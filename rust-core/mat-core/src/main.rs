//! mat-core executable — CLI + private stdin/stdout JSON-RPC daemon.

use mat_core::{
    atomic_state_write, parse_jsonrpc_line, read_state_json, recover_state,
    serialize_jsonrpc_response, write_boot_state, AppState, AudioState, EventLog,
    JsonRpcRequest, JsonRpcResponse,
};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const STATE_FILE: &str = "/data/adb/manual_audio_toggle/state.json";
const BOOT_STATE_FILE: &str = "/data/adb/manual_audio_toggle/boot_state";
const BOOT_FAILS_FILE: &str = "/data/adb/manual_audio_toggle/boot_fails";
const RECOVERY_FLAG_FILE: &str = "/data/adb/manual_audio_toggle/recovery_flag";
const MODULE_DIR: &str = "/data/adb/modules/manual_audio_toggle";
const LEGACY_PROP_FILE: &str = "/data/adb/modules/manual_audio_toggle/audio_state.prop";
const PROP_NAME: &str = "ro.audio.ignore_effects";

const RESETPROP_CANDIDATES: &[&str] = &[
    "/data/adb/magisk/resetprop",
    "/data/adb/ksu/bin/resetprop",
    "/data/adb/ap/bin/resetprop",
    "/debug_ramdisk/.magisk/mirror/system/bin/resetprop",
    "/system/bin/resetprop",
    "/system/xbin/resetprop",
    "/sbin/resetprop",
    "/vendor/bin/resetprop",
];

static DAEMON_LOG: LazyLock<Mutex<EventLog>> = LazyLock::new(|| Mutex::new(EventLog::new(200)));
static LAST_LATENCY_MS: AtomicU64 = AtomicU64::new(0);

fn log_event(entry: &str) {
    DAEMON_LOG.lock().unwrap_or_else(|e| e.into_inner()).log(entry);
}

fn daemon_uid() -> u32 {
    unsafe { libc::geteuid() }
}

fn detect_root_mgr() -> &'static str {
    let magisk = [
        "/data/adb/magisk",
        "/data/adb/magisk/magisk",
        "/debug_ramdisk/.magisk",
        "/sbin/magisk",
    ];
    let ksu = [
        "/data/adb/ksu",
        "/data/adb/ksud",
        "/data/adb/ksu/bin/resetprop",
    ];
    let apatch = [
        "/data/adb/ap",
        "/data/adb/apd",
        "/data/adb/ap/bin/resetprop",
        "/data/adb/apatch",
    ];
    if magisk.iter().any(|p| Path::new(p).exists()) {
        "Magisk"
    } else if ksu.iter().any(|p| Path::new(p).exists()) {
        "KernelSU"
    } else if apatch.iter().any(|p| Path::new(p).exists()) {
        "APatch"
    } else {
        "Unknown"
    }
}

fn resolve_resetprop() -> Option<PathBuf> {
    for cand in RESETPROP_CANDIDATES {
        let p = Path::new(cand);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in path_env.split(':') {
            let p = Path::new(dir).join("resetprop");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn read_prop_raw(resetprop: Option<&Path>, prop: &str) -> Option<String> {
    if let Some(rp) = resetprop {
        if let Ok(out) = Command::new(rp).arg(prop).output() {
            if out.status.success() {
                let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return if v.is_empty() { None } else { Some(v) };
            }
        }
    }
    let getprop = if Path::new("/system/bin/getprop").is_file() {
        "/system/bin/getprop"
    } else {
        "getprop"
    };
    let out = Command::new(getprop).arg(prop).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if v.is_empty() { None } else { Some(v) }
}

fn read_live_state_safe(resetprop: Option<&Path>) -> (AudioState, Option<String>) {
    match read_prop_raw(resetprop, PROP_NAME) {
        None => (AudioState::StockDefault, None),
        Some(v) if v.eq_ignore_ascii_case("true") => (AudioState::RawBypass, Some(v)),
        Some(v) if v.eq_ignore_ascii_case("false") => (AudioState::EffectsActive, Some(v)),
        Some(v) => (AudioState::EffectsActive, Some(v)),
    }
}

fn apply_audio_state(resetprop: Option<&Path>, target: &AudioState) -> Result<(), String> {
    let rp = resetprop.ok_or_else(|| "resetprop binary not found".to_string())?;
    match target {
        AudioState::EffectsActive | AudioState::RawBypass => {
            let val = if matches!(target, AudioState::RawBypass) {
                "true"
            } else {
                "false"
            };
            let out = Command::new(rp)
                .args(["-n", PROP_NAME, val])
                .output()
                .map_err(|e| format!("failed to exec resetprop: {}", e))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(format!("resetprop failed ({}): {}", out.status, err));
            }
            match read_prop_raw(Some(rp), PROP_NAME) {
                Some(actual) if actual == val => Ok(()),
                other => Err(format!("verify mismatch: expected {}, got {:?}", val, other)),
            }
        }
        AudioState::StockDefault => {
            if read_prop_raw(Some(rp), PROP_NAME).is_none() {
                return Ok(());
            }
            let out = Command::new(rp)
                .args(["--delete", PROP_NAME])
                .output()
                .map_err(|e| format!("failed to exec resetprop --delete: {}", e))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(format!("resetprop --delete failed ({}): {}", out.status, err));
            }
            match read_prop_raw(Some(rp), PROP_NAME) {
                None => Ok(()),
                Some(actual) => Err(format!("verify failed: prop still set to {}", actual)),
            }
        }
    }
}

fn read_selinux_mode() -> &'static str {
    match fs::read_to_string("/sys/fs/selinux/enforce") {
        Ok(s) => match s.trim() {
            "1" => "Enforcing",
            "0" => "Permissive",
            _ => "Unknown",
        },
        Err(_) => "Unknown",
    }
}

fn parse_proc_stat(stat: &str) -> Option<(char, u64)> {
    let idx = stat.rfind(')')?;
    let rest = stat.get(idx + 1..)?.trim();
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let state = fields.first()?.chars().next()?;
    let starttime = fields.get(19)?.parse::<u64>().ok()?;
    Some((state, starttime))
}

fn proc_uptime_secs() -> Option<f64> {
    let s = fs::read_to_string("/proc/uptime").ok()?;
    s.split_whitespace().next()?.parse::<f64>().ok()
}

fn clock_ticks_per_sec() -> f64 {
    let t = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if t > 0 { t as f64 } else { 100.0 }
}

fn pid_alive_not_zombie(pid: u32) -> bool {
    let stat_path = format!("/proc/{}/stat", pid);
    let stat = match fs::read_to_string(stat_path) {
        Ok(s) => s,
        Err(_) => return false,
    };
    match parse_proc_stat(&stat) {
        Some((ch, _)) => ch != 'Z' && ch != 'X',
        None => false,
    }
}

fn find_audioserver_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Ok(pid) = name.to_string_lossy().parse::<u32>() else {
            continue;
        };
        let comm_path = format!("/proc/{}/comm", pid);
        let Ok(comm) = fs::read_to_string(comm_path) else {
            continue;
        };
        if comm.trim() == "audioserver" && pid_alive_not_zombie(pid) {
            pids.push(pid);
        }
    }
    pids.sort_unstable();
    pids
}

fn audioserver_info() -> (Option<u32>, Option<u64>) {
    let pids = find_audioserver_pids();
    let Some(&pid) = pids.first() else {
        return (None, None);
    };
    let uptime = proc_uptime_secs();
    let stat = fs::read_to_string(format!("/proc/{}/stat", pid)).ok();
    let proc_up = match (uptime, stat.as_deref().and_then(parse_proc_stat)) {
        (Some(sys_up), Some((_, start_ticks))) => {
            let start_sec = start_ticks as f64 / clock_ticks_per_sec();
            if sys_up >= start_sec {
                Some((sys_up - start_sec) as u64)
            } else {
                None
            }
        }
        _ => None,
    };
    (Some(pid), proc_up)
}

#[derive(Debug, Clone, serde::Serialize)]
struct RestartReport {
    old_pid: Option<u32>,
    new_pid: Option<u32>,
    restarted: bool,
    latency_ms: u64,
    error: Option<String>,
}

fn supervise_audioserver_safe() -> RestartReport {
    let start = Instant::now();
    let old_pids = find_audioserver_pids();
    let old_pid = old_pids.first().copied();

    if !old_pids.is_empty() {
        for &pid in &old_pids {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGTERM);
            }
        }
        let term_deadline = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < term_deadline {
            if old_pids.iter().all(|&p| !pid_alive_not_zombie(p)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        let survivors: Vec<u32> = old_pids
            .iter()
            .copied()
            .filter(|&p| pid_alive_not_zombie(p))
            .collect();
        if !survivors.is_empty() {
            for &pid in &survivors {
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGKILL);
                }
            }
            let kill_deadline = Instant::now() + Duration::from_millis(2500);
            while Instant::now() < kill_deadline {
                if survivors.iter().all(|&p| !pid_alive_not_zombie(p)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let still_alive: Vec<u32> = survivors
                .iter()
                .copied()
                .filter(|&p| pid_alive_not_zombie(p))
                .collect();
            if !still_alive.is_empty() {
                let lat = start.elapsed().as_millis() as u64;
                LAST_LATENCY_MS.store(lat, Ordering::Relaxed);
                return RestartReport {
                    old_pid,
                    new_pid: None,
                    restarted: false,
                    latency_ms: lat,
                    error: Some(format!("audioserver pid(s) {:?} could not be stopped", still_alive)),
                };
            }
        }
    }

    let wait_deadline = Instant::now() + Duration::from_secs(12);
    let mut stable_candidate: Option<u32> = None;
    let mut new_pid: Option<u32> = None;

    while Instant::now() < wait_deadline {
        let cur = find_audioserver_pids().first().copied();
        if let Some(pid) = cur {
            if Some(pid) != old_pid {
                if stable_candidate == Some(pid) {
                    new_pid = Some(pid);
                    break;
                } else {
                    stable_candidate = Some(pid);
                }
            } else {
                stable_candidate = None;
            }
        } else {
            stable_candidate = None;
        }
        std::thread::sleep(Duration::from_millis(300));
    }

    let lat = start.elapsed().as_millis() as u64;
    LAST_LATENCY_MS.store(lat, Ordering::Relaxed);

    if new_pid.is_none() {
        RestartReport {
            old_pid,
            new_pid: None,
            restarted: old_pid.is_some(),
            latency_ms: lat,
            error: Some("audioserver did not restart with a stable new PID within 12s".to_string()),
        }
    } else {
        RestartReport {
            old_pid,
            new_pid,
            restarted: true,
            latency_ms: lat,
            error: None,
        }
    }
}

fn boot_state_str(s: &AudioState) -> &'static str {
    match s {
        AudioState::RawBypass => "true",
        AudioState::EffectsActive => "false",
        AudioState::StockDefault => "unset",
    }
}

fn parse_audio_state(s: &str) -> Option<AudioState> {
    match s.trim().to_ascii_lowercase().as_str() {
        "effects active" | "effects_active" | "false" => Some(AudioState::EffectsActive),
        "raw bypass" | "raw_bypass" | "true" => Some(AudioState::RawBypass),
        "stock default" | "stock_default" | "unset" => Some(AudioState::StockDefault),
        _ => None,
    }
}

fn atomic_write_file(path: &Path, content: &str, mode: u32) -> Result<(), String> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {} failed: {}", dir.display(), e))?;
    let tmp = path.with_extension("mat_tmp");
    let res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
        fs::rename(&tmp, path)?;
        let d = File::open(dir)?;
        d.sync_all()?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("write {} failed: {}", path.display(), e));
    }
    Ok(())
}

fn load_state() -> AppState {
    let p = Path::new(STATE_FILE);
    read_state_json(p).unwrap_or_else(|_| {
        if p.exists() {
            recover_state(p)
        } else {
            AppState::default()
        }
    })
}

fn save_state(state: &AppState) -> Result<(), String> {
    let json = serde_json::to_string(state).map_err(|e| e.to_string())?;
    atomic_state_write(Path::new(STATE_FILE), &json)
        .map_err(|e| format!("state.json write failed: {}", e))?;
    write_boot_state(Path::new(BOOT_STATE_FILE), boot_state_str(&state.desired_state))
        .map_err(|e| format!("boot_state write failed: {}", e))?;
    Ok(())
}

fn build_module_prop() -> String {
    "id=manual_audio_toggle\n\
name=Manual Audio Toggle (Boot Hook)\n\
version=v4.0\n\
versionCode=4\n\
author=@TimeToCookBro\n\
description=Lightweight crash-safe boot hook for ro.audio.ignore_effects (no system mount).\n"
        .to_string()
}

fn build_post_fs_data_sh() -> String {
    r#"#!/system/bin/sh
# post-fs-data.sh — Manual Audio Toggle boot hook (v4.0)
# Credits: @TimeToCookBro

APP_DIR="/data/adb/manual_audio_toggle"
BOOT_STATE_FILE="$APP_DIR/boot_state"
BOOT_FAILS_FILE="$APP_DIR/boot_fails"
RECOVERY_FLAG="$APP_DIR/recovery_flag"
PROP="ro.audio.ignore_effects"

mkdir -p "$APP_DIR"

log_msg() {
    if command -v log >/dev/null 2>&1; then
        log -p "$1" -t ManualAudioToggle "$2"
    fi
}

RESETPROP=""
for c in \
    /data/adb/magisk/resetprop \
    /data/adb/ksu/bin/resetprop \
    /data/adb/ap/bin/resetprop \
    /debug_ramdisk/.magisk/mirror/system/bin/resetprop \
    /system/bin/resetprop \
    /system/xbin/resetprop \
    /sbin/resetprop \
    /vendor/bin/resetprop; do
    if [ -x "$c" ]; then
        RESETPROP="$c"
        break
    fi
done
if [ -z "$RESETPROP" ]; then
    RESETPROP="$(command -v resetprop 2>/dev/null || true)"
fi
if [ -z "$RESETPROP" ]; then
    log_msg e "resetprop not found during post-fs-data"
    exit 0
fi

VALUE="unset"
if [ -f "$BOOT_STATE_FILE" ]; then
    RAW="$(tr -d '\r\n\t ' < "$BOOT_STATE_FILE" 2>/dev/null || true)"
    case "$RAW" in
        true) VALUE="true" ;;
        false) VALUE="false" ;;
        unset|"") VALUE="unset" ;;
        *)
            log_msg w "invalid boot_state '$RAW', defaulting to unset"
            VALUE="unset"
            ;;
    esac
fi

FAILS=0
if [ -f "$BOOT_FAILS_FILE" ]; then
    RAW_FAILS="$(tr -d '\r\n\t ' < "$BOOT_FAILS_FILE" 2>/dev/null || true)"
    case "$RAW_FAILS" in
        ''|*[!0-9]*) FAILS=0 ;;
        *) FAILS="$RAW_FAILS" ;;
    esac
fi

if [ "$FAILS" -ge 2 ]; then
    log_msg w "boot_fails=$FAILS >= 2; auto-reverting to Stock Default (unset)"
    printf 'unset\n' > "$BOOT_STATE_FILE"
    printf '1\n' > "$RECOVERY_FLAG"
    printf '0\n' > "$BOOT_FAILS_FILE"
    "$RESETPROP" --delete "$PROP" 2>/dev/null || true
    exit 0
fi

case "$VALUE" in
    true|false)
        # Persist incremented boot_fails before applying; service.sh resets to 0 after stable boot.
        printf '%s\n' "$((FAILS + 1))" > "$BOOT_FAILS_FILE"
        if "$RESETPROP" -n "$PROP" "$VALUE"; then
            log_msg i "applied $PROP=$VALUE (boot attempt $((FAILS + 1)))"
        else
            log_msg e "failed to apply $PROP=$VALUE"
        fi
        ;;
    unset)
        printf '0\n' > "$BOOT_FAILS_FILE"
        "$RESETPROP" --delete "$PROP" 2>/dev/null || true
        log_msg i "stock default (unset); deleted override if present"
        ;;
esac

exit 0
"#
    .to_string()
}

fn build_service_sh() -> String {
    r#"#!/system/bin/sh
# service.sh — Manual Audio Toggle boot-stability verifier (v4.0)
# Credits: @TimeToCookBro

APP_DIR="/data/adb/manual_audio_toggle"
BOOT_FAILS_FILE="$APP_DIR/boot_fails"

mkdir -p "$APP_DIR"

log_msg() {
    if command -v log >/dev/null 2>&1; then
        log -p "$1" -t ManualAudioToggle "$2"
    fi
}

audioserver_running() {
    if command -v pidof >/dev/null 2>&1; then
        pidof audioserver >/dev/null 2>&1 && return 0
    fi
    for comm in /proc/[0-9]*/comm; do
        if [ -r "$comm" ]; then
            if [ "$(tr -d '\r\n ' < "$comm" 2>/dev/null)" = "audioserver" ]; then
                return 0
            fi
        fi
    done
    return 1
}

WAITED=0
BOOTED=""
while [ "$WAITED" -lt 90 ]; do
    if [ -x /system/bin/getprop ]; then
        BOOTED="$(/system/bin/getprop sys.boot_completed 2>/dev/null | tr -d '\r\n ')"
    else
        BOOTED="$(getprop sys.boot_completed 2>/dev/null | tr -d '\r\n ')"
    fi
    if [ "$BOOTED" = "1" ]; then
        break
    fi
    WAITED=$((WAITED + 1))
    sleep 1
done

if [ "$BOOTED" != "1" ]; then
    log_msg w "sys.boot_completed did not reach 1 within 90s; leaving boot_fails intact"
    exit 0
fi

# Confirm audioserver is alive across two checks before clearing boot_fails.
CHECK=0
STABLE=0
while [ "$CHECK" -lt 10 ]; do
    if audioserver_running; then
        STABLE=$((STABLE + 1))
        if [ "$STABLE" -ge 2 ]; then
            printf '0\n' > "$BOOT_FAILS_FILE"
            log_msg i "boot completed and audioserver stable; reset boot_fails=0"
            exit 0
        fi
    else
        STABLE=0
    fi
    CHECK=$((CHECK + 1))
    sleep 2
done

log_msg w "audioserver not stable after boot; leaving boot_fails intact"
exit 0
"#
    .to_string()
}

fn verify_boot_hook_inner() -> (bool, String, Vec<String>) {
    let dir = Path::new(MODULE_DIR);
    if !dir.is_dir() {
        return (false, "Not Installed".to_string(), vec![]);
    }
    if Path::new(LEGACY_PROP_FILE).exists() && !dir.join("service.sh").exists() {
        return (false, "Legacy v3.0".to_string(), vec!["legacy audio_state.prop present without service.sh".to_string()]);
    }
    let mut issues = Vec::new();
    let checks = [
        ("module.prop", build_module_prop(), false),
        ("post-fs-data.sh", build_post_fs_data_sh(), true),
        ("service.sh", build_service_sh(), true),
    ];
    for (name, expected, need_exec) in checks {
        let p = dir.join(name);
        match fs::read_to_string(&p) {
            Err(_) => issues.push(format!("missing {}", name)),
            Ok(actual) => {
                if actual.contains('\r') {
                    issues.push(format!("{} has CRLF line endings", name));
                }
                if actual != expected {
                    issues.push(format!("{} content differs from v4.0", name));
                }
                if need_exec {
                    if let Ok(meta) = fs::metadata(&p) {
                        if meta.permissions().mode() & 0o111 == 0 {
                            issues.push(format!("{} is not executable", name));
                        }
                    }
                }
            }
        }
    }
    if dir.join("system").exists() {
        issues.push("stale system/ directory still exists".to_string());
    }
    if issues.is_empty() {
        let status = if Path::new(RECOVERY_FLAG_FILE).exists() {
            "Recovery Triggered"
        } else {
            "Installed v4.0"
        };
        (true, status.to_string(), issues)
    } else {
        (false, "Outdated / Modified".to_string(), issues)
    }
}

fn method_get_diagnostics(resetprop: Option<&Path>) -> serde_json::Value {
    let state = load_state();
    let (live, raw_prop) = read_live_state_safe(resetprop);
    let (as_pid, as_uptime) = audioserver_info();
    let (_bh_ok, bh_status, bh_issues) = verify_boot_hook_inner();
    let recovery_flag = Path::new(RECOVERY_FLAG_FILE).exists() || state.boot_recovery_triggered;
    serde_json::json!({
        "root_manager": detect_root_mgr(),
        "resetprop": resetprop.map(|p| p.to_string_lossy().to_string()),
        "selinux": read_selinux_mode(),
        "audioserver_pid": as_pid,
        "audioserver_uptime_sec": as_uptime,
        "daemon_uid": daemon_uid(),
        "daemon_pid": std::process::id(),
        "boot_hook_status": bh_status,
        "boot_hook_issues": bh_issues,
        "desired": state.desired_state.as_label(),
        "live": live.as_label(),
        "raw_prop": raw_prop,
        "in_sync": state.desired_state == live,
        "recovery_flag": recovery_flag,
        "consecutive_restart_fails": state.consecutive_restart_fails,
        "last_latency_ms": LAST_LATENCY_MS.load(Ordering::Relaxed),
    })
}

fn method_set_state(resetprop: Option<&Path>, params: &Option<serde_json::Value>) -> serde_json::Value {
    let state_str = params
        .as_ref()
        .and_then(|p| p.get("state"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let restart = params
        .as_ref()
        .and_then(|p| p.get("restart"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let Some(target) = parse_audio_state(state_str) else {
        return serde_json::json!({"ok": false, "error": format!("invalid state: {}", state_str)});
    };

    if let Err(err) = apply_audio_state(resetprop, &target) {
        log_event(&format!("set_state {} failed: {}", target.as_label(), err));
        return serde_json::json!({"ok": false, "error": err});
    }

    let mut state = load_state();
    state.desired_state = target.clone();
    state.boot_recovery_triggered = false;
    if let Err(err) = save_state(&state) {
        log_event(&format!("save_state failed: {}", err));
        return serde_json::json!({"ok": false, "error": err});
    }

    let mut restart_report: Option<RestartReport> = None;
    let mut auto_reverted = false;

    if restart {
        let rep = supervise_audioserver_safe();
        if rep.error.is_some() {
            state.consecutive_restart_fails = state.consecutive_restart_fails.saturating_add(1);
            if state.consecutive_restart_fails >= 2 {
                let _ = apply_audio_state(resetprop, &AudioState::StockDefault);
                state.desired_state = AudioState::StockDefault;
                state.boot_recovery_triggered = true;
                let _ = atomic_write_file(Path::new(RECOVERY_FLAG_FILE), "1\n", 0o644);
                auto_reverted = true;
                log_event("2 consecutive restart failures; auto-reverted to Stock Default");
            }
            let _ = save_state(&state);
        } else if state.consecutive_restart_fails != 0 {
            state.consecutive_restart_fails = 0;
            let _ = save_state(&state);
        }
        restart_report = Some(rep);
    }

    let (live, _) = read_live_state_safe(resetprop);
    let in_sync = state.desired_state == live;
    log_event(&format!(
        "set_state requested={} live={} in_sync={} restart={} latency_ms={}",
        target.as_label(),
        live.as_label(),
        in_sync,
        restart,
        LAST_LATENCY_MS.load(Ordering::Relaxed)
    ));

    let err_msg = if auto_reverted {
        Some("audioserver failed twice; auto-reverted to Stock Default".to_string())
    } else {
        restart_report.as_ref().and_then(|r| r.error.clone())
    };

    serde_json::json!({
        "ok": err_msg.is_none(),
        "live": live.as_label(),
        "desired": state.desired_state.as_label(),
        "in_sync": in_sync,
        "restart": restart_report,
        "auto_reverted": auto_reverted,
        "error": err_msg,
    })
}

fn method_recover_stock(resetprop: Option<&Path>) -> serde_json::Value {
    let prop_res = apply_audio_state(resetprop, &AudioState::StockDefault);
    let mut state = load_state();
    state.desired_state = AudioState::StockDefault;
    state.boot_recovery_triggered = false;
    state.consecutive_restart_fails = 0;
    let save_res = save_state(&state);
    let _ = fs::remove_file(RECOVERY_FLAG_FILE);
    let _ = atomic_write_file(Path::new(BOOT_FAILS_FILE), "0\n", 0o644);
    let rep = supervise_audioserver_safe();
    let (live, _) = read_live_state_safe(resetprop);
    let err = prop_res
        .err()
        .or_else(|| save_res.err())
        .or_else(|| rep.error.clone());
    log_event(&format!(
        "recover_stock ok={} live={} latency_ms={}",
        err.is_none(),
        live.as_label(),
        rep.latency_ms
    ));
    serde_json::json!({
        "ok": err.is_none(),
        "live": live.as_label(),
        "desired": state.desired_state.as_label(),
        "in_sync": state.desired_state == live,
        "restart": rep,
        "error": err,
    })
}

fn method_install_boot_hook() -> serde_json::Value {
    let dir = Path::new(MODULE_DIR);
    let r1 = atomic_write_file(&dir.join("module.prop"), &build_module_prop(), 0o644);
    let r2 = atomic_write_file(&dir.join("post-fs-data.sh"), &build_post_fs_data_sh(), 0o755);
    let r3 = atomic_write_file(&dir.join("service.sh"), &build_service_sh(), 0o755);
    let sys_dir = dir.join("system");
    let mount_file = sys_dir.join("mount.file");
    if mount_file.is_file() {
        if let Ok(m) = fs::metadata(&mount_file) {
            if m.len() == 0 {
                let _ = fs::remove_file(&mount_file);
            }
        }
    }
    if sys_dir.is_dir() {
        let _ = fs::remove_dir(&sys_dir);
    }
    if let Err(err) = r1.and(r2).and(r3) {
        log_event(&format!("install_boot_hook failed: {}", err));
        return serde_json::json!({"ok": false, "status": "Error", "error": err});
    }
    let state = load_state();
    let _ = write_boot_state(Path::new(BOOT_STATE_FILE), boot_state_str(&state.desired_state));
    let (ok, status, issues) = verify_boot_hook_inner();
    log_event(&format!("install_boot_hook ok={} status={}", ok, status));
    serde_json::json!({
        "ok": ok,
        "status": status,
        "issues": issues,
        "message": if ok { "Boot hook v4.0 installed & verified (reboot to activate)" } else { "Installed with verification warnings" }
    })
}

fn method_verify_boot_hook() -> serde_json::Value {
    let (ok, status, issues) = verify_boot_hook_inner();
    log_event(&format!("verify_boot_hook ok={} status={}", ok, status));
    serde_json::json!({
        "ok": ok,
        "status": status,
        "issues": issues,
        "message": if issues.is_empty() {
            format!("Boot hook status: {}", status)
        } else {
            format!("{}: {}", status, issues.join("; "))
        }
    })
}

fn method_remove_boot_hook() -> serde_json::Value {
    let dir = Path::new(MODULE_DIR);
    let res = if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| format!("remove failed: {}", e))
    } else {
        Ok(())
    };
    let _ = fs::remove_file(BOOT_FAILS_FILE);
    let _ = fs::remove_file(RECOVERY_FLAG_FILE);
    match res {
        Ok(()) => {
            log_event("remove_boot_hook ok");
            serde_json::json!({"ok": true, "status": "Not Installed", "message": "Boot hook removed"})
        }
        Err(err) => {
            log_event(&format!("remove_boot_hook failed: {}", err));
            serde_json::json!({"ok": false, "error": err})
        }
    }
}

fn parse_legacy_v3_prop(content: &str) -> Option<AudioState> {
    let trimmed = content.trim().trim_matches('\r');
    match trimmed.to_ascii_lowercase().as_str() {
        "true" => return Some(AudioState::RawBypass),
        "false" => return Some(AudioState::EffectsActive),
        _ => {}
    }
    for line in content.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            if k.trim() == PROP_NAME {
                return match v.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" => Some(AudioState::RawBypass),
                    "false" | "0" => Some(AudioState::EffectsActive),
                    _ => None,
                };
            }
        }
    }
    None
}

fn method_migrate_legacy() -> serde_json::Value {
    let state_path = Path::new(STATE_FILE);
    if state_path.exists() && read_state_json(state_path).is_ok() {
        return serde_json::json!({
            "ok": true,
            "migrated": false,
            "message": "state.json already exists; skipped overwrite"
        });
    }
    let legacy = Path::new(LEGACY_PROP_FILE);
    if !legacy.is_file() {
        return serde_json::json!({
            "ok": true,
            "migrated": false,
            "message": "No legacy audio_state.prop found"
        });
    }
    let content = match fs::read_to_string(legacy) {
        Ok(c) => c,
        Err(e) => return serde_json::json!({"ok": false, "error": format!("read failed: {}", e)}),
    };
    let Some(migrated_state) = parse_legacy_v3_prop(&content) else {
        return serde_json::json!({"ok": false, "error": format!("unrecognized legacy value: {:?}", content.trim())});
    };
    let mut state = AppState::default();
    state.desired_state = migrated_state.clone();
    if let Err(err) = save_state(&state) {
        return serde_json::json!({"ok": false, "error": err});
    }
    log_event(&format!("migrated legacy v3.0 state -> {}", migrated_state.as_label()));
    serde_json::json!({
        "ok": true,
        "migrated": true,
        "desired": migrated_state.as_label(),
        "message": format!("Migrated v3.0 state: {}", migrated_state.as_label())
    })
}

fn method_logs() -> serde_json::Value {
    let logs = DAEMON_LOG.lock().unwrap_or_else(|e| e.into_inner()).get_logs();
    serde_json::json!({"logs": logs})
}

fn dispatch(resetprop: Option<&Path>, req: JsonRpcRequest) -> JsonRpcResponse {
    let id = req.id.clone();
    let result = match req.method.as_str() {
        "get_state" | "get_diagnostics" => Some(method_get_diagnostics(resetprop)),
        "set_state" => Some(method_set_state(resetprop, &req.params)),
        "recover_stock" => Some(method_recover_stock(resetprop)),
        "install_boot_hook" => Some(method_install_boot_hook()),
        "verify_boot_hook" => Some(method_verify_boot_hook()),
        "remove_boot_hook" => Some(method_remove_boot_hook()),
        "migrate_legacy" => Some(method_migrate_legacy()),
        "logs" => Some(method_logs()),
        "restart_audioserver" => Some(serde_json::json!(supervise_audioserver_safe())),
        "boot_hook_scripts" => Some(serde_json::json!({
            "module_prop": build_module_prop(),
            "post_fs_data": build_post_fs_data_sh(),
            "service_sh": build_service_sh(),
        })),
        _ => None,
    };
    match result {
        Some(v) => JsonRpcResponse::ok(id, v),
        None => JsonRpcResponse::err(id, -32601, format!("method not found: {}", req.method)),
    }
}

fn run_daemon() -> std::process::ExitCode {
    log_event(&format!("mat-core daemon started uid={} pid={}", daemon_uid(), std::process::id()));
    let resetprop = resolve_resetprop();
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                log_event(&format!("stdin read error: {}", e));
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let req = match parse_jsonrpc_line(&line) {
            Some(r) => r,
            None => {
                let resp = JsonRpcResponse::err(serde_json::Value::Null, -32700, "parse error");
                let _ = writeln!(out, "{}", serialize_jsonrpc_response(&resp));
                let _ = out.flush();
                continue;
            }
        };
        let resp = dispatch(resetprop.as_deref(), req);
        let out_str = serialize_jsonrpc_response(&resp);
        if writeln!(out, "{}", out_str).is_err() {
            break;
        }
        if out.flush().is_err() {
            break;
        }
    }
    log_event("mat-core daemon stopping");
    std::process::ExitCode::SUCCESS
}

fn dump_scripts(dir: &Path) -> std::process::ExitCode {
    if let Err(e) = atomic_write_file(&dir.join("module.prop"), &build_module_prop(), 0o644)
        .and_then(|_| atomic_write_file(&dir.join("post-fs-data.sh"), &build_post_fs_data_sh(), 0o755))
        .and_then(|_| atomic_write_file(&dir.join("service.sh"), &build_service_sh(), 0o755))
    {
        eprintln!("dump-scripts failed: {}", e);
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: mat-core daemon | dump-scripts <dir>");
        return std::process::ExitCode::FAILURE;
    }
    match args[1].as_str() {
        "daemon" => run_daemon(),
        "dump-scripts" => {
            if args.len() < 3 {
                eprintln!("usage: mat-core dump-scripts <dir>");
                return std::process::ExitCode::FAILURE;
            }
            dump_scripts(Path::new(&args[2]))
        }
        _ => {
            eprintln!("unknown subcommand: {}", args[1]);
            std::process::ExitCode::FAILURE
        }
    }
}
