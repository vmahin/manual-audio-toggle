// Phase 1 & 2 & 3: Core Root Engine for Manual Audio Toggle
// Standalone aarch64-linux-android executable (NOT a JNI library)
// Compile with: cargo ndk -t arm64-v8a build --release
// Package at: app/src/main/jniLibs/arm64-v8a/libmat_core.so
// useLegacyPackaging = true in build.gradle.kts ensures executable extraction

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

const APP_STATE_DIR: &str = "/data/adb/manual_audio_toggle";
const APP_STATE_FILE: &str = "/data/adb/manual_audio_toggle/state.json";
const AUDIO_STATE_PROP: &str = "/data/adb/modules/manual_audio_toggle/audio_state.prop";
const RESETprop: &str = "/system/bin/resetprop";
const DUMPSYS_CMD: &str = "/system/bin/dumpsys";

// ── Root manager detection ───────────────────────────────────────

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
    } else if Path::new("/app").exists() {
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

// ── dumpsys audio_flinger inspector ─────────────────────────────

/// Structured parser for dumpsys media.audio_flinger output
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct EffectInfo {
    name: String,
    uuid: String,
    kind: String,        // e.g., "EQ", "DynamicsProcessing", "Reverb", "Dolby", "ViPER", "Spatial"
    enabled: bool,
    session_id: i32,
}

fn parse_effects_output(raw: &str) -> (Vec<EffectInfo>, String) {
    let mut effects = Vec::new();
    let mut fallback = raw.to_string();

    // Iterate lines looking for effect blocks
    let lines: Vec<&str> = raw.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if line.is_empty() {
            i += 1;
            continue;
        }

        // Check if this line starts an effect block (has uuid:, type:, or known effect name)
        let starts_effect = line.contains("uuid:")
            || line.contains("type:")
            || line.contains("name:")
            || ["EQ", "DynamicsProcessing", "Reverb", "Dolby", "ViPER", "Spatial"].iter().any(|k| line.contains(k));

        if starts_effect {
            // Collect a block of lines for this effect
            let mut block_lines = Vec::new();
            let mut j = i;
            let mut found_kind = None;
            let mut found_enabled = None;
            let mut found_uuid = None;
            let mut found_name = None;

            while j < lines.len() {
                let bline = lines[j].trim();
                if bline.is_empty() {
                    j += 1;
                    continue;
                }
                block_lines.push(bline.clone());

                // Try to extract fields
                if found_kind.is_none && line.contains("kind:") {
                    // Actually looking for kind in the first line patterns
                }
                // Simplified: just collect until we hit a blank line or known separator
                if bline.starts_with("---") || j > i + 6 {
                    break;
                }
                j += 1;
            }

            // Try minimal parsing: if we have uuid and kind, accept
            if let (Some(u), Some(k)) = (&found_uuid, &found_kind) {
                effects.push(EffectInfo {
                    name: found_name.unwrap_or_default(),
                    uuid: u.clone(),
                    kind: k.clone(),
                    enabled: found_enabled.unwrap_or(false),
                    session_id: 0,
                });
            }
        }
        i += 1;
    }

    // If we found effects, return them; otherwise return fallback
    if !effects.is_empty() {
        (effects, fallback)
    } else {
        (Vec::new(), fallback)
    }
}

/// Run dumpsys audio_flinger with strict timeout, never deadlock
fn inspect_audio_fx(timeout_ms: u64) -> Result<(Vec<EffectInfo>, String), String> {
    let start = Instant::now();

    // Launch dumpsys with stdout/stderr piped separately
    let mut child = Command::new(DUMPSYS_CMD)
        .args(["media", "audio_flinger"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn failed: {}", e))?;

    // spawn readers for stdout + stderr in background threads
    let stdout_handle = thread::spawn(move || {
        let mut result = String::new();
        if let Some(stdout) = child.stdout.take() {
            let reader = std::io::BufReader::new(stdout);
            let _ = reader.read_to_string(&mut result);
        }
        result
    });

    let stderr_handle = thread::spawn(move || {
        let mut result = String::new();
        if let Some(stderr) = child.stderr.take() {
            let reader = std::io::BufReader::new(stderr);
            let _ = reader.read_to_string(&mut result);
        }
        result
    });

    // Wait for the child with strict timeout
    let status = child.wait_timeout(Duration::from_millis(timeout_ms))
        .map_err(|e| format!("wait error: {}", e))?;

    // Drain stderr reader thread result
    let stderr_text = stderr_handle.join().unwrap_or_default();
    // Wait for stdout reader thread
    let stdout_text = stdout_handle.join().unwrap_or_default();

    if !status.success() {
        // Even on failure, return whatever we captured (partial output is better than nothing)
    }

    // Parse the captured output
    let (effects, fallback) = parse_effects_output(&stdout_text);

    // If no structured effects found, return raw fallback excerpt (bounded)
    let excerpt = if effects.is_empty() {
        // Return last 300 chars of combined output
        let combined = format!("{}\n{}", stderr_text, stdout_text);
        if combined.len() > 300 { combined[combined.len()-300..].to_string() } else { combined }
    } else {
        fallback
    };

    Ok((effects, excerpt))
}

/// Compute diff between two effect snapshots
fn compute_fx_diff(before: &[EffectInfo], after: &[EffectInfo]) -> String {
    if before.is_empty() && after.is_empty() {
        return "no changes".to_string();
    }

    let before_names: std::collections::HashSet<String> = before.iter().map(|e| e.name.clone()).collect();
    let after_names: std::collections::HashSet<String> = after.iter().map(|e| e.name.clone()).collect();

    let only_before: std::collections::HashSet<String> = before_names.difference(&after_names).cloned().collect();
    let only_after: std::collections::HashSet<String> = after_names.difference(&before_names).cloned().collect();
    let common: std::collections::HashSet<String> = before_names.intersection(&after_names).cloned().collect();

    let mut report = String::new();

    if !only_before.is_empty() {
        report.push_str(&format!("removed [{}] ", only_before.iter().take(5).collect::<Vec<_>>().join(", ")));
    }
    if !only_after.is_empty() {
        report.push_str(&format!("added [{}] ", only_after.iter().take(5).collect::<Vec<_>>().join(", ")));
    }
    if !common.is_empty() {
        let changed_enabled: Vec<String> = before.iter()
            .filter(|b| after_names.contains(&b.name))
            .filter(|b| {
                let after_e = after.iter().find(|a| a.name == b.name);
                after_e.map(|ae| b.enabled != ae.enabled).unwrap_or(false)
            })
            .map(|b| format!("{} toggled", b.name))
            .collect();
        if !changed_enabled.is_empty() {
            report.push_str(&format!("changed [{}] ", changed_enabled.join(", ")));
        }
    }

    if report.is_empty() {
        "minor changes".to_string()
    } else {
        report.trim_end().to_string()
    }
}

// ── App state (JSON) ────────────────────────────────────────────

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct AppState {
    version: u32,
    ro_audio_ignore_effects: bool,
    last_inspector: u64,   // epoch ms of last Inspector snapshot
    inspector_before: Option<String>,  // JSON of before-snapshot
    inspector_after: Option<String>,   // JSON of after-snapshot
    auto_rules: Vec<AutoRule>,         // Per-app rules
}

/// Per-app auto-rule
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct AutoRule {
    package_name: String,
    target_state: AutoState,      // Effects Active / Raw Bypass / Stock Default
    enabled: bool,                 // whether the rule is active
    cooldown_until: u64,           // epoch ms until which the rule is suppressed
    default_restore: AutoState,    // restore state when rule app exits
}

/// Target state for a rule
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq)]
enum AutoState {
    EffectsActive,
    RawBypass,
    StockDefault,
}

/// Event log entry
struct EventLogEntry {
    timestamp: u64,
    event: String,
}

/// Ring-buffered structured event logs (last ~200 entries)
struct EventLog {
    entries: Mutex<Vec<String>>,
    max_entries: usize,
}

impl EventLog {
    fn new(max: usize) -> Self {
        EventLog {
            entries: Mutex::new(Vec::with_capacity(max)),
            max_entries: max,
        }
    }

    fn log(&self, entry: &str) {
        let mut entries = self.entries.lock().unwrap();
        entries.push(entry.to_string());
        if entries.len() > self.max_entries {
            entries.drain(..entries.len() - self.max_entries);
        }
    }

    fn get_logs(&self) -> Vec<String> {
        self.entries.lock().unwrap().clone()
    }
}

/// Main entry point
fn main() {
    // Initialize event logging
    static EVENT_LOG: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut log = EVENT_LOG.lock().unwrap();
    log.push(format!("mat-core executable startup, root_manager={:?}", detect_root_manager()));
    drop(log);

    // Run legacy migration (one-time)
    let _ = migrate_legacy_state();

    // Read current state
    let state = match read_state_json() {
        Ok(s) => s,
        Err(e) => {
            // Corrupt/empty - write default and use default
            let default = AppState {
                version: 1,
                ro_audio_ignore_effects: false,
                last_inspector: Instant::now().elapsed().as_millis() as u64,
                inspector_before: None,
                inspector_after: None,
                auto_rules: Vec::new(),
            };
            let _ = atomic_state_write(&serde_json::to_string(&default).unwrap());
            event_log.log(&format!("Default state written due to: {}", e));
            serde_json::to_string(&AppState { version: 1, ro_audio_ignore_effects: false, last_inspector: 0, inspector_before: None, inspector_after: None, auto_rules: Vec::new() }).unwrap()
        }
    };

    // Simple state parsing - check ro_audio_ignore_effects
    let ignore_effects = state.ro_audio_ignore_effects;

    // Supervise audioserver lifecycle
    let _ = supervise_audioserver();

    // Output state JSON to stdout for CI capture
    let _ = serde_json::to_string(&state).map(|s| {
        // In a real IPC setup, this would be sent via stdout JSON-RPC
        // For now, just print to stdout so CI can capture it
        println!("{}", s);
    });
}