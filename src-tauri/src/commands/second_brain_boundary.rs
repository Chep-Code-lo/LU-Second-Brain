//! Full LU and the dedicated protected workspace must not share an app-command
//! dispatcher. The separate synthetic candidate uses its own builder.
use tauri::{ipc::Invoke, Runtime};

const PROTECTED_WINDOW: &str = "second-brain-workspace";

/// A reserved label can only narrow access. Production admission requires a
/// separate native implementation with live browser, artifact and storage proof.
pub(super) fn restricted<R: Runtime>(invoke: &Invoke<R>) -> bool {
    let webview = invoke.message.webview_ref();
    invoke.message.command().starts_with("second_brain_")
        || webview.label() == PROTECTED_WINDOW
        || webview.window_ref().label() == PROTECTED_WINDOW
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::mobile_guard::GuardExt;
    use serde_json::{json, Value};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use tauri::{
        ipc::{CallbackFn, InvokeBody}, test::{self, INVOKE_KEY},
        webview::InvokeRequest, WebviewUrl, WebviewWindowBuilder,
    };

    #[test]
    fn full_shell_routes_only_ordinary_commands_from_ordinary_windows() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&calls);
        // A permissive downstream handler makes accidental dispatch observable
        // without registering any real filesystem, vault, or model command.
        let app = test::mock_builder()
            .mobile_guard()
            .invoke_handler(move |invoke| {
                count.fetch_add(1, Ordering::Relaxed);
                invoke.resolver.resolve("ordinary");
                true
            })
            .build(test::mock_context(test::noop_assets()))
            .unwrap();
        for label in ["main", "onboarding", "lu-browser", PROTECTED_WINDOW] {
            let window = WebviewWindowBuilder::new(&app, label, WebviewUrl::default())
                .build().unwrap();
            for cmd in ["fixture_read", "second_brain_get", "second_brain_unlock", "second_brain_context_preview", "second_brain_local_inference", "second_brain_conversations", "second_brain_transcript", "second_brain_forget_conversation", "second_brain_suggest_turn", "second_brain_future"] {
                let result = test::get_ipc_response(&window, InvokeRequest {
                    cmd: cmd.into(), callback: CallbackFn(0), error: CallbackFn(1),
                    url: window.url().unwrap(), invoke_key: INVOKE_KEY.into(),
                    body: InvokeBody::Json(json!({"window":"main","protected":true})),
                    headers: Default::default(),
                });
                if cmd == "fixture_read" && label != PROTECTED_WINDOW {
                    assert_eq!(result.unwrap().deserialize::<String>().unwrap(), "ordinary");
                } else {
                    let error: Value = result.unwrap_err();
                    let expected = if cfg!(feature="second-brain-production") && cmd.starts_with("second_brain_") {
                        "admitted native protected workspace required"
                    } else { "Second Brain requires a dedicated native command boundary." };
                    assert_eq!(error.as_str(), Some(expected));
                }
            }
        }
        assert_eq!(calls.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn compiled_windows_plugin_permissions_stay_on_the_intended_window() {
        // Use the full app's resolved capabilities, not the empty authority
        // that mock_context supplies. No plugin operation is executed.
        let mut context = tauri::generate_context!();
        context.config_mut().app.windows.clear();
        let app = test::mock_builder().build(context).unwrap();
        for label in ["main", PROTECTED_WINDOW] {
            let window = WebviewWindowBuilder::new(&app, label, WebviewUrl::default())
                .build().unwrap();
            // `core:window` is the capability identifier; the actual IPC
            // namespace is `window` (tauri-utils::acl::Resolved::resolve).
            for (plugin, command) in [("shell", "spawn"), ("shell", "open"), ("window", "minimize")] {
                let permission = window.as_ref().resolve_command_scope::<Value>(plugin, command).unwrap();
                assert_eq!(permission.is_some(), label == "main", "{label} {plugin} {command}");
            }
            for command in ["listen", "unlisten"] {
                assert!(window.as_ref().resolve_command_scope::<Value>("event", command).unwrap().is_some(), "{label} event {command}");
            }
            if label == PROTECTED_WINDOW {
                for command in ["emit", "emit_to"] {
                    assert!(window.as_ref().resolve_command_scope::<Value>("event", command).unwrap().is_none(), "protected event {command} must deny");
                }
            }
        }
    }
}
