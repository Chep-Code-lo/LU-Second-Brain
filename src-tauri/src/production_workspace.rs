//! Native-owned production workspace lifetimes. Each opening is bound to a
//! cancellable native epoch; delayed callbacks can only close their own epoch.
use crate::production_browser::{self, NativeBrowser};
use lu_memory_pilot::{native_candidate, production_runtime::NativeProductionRuntime};
use std::{sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}}, time::{Duration, Instant}};
use tauri::{Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

type R<T> = Result<T, String>;
struct Workspace { epoch: u64, browser: NativeBrowser }
#[derive(Default)]
pub(crate) struct WorkspaceState {
    workspace: Mutex<Option<Workspace>>,
    epoch: Arc<AtomicU64>,
    opening: AtomicBool,
}

/// Untrusted text for the user to review; it grants no provenance or authority.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft { title: String, content: String, source: DraftSource }
#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all="camelCase")]
struct DraftSource { conversation_id: String, message_id: String, revision: u64, digest: String }
impl Draft {
    fn validate(&self) -> R<()> {
        let source = &self.source;
        if self.title.trim().is_empty() || self.title.chars().count() > 200
            || self.title.chars().any(char::is_control) || self.content.trim().is_empty()
            || self.content.chars().count() > 100_000 || self.content.contains('\0')
            || [&source.conversation_id, &source.message_id].iter().any(|id| id.is_empty()
                || id.len() > 160 || id.chars().any(char::is_control))
            || source.revision == 0 || source.digest.len() != 64
            || !source.digest.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
            return Err("bounded user-supplied chat draft required".into());
        }
        Ok(())
    }
}
fn ordinary(window: &WebviewWindow) -> R<()> {
    let url = window.url().map_err(|_| "ordinary native source unavailable")?;
    if window.config().identifier != production_browser::APPLICATION || window.label() != "main"
        || url.scheme() != "http" || url.host_str() != Some("tauri.localhost")
        || !matches!(url.path(), "/" | "/index.html") || url.port().is_some()
        || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err("local native main window required".into());
    }
    Ok(())
}
fn main_live(hwnd: usize) -> R<()> {
    type H = *mut std::ffi::c_void;
    #[link(name="user32")]
    extern "system" {
        fn IsWindow(hwnd: H) -> i32;
        fn IsWindowVisible(hwnd: H) -> i32;
        fn GetWindowThreadProcessId(hwnd: H, pid: *mut u32) -> u32;
    }
    let mut pid = 0;
    if unsafe { IsWindow(hwnd as H) } == 0 || unsafe { IsWindowVisible(hwnd as H) } == 0
        || unsafe { GetWindowThreadProcessId(hwnd as H, &mut pid) } == 0 || pid != std::process::id() {
        return Err("native LU main window closed or hidden".into());
    }
    Ok(())
}
fn epoch_live(epochs: &AtomicU64, expected: u64) -> R<()> {
    if epochs.load(Ordering::Acquire) != expected { return Err("protected workspace context revoked".into()); }
    Ok(())
}
fn cancel_epoch(epochs: &AtomicU64, expected: u64) {
    let _ = epochs.compare_exchange(expected, expected.saturating_add(1), Ordering::AcqRel, Ordering::Acquire);
}
/// Slow key closure is off the UI and browser-gate stack. This serialization
/// includes installation, so an old callback cannot close a newer backend.
fn close_epoch(app: &tauri::AppHandle, epoch: u64) -> R<()> {
    let state = app.state::<WorkspaceState>();
    let mut current = state.workspace.lock().map_err(|_| "protected workspace state unavailable")?;
    if !current.as_ref().is_some_and(|workspace| workspace.epoch == epoch) { return Ok(()); }
    let browser = &current.as_ref().unwrap().browser;
    browser.revoke();
    native_candidate::close_production(app)?;
    // Destroy the exact captured page to remove protected results even if the
    // renderer is unresponsive. A same-label replacement is never selected.
    browser.close_window()?;
    *current = None;
    Ok(())
}
async fn open(main: &WebviewWindow, state: &WorkspaceState, epoch: u64, draft: Option<Draft>) -> R<()> {
    ordinary(main)?;
    epoch_live(&state.epoch, epoch)?;
    let app = main.app_handle();
    let old = state.workspace.lock().map_err(|_| "protected workspace state unavailable")?
        .as_ref().map(|workspace| workspace.epoch);
    if let Some(old) = old {
        let close_app = app.clone();
        tauri::async_runtime::spawn_blocking(move || close_epoch(&close_app, old)).await
            .map_err(|_| "prior protected workspace closure unavailable")??;
    }
    epoch_live(&state.epoch, epoch)?;
    let main_hwnd = main.hwnd().map_err(|_| "native main HWND unavailable")?.0 as usize;
    main_live(main_hwnd)?;
    let mut runtime = NativeProductionRuntime::observe()?;
    let udf = runtime.prepare_browser_directory()?;
    let initial_blank = Arc::new(AtomicBool::new(true));
    let blank = Arc::clone(&initial_blank);
    let window = WebviewWindowBuilder::new(app, production_browser::WINDOW,
        WebviewUrl::External(tauri::Url::parse("about:blank").map_err(|_| "native bootstrap URL invalid")?))
        .title("LU Second Brain").inner_size(1100.0, 820.0).data_directory(udf.clone()).devtools(false)
        .on_navigation(move |url| production_browser::protected_source(url)
            || (url.as_str() == "about:blank" && blank.swap(false, Ordering::AcqRel)))
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_download(|_, _| false)
        .build().map_err(|_| "protected native window could not be created")?;
    let revoke_app = app.clone();
    let browser = match NativeBrowser::install(window.clone(), udf, epoch, Arc::new(move || {
        let _ = close_epoch(&revoke_app, epoch);
    })) { Ok(browser) => browser, Err(error) => { let _ = window.close(); return Err(error); } };
    {
        let mut current = state.workspace.lock().map_err(|_| "protected workspace state unavailable")?;
        if epoch_live(&state.epoch, epoch).is_err() {
            drop(current);
            browser.revoke();
            let _ = window.close();
            return Err("workspace opening context revoked".into());
        }
        *current = Some(Workspace { epoch, browser: browser.clone() });
    }
    let epochs = Arc::clone(&state.epoch);
    let closing = browser.weak_revoke();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed) {
            cancel_epoch(&epochs, epoch);
            closing();
        }
    });
    let epochs = Arc::clone(&state.epoch);
    let closing = browser.weak_revoke();
    main.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed) {
            cancel_epoch(&epochs, epoch);
            closing();
        }
    });
    let epochs = Arc::clone(&state.epoch);
    browser.watch_owner_source(main, Arc::new(move || cancel_epoch(&epochs, epoch))).await?;
    // Native visibility/process watch also covers hide calls without a close
    // event. All operations use this same gate, so polling is not authority.
    let epochs = Arc::clone(&state.epoch);
    let live_browser = browser.clone();
    let live: lu_memory_pilot::production_runtime::LiveProductionBrowser = Arc::new(move || {
        epoch_live(&epochs, epoch)?;
        main_live(main_hwnd)?;
        live_browser.require_live().map(|_| ())
    });
    let watch_browser = browser.clone();
    let watch_epochs = Arc::clone(&state.epoch);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if epoch_live(&watch_epochs, epoch).is_err() || main_live(main_hwnd).is_err() {
                watch_browser.revoke(); break;
            }
            // Not-ready is allowed only while the initial page is loading.
            if watch_browser.ended() { break; }
        }
    });
    let loading_deadline = Instant::now() + Duration::from_secs(10);
    while browser.require_live().is_err() {
        epoch_live(&state.epoch, epoch)?;
        main_live(main_hwnd)?;
        if browser.ended() || Instant::now() >= loading_deadline { return Err("protected browser admission timed out".into()); }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let stamp = browser.recheck().await?;
    let owner = window.hwnd().map_err(|_| "protected owner HWND unavailable")?.0 as isize;
    let approval_gate = Arc::clone(&live);
    let prompt_browser = browser.clone();
    let prompt_epochs = Arc::clone(&state.epoch);
    let pending_alive = move || {
        epoch_live(&prompt_epochs, epoch)?;
        main_live(main_hwnd)?;
        prompt_browser.approval_live(stamp)
    };
    let approved = tauri::async_runtime::spawn_blocking(move || runtime.approve(owner, approval_gate, pending_alive))
        .await.map_err(|_| "native artifact approval did not complete")??;
    // Capture the absolute lifetime before moving the capability into storage.
    let approved_until = Instant::now() + approved.remaining();
    browser.recheck().await?;
    browser.validate(stamp)?;
    live()?;
    ordinary(main)?;
    let install_app = app.clone();
    let install_window = window.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = install_app.state::<WorkspaceState>();
        let current = state.workspace.lock().map_err(|_| "protected workspace state unavailable")?;
        epoch_live(&state.epoch, epoch)?;
        if !current.as_ref().is_some_and(|workspace| workspace.epoch == epoch) { return Err("workspace admission superseded".into()); }
        let draft = draft.map(serde_json::to_value).transpose().map_err(|_| "chat draft serialization unavailable")?;
        lu_memory_pilot::diagnostics::Operation::new(0).for_window(epoch).within(|| {
            native_candidate::install_production(&install_app, &install_window, approved, live, draft)
        })?;
        Ok::<(), String>(())
    }).await.map_err(|_| "native protected installation unavailable")??;
    let expiry = browser.clone();
    let epochs = Arc::clone(&state.epoch);
    tauri::async_runtime::spawn(async move {
        loop {
            let remaining = approved_until.saturating_duration_since(Instant::now());
            if remaining.is_zero() || expiry.require_live().is_err() || epoch_live(&epochs, epoch).is_err() || main_live(main_hwnd).is_err() {
                cancel_epoch(&epochs, epoch);
                expiry.revoke(); break;
            }
            tokio::time::sleep(remaining.min(Duration::from_millis(250))).await;
        }
    });
    Ok(())
}

#[tauri::command]
pub(crate) async fn open_second_brain_workspace(window: WebviewWindow, state: State<'_, WorkspaceState>, draft: Option<Draft>) -> R<()> {
    ordinary(&window)?;
    if let Some(draft) = &draft { draft.validate()?; }
    if state.opening.swap(true, Ordering::AcqRel) { return Err("protected workspace opening already in progress".into()); }
    let epoch = match state.epoch.fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| value.checked_add(1)) {
        Ok(old) => old + 1,
        Err(_) => { state.opening.store(false, Ordering::Release); return Err("workspace lifetime exhausted".into()); }
    };
    let result = open(&window, &state, epoch, draft).await;
    state.opening.store(false, Ordering::Release);
    if result.is_err() {
        cancel_epoch(&state.epoch, epoch);
        let app = window.app_handle().clone();
        let _ = tauri::async_runtime::spawn_blocking(move || close_epoch(&app, epoch)).await;
    }
    result
}

/// Ordinary context only revokes; it cannot select native owner, scope or grants.
#[tauri::command]
pub(crate) async fn invalidate_second_brain_workspace(window: WebviewWindow, state: State<'_, WorkspaceState>) -> R<()> {
    ordinary(&window)?;
    // Cancels approval even before a protected page or backend is installed.
    state.epoch.fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| value.checked_add(1))
        .map_err(|_| "workspace lifetime exhausted")?;
    let browser = state.workspace.lock().map_err(|_| "protected workspace state unavailable")?
        .as_ref().map(|workspace| workspace.browser.clone());
    if let Some(browser) = browser { browser.revoke(); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_change_during_native_approval_invalidates_the_opening_epoch() {
        let epochs = AtomicU64::new(41);
        epoch_live(&epochs, 41).unwrap();
        cancel_epoch(&epochs, 41);
        assert!(epoch_live(&epochs, 41).is_err());
        assert!(epoch_live(&epochs, 42).is_ok());
        // A delayed close of the prior native window cannot end a newer one.
        cancel_epoch(&epochs, 41);
        epoch_live(&epochs, 42).unwrap();
    }
    #[test]
    fn chat_drafts_are_strict_untrusted_text_not_authority() {
        let value = serde_json::json!({"title":"Reviewed quote", "content":"Synthetic quoted text",
            "source":{"conversationId":"room-1", "messageId":"msg-1", "revision":1, "digest":"a".repeat(64)}});
        serde_json::from_value::<Draft>(value.clone()).unwrap().validate().unwrap();
        for (key,bad) in [("lease",serde_json::json!({"token":"forged"})), ("owner",serde_json::json!("other"))] {
            let mut forged = value.clone(); forged[key] = bad;
            assert!(serde_json::from_value::<Draft>(forged).is_err());
        }
        let mut oversized = value.clone(); oversized["content"] = serde_json::json!("x".repeat(100_001));
        assert!(serde_json::from_value::<Draft>(oversized).unwrap().validate().is_err());
        let mut forged_source = value; forged_source["source"]["managedLocal"] = serde_json::json!(true);
        assert!(serde_json::from_value::<Draft>(forged_source).is_err());
    }
}
