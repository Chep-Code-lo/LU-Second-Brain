//! Actual existing Second Brain UI + encrypted native adapter, isolated startup.
//! No normal AppState, OS vault hydration, installers, network server, sidecars,
//! model bootstrap, updater or legacy application commands are registered here.
use std::{fs::{self, OpenOptions}, io::Write, path::{Path, PathBuf}};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use lu_memory_pilot::{local_identity::{CANDIDATE_APP, CANDIDATE_WINDOW}, runtime_isolation};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{core::{Interface, PWSTR}, Win32::System::Com::CoTaskMemFree};

type Result<T> = std::result::Result<T, String>;

fn synthetic_examples(profile: &Path) -> Result<()> {
    let directory = profile.join("selected-files");
    runtime_isolation::native_verified_profile_path(&directory)?;
    fs::create_dir_all(&directory).map_err(|_| "native selected-files directory unavailable")?;
    for (name, content) in [
        ("synthetic-notes.txt", "Synthetic Phase 8B GUI note. Project Atlas reviews a local document. The sample contains no real history or private memories.\n"),
        ("synthetic-project.md", "# Synthetic Project Atlas\n\nThis is an offline acceptance fixture.\n\n- Review the imported text manually.\n- Link the synthetic memory to a graph node.\n- No inference, automatic extraction or context injection is requested.\n"),
    ] {
        let path = directory.join(name);
        runtime_isolation::native_verified_profile_path(&path)?;
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => file.write_all(content.as_bytes()).and_then(|_| file.sync_all()).map_err(|_| "synthetic fixture write failed")?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                // Restart never overwrites an existing fixture or canary.
                runtime_isolation::native_verified_profile_path(&path)?;
                if !path.is_file() { return Err("synthetic fixture is not a regular file".into()); }
            }
            Err(_) => return Err("synthetic fixture creation unavailable".into()),
        }
    }
    Ok(())
}

unsafe fn actual_environment_udf(environment: &ICoreWebView2Environment) -> Result<PathBuf> {
    let environment: ICoreWebView2Environment7 = environment.cast().map_err(|e| format!("actual WebView2 environment7 unavailable: {e}"))?;
    let mut value = PWSTR::null();
    let result = environment.UserDataFolder(&mut value);
    // Always free native output, including a failure with allocated output.
    let text = if value.is_null() { None } else { Some(value.to_string()) };
    if !value.is_null() { CoTaskMemFree(Some(value.0.cast())); }
    result.map_err(|e| format!("actual WebView2 UDF query failed: {e}"))?;
    let text = text.ok_or("actual WebView2 UDF returned NULL")?.map_err(|_| "actual WebView2 UDF UTF16 invalid")?;
    if text.is_empty() { return Err("actual WebView2 UDF empty".into()); }
    Ok(PathBuf::from(text))
}

unsafe fn actual_webview_source(core: &ICoreWebView2) -> Result<String> {
    let mut value = PWSTR::null();
    let result = core.Source(&mut value);
    let text = if value.is_null() { None } else { Some(value.to_string()) };
    if !value.is_null() { CoTaskMemFree(Some(value.0.cast())); }
    result.map_err(|e| format!("native WebView source query failed: {e}"))?;
    text.ok_or("native WebView source returned NULL")?.map_err(|_| "native WebView source UTF16 invalid".into())
}

fn diagnostic_url(value: &str) -> serde_json::Value {
    serde_json::json!({ "url": value.chars().take(2048).collect::<String>(), "url_truncated": value.chars().count() > 2048 })
}

/// Metadata only: these handlers never navigate, reload, grant access, enable
/// DevTools or alter the navigation/browser/Job policies.
unsafe fn install_navigation_diagnostics(core: &ICoreWebView2) -> Result<()> {
    let mut token = 0i64;
    core.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(|sender, args| {
        let observed: Result<serde_json::Value> = (|| unsafe {
            let args = args.ok_or("native NavigationCompleted args unavailable")?;
            let mut success = Default::default();
            args.IsSuccess(&mut success).map_err(|e| format!("native navigation success unavailable: {e}"))?;
            let mut web_error = COREWEBVIEW2_WEB_ERROR_STATUS::default();
            args.WebErrorStatus(&mut web_error).map_err(|e| format!("native navigation error unavailable: {e}"))?;
            let mut navigation_id = 0;
            args.NavigationId(&mut navigation_id).map_err(|e| format!("native navigation ID unavailable: {e}"))?;
            let http_status = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>().ok().and_then(|args| {
                let mut status = 0;
                args.HttpStatusCode(&mut status).ok().map(|_| status)
            });
            let source = sender.as_ref().and_then(|core| actual_webview_source(core).ok()).map(|url| diagnostic_url(&url));
            Ok(serde_json::json!({ "navigation_id": navigation_id, "is_success": success.as_bool(),
                "web_error_status": web_error.0, "http_status_code": http_status, "source": source }))
        })();
        match observed {
            Ok(value) => println!("NATIVE_NAVIGATION_COMPLETED={value}"),
            Err(error) => eprintln!("NATIVE_NAVIGATION_COMPLETED_DIAGNOSTIC_UNAVAILABLE: {error}"),
        }
        Ok(())
    })), &mut token).map_err(|e| format!("native NavigationCompleted diagnostic registration failed: {e}"))?;
    core.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new(|sender, args| {
        let observed: Result<serde_json::Value> = (|| unsafe {
            let args = args.ok_or("native ProcessFailed args unavailable")?;
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            args.ProcessFailedKind(&mut kind).map_err(|e| format!("native failed process kind unavailable: {e}"))?;
            let (reason, exit_code) = if let Ok(args) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                let reason = args.Reason(&mut reason).ok().map(|_| reason.0);
                let mut code = 0;
                let code = args.ExitCode(&mut code).ok().map(|_| code);
                (reason, code)
            } else { (None, None) };
            let source = sender.as_ref().and_then(|core| actual_webview_source(core).ok()).map(|url| diagnostic_url(&url));
            Ok(serde_json::json!({ "process_failed_kind": kind.0, "reason": reason, "exit_code": exit_code, "source": source }))
        })();
        match observed {
            Ok(value) => eprintln!("NATIVE_WEBVIEW_PROCESS_FAILED={value}"),
            Err(error) => eprintln!("NATIVE_WEBVIEW_PROCESS_FAILED_DIAGNOSTIC_UNAVAILABLE: {error}"),
        }
        Ok(())
    })), &mut token).map_err(|e| format!("native ProcessFailed diagnostic registration failed: {e}"))?;
    match actual_webview_source(core) {
        Ok(url) => println!("NATIVE_INITIAL_WEBVIEW_SOURCE={}", diagnostic_url(&url)),
        Err(error) => eprintln!("NATIVE_INITIAL_WEBVIEW_SOURCE_DIAGNOSTIC_UNAVAILABLE: {error}"),
    }
    Ok(())
}

/// Entry only after main's native require_launch. A second validation here
/// prevents an accidental internal caller from bypassing that startup gate.
pub fn run() -> Result<()> {
    runtime_isolation::require_launch(CANDIDATE_APP)?;
    let runtime_version = tauri::webview_version().map_err(|e| format!("existing guest WebView2 runtime unavailable: {e}; no download/install fallback"))?;
    println!("GUEST_WEBVIEW2_RUNTIME={runtime_version}");
    let guest = runtime_isolation::guest_runtime()?;
    let mut context = tauri::generate_context!();
    if context.config().identifier != CANDIDATE_APP {
        return Err("candidate must embed the separate dev.lu.phase8b.candidate identifier".into());
    }
    // Never inherit the default LU config's automatic hidden main window.
    // Only the native builder below may create this candidate's WebView/UDF.
    context.config_mut().app.windows.clear();
    let encrypted = lu_memory_pilot::native_candidate::init_guest_candidate()?;
    synthetic_examples(&guest.profile)?;
    println!("CANDIDATE_ENCRYPTED_BOOTSTRAP=LOCKED; profile={}; auto_extraction=DISABLED; dreaming=DISABLED; inference=DISABLED; context_injection=DISABLED; OPENSSL_SECURITY_ACCEPTANCE=BLOCKED", guest.profile.display());

    tauri::Builder::default()
        .plugin(encrypted)
        .invoke_handler(lu_memory_pilot::native_candidate::handler())
        .setup(move |app| {
            let app_handle = app.handle().clone();
            let window = WebviewWindowBuilder::new(app, CANDIDATE_WINDOW, WebviewUrl::App("index.html".into()))
                .title("LU Phase 8B - Second Brain - SYNTHETIC SANDBOX ONLY")
                .inner_size(1280.0, 900.0)
                .resizable(true).decorations(true).transparent(false).visible(false)
                .data_directory(guest.webview2.clone())
                .devtools(false)
                .additional_browser_args("--disable-background-networking --disable-component-update --disable-sync --no-first-run --disable-quic")
                .on_navigation(|url| {
                    let allowed = lu_memory_pilot::ipc::local_url(url);
                    println!("NATIVE_NAVIGATION_STARTING={}", serde_json::json!({ "destination": diagnostic_url(url.as_str()), "allowed": allowed }));
                    allowed
                })
                .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
                .on_download(|_, _| false)
                .build()?;
            let shown = window.clone();
            window.with_webview(move |platform| {
                let observed: Result<(u32, PathBuf)> = (|| unsafe {
                    let core = platform.controller().CoreWebView2().map_err(|e| format!("actual native WebView unavailable: {e}"))?;
                    install_navigation_diagnostics(&core)?;
                    let actual_udf = actual_environment_udf(&platform.environment())?;
                    let mut browser_pid = 0;
                    core.BrowserProcessId(&mut browser_pid).map_err(|e| format!("actual browser PID unavailable: {e}"))?;
                    let settings = core.Settings().map_err(|e| format!("WebView settings unavailable: {e}"))?;
                    settings.SetAreHostObjectsAllowed(false).map_err(|e| format!("host-object deny failed: {e}"))?;
                    settings.SetAreDevToolsEnabled(false).map_err(|e| format!("devtools deny failed: {e}"))?;
                    settings.SetAreDefaultContextMenusEnabled(false).map_err(|e| format!("context-menu deny failed: {e}"))?;
                    let mut token = 0i64;
                    core.add_PermissionRequested(&PermissionRequestedEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args { args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?; }
                        Ok(())
                    })), &mut token).map_err(|e| format!("native permission deny failed: {e}"))?;
                    runtime_isolation::verify_browser_boundary(browser_pid, &actual_udf)?;
                    let observation = runtime_isolation::current_preflight(CANDIDATE_APP)?;
                    println!("NATIVE_POST_BROWSER_OBSERVATION={}", serde_json::to_string(&serde_json::json!({
                        "native_preflight": observation,
                        "gui_acceptance": "HOLD_PENDING_INDIVIDUAL_ACTUAL_OBSERVATIONS",
                        "openssl_security_acceptance": "BLOCKED"
                    })).map_err(|_| "native post-browser observation serialization failed")?);
                    Ok((browser_pid, actual_udf))
                })();
                match observed {
                    Ok((pid, actual)) => {
                        println!("NATIVE_BROWSER_BOUNDARY=OBSERVED; browser_pid={pid}; ACTUAL_ENVIRONMENT_UDF={}; native_token_job_paths=VERIFIED_BOUNDED_SYNTHETIC; FULL_ISOLATION=HOLD", actual.display());
                        if let Err(error) = shown.show() {
                            eprintln!("CANDIDATE_WINDOW_SHOW_HOLD: {error}");
                            app_handle.exit(2);
                        }
                    }
                    Err(error) => {
                        eprintln!("NATIVE_BROWSER_BOUNDARY_HOLD: {error}; no unlock/IPC authority granted");
                        let _ = shown.destroy();
                        app_handle.exit(2);
                    }
                }
            })?;
            Ok(())
        })
        .run(context)
        .map_err(|e| format!("isolated actual LU candidate runtime unavailable: {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_navigation_policy_allows_tauri_startup_but_not_blank_or_external_origins() {
        for value in ["http://tauri.localhost/", "https://tauri.localhost/", "http://tauri.localhost/index.html", "tauri://localhost/index.html"] {
            assert!(lu_memory_pilot::ipc::local_url(&tauri::Url::parse(value).unwrap()), "expected startup URL denied: {value}");
        }
        for value in ["about:blank", "data:text/html,synthetic", "file:///C:/Phase8B-Candidate/index.html", "http://localhost:5273/", "http://tauri.localhost:5273/", "http://user@tauri.localhost/", "https://example.invalid/"] {
            assert!(!lu_memory_pilot::ipc::local_url(&tauri::Url::parse(value).unwrap()), "unexpected navigation allowed: {value}");
        }
        let observed = super::diagnostic_url(&"x".repeat(2049));
        assert_eq!(observed["url"].as_str().unwrap().len(), 2048);
        assert_eq!(observed["url_truncated"], true);
    }

    #[test]
    fn isolated_entry_registers_actual_adapter_without_normal_bootstrap() {
        let source = include_str!("sandbox_candidate.rs");
        let body = source.split("#[cfg(test)]").next().unwrap();
        assert!(body.contains("runtime_isolation::require_launch(CANDIDATE_APP)?"));
        assert!(body.contains("native_candidate::init_guest_candidate()?"));
        assert!(body.contains("native_candidate::handler()"));
        assert!(body.contains("environment.UserDataFolder(&mut value)"));
        assert!(body.contains("core.BrowserProcessId(&mut browser_pid)"));
        assert!(body.contains("verify_browser_boundary(browser_pid, &actual_udf)?"));
        assert!(body.contains(".visible(false)"));
        assert!(!body.contains("AppState::new("));
        assert!(!body.contains("ensure_runtime("));
        assert!(!body.contains("plugin(tauri_plugin_shell"));
        assert!(!body.contains("auto_start_"));
    }
}
