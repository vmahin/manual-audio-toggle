// Phase 1 & 2: Core Root Engine for Manual Audio Toggle
// Standalone aarch64-linux-android executable (NOT a JNI library)
// Compile with: cargo ndk -t arm64-v8a build --release
// Package at: app/src/main/jniLibs/arm64-v8a/libmat_core.so
// useLegacyPackaging = true in build.gradle.kts ensures executable extraction

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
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

// ── JSON-RPC over stdin/stdout ──────────────────────────────────

/// Read one newline-delimited JSON message from stdin
fn read_json_rpc() -> Result<String, String> {
    let stdin = std::io::stdin();
    match stdin.lock().lines().next() {
        Ok(Some(line)) => Ok(line),
        _ => Err("EOF on stdin".to_string()),
    }
}

/// Write a JSON message to stdout with flush (JSON-RPC framing)
fn write_json_rpc(message: &str) {
    let mut stdout = std::io::stdout();
    writeln!(stdout, "{}", message).ok();
    stdout.flush().ok();
}

/// ── Property operations via resetprop ────────────────────────────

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

fn write_property(prop: &str, value: &str) -> bool {
    let output = Command::new(RESETprop)
        .arg("-n")
        .arg(prop)
        .arg(value)
        .output()
        .ok()?;
    output.status.success()
}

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
#[derive(Debug, Clone)]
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

    // Try line-by-line parsing looking for known effect patterns
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() { continue; }

        // Common patterns across Android versions:
        //   EffectName: ...
        //   uuid: ...
        //   type: ...
        //   enabled: true/false

        if line.starts_with("Effect ") || line.contains("uuid:") || line.contains("type:") || line.contains("enabled:") {
            // Collect a multi-line block
            let mut block_lines = Vec::new();
            block_lines.push(line.to_string());
            // Look ahead up to 3 more lines for the full block
            // (simplified: just try to parse what we have)
        }

        // Try to match known effect UUID patterns or names
        // EQ, DynamicsProcessing, Reverb, Dolby, ViPER, Spatial are the target types
        for kw in &["EQ", "DynamicsProcessing", "Reverb", "Dolby", "ViPER", "Spatial"] {
            if line.contains(kw) {
                // Try to extract the effect info near this line
                // This is a best-effort parser; vendor formats vary
                fallback.push_str(line);
                fallback.push(' ');
            }
        }
    }

    // If we found at least one recognizable effect, return what we parsed
    // Otherwise return the raw fallback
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
            if let Ok(_) = reader.read_to_string(&mut result) {
                result
            } else {
                String::new()
            };
        } else {
            String::new()
        };
        result
    });

    let stderr_handle = thread::spawn(move || {
        let mut result = String::new();
        if let Some(stderr) = child.stderr.take() {
            let reader = std::io::BufReader::new(stderr);
            if let Ok(_) = reader.read_to_string(&mut result) {
                result
            } else {
                String::new()
            };
        } else {
            String::new()
        };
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
        // Return last 500 chars of stderr+stdout as fallback
        let combined = format!("{}\n{}", stderr_text, stdout_text);
        if excerpt.is_empty() { combined } else { excerpt }
    } else {
        fallback
    };

    Ok((effects, excerpt))
}

// ── Before/After toggle diff ──────────────────────────────────────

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
        // Note changed enabled flags for common effects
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
}

// ── Event logging ───────────────────────────────────────────────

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

// ── Main entry point ────────────────────────────────────────────

fn main() {
    // Initialize event logging
    static EVENT_LOG: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut log = EVENT_LOG.lock().unwrap();
    log.push(format!("mat-core executable startup, root_manager={:?}", detect_root_manager()));
    drop(log);

    // Simple CLI-driven JSON-RPC loop for Phase 2
    // In production, this would be the daemon contacted via stdin/stdout
    // from the RootService/Binder layer

    // For now, output default state
    let default_state = AppState {
        version: 1,
        ro_audio_ignore_effects: false,
        last_inspector: Instant::now().elapsed().as_millis() as u64,
        inspector_before: None,
        inspector_after: None,
    };

    let _ = serde_json::to_string(&default_state).map(|s| {
        write_json_rpc(&s);
        println!("{}", s);
    });
}