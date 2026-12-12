use std::path::{Path, PathBuf};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use crate::{Host, WINDOW, ipc::{attach, local_url, PilotState}};
fn isolated_root() -> Result<PathBuf, String> {
    if !cfg!(debug_assertions) { return Err("debug pilot only".into()) }
    let exe = std::env::current_exe().map_err(|_| "executable path")?;
    let root =
        exe.ancestors().find(|p|
                            p.file_name() ==
                                Some(std::ffi::OsStr::new("phase-8b-profile"))).ok_or("isolated profile required")?.to_owned();
    for (key, leaf) in
        [("LOCALAPPDATA", "local"), ("APPDATA", "appdata"),
                ("USERPROFILE", "home"),
                ("WEBVIEW2_USER_DATA_FOLDER", "webview2"), ("TEMP", "temp")] {
        if std::env::var_os(key).as_deref().map(Path::new) !=
                Some(root.join(leaf).as_path()) {
            return Err(format!("isolation required: {key}"))
        }
        crate::repository::safe(&root.join(leaf))?;
    }
    Ok(root)
}
pub fn run_desktop() -> Result<(), String> {
    // Fail before opening a database, constructing Tauri or invoking any normal
    // application/bootstrap path. Environment variables alone cannot lift HOLD.
    crate::runtime_isolation::require_launch(crate::APP)?;
    let root = isolated_root()?;
    let host = Host::open(&root.join("data/desktop-synthetic"))?;
    attach(tauri::Builder::default(),
                        host).setup(move |app|
                        {
                            WebviewWindowBuilder::new(app, WINDOW,
                                                            WebviewUrl::App("dashboard.html".into())).title("Locally Uncensored · Second Brain").data_directory(root.join("webview2")).additional_browser_args("--disable-background-networking --disable-sync --disable-component-update --disable-quic --no-first-run").on_navigation(local_url).on_page_load(|w,
                                            _|
                                            {
                                                if let Some(s) = w.try_state::<PilotState>() {
                                                    s.invalidate()
                                                }
                                            }).build()?;
                            Ok(())
                        }).on_window_event(|w, e|
                    {
                        if matches!(e,tauri::WindowEvent::Destroyed|tauri::WindowEvent::CloseRequested{..})
                            {
                            if let Some(s) = w.try_state::<PilotState>() {
                                s.invalidate()
                            }
                        }
                    }).run(tauri::generate_context!()).map_err(|_|
            "isolated desktop unavailable".into())
}
