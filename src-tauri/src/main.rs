// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(feature = "second-brain-production", any(feature = "second-brain-candidate", feature = "synthetic-memory-pilot")))]
compile_error!("Production and Sandbox pilot entrypoints must be built separately");

// The whole app lives in lib.rs (`run`), because the phone builds need a
// library: Android loads it as a cdylib, iOS links it as a staticlib. This
// file is only the desktop executable around the same entry point.
#[cfg(not(all(windows, any(feature = "synthetic-memory-pilot", feature = "second-brain-candidate"))))]
fn main() {
    locally_uncensored_lib::run()
}

#[cfg(all(windows, feature = "second-brain-candidate", not(feature = "synthetic-memory-pilot")))]
fn main() {
    // Gate before the normal LU bootstrap can resolve user paths, credentials,
    // cloud/updater hooks, tray helpers or sidecar watchers. No GUI is launched.
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.len() == 1 && arguments[0] == "--native-preflight" {
        match lu_memory_pilot::runtime_isolation::current_preflight(lu_memory_pilot::local_identity::CANDIDATE_APP) {
            Ok(report) => {
                // Metadata-only runtime discovery; never offer an installer or
                // open a download page in the offline Sandbox candidate.
                let webview2_runtime = tauri::webview_version().ok();
                let allowed = report.launch_allowed && webview2_runtime.is_some();
                println!("{}", serde_json::to_string_pretty(&serde_json::json!({
                    "native_preflight": report, "webview2_runtime": webview2_runtime,
                    "launch_allowed": allowed, "actual_browser_boundary": "REQUIRED_AFTER_CONSTRUCTION_BEFORE_UNLOCK",
                    "production_acceptance": "HOLD", "openssl_security_acceptance": "BLOCKED"
                })).unwrap_or_else(|_| "{\"launch_allowed\":false}".into()));
                std::process::exit(if allowed { 0 } else { 2 });
            }
            Err(error) => { eprintln!("NATIVE_PREFLIGHT_HOLD: {error}"); std::process::exit(2); }
        }
    }
    if !arguments.is_empty() {
        eprintln!("Candidate accepts only a normal launch or --native-preflight; no renderer/environment launch authority");
        std::process::exit(2);
    }
    if let Err(error) = lu_memory_pilot::runtime_isolation::require_launch(lu_memory_pilot::local_identity::CANDIDATE_APP) {
        eprintln!("Isolated Second Brain candidate: {error}");
        std::process::exit(2);
    }
    if let Err(error) = locally_uncensored_lib::sandbox_candidate::run() {
        eprintln!("CANDIDATE_GUI_HOLD: {error}");
        std::process::exit(2);
    }
}

#[cfg(all(windows, feature = "synthetic-memory-pilot"))]
fn main() {
    if let Err(error) = lu_memory_pilot::run_desktop() {
        eprintln!("Synthetic pilot: {error}");
        std::process::exit(1);
    }
}
