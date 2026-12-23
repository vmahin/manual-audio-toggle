//! mat-core library — root-powered audio toggle engine.
//!
//! Pure Rust library (no Android NDK required for `cargo test` on the host).
//! All Android-specific paths (/data/adb/..., /system/bin/resetprop, /proc)
//! are constants used by the library functions; unit tests override them with
//! temp directories so `cargo test` passes on a plain Linux host.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// libc is only needed for signal constants on the host; it compiles fine on
// Linux and is a no-op dependency target for the Android build too.
use libc::{SIGKILL, SIGTERM};

// ── Paths (production values; tests inject their own via function args) ─────

const APP_STATE_DIR: &str = "/data/adb/manual_audio_toggle";
const APP_STATE_FILE: &str = "/data/adb/manual_audio_toggle/state.json";
const AUDIO_STATE_PROP: &str = "/data/adb/modules/manual_audio_toggle/audio_state.prop";
const PROP_NAME: &str = "ro.audio.ignore_effects";

const RESETPRO_CANDIDATES: &[&str] = &[
    "/system/bin/resetprop",
    "/system/xbin/resetprop",
    "/data/adb/magisk/resetprop",
    "/sbin/resetprop",
    "/vendor/bin/resetprop",
];

const MAX_LOG_ENTRIES: usize = 200;
const BOOT_FAIL_REVERT_THRESHOLD: u32 = 2;

// ── Root manager detection ─────────────────────────────────────────────────

/// Detected root manager.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RootManager {
    Magisk,
    Kernelsu,
    Apatch,
    Unknown,
}

impl std::fmt::Display for RootManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RootManager::Magisk => write!(f, "Magisk"),
            RootManager::Kernelsu => write!(f, "Kernelsu"),
            RootManager::Apatch => write!(f, "Apatch"),
            RootManager::Unknown => write!(f, "Unknown"),
        }
    }
}

/// Detect the installed root manager by probing well-known marker paths.
pub fn detect_root_manager() -> RootManager {
    if Path::new("/sbin/magisk").exists() || Path::new("/magisk").exists() {
        RootManager::Magisk
    } else if Path::new("/sys/kernel/su").exists() {
        RootManager::Kernelsu
    } else if Path::new("/app").exists() || Path::new("/data/adb/apatch").exists() {
        RootManager::Apatch
    } else {
        RootManager::Unknown
    }
}

/// Look up an absolute `resetprop` binary path, checking candidates in order.
pub fn find_resetprop() -> Option<PathBuf> {
    for cand in RESETPRO_CANDIDATES {
        if Path::new(cand).exists() {
            return Some(PathBuf::from(cand));
        }
    }
    None
}

/// Read a property value via resetprop.
pub fn read_property(resetprop: &Path, prop: &str) -> Option<String> {
    let output = Command::new(resetprop)
        .arg("-n")
        .arg(prop)
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let val = stdout.trim();
    if val.is_empty() { None } else { Some(val.to_string()) }
}

/// Write a property value via resetprop.
pub fn write_property(resetprop: &Path, prop: &str, value: &str) -> bool {
    let output = match Command::new(resetprop)
        .arg("-n")
        .arg(prop)
        .arg(value)
        .output()
    {
        Ok(o) => o,
        Err(_) => return false,
    };
    output.status.success()
}

/// Delete a property via resetprop (`resetprop --delete <prop>`).
pub fn delete_property(resetprop: &Path, prop: &str) -> bool {
    let output = match Command::new(resetprop)
        .arg("--delete")
        .arg(prop)
        .output()
    {
        Ok(o) => o,
        Err(_) => return false,
    };
    output.status.success()
}

/// Write `ro.audio.ignore_effects` and verify by reading back.
pub fn set_ignore_effects(resetprop: &Path, enabled: bool) -> bool {
    let value = if enabled { "true" } else { "false" };
    if !write_property(resetprop, PROP_NAME, value) {
        return false;
    }
    // Post-write read-back verification.
    match read_property(resetprop, PROP_NAME) {
        Some(v) => v == value,
        None => false,
    }
}

/// Unset (delete) `ro.audio.ignore_effects` and verify it is gone.
pub fn unset_ignore_effects(resetprop: &Path) -> bool {
    if !delete_property(resetprop, PROP_NAME) {
        return false;
    }
    read_property(resetprop, PROP_NAME).is_none()
}

// ── /proc audioserver supervision ──────────────────────────────────────────

/// Result of supervising (restarting) audioserver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AudioserverSupervision {
    pub old_pid: Option<u32>,
    pub new_pid: Option<u32>,
    pub restarted: bool,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// Read the `comm` of a PID from /proc/<pid>/comm.
fn comm_of(pid: u32) -> Option<String> {
    let path = format!("/proc/{}/comm", pid);
    fs::read_to_string(&path).ok().map(|s| s.trim().to_string())
}

/// Find the PID of a process whose /proc/<pid>/comm exactly equals `name`.
fn find_pid_by_comm(name: &str) -> Option<u32> {
    let proc = fs::read_dir("/proc").ok()?;
    for entry in proc.flatten() {
        let pid_str = entry.file_name().to_string_lossy().to_string();
        let pid: u32 = match pid_str.parse() {
            Ok(p) => p,
            Err(_) => continue,
        };
        if let Some(comm) = comm_of(pid) {
            if comm == name {
                return Some(pid);
            }
        }
    }
    None
}

/// Send a signal to a PID; returns true if the signal was delivered.
fn signal_pid(pid: u32, sig: i32) -> bool {
    unsafe { libc::kill(pid as libc::pid_t, sig) == 0 }
}

/// Check whether a PID still exists (signal 0 is a null probe).
fn pid_exists(pid: u32) -> bool {
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

/// Supervise audioserver: SIGTERM -> bounded wait -> SIGKILL, wait for new
/// PID stability window, return old/new PID + latency ms.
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
        // SIGTERM first.
        let _ = signal_pid(pid, SIGTERM);

        // Bounded wait: up to 2 seconds for the process to exit.
        let term_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < term_deadline {
            if !pid_exists(pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        // If still alive, SIGKILL.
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

    // Wait for a new audioserver to appear (system restarts it), with a
    // stability window: the same PID must be observed in two consecutive polls.
    let mut last_pid: Option<u32> = None;
    let stability_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < stability_deadline {
        if let Some(pid) = find_pid_by_comm("audioserver") {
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

    result.latency_ms = start.elapsed().as_millis() as u64;
    result
}

// ── App state (JSON) ───────────────────────────────────────────────────────

/// Target audio state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AudioState {
    #[serde(rename = "effects_active")]
    EffectsActive,      // ro.audio.ignore_effects = false
    #[serde(rename = "raw_bypass")]
    RawBypass,          // ro.audio.ignore_effects = true
    #[serde(rename = "stock_default")]
    StockDefault,       // unset / deleted via resetprop --delete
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
}

/// Persisted application state.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppState {
    pub version: u32,
    pub ro_audio_ignore_effects: bool,
    pub last_inspector: u64,
    pub inspector_before: Option<String>,
    pub inspector_after: Option<String>,
    pub auto_rules: Vec<AutoRule>,
}

/// Per-app auto-rule.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AutoRule {
    pub package_name: String,
    pub target_state: AudioState,
    pub enabled: bool,
    pub cooldown_until: u64,
    pub default_restore: AudioState,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            version: 1,
            ro_audio_ignore_effects: false,
            last_inspector: 0,
            inspector_before: None,
            inspector_after: None,
            auto_rules: Vec::new(),
        }
    }
}

/// Read app state from JSON file. Returns error if file missing or corrupt.
pub fn read_state_json(state_file: &Path) -> std::io::Result<AppState> {
    let data = fs::read_to_string(state_file)?;
    let state: AppState = serde_json::from_str(&data)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(state)
}

/// Write app state atomically: temp file -> sync_all -> rename -> dir fsync.
/// On corrupt-JSON recovery the caller writes a default state.
pub fn atomic_state_write(state_file: &Path, json: &str) -> std::io::Result<()> {
    let dir = state_file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;

    let temp_path = state_file.with_extension("state.json.tmp");
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp_path)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
    }

    // Atomic rename on the same filesystem.
    fs::rename(&temp_path, state_file)?;

    // fsync the directory so the rename is durable.
    let dir_file = File::open(dir)?;
    dir_file.sync_all()?;

    Ok(())
}

/// Recover from a corrupt or missing state file by writing defaults.
pub fn recover_state(state_file: &Path) -> AppState {
    let default = AppState::default();
    let _ = atomic_state_write(state_file, &serde_json::to_string(&default).unwrap_or_default());
    default
}

// ── Legacy prop migration ──────────────────────────────────────────────────

/// Parse a legacy `key=value` .prop file into a HashMap.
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

/// One-time migration from legacy `/data/adb/modules/manual_audio_toggle/audio_state.prop`.
/// Returns true if a migration was performed.
pub fn migrate_legacy_state(legacy_prop: &Path, state_file: &Path) -> bool {
    if !legacy_prop.exists() {
        return false;
    }
    // Skip if already migrated (state file exists with version >= 1).
    if state_file.exists() {
        if let Ok(state) = read_state_json(state_file) {
            if state.version >= 1 {
                // Already migrated; leave legacy file in place but don't re-migrate.
                return false;
            }
        }
    }

    let content = match fs::read_to_string(legacy_prop) {
        Ok(c) => c,
        Err(_) => return false,
    };
    let map = parse_prop_file(&content);

    let mut state = AppState::default();
    if let Some(v) = map.get("ro.audio.ignore_effects") {
        state.ro_audio_ignore_effects = v == "true" || v == "1";
    }

    let _ = atomic_state_write(state_file, &serde_json::to_string(&state).unwrap_or_default());
    true
}

// ── Event log (ring buffer) ────────────────────────────────────────────────

/// Ring-buffered structured event log (last 200 entries).
#[derive(Debug)]
pub struct EventLog {
    entries: Mutex<Vec<String>>,
    max_entries: usize,
}

impl EventLog {
    pub fn new(max: usize) -> Self {
        EventLog {
            entries: Mutex::new(Vec::with_capacity(max)),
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

// ── Boot-hook script generator ─────────────────────────────────────────────

/// Generate `module.prop` (v4.0, crediting @TimeToCookBro).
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

/// Generate `post-fs-data.sh`.
/// Whitelist: only `true`, `false`, `unset` values for ro.audio.ignore_effects.
/// No `killall audioserver`. boot_fails >= 2 auto-reverts to stock default.
pub fn generate_post_fs_data() -> String {
    r#"#!/system/bin/sh
# post-fs-data.sh — Manual Audio Toggle boot hook (v4.0)
# Credits: @TimeToCookBro

MODDIR=${0%/*}
STATE_FILE="/data/adb/manual_audio_toggle/state.json"
BOOT_FAILS_FILE="/data/adb/manual_audio_toggle/boot_fails"
RESETPROP="/system/bin/resetprop"
PROP="ro.audio.ignore_effects"

log() { echo "[manual-audio-toggle] $*"; }

# Read desired state from state.json (best effort).
DESIRED=""
if [ -f "$STATE_FILE" ]; then
    DESIRED=$(grep -o '"ro_audio_ignore_effects":[^,]*' "$STATE_FILE" 2>/dev/null | head -1 | cut -d: -f2 | tr -d ' "')
fi

# Whitelist check: only true / false / unset are allowed.
case "$DESIRED" in
    true)  VALUE="true" ;;
    false) VALUE="false" ;;
    unset|"") VALUE="unset" ;;
    *)     log "invalid desired state '$DESIRED', reverting to stock default";
           VALUE="unset" ;;
esac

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

# Apply the property. resetprop -n <prop> <value> writes; --delete unsets.
case "$VALUE" in
    true)
        $RESETPROP -n "$PROP" true || { echo $((FAILS + 1)) > "$BOOT_FAILS_FILE"; exit 1; }
        ;;
    false)
        $RESETPROP -n "$PROP" false || { echo $((FAILS + 1)) > "$BOOT_FAILS_FILE"; exit 1; }
        ;;
    unset)
        $RESETPROP --delete "$PROP" || { echo $((FAILS + 1)) > "$BOOT_FAILS_FILE"; exit 1; }
        ;;
esac

echo 0 > "$BOOT_FAILS_FILE"
log "applied ro.audio.ignore_effects=$VALUE"
exit 0
"#
    .to_string()
}

/// Generate `service.sh`.
/// Bounded sys.boot_completed=1 wait, resetting boot_fails=0; no system/ mount dir.
pub fn generate_service_sh() -> String {
    r#"#!/system/bin/sh
# service.sh — Manual Audio Toggle service hook (v4.0)
# Credits: @TimeToCookBro

MODDIR=${0%/*}
STATE_FILE="/data/adb/manual_audio_toggle/state.json"
BOOT_FAILS_FILE="/data/adb/manual_audio_toggle/boot_fails"
RESETPROP="/system/bin/resetprop"
PROP="ro.audio.ignore_effects"

log() { echo "[manual-audio-toggle] $*"; }

# Wait for boot to complete, bounded (max ~60 seconds).
WAITED=0
while [ "$WAITED" -lt 60 ]; do
    BOOTED=$($RESETPROP -n sys.boot_completed 2>/dev/null)
    if [ "$BOOTED" = "1" ]; then
        break
    fi
    WAITED=$((WAITED + 1))
    sleep 1
done

# Reset boot failure counter on successful service start.
echo 0 > "$BOOT_FAILS_FILE"

# Apply persisted state if present.
if [ -f "$STATE_FILE" ]; then
    DESIRED=$(grep -o '"ro_audio_ignore_effects":[^,]*' "$STATE_FILE" 2>/dev/null | head -1 | cut -d: -f2 | tr -d ' "')
    case "$DESIRED" in
        true)  $RESETPROP -n "$PROP" true ;;
        false) $RESETPROP -n "$PROP" false ;;
        unset|"") $RESETPROP --delete "$PROP" ;;
    esac
fi

log "service hook complete"
exit 0
"#
    .to_string()
}

/// Validate a generated boot-hook script: whitelist values, no killall, no
/// system/ mount dir, boot_fails revert present.
pub fn validate_boot_hook(script: &str) -> bool {
    let mut ok = true;

    // Must contain whitelist keywords.
    if !script.contains("true") || !script.contains("false") || !script.contains("unset") {
        ok = false;
    }

    // Must NOT contain killall audioserver.
    if script.contains("killall") {
        ok = false;
    }

    // Must NOT mount system/.
    if script.contains("system/") && script.contains("mount") {
        ok = false;
    }

    // Must contain boot_fails revert logic.
    if !script.contains("boot_fails") || !script.contains(">= 2") {
        ok = false;
    }

    ok
}

// ── JSON-RPC framing ───────────────────────────────────────────────────────

/// A JSON-RPC 2.0 request.
#[derive(Debug, serde::Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    pub method: String,
    #[serde(default)]
    pub params: Option<serde_json::Value>,
}

/// A JSON-RPC 2.0 response.
#[derive(Debug, serde::Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

/// A JSON-RPC error.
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

/// Parse a single line into a JsonRpcRequest.
pub fn parse_jsonrpc_line(line: &str) -> Option<JsonRpcRequest> {
    serde_json::from_str(line).ok()
}

/// Serialize a response to a single JSON line (no trailing newline).
pub fn serialize_jsonrpc_response(resp: &JsonRpcResponse) -> String {
    serde_json::to_string(resp).unwrap_or_else(|_| {
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"internal error"}}"#.to_string()
    })
}

// ── State application helper ───────────────────────────────────────────────

/// Apply a desired AudioState to the system property via resetprop.
/// Returns the resulting live boolean value (true if ignore_effects=live true).
pub fn apply_state(resetprop: &Path, state: &AudioState) -> bool {
    match state {
        AudioState::EffectsActive => set_ignore_effects(resetprop, false),
        AudioState::RawBypass => set_ignore_effects(resetprop, true),
        AudioState::StockDefault => unset_ignore_effects(resetprop),
    }
}

/// Read the live value of ro.audio.ignore_effects.
pub fn read_live_state(resetprop: &Path) -> AudioState {
    match read_property(resetprop, PROP_NAME) {
        Some(v) if v == "true" => AudioState::RawBypass,
        Some(_) => AudioState::EffectsActive,
        None => AudioState::StockDefault,
    }
}

// ─── Unit tests ────────────────────────────────────────────────────────────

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
        // On a CI/Linux host none of the Android markers exist.
        assert_eq!(detect_root_manager(), RootManager::Unknown);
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
            ro_audio_ignore_effects: true,
            last_inspector: 12345,
            inspector_before: Some("{}".into()),
            inspector_after: None,
            auto_rules: vec![],
        };
        let json = serde_json::to_string(&state).unwrap();
        assert!(atomic_state_write(&state_file, &json).is_ok());
        let back = read_state_json(&state_file).unwrap();
        assert_eq!(back.version, 1);
        assert_eq!(back.ro_audio_ignore_effects, true);
    }

    #[test]
    fn test_atomic_write_corrupt_recovery() {
        reset_tmp();
        let state_file = tmp_dir().join("state.json");

        // Write corrupt JSON directly.
        fs::create_dir_all(state_file.parent().unwrap()).unwrap();
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&state_file).unwrap();
        f.write_all(b"{not valid json").unwrap();
        f.sync_all().unwrap();

        let recovered = recover_state(&state_file);
        assert_eq!(recovered.version, 1);
        assert_eq!(recovered.ro_audio_ignore_effects, false);

        // The file should now contain valid JSON.
        let back = read_state_json(&state_file).unwrap();
        assert_eq!(back.version, 1);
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
        assert_eq!(state.ro_audio_ignore_effects, true);
    }

    #[test]
    fn test_legacy_migration_idempotent() {
        reset_tmp();
        let legacy = tmp_dir().join("audio_state.prop");
        let state_file = tmp_dir().join("state.json");

        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&legacy).unwrap();
        f.write_all(b"ro.audio.ignore_effects=true\n").unwrap();

        let mut state = AppState::default();
        state.ro_audio_ignore_effects = false;
        let _ = atomic_state_write(&state_file, &serde_json::to_string(&state).unwrap());

        // state file already exists -> migration should not overwrite.
        assert!(!migrate_legacy_state(&legacy, &state_file));
        let back = read_state_json(&state_file).unwrap();
        assert_eq!(back.ro_audio_ignore_effects, false);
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
    fn test_event_log_ring_buffer() {
        let log = EventLog::new(3);
        log.log("a");
        log.log("b");
        log.log("c");
        assert_eq!(log.get_logs().len(), 3);
        log.log("d"); // should evict "a"
        let logs = log.get_logs();
        assert_eq!(logs.len(), 3);
        assert!(!logs.iter().any(|l| l.contains("\ta")));
        assert!(logs.iter().any(|l| l.contains("\td")));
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
        // Whitelist present.
        assert!(script.contains("true"));
        assert!(script.contains("false"));
        assert!(script.contains("unset"));
        // No killall audioserver.
        assert!(!script.contains("killall"));
        // No system/ mount.
        assert!(!script.contains("mount"));
        // boot_fails revert threshold present.
        assert!(script.contains("boot_fails"));
        assert!(script.contains(">= 2"));
    }

    #[test]
    fn test_service_sh_validation() {
        let script = generate_service_sh();
        // service.sh resets boot_fails=0 but does not contain the >=2 revert threshold.
        assert!(script.contains("boot_fails"));
        assert!(script.contains("sys.boot_completed"));
        // No system/ mount dir.
        assert!(!script.contains("mount"));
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
    fn test_read_live_state_mapping() {
        // Use a fake resetprop path; read_property will fail (no binary) -> None -> StockDefault.
        let fake = Path::new("/nonexistent/resetprop");
        assert_eq!(read_live_state(fake), AudioState::StockDefault);
    }
}
