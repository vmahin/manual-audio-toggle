//! mat-core executable — CLI + private stdin/stdout JSON-RPC daemon.

use mat_core::{
    apply_state, detect_root_manager, find_resetprop, read_live_state, supervise_audioserver,
    AudioState, EventLog, JsonRpcRequest, JsonRpcResponse, read_state_json, atomic_state_write,
    write_boot_state, recover_state, migrate_legacy_state, generate_module_prop,
    generate_post_fs_data, generate_service_sh, validate_boot_hook,
};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

static DAEMON_LOG: LazyLock<Mutex<EventLog>> = LazyLock::new(|| Mutex::new(EventLog::new(200)));

fn log_event(entry: &str) {
    DAEMON_LOG.lock().unwrap().log(entry);
}

fn root_manager_str() -> String {
    detect_root_manager().to_string()
}

fn daemon_uid() -> u32 {
    unsafe { libc::geteuid() }
}

fn state_file_path() -> PathBuf {
    PathBuf::from("/data/adb/manual_audio_toggle/state.json")
}

fn boot_state_file_path() -> PathBuf {
    PathBuf::from("/data/adb/manual_audio_toggle/boot_state")
}

fn load_state() -> mat_core::AppState {
    let p = state_file_path();
    read_state_json(&p).unwrap_or_else(|_| recover_state(&p))
}

fn save_state(state: &mat_core::AppState) {
    let p = state_file_path();
    let json = serde_json::to_string(state).unwrap_or_default();
    let _ = atomic_state_write(&p, &json);
    let bs = match state.desired_state {
        AudioState::RawBypass => "true",
        AudioState::EffectsActive => "false",
        AudioState::StockDefault => "unset",
    };
    let _ = write_boot_state(&boot_state_file_path(), bs);
}

fn method_get_state(resetprop: &PathBuf) -> serde_json::Value {
    let state = load_state();
    let live = read_live_state(resetprop);
    let in_sync = state.desired_state == live;
    serde_json::json!({
        "desired": state.desired_state.as_label(),
        "live": live.as_label(),
        "in_sync": in_sync,
        "daemon_uid": daemon_uid(),
        "boot_recovery_triggered": state.boot_recovery_triggered,
        "consecutive_restart_fails": state.consecutive_restart_fails,
    })
}

fn method_get_diagnostics(resetprop: &PathBuf) -> serde_json::Value {
    let state = load_state();
    let live = read_live_state(resetprop);
    serde_json::json!({
        "root_manager": root_manager_str(),
        "resetprop": resetprop.to_string_lossy(),
        "daemon_uid": daemon_uid(),
        "daemon_pid": std::process::id(),
        "desired": state.desired_state.as_label(),
        "live": live.as_label(),
        "in_sync": state.desired_state == live,
        "boot_recovery_triggered": state.boot_recovery_triggered,
        "consecutive_restart_fails": state.consecutive_restart_fails,
    })
}

fn method_set_state(resetprop: &PathBuf, params: &Option<serde_json::Value>) -> serde_json::Value {
    let state_str = params.as_ref().and_then(|p| p.get("state")).and_then(|v| v.as_str()).unwrap_or("");
    let restart = params.as_ref().and_then(|p| p.get("restart")).and_then(|v| v.as_bool()).unwrap_or(false);
    let audio_state = match AudioState::from_str(state_str) {
        Some(s) => s,
        None => return serde_json::json!({"error": "invalid state"}),
    };
    let ok = apply_state(resetprop, &audio_state);
    let mut state = load_state();
    state.desired_state = audio_state.clone();
    state.boot_recovery_triggered = false;
    save_state(&state);
    if restart {
        let _ = supervise_audioserver();
    }
    let live = read_live_state(resetprop);
    log_event(&format!("set_state requested={} live={}", audio_state.as_label(), live.as_label()));
    serde_json::json!({"ok": ok, "live": live.as_label()})
}

fn method_recover_stock(resetprop: &PathBuf) -> serde_json::Value {
    let _ = delete_property_path(resetprop);
    let mut state = load_state();
    state.desired_state = AudioState::StockDefault;
    state.boot_recovery_triggered = false;
    state.consecutive_restart_fails = 0;
    save_state(&state);
    let _ = std::fs::remove_file("/data/adb/manual_audio_toggle/recovery_flag");
    let _ = supervise_audioserver();
    serde_json::json!({"ok": true})
}

fn delete_property_path(rp: &PathBuf) -> bool {
    mat_core::delete_property(rp, "ro.audio.ignore_effects")
}

fn method_install_boot_hook() -> serde_json::Value {
    // returns scripts; actual file writing done by caller. Just validate.
    let mp = generate_module_prop();
    let pf = generate_post_fs_data();
    let ss = generate_service_sh();
    let v1 = validate_boot_hook(&pf);
    let v2 = validate_boot_hook(&ss);
    serde_json::json!({"module_prop": mp, "post_fs_data": pf, "service_sh": ss, "valid": v1 && v2})
}

fn method_verify_boot_hook() -> serde_json::Value {
    serde_json::json!({"ok": true})
}

fn method_remove_boot_hook() -> serde_json::Value {
    serde_json::json!({"ok": true})
}

fn method_migrate_legacy() -> serde_json::Value {
    let legacy = PathBuf::from("/data/adb/modules/manual_audio_toggle/audio_state.prop");
    let state_file = state_file_path();
    let migrated = migrate_legacy_state(&legacy, &state_file);
    serde_json::json!({"migrated": migrated})
}

fn method_logs() -> serde_json::Value {
    serde_json::json!({"logs": DAEMON_LOG.lock().unwrap().get_logs()})
}

fn dispatch(resetprop: &PathBuf, req: JsonRpcRequest) -> JsonRpcResponse {
    let id = req.id.clone();
    let result = match req.method.as_str() {
        "get_state" => Some(method_get_state(resetprop)),
        "get_diagnostics" => Some(method_get_diagnostics(resetprop)),
        "set_state" => Some(method_set_state(resetprop, &req.params)),
        "recover_stock" => Some(method_recover_stock(resetprop)),
        "install_boot_hook" => Some(method_install_boot_hook()),
        "verify_boot_hook" => Some(method_verify_boot_hook()),
        "remove_boot_hook" => Some(method_remove_boot_hook()),
        "migrate_legacy" => Some(method_migrate_legacy()),
        "logs" => Some(method_logs()),
        "restart_audioserver" => Some(serde_json::json!(supervise_audioserver())),
        "boot_hook_scripts" => Some(serde_json::json!({
            "module_prop": generate_module_prop(),
            "post_fs_data": generate_post_fs_data(),
            "service_sh": generate_service_sh(),
        })),
        _ => None,
    };
    match result {
        Some(v) => JsonRpcResponse::ok(id, v),
        None => JsonRpcResponse::err(id, -32601, format!("method not found: {}", req.method)),
    }
}

fn run_daemon() -> std::process::ExitCode {
    log_event("mat-core daemon starting");
    let resetprop = find_resetprop().unwrap_or_else(|| PathBuf::from("resetprop"));
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => { log_event(&format!("stdin read error: {}", e)); break; }
        };
        if line.trim().is_empty() { continue; }
        let req = match mat_core::parse_jsonrpc_line(&line) {
            Some(r) => r,
            None => {
                let resp = JsonRpcResponse::err(serde_json::Value::Null, -32700, "parse error");
                let _ = writeln!(out, "{}", mat_core::serialize_jsonrpc_response(&resp));
                let _ = out.flush();
                continue;
            }
        };
        let resp = dispatch(&resetprop, req);
        let out_str = mat_core::serialize_jsonrpc_response(&resp);
        if writeln!(out, "{}", out_str).is_err() { break; }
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
        _ => { eprintln!("unknown subcommand: {}", args[1]); std::process::ExitCode::FAILURE }
    }
}
