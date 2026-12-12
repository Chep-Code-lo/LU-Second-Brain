//! Fail-closed startup preflight. Environment redirection is not an OS sandbox.
use crate::sql::R;
use serde::Serialize;
use std::{collections::BTreeMap, path::{Component, Path, PathBuf}};
mod sandbox;
pub use sandbox::{GuestRuntime, guest_runtime, candidate_profile_root, native_verified_profile_path,
                  verify_browser_boundary, require_browser_ready};

pub const CANDIDATE_APP_ID: &str = crate::local_identity::CANDIDATE_APP;

const ROOTS: [(&str, &str); 15] = [
    ("CARGO_TARGET_DIR", "target"), ("CARGO_HOME", "packages"),
    ("LOCALAPPDATA", "local"), ("APPDATA", "appdata"), ("USERPROFILE", "home"),
    ("HOME", "home"), ("TEMP", "temp"), ("TMP", "temp"),
    ("WEBVIEW2_USER_DATA_FOLDER", "webview2"), ("XDG_DATA_HOME", "native"),
    ("XDG_CACHE_HOME", "cache"), ("LU_SECOND_BRAIN_DATA_ROOT", "data"),
    ("LU_PILOT_TEST_ROOT", "data"), ("LU_ENCRYPTION_TEST_KEY_ROOT", "keys"),
    ("LU_SYNTHETIC_BACKUP_ROOT", "backups"),
];

#[derive(Debug, Serialize)]
pub struct StorageRoot {
    pub variable: String,
    pub path: Option<PathBuf>,
    pub expected: PathBuf,
    pub isolated: bool,
}

#[derive(Debug, Serialize)]
pub struct Preflight {
    pub application_identifier: String,
    pub expected_application_identifier: &'static str,
    pub application_identifier_isolated: bool,
    pub executable: PathBuf,
    pub executable_in_isolated_target: bool,
    pub storage_roots: Vec<StorageRoot>,
    pub windows_known_folders: BTreeMap<String, PathBuf>,
    pub known_folders_redirected: bool,
    pub blockers: Vec<String>,
    pub launch_allowed: bool,
    pub native_guest: Option<sandbox::GuestObservation>,
}

fn direct(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|p| matches!(p, Component::CurDir | Component::ParentDir))
        && crate::repository::safe(path).is_ok()
}

fn assess(root: &Path, executable: PathBuf, application_identifier: &str,
          environment: &BTreeMap<String, PathBuf>, known_folders: BTreeMap<String, PathBuf>) -> Preflight {
    let application_identifier_isolated = application_identifier == CANDIDATE_APP_ID;
    let executable_in_isolated_target = direct(root) && direct(&executable)
        && executable.starts_with(root.join("target"));
    let storage_roots = ROOTS.into_iter().map(|(variable, leaf)| {
        let expected = root.join(leaf);
        let path = environment.get(variable).cloned();
        let isolated = path.as_deref() == Some(expected.as_path()) && direct(&expected);
        StorageRoot { variable: variable.into(), path, expected, isolated }
    }).collect::<Vec<_>>();
    let known_folders_redirected = known_folders.get("LocalAppData") == Some(&root.join("local"))
        && known_folders.get("RoamingAppData") == Some(&root.join("appdata"));
    let mut blockers = Vec::new();
    if !application_identifier_isolated { blockers.push("application_identifier_not_isolated".into()); }
    if !executable_in_isolated_target { blockers.push("executable_outside_isolated_target".into()); }
    if storage_roots.iter().any(|r| !r.isolated) { blockers.push("writable_root_not_isolated".into()); }
    if !known_folders_redirected { blockers.push("windows_known_folder_redirection_not_proven".into()); }
    // There is deliberately no caller-supplied boolean, env flag, or stale JSON
    // certificate that can convert these missing OS proofs into permission.
    blockers.extend([
        "browser_child_process_containment_not_proven".into(),
        "operating_system_network_denial_not_proven".into(),
        "credential_namespace_and_bootstrap_isolation_not_proven".into(),
    ]);
    Preflight {
        application_identifier: application_identifier.into(),
        expected_application_identifier: CANDIDATE_APP_ID,
        application_identifier_isolated, executable, executable_in_isolated_target,
        storage_roots, windows_known_folders: known_folders, known_folders_redirected,
        blockers, launch_allowed: false, native_guest: None,
    }
}

// Read path metadata only. Never enumerate/open Known Folder contents or change
// Windows folder mappings, tokens, ACLs, registry entries, or network settings.
pub(super) fn known_folders() -> R<BTreeMap<String, PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)] struct Guid { a: u32, b: u16, c: u16, d: [u8; 8] }
    #[link(name = "shell32")]
    extern "system" { fn SHGetKnownFolderPath(id: *const Guid, flags: u32, token: *mut std::ffi::c_void, path: *mut *mut u16) -> i32; }
    #[link(name = "ole32")]
    extern "system" { fn CoTaskMemFree(memory: *mut std::ffi::c_void); }
    let ids = [
        ("LocalAppData", Guid { a: 0xf1b32785, b: 0x6fba, c: 0x4fcf, d: [0x9d,0x55,0x7b,0x8e,0x7f,0x15,0x70,0x91] }),
        ("RoamingAppData", Guid { a: 0x3eb685db, b: 0x65f9, c: 0x4cf6, d: [0xa0,0x3a,0xe3,0xef,0x65,0x72,0x9f,0x3d] }),
        ("Profile", Guid { a: 0x5e6c858f, b: 0x0e22, c: 0x4760, d: [0x9a,0xfe,0xea,0x33,0x17,0xb6,0x71,0x73] }),
    ];
    let mut result = BTreeMap::new();
    for (name, id) in ids {
        let mut path = std::ptr::null_mut();
        // KF_FLAG_DONT_VERIFY: obtain the configured path without creating or
        // accessing the folder. It remains diagnostic, never an approval.
        let status = unsafe { SHGetKnownFolderPath(&id, 0x4000, std::ptr::null_mut(), &mut path) };
        if status < 0 || path.is_null() {
            if !path.is_null() { unsafe { CoTaskMemFree(path.cast()); } }
            return Err(format!("native KnownFolder {name} failed HRESULT=0x{:08X}",status as u32));
        }
        let mut length = 0;
        while length < 32768 && unsafe { *path.add(length) } != 0 { length += 1; }
        let value = if length < 32768 {
            Some(PathBuf::from(std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(path, length) })))
        } else { None };
        unsafe { CoTaskMemFree(path.cast()); }
        result.insert(name.into(), value.ok_or("Windows Known Folder path limit")?);
    }
    Ok(result)
}

/// Legacy host-layout diagnostics remain HOLD. At the exact synthetic candidate
/// image location this performs native guest checks and installs a process-local
/// no-breakaway Job; it never launches a process or accepts a receipt as authority.
pub fn current_preflight(application_identifier: &str) -> R<Preflight> {
    if !cfg!(debug_assertions) { return Err("isolated development candidate only".into()); }
    if sandbox::is_candidate_image_location() { return sandbox::preflight(application_identifier); }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3)
        .ok_or("development workspace unavailable")?;
    let root = workspace.join("phase-8b-profile");
    if !direct(&root) { return Err("isolated Phase 8B profile required".into()); }
    let environment = ROOTS.into_iter().filter_map(|(name, _)|
        std::env::var_os(name).map(|value| (name.into(), PathBuf::from(value)))).collect();
    Ok(assess(&root, std::env::current_exe().map_err(|_| "executable path unavailable")?,
              application_identifier, &environment, known_folders()?))
}

/// Required startup gate, before any normal application bootstrap or repository.
/// Only a native-validated synthetic guest may construct its locked encrypted
/// backend/WebView. Protected actions additionally require_browser_ready(), which
/// consumes actual COM UDF/PID observations rather than a requested directory.
pub fn require_launch(application_identifier: &str) -> R<()> {
    if application_identifier == CANDIDATE_APP_ID && sandbox::is_candidate_image_location() {
        let report=sandbox::preflight(application_identifier)?;
        if report.launch_allowed { return Ok(()); }
        return Err(format!("isolated candidate native preflight HOLD: {}",report.blockers.join(", ")));
    }
    Err("isolated GUI runtime HOLD: OS child, network and credential isolation unverified".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inputs() -> (PathBuf, BTreeMap<String, PathBuf>, BTreeMap<String, PathBuf>) {
        let root = PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").unwrap()).parent().unwrap().to_owned();
        assert!(root.ends_with("phase-8b-profile"));
        let paths = ROOTS.into_iter().map(|(key, leaf)| (key.into(), root.join(leaf))).collect();
        let known = [("LocalAppData".into(), root.join("local")), ("RoamingAppData".into(), root.join("appdata"))].into();
        (root, paths, known)
    }
    #[test]
    fn valid_path_configuration_cannot_forge_os_proof() {
        let (root, paths, known) = inputs();
        let report = assess(&root, root.join("target/debug/candidate.exe"), CANDIDATE_APP_ID, &paths, known);
        assert!(report.application_identifier_isolated && report.executable_in_isolated_target);
        assert!(report.storage_roots.iter().all(|r| r.isolated));
        assert!(report.known_folders_redirected);
        assert!(!report.launch_allowed);
        assert_eq!(report.blockers.len(), 3);
    }
    #[test]
    fn wrong_identifier_paths_and_known_folders_fail_closed() {
        let (root, mut paths, mut known) = inputs();
        paths.insert("WEBVIEW2_USER_DATA_FOLDER".into(), root.join("../live"));
        known.insert("LocalAppData".into(), root.join("unrelated"));
        let report = assess(&root, root.join("../installed.exe"), "app.production", &paths, known);
        assert!(!report.application_identifier_isolated);
        assert!(!report.executable_in_isolated_target);
        assert!(!report.storage_roots.iter().all(|r| r.isolated));
        assert!(!report.known_folders_redirected && !report.launch_allowed);
        assert!(report.blockers.len() >= 7);
    }
    #[test]
    fn startup_gate_does_not_accept_environment_claims_or_launch() {
        let report = current_preflight(CANDIDATE_APP_ID).unwrap();
        assert!(report.application_identifier_isolated);
        assert_eq!(report.windows_known_folders.len(), 3);
        assert!(report.windows_known_folders.values().all(|p| p.is_absolute()));
        assert!(!report.launch_allowed);
        let directory = PathBuf::from(std::env::var_os("LU_PILOT_ARTIFACTS").unwrap());
        assert!(directory.ends_with("phase-8b-profile/results"));
        let path = directory.join(format!("runtime-preflight-observed-{}.json", uuid::Uuid::new_v4()));
        use std::io::Write;
        std::fs::OpenOptions::new().write(true).create_new(true).open(&path).unwrap()
            .write_all(&serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        println!("native metadata-only preflight: {}", path.display());
        assert!(require_launch(CANDIDATE_APP_ID).is_err());
        assert!(require_launch(crate::APP).is_err());
    }
}
