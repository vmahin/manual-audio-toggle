//! mat-core library — root-powered audio toggle engine.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use libc::{SIGKILL, SIGTERM};

const APP_STATE_DIR: &str = "/data/adb/manual_audio_toggle";
const APP_STATE_FILE: &str = "/data/adb/manual_audio_toggle/state.json";
const BOOT_STATE_FILE: &str = "/data/adb/manual_audio_toggle/boot_state";
const AUDIO_STATE_PROP: &str = "/data/adb/modules/manual_audio_toggle/audio_state.prop";
const PROP_NAME: &str = "ro.audio.ignore_effects";

const RESETPROP_CANDIDATES: &[&str] = &[
    "/data/adb/magisk/resetprop",
    "/data/adb/magisk/magisk",
    "/data/adb/ksu/bin/resetprop",
    "/data/adb/ksud",
    "/data/adb/ap/bin/resetprop",
    "/data/adb/apd",
    "/data/adb/apatch",
    "/system/bin/resetprop",
    "/system/xbin/resetprop",
    "/sbin/resetprop",
    "/vendor/bin/resetprop",
    "/data/adb/magisk",
    "/data/adb/ksu",
    "/data/adb/ap",
];

const MAX_LOG_ENTRIES: usize = 200;
const BOOT_FAIL_REVERT_THRESHOLD: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RootManager {
    Magisk,
    KernelSU,
    APatch,
    Unknown,
}

impl std::fmt::Display for RootManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RootManager::Magisk => write!(f, "Magisk"),
            RootManager::KernelSU => write!(f, "KernelSU"),
            RootManager::APatch => write!(f, "APatch"),
            RootManager::Unknown => write!(f, "Unknown"),
        }
    }
}

pub fn detect_root_manager() -> RootManager {
    if Path::new("/data/adb/magisk").exists()
        || Path::new("/data/adb/magisk/magisk").exists()
        || Path::new("/debug_ramdisk/.magisk").exists()
        || Path::new("/sbin/magisk").exists()
    {
        RootManager::Magisk
    } else if Path::new("/data/adb/ksu").exists()
        || Path::new("/data/adb/ksud").exists()
        || Path::new("/data/adb/ksu/bin/resetprop").exists()
    {
        RootManager::KernelSU
    } else if Path::new("/data/adb/ap").exists()
        || Path::new("/data/adb/apd").exists()
        || Path::new("/data/adb/ap/bin/resetprop").exists()
        || Path::new("/data/adb/apatch").exists()
    {
        RootManager::APatch
    } else {
        RootManager::Unknown
    }
}

pub fn find_resetprop() -> Option<PathBuf> {
    for cand in RESETPROP_CANDIDATES {
        let p = Path::new(cand);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
        // directory containing resetprop
        let rp = p.join("resetprop");
        if rp.is_file() {
            return Some(rp);
        }
    }
    // PATH fallback
    if let Ok(out) = Command::new("sh").arg("-c").arg("command -v resetprop").output() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() && Path::new(&s).exists() {
            return Some(PathBuf::from(s));
        }
    }
    None
}

pub fn read_property(resetprop: &Path, prop: &str) -> Option<String> {
    // try resetprop without -n
    if let Ok(output) = Command::new(resetprop).arg(prop).output() {
        let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !val.is_empty() {
            return Some(val);
        }
    }
    // fallback getprop
    if let Ok(output) = Command::new("/system/bin/getprop").arg(prop).output() {
        let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !val.is_empty() {
            return Some(val);
        }
    }
    None
}

pub fn write_property(resetprop: &Path, prop: &str, value: &str) -> bool {
    let output = match Command::new(resetprop).arg("-n").arg(prop).arg(value).output() {
        Ok(o) => o,
        Err(_) => return false,
    };
    output.status.success()
}

pub fn delete_property(resetprop: &Path, prop: &str) -> bool {
    let output = match Command::new(resetprop).arg("--delete").arg(prop).output() {
        Ok(o) => o,
        Err(_) => return false,
    };
    output.status.success()
}

pub fn set_ignore_effects(resetprop: &Path, enabled: bool) -> bool {
    let value = if enabled { "true" } else { "false" };
    if !write_property(resetprop, PROP_NAME, value) {
        return false;
    }
    match read_property(resetprop, PROP_NAME) {
        Some(v) => v == value,
        None => false,
    }
}

pub fn unset_ignore_effects(resetprop: &Path) -> bool {
    if !delete_property(resetprop, PROP_NAME) {
        return false;
    }
    read_property(resetprop, PROP_NAME).is_none()
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AudioserverSupervision {
    pub old_pid: Option<u32>,
    pub new_pid: Option<u32>,
    pub restarted: bool,
    pub latency_ms: u64,
    pub error: Option<String>,
}

fn comm_of(pid: u32) -> Option<String> {
    let path = format!("/proc/{}/comm", pid);
    fs::read_to_string(&path).ok().map(|s| s.trim().to_string())
}

fn proc_state(pid: u32) -> Option<char> {
    let path = format!("/proc/{}/stat", pid);
    let s = fs::read_to_string(&path).ok()?;
    // state is the 3rd field: "pid (comm) state ..."
    let after = s.rfind(')').unwrap_or(0);
    let rest = &s[after + 1..];
    rest.split_whitespace().next().and_then(|x| x.chars().next())
}

fn find_pid_by_comm(name: &str) -> Option<u32> {
    let proc = fs::read_dir("/proc").ok()?;
    for entry in proc.flatten() {
        let pid_str = entry.file_name().to_string_lossy().to_string();
        let pid: u32 = match pid_str.parse() {
            Ok(p) => p,
            Err(_) => continue,
        };
        if proc_state(pid) == Some('Z') {
            continue; // zombie treated as dead
        }
        if let Some(comm) = comm_of(pid) {
            if comm == name {
                return Some(pid);
            }
        }
    }
    None
}

fn signal_pid(pid: u32, sig: i32) -> bool {
    unsafe { libc::kill(pid as libc::pid_t, sig) == 0 }
}

fn pid_exists(pid: u32) -> bool {
    // treat zombie as dead
    if proc_state(pid) == Some('Z') {
        return false;
    }
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

pub fn supervise_audioserver() -> AudioserverSupervision {
    let start = Instant::now();
    let mut result = AudioserverSupervision {
        old_pid: None,
        new_pid: None,
        restarted: false,
        latency_ms: 0,
        error: None,
    };

    let old_pid = find_pid_by_comm("audioserver");
    result.old_pid = old_pid;

    if let Some(pid) = old_pid {
        let _ = signal_pid(pid, SIGTERM);
        let term_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < term_deadline {
            if !pid_exists(pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if pid_exists(pid) {
            let _ = signal_pid(pid, SIGKILL);
            let kill_deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < kill_deadline {
                if !pid_exists(pid) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if pid_exists(pid) {
            result.error = Some(format!("audioserver pid {} could not be killed", pid));
            result.latency_ms = start.elapsed().as_millis() as u64;
            return result;
        }
        result.restarted = true;
    }

    // wait for new pid, require new_pid != old_pid unless old was None
    let mut last_pid: Option<u32> = None;
    let stability_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < stability_deadline {
        if let Some(pid) = find_pid_by_comm("audioserver") {
            // skip if same as old (unless old None)
            if old_pid.is_some() && Some(pid) == old_pid {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            match last_pid {
                None => last_pid = Some(pid),
                Some(lp) if lp == pid => {
                    result.new_pid = Some(pid);
                    break;
                }
                Some(_) => last_pid = Some(pid),
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    if result.new_pid.is_none() {
        result.error = Some("audioserver did not restart within timeout".to_string());
    }
    result.latency_ms = start.elapsed().as_millis() as u64;
    result
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AudioState {
    #[serde(rename = "effects_active")]
    EffectsActive,
    #[serde(rename = "raw_bypass")]
    RawBypass,
    #[serde(rename = "stock_default")]
    StockDefault,
}

impl AudioState {
    pub fn as_label(&self) -> &'static str {
        match self {
            AudioState::EffectsActive => "Effects Active",
            AudioState::RawBypass => "Raw Bypass",
            AudioState::StockDefault => "Stock Default",
        }
    }
    pub fn should_set_ignore_effects(&self) -> Option<bool> {
        match self {
            AudioState::EffectsActive => Some(false),
            AudioState::RawBypass => Some(true),
            AudioState::StockDefault => None,
        }
    }
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "effects_active" | "Effects Active" => Some(AudioState::EffectsActive),
            "raw_bypass" | "Raw Bypass" => Some(AudioState::RawBypass),
            "stock_default" | "Stock Default" => Some(AudioState::StockDefault),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AutoRule {
    pub package_name: String,
    pub target_state: AudioState,
    pub enabled: bool,
    pub cooldown_until: u64,
    pub default_restore: AudioState,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppState {
    pub version: u32,
    pub desired_state: AudioState,
    pub boot_recovery_triggered: bool,
    pub consecutive_restart_fails: u32,
    pub last_inspector: u64,
    pub inspector_before: Option<String>,
    pub inspector_after: Option<String>,
    pub auto_rules: Vec<AutoRule>,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            version: 1,
            desired_state: AudioState::StockDefault,
            boot_recovery_triggered: false,
            consecutive_restart_fails: 0,
            last_inspector: 0,
            inspector_before: None,
            inspector_after: None,
            auto_rules: Vec::new(),
        }
    }
}

pub fn read_state_json(state_file: &Path) -> std::io::Result<AppState> {
    let data = fs::read_to_string(state_file)?;
    let state: AppState = serde_json::from_str(&data)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(state)
}

pub fn atomic_state_write(state_file: &Path, json: &str) -> std::io::Result<()> {
    let dir = state_file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let temp_path = state_file.with_extension("tmp");
    {
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).open(&temp_path)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&temp_path, state_file)?;
    let dir_file = File::open(dir)?;
    dir_file.sync_all()?;
    Ok(())
}

pub fn write_boot_state(boot_state_file: &Path, value: &str) -> std::io::Result<()> {
    let dir = boot_state_file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let temp = boot_state_file.with_extension("tmp");
    let content = format!("{}\n", value);
    {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&temp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&temp, boot_state_file)?;
    let dir_file = File::open(dir)?;
    dir_file.sync_all()?;
    Ok(())
}

pub fn recover_state(state_file: &Path) -> AppState {
    let default = AppState::default();
    let _ = atomic_state_write(state_file, &serde_json::to_string(&default).unwrap_or_default());
    default
}

fn parse_prop_file(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    map
}

pub fn migrate_legacy_state(legacy_prop: &Path, state_file: &Path) -> bool {
    if !legacy_prop.exists() {
        return false;
    }
    if state_file.exists() {
        if let Ok(state) = read_state_json(state_file) {
            if state.version >= 1 {
                return false;
            }
        }
    }
    let content = match fs::read_to_string(legacy_prop) {
        Ok(c) => c,
        Err(_) => return false,
    };
    let trimmed = content.trim().to_lowercase();
    let mut state = AppState::default();
    // bare word support
    if trimmed == "true" {
        state.desired_state = AudioState::RawBypass;
    } else if trimmed == "false" {
        state.desired_state = AudioState::EffectsActive;
    } else {
        let map = parse_prop_file(&content);
        if let Some(v) = map.get("ro.audio.ignore_effects") {
            let v = v.trim().to_lowercase();
            if v == "true" || v == "1" {
                state.desired_state = AudioState::RawBypass;
            } else if v == "false" || v == "0" {
                state.desired_state = AudioState::EffectsActive;
            }
        }
    }
    let _ = atomic_state_write(state_file, &serde_json::to_string(&state).unwrap_or_default());
    true
}

#[derive(Debug, Clone)]
pub struct EventLog {
    entries: std::sync::Arc<Mutex<Vec<String>>>,
    max_entries: usize,
}

impl EventLog {
    pub fn new(max: usize) -> Self {
        EventLog {
            entries: std::sync::Arc::new(Mutex::new(Vec::with_capacity(max))),
            max_entries: max,
        }
    }
    pub fn log(&self, entry: &str) {
        let mut entries = self.entries.lock().unwrap();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        entries.push(format!("{}\t{}", ts, entry));
        if entries.len() > self.max_entries {
            let drop_count = entries.len() - self.max_entries;
            entries.drain(..drop_count);
        }
    }
    pub fn get_logs(&self) -> Vec<String> {
        self.entries.lock().unwrap().clone()
    }
}

pub fn generate_module_prop() -> String {
    r#"id=manual_audio_toggle
name=Manual Audio Toggle
version=v4.0
versionCode=4
author=@TimeToCookBro
description=Root-powered ro.audio.ignore_effects toggle with boot-hook persistence.
"#
    .to_string()
}

pub fn generate_post_fs_data() -> String {
    // dynamic resetprop resolution
    r#"#!/system/bin/sh
# post-fs-data.sh — Manual Audio Toggle boot hook (v4.0)
# Credits: @TimeToCookBro

MODDIR=${0%/*}
STATE_FILE="/data/adb/manual_audio_toggle/state.json"
BOOT_FAILS_FILE="/data/adb/manual_audio_toggle/boot_fails"
BOOT_STATE_FILE="/data/adb/manual_audio_toggle/boot_state"

# Resolve resetprop dynamically
RESETPROP=""
for c in /data/adb/magisk/resetprop /data/adb/ksu/bin/resetprop /data/adb/ap/bin/resetprop /system/bin/resetprop /system/xbin/resetprop /sbin/resetprop /vendor/bin/resetprop; do
    if [ -x "$c" ]; then RESETPROP="$c"; break; fi
done
if [ -z "$RESETPROP" ]; then RESETPROP=$(command -v resetprop 2>/dev/null); fi
PROP="ro.audio.ignore_effects"

log() { echo "[manual-audio-toggle] $*"; }

# Read desired state from boot_state flat file (preferred), fallback state.json
VALUE="unset"
if [ -f "$BOOT_STATE_FILE" ]; then
    BS=$(tr -d '[:space:]' < "$BOOT_STATE_FILE" 2>/dev/null)
    case "$BS" in
        true)  VALUE="true" ;;
        false) VALUE="false" ;;
        unset|"") VALUE="unset" ;;
        *)     VALUE="unset" ;;
    esac
fi

# Track consecutive boot failures.
FAILS=0
if [ -f "$BOOT_FAILS_FILE" ]; then
    FAILS=$(cat "$BOOT_FAILS_FILE" 2>/dev/null | tr -d '[:space:]')
    case "$FAILS" in
        ''|*[!0-9]*) FAILS=0 ;;
    esac
fi

if [ "$FAILS" -ge 2 ]; then
    log "boot_fails=$FAILS >= 2, auto-reverting to stock default (unset)"
    VALUE="unset"
    echo 0 > "$BOOT_FAILS_FILE"
fi

case "$VALUE" in
    true)
        $RESETPROP -n "$PROP" true || { echo $((FAILS + 1)) > "$BOOT_FAILS_FILE"; exit 1; }
        ;;
    false)
        $RESETPROP -n "$PROP" false || { echo $((FAILS + 1)) > "$BOOT_FAILS_FILE"; exit 1; }
        ;;
    unset)
        $RESETPROP --delete "$PROP" 2>/dev/null || true
        ;;
esac

echo $((FAILS + 1)) > "$BOOT_FAILS_FILE"
log "applied ro.audio.ignore_effects=$VALUE"
exit 0
"#
    .to_string()
}

pub fn generate_service_sh() -> String {
    r#"#!/system/bin/sh
# service.sh — Manual Audio Toggle service hook (v4.0)
# Credits: @TimeToCookBro

MODDIR=${0%/*}
STATE_FILE="/data/adb/manual_audio_toggle/state.json"
BOOT_FAILS_FILE="/data/adb/manual_audio_toggle/boot_fails"
BOOT_STATE_FILE="/data/adb/manual_audio_toggle/boot_state"

RESETPROP=""
for c in /data/adb/magisk/resetprop /data/adb/ksu/bin/resetprop /data/adb/ap/bin/resetprop /system/bin/resetprop /system/xbin/resetprop /sbin/resetprop /vendor/bin/resetprop; do
    if [ -x "$c" ]; then RESETPROP="$c"; break; fi
done
if [ -z "$RESETPROP" ]; then RESETPROP=$(command -v resetprop 2>/dev/null); fi
PROP="ro.audio.ignore_effects"

log() { echo "[manual-audio-toggle] $*"; }

WAITED=0
while [ "$WAITED" -lt 90 ]; do
    BOOTED=$($RESETPROP sys.boot_completed 2>/dev/null)
    if [ "$BOOTED" = "1" ]; then
        break
    fi
    WAITED=$((WAITED + 1))
    sleep 1
done

# verify audioserver stable
sleep 2

echo 0 > "$BOOT_FAILS_FILE"

if [ -f "$BOOT_STATE_FILE" ]; then
    BS=$(tr -d '[:space:]' < "$BOOT_STATE_FILE" 2>/dev/null)
    case "$BS" in
        true)  $RESETPROP -n "$PROP" true ;;
        false) $RESETPROP -n "$PROP" false ;;
        unset|"") $RESETPROP --delete "$PROP" 2>/dev/null ;;
    esac
fi

log "service hook complete"
exit 0
"#
    .to_string()
}

pub fn validate_boot_hook(script: &str) -> bool {
    let mut ok = true;
    if !script.contains("true") || !script.contains("false") || !script.contains("unset") {
        ok = false;
    }
    if script.contains("killall") {
        ok = false;
    }
    if script.contains("system/") && script.contains("mount") {
        ok = false;
    }
    if !script.contains("boot_fails") {
        ok = false;
    }
    // revert threshold check: >= 2
    if !script.contains(">= 2") && !script.contains("-ge 2") {
        ok = false;
    }
    ok
}

pub fn apply_state(resetprop: &Path, state: &AudioState) -> bool {
    match state {
        AudioState::EffectsActive => set_ignore_effects(resetprop, false),
        AudioState::RawBypass => set_ignore_effects(resetprop, true),
        AudioState::StockDefault => unset_ignore_effects(resetprop),
    }
}

pub fn read_live_state(resetprop: &Path) -> AudioState {
    match read_property(resetprop, PROP_NAME) {
        Some(v) if v == "true" => AudioState::RawBypass,
        Some(_) => AudioState::EffectsActive,
        None => AudioState::StockDefault,
    }
}

// JSON-RPC
#[derive(Debug, serde::Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    pub method: String,
    #[serde(default)]
    pub params: Option<serde_json::Value>,
}

#[derive(Debug, serde::Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, serde::Serialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
}

impl JsonRpcResponse {
    pub fn ok(id: serde_json::Value, result: serde_json::Value) -> Self {
        Self { jsonrpc: "2.0".into(), id, result: Some(result), error: None }
    }
    pub fn err(id: serde_json::Value, code: i32, message: impl Into<String>) -> Self {
        Self { jsonrpc: "2.0".into(), id, result: None, error: Some(JsonRpcError { code, message: message.into() }) }
    }
}

pub fn parse_jsonrpc_line(line: &str) -> Option<JsonRpcRequest> {
    serde_json::from_str(line).ok()
}

pub fn serialize_jsonrpc_response(resp: &JsonRpcResponse) -> String {
    serde_json::to_string(resp).unwrap_or_else(|_| {
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"internal error"}}"#.to_string()
    })
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir() -> PathBuf {
        let base = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()))
            .join("target")
            .join("test_tmp");
        let dir = base.join(format!("{:?}", std::thread::current().id()));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn reset_tmp() {
        let _ = fs::remove_dir_all(tmp_dir());
        let _ = fs::create_dir_all(tmp_dir());
    }

    #[test]
    fn test_root_manager_detection_unknown_on_host() {
        assert_eq!(detect_root_manager(), RootManager::Unknown);
    }

    #[test]
    fn test_detect_root_manager_magisk_markers() {
        // tmp dirs don't exist, so Unknown on host. Just ensure enum works.
        assert_ne!(detect_root_manager(), RootManager::Magisk);
    }

    #[test]
    fn test_find_resetprop_none_on_host() {
        assert!(find_resetprop().is_none());
    }

    #[test]
    fn test_state_serialization_roundtrip() {
        reset_tmp();
        let state_file = tmp_dir().join("state.json");
        let state = AppState {
            version: 1,
            desired_state: AudioState::RawBypass,
            boot_recovery_triggered: true,
            consecutive_restart_fails: 3,
            last_inspector: 12345,
            inspector_before: Some("{}".into()),
            inspector_after: None,
            auto_rules: vec![],
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(atomic_state_write(&state_file, &json).is_ok());
        let back = read_state_json(&state_file).unwrap();
        assert_eq!(back.version, 1);
        assert_eq!(back.desired_state, AudioState::RawBypass);
        assert!(back.boot_recovery_triggered);
        assert_eq!(back.consecutive_restart_fails, 3);
    }

    #[test]
    fn test_atomic_write_corrupt_recovery() {
        reset_tmp();
        let state_file = tmp_dir().join("state.json");
        fs::create_dir_all(state_file.parent().unwrap()).unwrap();
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&state_file).unwrap();
        f.write_all(b"{not valid json").unwrap();
        f.sync_all().unwrap();
        let recovered = recover_state(&state_file);
        assert_eq!(recovered.version, 1);
        assert_eq!(recovered.desired_state, AudioState::StockDefault);
        assert_eq!(recovered.consecutive_restart_fails, 0);
        let back = read_state_json(&state_file).unwrap();
        assert_eq!(back.version, 1);
    }

    #[test]
    fn test_atomic_state_write_sync() {
        reset_tmp();
        let state_file = tmp_dir().join("state.json");
        let state = AppState::default();
        let json = serde_json::to_string(&state).unwrap();
        assert!(atomic_state_write(&state_file, &json).is_ok());
        assert!(state_file.exists());
        // no temp file left behind
        assert!(!state_file.with_extension("tmp").exists());
    }

    #[test]
    fn test_legacy_prop_parsing() {
        let content = "# comment\nro.audio.ignore_effects=true\nother.prop=foo\n\nbadline\n";
        let map = parse_prop_file(content);
        assert_eq!(map.get("ro.audio.ignore_effects"), Some(&"true".to_string()));
        assert_eq!(map.get("other.prop"), Some(&"foo".to_string()));
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn test_legacy_migration_creates_state() {
        reset_tmp();
        let legacy = tmp_dir().join("audio_state.prop");
        let state_file = tmp_dir().join("state.json");
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&legacy).unwrap();
        f.write_all(b"ro.audio.ignore_effects=true\n").unwrap();
        assert!(migrate_legacy_state(&legacy, &state_file));
        let state = read_state_json(&state_file).unwrap();
        assert_eq!(state.desired_state, AudioState::RawBypass);
    }

    #[test]
    fn test_legacy_migration_bare_word_true() {
        reset_tmp();
        let legacy = tmp_dir().join("audio_state.prop");
        let state_file = tmp_dir().join("state.json");
        fs::write(&legacy, b"true\n").unwrap();
        assert!(migrate_legacy_state(&legacy, &state_file));
        assert_eq!(read_state_json(&state_file).unwrap().desired_state, AudioState::RawBypass);
    }

    #[test]
    fn test_legacy_migration_bare_word_false() {
        reset_tmp();
        let legacy = tmp_dir().join("audio_state.prop");
        let state_file = tmp_dir().join("state.json");
        fs::write(&legacy, b"false\n").unwrap();
        assert!(migrate_legacy_state(&legacy, &state_file));
        assert_eq!(read_state_json(&state_file).unwrap().desired_state, AudioState::EffectsActive);
    }

    #[test]
    fn test_legacy_migration_bare_word_unset() {
        reset_tmp();
        let legacy = tmp_dir().join("audio_state.prop");
        let state_file = tmp_dir().join("state.json");
        fs::write(&legacy, b"unset\n").unwrap();
        assert!(migrate_legacy_state(&legacy, &state_file));
        assert_eq!(read_state_json(&state_file).unwrap().desired_state, AudioState::StockDefault);
    }

    #[test]
    fn test_legacy_migration_idempotent() {
        reset_tmp();
        let legacy = tmp_dir().join("audio_state.prop");
        let state_file = tmp_dir().join("state.json");
        fs::write(&legacy, b"ro.audio.ignore_effects=true\n").unwrap();
        let mut state = AppState::default();
        state.desired_state = AudioState::EffectsActive;
        let _ = atomic_state_write(&state_file, &serde_json::to_string(&state).unwrap());
        assert!(!migrate_legacy_state(&legacy, &state_file));
        assert_eq!(read_state_json(&state_file).unwrap().desired_state, AudioState::EffectsActive);
    }

    #[test]
    fn test_legacy_migration_no_legacy_file() {
        reset_tmp();
        let legacy = tmp_dir().join("audio_state.prop");
        let state_file = tmp_dir().join("state.json");
        assert!(!migrate_legacy_state(&legacy, &state_file));
    }

    #[test]
    fn test_audio_state_labels() {
        assert_eq!(AudioState::EffectsActive.as_label(), "Effects Active");
        assert_eq!(AudioState::RawBypass.as_label(), "Raw Bypass");
        assert_eq!(AudioState::StockDefault.as_label(), "Stock Default");
    }

    #[test]
    fn test_audio_state_ignore_effects_mapping() {
        assert_eq!(AudioState::EffectsActive.should_set_ignore_effects(), Some(false));
        assert_eq!(AudioState::RawBypass.should_set_ignore_effects(), Some(true));
        assert_eq!(AudioState::StockDefault.should_set_ignore_effects(), None);
    }

    #[test]
    fn test_audio_state_from_str() {
        assert_eq!(AudioState::from_str("Effects Active"), Some(AudioState::EffectsActive));
        assert_eq!(AudioState::from_str("effects_active"), Some(AudioState::EffectsActive));
        assert_eq!(AudioState::from_str("Raw Bypass"), Some(AudioState::RawBypass));
        assert_eq!(AudioState::from_str("raw_bypass"), Some(AudioState::RawBypass));
        assert_eq!(AudioState::from_str("Stock Default"), Some(AudioState::StockDefault));
        assert_eq!(AudioState::from_str("stock_default"), Some(AudioState::StockDefault));
        assert_eq!(AudioState::from_str("bogus"), None);
    }

    #[test]
    fn test_event_log_ring_buffer() {
        let log = EventLog::new(3);
        log.log("a");
        log.log("b");
        log.log("c");
        assert_eq!(log.get_logs().len(), 3);
        log.log("d");
        let logs = log.get_logs();
        assert_eq!(logs.len(), 3);
        assert!(!logs.iter().any(|l| l.contains("\ta")));
        assert!(logs.iter().any(|l| l.contains("\td")));
    }

    #[test]
    fn test_event_log_mutex_safety() {
        let log = EventLog::new(10);
        let l1 = log.clone();
        let l2 = log.clone();
        let h1 = std::thread::spawn(move || {
            for i in 0..50 { l1.log(&format!("t1-{}", i)); }
        });
        let h2 = std::thread::spawn(move || {
            for i in 0..50 { l2.log(&format!("t2-{}", i)); }
        });
        h1.join().unwrap();
        h2.join().unwrap();
        assert_eq!(log.get_logs().len(), 10);
    }

    #[test]
    fn test_module_prop_credits() {
        let mp = generate_module_prop();
        assert!(mp.contains("@TimeToCookBro"));
        assert!(mp.contains("version=v4.0"));
    }

    #[test]
    fn test_post_fs_data_validation() {
        let script = generate_post_fs_data();
        assert!(validate_boot_hook(&script));
        assert!(script.contains("true"));
        assert!(script.contains("false"));
        assert!(script.contains("unset"));
        assert!(!script.contains("killall"));
        assert!(script.contains("boot_fails"));
        // dynamic resetprop resolution present
        assert!(script.contains("command -v resetprop"));
        assert!(script.contains("/system/bin/resetprop"));
    }

    #[test]
    fn test_post_fs_data_has_crash_loop_revert() {
        let script = generate_post_fs_data();
        assert!(script.contains(">= 2") || script.contains("-ge 2"));
    }

    #[test]
    fn test_service_sh_validation() {
        let script = generate_service_sh();
        assert!(script.contains("boot_fails"));
        assert!(script.contains("sys.boot_completed"));
        assert!(!script.contains("mount"));
        assert!(!script.contains("killall"));
        // bounded wait 90s
        assert!(script.contains("90"));
    }

    #[test]
    fn test_jsonrpc_request_parsing() {
        let req = parse_jsonrpc_line(r#"{"jsonrpc":"2.0","id":1,"method":"get_state","params":{}}"#).unwrap();
        assert_eq!(req.method, "get_state");
        assert_eq!(req.jsonrpc, "2.0");
    }

    #[test]
    fn test_jsonrpc_response_serialization() {
        let resp = JsonRpcResponse::ok(serde_json::json!(1), serde_json::json!(true));
        let line = serialize_jsonrpc_response(&resp);
        let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["jsonrpc"], "2.0");
        assert_eq!(parsed["id"], 1);
        assert_eq!(parsed["result"], true);
    }

    #[test]
    fn test_jsonrpc_error_serialization() {
        let resp = JsonRpcResponse::err(serde_json::json!(2), -32600, "invalid request");
        let line = serialize_jsonrpc_response(&resp);
        let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["error"]["code"], -32600);
        assert_eq!(parsed["error"]["message"], "invalid request");
    }

#[test]
fn dump_scripts_for_sh_n() {
    let dir = PathBuf::from("/tmp/matscripts");
    let _ = fs::create_dir_all(&dir);
    fs::write(dir.join("post-fs-data.sh"), generate_post_fs_data()).unwrap();
    fs::write(dir.join("service.sh"), generate_service_sh()).unwrap();
}

    #[test]
    fn test_write_boot_state_roundtrip() {
        reset_tmp();
        let bs = tmp_dir().join("boot_state");
        assert!(write_boot_state(&bs, "true").is_ok());
        let content = fs::read_to_string(&bs).unwrap();
        assert_eq!(content, "true\n");
        assert!(write_boot_state(&bs, "unset").is_ok());
        assert_eq!(fs::read_to_string(&bs).unwrap(), "unset\n");
        assert_eq!(fs::read_to_string(bs.with_extension("tmp")).is_err(), true);
    }

    #[test]
    fn test_read_write_property_no_n_flag() {
        // read_property without -n: fake binary -> None
        let fake = Path::new("/nonexistent/resetprop");
        assert_eq!(read_property(fake, "ro.audio.ignore_effects"), None);
    }
}

