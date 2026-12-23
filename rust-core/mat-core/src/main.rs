//! mat-core executable — CLI + private stdin/stdout JSON-RPC daemon.

use mat_core::{
    apply_state, detect_root_manager, find_resetprop, read_live_state, supervise_audioserver,
    AudioState, EventLog, JsonRpcRequest, JsonRpcResponse,
};
use std::io::{BufRead, Write};
use std::sync::{LazyLock, Mutex};

static DAEMON_LOG: LazyLock<Mutex<EventLog>> = LazyLock::new(|| Mutex::new(EventLog::new(200)));

fn log_event(entry: &str) {
    DAEMON_LOG.lock().unwrap().log(entry);
}

fn root_manager_str() -> String {
    match detect_root_manager() {
        mat_core::RootManager::Magisk => "Magisk".to_string(),
        mat_core::RootManager::Kernelsu => "Kernelsu".to_string(),
        mat_core::RootManager::Apatch => "Apatch".to_string(),
        mat_core::RootManager::Unknown => "Unknown".to_string(),
    }
}

fn method_get_state(resetprop: &std::path::Path) -> serde_json::Value {
    let live = read_live_state(resetprop);
    serde_json::json!({
        "live": live.as_label(),
        "ro_audio_ignore_effects": match live {
            AudioState::RawBypass => serde_json::json!(true),
            AudioState::EffectsActive => serde_json::json!(false),
            AudioState::StockDefault => serde_json::Value::Null,
        },
        "root_manager": root_manager_str(),
        "resetprop": resetprop.to_string_lossy().as_ref(),
    })
}

fn method_set_state(resetprop: &std::path::Path, params: &Option<serde_json::Value>) -> serde_json::Value {
    let state_str: String = params
        .as_ref()
        .and_then(|p| p.get("state"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let audio_state = match state_str.as_str() {
        "Effects Active" => AudioState::EffectsActive,
        "Raw Bypass" => AudioState::RawBypass,
        "Stock Default" => AudioState::StockDefault,
        _ => return serde_json::json!({"error": "invalid state"}),
    };
    let ok = apply_state(resetprop, &audio_state);
    let live = read_live_state(resetprop);
    log_event(&format!("set_state requested={} live={}", audio_state.as_label(), live.as_label()));
    serde_json::json!({
        "ok": ok,
        "live": live.as_label(),
    })
}

fn method_restart_audioserver() -> serde_json::Value {
    let sup = supervise_audioserver();
    log_event(&format!("supervise_audioserver old_pid={:?} new_pid={:?} restarted={} latency_ms={}",
        sup.old_pid, sup.new_pid, sup.restarted, sup.latency_ms));
    serde_json::json!(sup)
}

fn method_boot_hook_scripts() -> serde_json::Value {
    serde_json::json!({
        "module_prop": mat_core::generate_module_prop(),
        "post_fs_data": mat_core::generate_post_fs_data(),
        "service_sh": mat_core::generate_service_sh(),
    })
}

fn method_logs() -> serde_json::Value {
    serde_json::json!({"logs": DAEMON_LOG.lock().unwrap().get_logs()})
}

fn dispatch(resetprop: &std::path::Path, req: JsonRpcRequest) -> JsonRpcResponse {
    let id = req.id.clone();
    let result = match req.method.as_str() {
        "get_state" => Some(method_get_state(resetprop)),
        "set_state" => Some(method_set_state(resetprop, &req.params)),
        "restart_audioserver" => Some(method_restart_audioserver()),
        "boot_hook_scripts" => Some(method_boot_hook_scripts()),
        "logs" => Some(method_logs()),
        _ => None,
    };
    match result {
        Some(v) => JsonRpcResponse::ok(id, v),
        None => JsonRpcResponse::err(id, -32601, format!("method not found: {}", req.method)),
    }
}

fn run_daemon() -> std::process::ExitCode {
    log_event("mat-core daemon starting");
    let resetprop = find_resetprop().unwrap_or_else(|| std::path::PathBuf::from("resetprop"));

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

        let req = match mat_core::parse_jsonrpc_line(&line) {
            Some(r) => r,
            None => {
                let resp = JsonRpcResponse::err(
                    serde_json::Value::Null,
                    -32700,
                    "parse error",
                );
                let _ = writeln!(out, "{}", mat_core::serialize_jsonrpc_response(&resp));
                let _ = out.flush();
                continue;
            }
        };

        let resp = dispatch(&resetprop, req);
        let out_str = mat_core::serialize_jsonrpc_response(&resp);
        if writeln!(out, "{}", out_str).is_err() {
            log_event("stdout write error, shutting down");
            break;
        }
        let _ = out.flush();
    }

    log_event("mat-core daemon stopping");
    std::process::ExitCode::SUCCESS
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: mat-core daemon");
        return std::process::ExitCode::FAILURE;
    }
    match args[1].as_str() {
        "daemon" => run_daemon(),
        _ => {
            eprintln!("unknown subcommand: {}", args[1]);
            std::process::ExitCode::FAILURE
        }
    }
}
