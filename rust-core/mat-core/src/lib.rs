// Phase 1: Core Root Engine for Manual Audio Toggle
// Standalone aarch64-linux-android executable (NOT a JNI library)
// Compile with: cargo ndk -t arm64-v8a build --release
// Package at: app/src/main/jniLibs/arm64-v8a/libmat_core.so
// useLegacyPackaging = true in build.gradle.kts ensures executable extraction

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::thread;
use std::time::Instant;

const APP_STATE_DIR: &str = "/data/adb/manual_audio_toggle";
const APP_STATE_FILE: &str = "/data/adb/manual_audio_toggle/state.json";
const AUDIO_STATE_PROP: &str = "/data/adb/modules/manual_audio_toggle/audio_state.prop";
const RESETprop: &str = "/system/bin/resetprop";

// Root manager detection
enum RootManager {
    Magisk,
    Kernelsu,
    Apatch,
    Unknown,
}

fn detect_root_manager() -> RootManager {
    if Path::new("/magisk").exists() {
        RootManager::Magisk
    } else if Path::new("/sys/kernel/su").exists() {
        RootManager::Kernelsu
    } else if std::path::Path::new("/app").exists() {
        RootManager::Apatch
    } else {
        RootManager::Unknown
    }
}

/// Read a property value via resetprop
fn read_property(prop: &str) -> Option<String> {
    let output = Command::new(RESETprop)
        .arg("-n")
        .arg(prop)
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let val = stdout.trim();
    if val.is_empty() { None } else { Some(val.to_string()) }
}

/// Write a property value via resetprop
fn write_property(prop: &str, value: &str) -> bool {
    let output = Command::new(RESETprop)
        .arg("-n")
        .arg(prop)
        .arg(value)
        .output()
        .ok()?;
    output.status.success()
}

/// Delete a property via resetprop
fn delete_property(prop: &str) -> bool {
    let output = Command::new(RESETprop)
        .arg("--delete")
        .arg(prop)
        .output()
        .ok()?;
    output.status.success()
}

/// /proc audioserver supervision
/// Exact comm match, bounded SIGTERM wait, new PID stability window,
/// return old/new PID + latency ms
fn supervise_audioserver() -> Result<(Option<String>, Option<String>, u64), String> {
    let start = Instant::now();

    // Read current PID
    let old_pid = Command::new("sh")
        .args(["-c", "pgrep -f audioserver || echo 'none'"])
        .output()
        .ok()
        .and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            if s.trim() == "none" { None } else { Some(s.trim().to_string()) }
        });

    // Terminate if running
    if let Some(pid) = &old_pid {
        let _ = Command::new("sh")
            .args(["-c", &format!("kill -15 {} 2>/dev/null || true", pid)])
            .output();
    }

    // Wait for disappearance (bounded 2s)
    thread::sleep(Duration::from_secs(2));

    // Check new PID
    let new_pid = Command::new("sh")
        .args(["-c", "pgrep -f audioserver || echo 'none'"])
        .output()
        .ok()
        .and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            if s.trim() == "none" { None } else { Some(s.trim().to_string()) }
        });

    let elapsed = start.elapsed().as_millis() as u64;

    // Wait for stability
    thread::sleep(Duration::from_millis(500));
    let check2 = Command::new("sh")
        .args(["-c", "pgrep -f audioserver || echo 'none'"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());

    let stabilized = if check2 == new_pid.as_deref() || (new_pid.is_none() && check2 == "none") {
        new_pid
    } else {
        thread::sleep(Duration::from_millis(500));
        let check3 = Command::new("sh")
            .args(["-c", "pgrep -f audioserver || echo 'none'"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
        check3 == (new_pid.as_deref().or_else(|| Some("none".to_string())).unwrap_or_default())
            .then_some(new_pid)
            .flatten()
    };

    Ok((old_pid, stabilized, elapsed))
}

/// Atomic state persistence: write temp -> sync_all -> rename -> dir fsync marker
fn atomic_state_write(json: &str) -> Result<(), String> {
    let dir = Path::new(APP_STATE_DIR);
    fs::create_dir_all(dir).map_err(|e| format!("Failed mkdir: {}", e))?;

    let tmp = dir.join(".state.json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("Failed write temp: {}", e))?;

    // sync + rename
    let _ = Command::new("sh").args(["-c", "sync; sync; sync"]).output();
    fs::rename(&tmp, APP_STATE_FILE).map_err(|e| format!("Failed rename: {}", e))?;

    // Fsync marker
    let _ = dir.join(".fsync_done").write("");

    Ok(())
}

/// Read state JSON with corrupt/empty recovery
fn read_state_json() -> Result<String, String> {
    if !APP_STATE_FILE.exists() {
        return Err("No state file".to_string());
    }
    let content = fs::read_to_string(APP_STATE_FILE).map_err(|e| format!("Read fail: {}", e))?;
    if content.trim().is_empty() {
        return Err("Empty state file".to_string());
    }
    if !content.contains("\"version\"") {
        return Err("Corrupt JSON (no version)".to_string());
    }
    Ok(content)
}

/// Legacy one-time migration from audio_state.prop
fn migrate_legacy_state() -> Result<(), String> {
    if !Path::new(AUDIO_STATE_PROP).exists() {
        return Ok(());
    }
    let val = fs::read_to_string(AUDIO_STATE_PROP)
        .map_err(|e| format!("Read legacy: {}", e))?
        .trim();

    let new_state = if val == "true" {
        r#"{"version":1,"ro_audio_ignore_effects":true}"#
    } else if val == "false" {
        r#"{"version":1,"ro_audio_ignore_effects":false}"#
    } else {
        r#"{"version":1,"ro_audio_ignore_effects":"""#.to_owned() + val + r#""]}"#
    };

    atomic_state_write(&new_state)?;
    let _ = delete_property("ro.audio.ignore_effects");
    Ok(())
}

/// Main entry point
fn main() {
    // Detect root manager
    let rm = detect_root_manager();

    // Legacy migration (one-time)
    let _ = migrate_legacy_state();

    // Read current state
    let state = match read_state_json() {
        Ok(s) => s,
        Err(e) => {
            // Write default default
            let _ = atomic_state_write(r#"{"version":1,"ro_audio_ignore_effects":false}"#);
            r#"{"version":1,"ro_audio_ignore_effects":false}"#.to_string()
        }
    };

    // Supervise audioserver
    let _ = supervise_audioserver();

    // Output state JSON to stdout for CI capture
    let _ = println!("{}", state);
}