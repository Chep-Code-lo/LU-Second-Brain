//! Native observation of the dedicated protected WebView. This is one input
//! to production admission, never an artifact, storage, or human approval.
use std::{
    fs::{File, OpenOptions},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}},
};
use tauri::{Manager, WebviewWindow};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{core::{w, Interface, PWSTR}, Win32::System::Com::CoTaskMemFree};
use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::OpenProcess};

type R<T> = std::result::Result<T, String>;
type H = *mut std::ffi::c_void;
pub(crate) use lu_memory_pilot::local_identity::PRODUCTION_APP as APPLICATION;
pub(crate) const WINDOW: &str = "second-brain-workspace";

/// Reject runtime redirection/debug overrides before the first ordinary
/// WebView is constructed, and recheck at protected admission. No environment
/// or policy value is changed. Only documented WebView2 policy fields are read.
/// Microsoft CreateCoreWebView2EnvironmentWithOptions documents the five
/// override fields and the executable/AUMID/wildcard selection order.
pub(crate) fn startup_policy() -> R<()> {
    if std::env::vars_os().any(|(name,value)| blocked_override(&name.to_string_lossy(), !value.is_empty())) {
        return Err("WebView2 startup override is incompatible with protected runtime".into());
    }
    registry_policy()
}
fn blocked_override(name: &str, nonempty: bool) -> bool {
    let name = name.to_ascii_uppercase();
    nonempty && (name.starts_with("WEBVIEW2_") || name.starts_with("COREWEBVIEW2_"))
}
fn registry_policy() -> R<()> {
    type K = usize;
    #[link(name="advapi32")]
    extern "system" {
        fn RegOpenKeyExW(key: K, path: *const u16, options: u32, access: u32, result: *mut K) -> i32;
        fn RegQueryValueExW(key: K, name: *const u16, reserved: *mut u32, kind: *mut u32, data: *mut u8, size: *mut u32) -> i32;
        fn RegCloseKey(key: K) -> i32;
    }
    #[link(name="shell32")]
    extern "system" { fn GetCurrentProcessExplicitAppUserModelID(id: *mut *mut u16) -> i32; }
    struct Key(K);
    impl Drop for Key { fn drop(&mut self) { unsafe { RegCloseKey(self.0); } } }
    let executable = std::env::current_exe().map_err(|_| "native WebView2 host identity unavailable")?;
    let name = executable.file_name().and_then(|name| name.to_str()).ok_or("native WebView2 host name invalid")?;
    let mut applications = vec![APPLICATION.to_string(), name.to_string(), "*".to_string()];
    let mut id = std::ptr::null_mut();
    let status = unsafe { GetCurrentProcessExplicitAppUserModelID(&mut id) };
    let has_id = explicit_aumid_present(status, !id.is_null());
    if has_id == Ok(true) {
        let mut size = 0;
        while size < 32768 && unsafe { *id.add(size) } != 0 { size += 1; }
        let value = if size < 32768 { String::from_utf16(unsafe { std::slice::from_raw_parts(id,size) }).ok() } else { None };
        unsafe { CoTaskMemFree(Some(id.cast())); }
        let value = value.ok_or("native WebView2 AUMID invalid")?;
        if value.is_empty() || value.chars().any(char::is_control) { return Err("native WebView2 AUMID invalid".into()); }
        applications.push(value);
    } else {
        if !id.is_null() { unsafe { CoTaskMemFree(Some(id.cast())); } }
        has_id?;
    }
    applications.sort(); applications.dedup();
    for hive in [0x80000002u32 as i32 as isize as usize, 0x80000001u32 as i32 as isize as usize] {
        for view in [0x100,0x200] {
            for field in ["BrowserExecutableFolder", "ChannelSearchKind", "ReleaseChannels", "AdditionalBrowserArguments", "UserDataFolder"] {
                let path: Vec<u16> = format!(r"Software\Policies\Microsoft\Edge\WebView2\{field}").encode_utf16().chain(Some(0)).collect();
                let mut key = 0;
                let status = unsafe { RegOpenKeyExW(hive,path.as_ptr(),0,0x20019 | view,&mut key) };
                if matches!(status,2|3) { continue; }
                if status != 0 { return Err("native WebView2 policy could not be verified".into()); }
                let key = Key(key);
                for application in &applications {
                    let name: Vec<u16> = application.encode_utf16().chain(Some(0)).collect();
                    let (mut kind, mut size) = (0,0);
                    let status = unsafe { RegQueryValueExW(key.0,name.as_ptr(),std::ptr::null_mut(),&mut kind,std::ptr::null_mut(),&mut size) };
                    if status == 2 { continue; }
                    if status != 0 || !matches!(kind,1|2) || !matches!(size,0|2) {
                        return Err("applicable WebView2 policy override denied".into());
                    }
                    if size == 2 {
                        let mut empty = 1u16;
                        if unsafe { RegQueryValueExW(key.0,name.as_ptr(),std::ptr::null_mut(),&mut kind,(&mut empty as *mut u16).cast(),&mut size) } != 0
                            || size != 2 || empty != 0 { return Err("applicable WebView2 policy override denied".into()); }
                    }
                }
            }
        }
    }
    Ok(())
}

fn explicit_aumid_present(status: i32, has_output: bool) -> R<bool> {
    // The documented API retrieves explicit IDs only, not a system default.
    // An unset explicit ID on this Windows runtime returns E_FAIL with NULL.
    // Do not turn arbitrary HRESULT failures (or malformed success) into an
    // absent ID: executable/configured-ID/wildcard policy checks still apply.
    match (status as u32, has_output) {
        (0, true) => Ok(true),
        (0x80004005, false) => Ok(false),
        _ => Err("native WebView2 AUMID unavailable".into()),
    }
}


#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Time { lo: u32, hi: u32 }
#[repr(C)]
#[derive(Default)]
struct Info { attrs: u32, times: [u32; 6], volume: u32, size: [u32; 2], links: u32, index: [u32; 2] }
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Luid { lo: u32, hi: i32 }
#[repr(C)]
#[derive(Default)]
struct Statistics { token: Luid, authentication: Luid, expiration: i64, kind: u32, impersonation: u32,
    dynamic_charged: u32, dynamic_available: u32, groups: u32, privileges: u32, modified: Luid }
#[repr(C)]
struct TokenUser { sid: H, attributes: u32 }
#[link(name="kernel32")]
extern "system" {
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentProcess() -> H;
    fn GetProcessTimes(handle: H, created: *mut Time, exited: *mut Time, kernel: *mut Time, user: *mut Time) -> i32;
    fn WaitForSingleObject(handle: H, milliseconds: u32) -> u32;
    fn GetFileInformationByHandle(handle: H, info: *mut Info) -> i32;
    fn GetFinalPathNameByHandleW(handle: H, out: *mut u16, size: u32, flags: u32) -> u32;
    fn QueryFullProcessImageNameW(handle: H, flags: u32, out: *mut u16, size: *mut u32) -> i32;
}
#[link(name="advapi32")]
extern "system" {
    fn OpenProcessToken(process: H, access: u32, token: *mut H) -> i32;
    fn GetTokenInformation(token: H, class: u32, output: H, size: u32, required: *mut u32) -> i32;
    fn IsValidSid(sid: H) -> i32;
    fn GetLengthSid(sid: H) -> u32;
}
#[link(name="user32")]
extern "system" {
    fn IsWindow(window: H) -> i32;
    fn IsWindowVisible(window: H) -> i32;
    fn GetWindowThreadProcessId(window: H, pid: *mut u32) -> u32;
}

fn window_live(hwnd: usize) -> R<()> {
    let mut owner = 0;
    if unsafe { IsWindow(hwnd as H) } == 0 || unsafe { IsWindowVisible(hwnd as H) } == 0
        || unsafe { GetWindowThreadProcessId(hwnd as H, &mut owner) } == 0
        || owner != unsafe { GetCurrentProcessId() } {
        return Err("protected native window closed or hidden".into());
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Credential { sid: Vec<u8>, authentication: Luid, session: u32 }
fn credential(process: H) -> R<Credential> {
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, 8, &mut token) } == 0 { return Err("native browser token unavailable".into()); }
    struct Token(H);
    impl Drop for Token { fn drop(&mut self) { unsafe { CloseHandle(self.0); } } }
    let token = Token(token);
    let mut required = 0;
    let mut stats = Statistics::default();
    let mut session = 0u32;
    if unsafe { GetTokenInformation(token.0, 10, (&mut stats as *mut Statistics).cast(), std::mem::size_of::<Statistics>() as u32, &mut required) } == 0
        || stats.kind != 1
        || unsafe { GetTokenInformation(token.0, 12, (&mut session as *mut u32).cast(), 4, &mut required) } == 0 {
        return Err("native browser token/session identity unavailable".into());
    }
    unsafe { GetTokenInformation(token.0, 1, std::ptr::null_mut(), 0, &mut required); }
    if required < std::mem::size_of::<TokenUser>() as u32 || required > 65536 { return Err("native browser user token size invalid".into()); }
    let mut buffer = vec![0u64; (required as usize + 7) / 8];
    if unsafe { GetTokenInformation(token.0, 1, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut required) } == 0 {
        return Err("native browser user token unavailable".into());
    }
    let user = unsafe { &*buffer.as_ptr().cast::<TokenUser>() };
    if unsafe { IsValidSid(user.sid) } == 0 { return Err("native browser user SID invalid".into()); }
    let n = unsafe { GetLengthSid(user.sid) } as usize;
    if n == 0 || n > 256 { return Err("native browser user SID size invalid".into()); }
    let sid = unsafe { std::slice::from_raw_parts(user.sid.cast::<u8>(), n) }.to_vec();
    Ok(Credential { sid, authentication: stats.authentication, session })
}
struct Process { handle: usize, pid: u32, created: Time, credential: Credential, image: Option<Image> }
impl Drop for Process { fn drop(&mut self) { unsafe { CloseHandle(self.handle as H); } } }
impl Process {
    fn observe(pid: u32, expected_udf: &Path) -> R<Self> {
        let value = Self::hold(pid)?;
        value.browser_configuration(expected_udf)?;
        Ok(value)
    }
    fn hold(pid: u32) -> R<Self> {
        if pid == 0 || pid == unsafe { GetCurrentProcessId() } { return Err("separate actual browser process required".into()); }
        let handle = unsafe { OpenProcess(0x1000 | 0x100000, 0, pid) };
        if handle.is_null() { return Err("actual browser process unavailable".into()); }
        let who = match credential(handle) { Ok(who) => who, Err(error) => { unsafe { CloseHandle(handle); } return Err(error); } };
        let owner = match credential(unsafe { GetCurrentProcess() }) { Ok(who) => who, Err(error) => { unsafe { CloseHandle(handle); } return Err(error); } };
        if who != owner { unsafe { CloseHandle(handle); } return Err("browser user/logon/session differs from native owner".into()); }
        let mut value = Self { handle: handle as usize, pid, created: Time::default(), credential: who, image: None };
        value.created = value.time()?;
        value.image = Some(Image::pin(&value.image_path()?)?);
        value.check()?;
        Ok(value)
    }
    fn time(&self) -> R<Time> {
        let (mut created, mut exited, mut kernel, mut user) = (Time::default(), Time::default(), Time::default(), Time::default());
        if unsafe { GetProcessTimes(self.handle as H, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
            return Err("actual browser lifetime unavailable".into());
        }
        Ok(created)
    }
    fn check(&self) -> R<()> {
        if unsafe { WaitForSingleObject(self.handle as H, 0) } != 258 || self.time()? != self.created
            || credential(self.handle as H)? != self.credential || credential(unsafe { GetCurrentProcess() })? != self.credential {
            return Err("actual browser lifetime ended".into());
        }
        let image = self.image.as_ref().ok_or("actual browser image not held")?;
        if !same_path(&self.image_path()?, &image.path) { return Err("actual browser mapped image changed".into()); }
        image.check()?;
        Ok(())
    }
    fn image_path(&self) -> R<PathBuf> {
        let mut buffer = [0u16; 32768];
        let mut size = buffer.len() as u32;
        if unsafe { QueryFullProcessImageNameW(self.handle as H, 0, buffer.as_mut_ptr(), &mut size) } == 0
            || size == 0 || size as usize >= buffer.len() { return Err("actual browser mapped image unavailable".into()); }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..size as usize])))
    }
    fn browser_configuration(&self, expected_udf: &Path) -> R<()> {
        let image = &self.image.as_ref().ok_or("actual browser image not held")?.path;
        if image.file_name().is_none_or(|name| !name.eq_ignore_ascii_case("msedgewebview2.exe")) {
            return Err("actual WebView2 browser image required".into());
        }
        browser_arguments(image, &self.arguments()?, expected_udf)
    }
    fn arguments(&self) -> R<Vec<std::ffi::OsString>> {
        self.check()?;
        let image = &self.image.as_ref().ok_or("actual browser image not held")?.path;
        // Fresh, PID-filtered data only. No unrelated command lines, process
        // environments, CPU, disk or memory metrics are requested or logged.
        // The pinned Windows sysinfo implementation enumerates process IDs
        // internally but opens/refreshes these fields only for the held PID.
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let pid = Pid::from_u32(self.pid);
        let mut system = System::new();
        let refreshed = system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true,
            ProcessRefreshKind::nothing().without_tasks().with_cmd(UpdateKind::Always).with_exe(UpdateKind::Always));
        let observed = system.process(pid).ok_or("held browser configuration unavailable")?;
        let started = (((self.created.hi as u64) << 32) | self.created.lo as u64) / 10_000_000;
        if refreshed != 1 || observed.start_time() != started.saturating_sub(11_644_473_600)
            || observed.exe().is_none_or(|path| !same_path(path, image)) {
            return Err("held browser configuration identity mismatch".into());
        }
        if observed.cmd().is_empty() { return Err("held browser command line unavailable".into()); }
        // A PID observation cannot outlive or replace the actual held native
        // process. Recheck exact native creation/token/image after the read.
        self.check()?;
        Ok(observed.cmd().to_vec())
    }
}

fn same_path(left: &Path, right: &Path) -> bool { left.as_os_str().eq_ignore_ascii_case(right.as_os_str()) }

struct Image { path: PathBuf, file: File, identity: (u32, [u32; 2]), _parent: Udf }
impl Image {
    fn pin(path: &Path) -> R<Self> {
        let parent = Udf::pin(path.parent().ok_or("actual browser image parent unavailable")?)?;
        let file = OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path)
            .map_err(|_| "actual browser executable could not be held")?;
        let mut info = Info::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || info.attrs & (0x10 | 0x400) != 0 || info.links == 0 {
            return Err("direct actual browser executable required".into());
        }
        let value = Self { path: path.into(), file, identity: (info.volume, info.index), _parent: parent };
        value.check()?;
        Ok(value)
    }
    fn check(&self) -> R<()> {
        self._parent.check()?;
        let mut info = Info::default();
        let mut buffer = [0u16; 32768];
        let size = unsafe { GetFinalPathNameByHandleW(self.file.as_raw_handle(), buffer.as_mut_ptr(), buffer.len() as u32, 0) } as usize;
        if unsafe { GetFileInformationByHandle(self.file.as_raw_handle(), &mut info) } == 0
            || (info.volume, info.index) != self.identity || info.attrs & (0x10 | 0x400) != 0
            || size == 0 || size >= buffer.len()
            || !std::ffi::OsString::from_wide(&buffer[..size]).eq_ignore_ascii_case(format!(r"\\?\{}", self.path.display())) {
            return Err("held actual browser executable changed".into());
        }
        Ok(())
    }
}

fn browser_arguments(image: &Path, arguments: &[std::ffi::OsString], expected_udf: &Path) -> R<()> {
    let denied = || "protected browser launch configuration denied".to_string();
    if arguments.len() < 2 || arguments.len() > 256
        || !same_path(Path::new(&arguments[0]), image) { return Err(denied()); }
    let mut total = 0;
    let (mut embedded, mut data) = (false, false);
    for argument in &arguments[1..] {
        let text = argument.to_str().ok_or_else(denied)?;
        total += text.len();
        if total > 32768 || text.chars().any(char::is_control) { return Err(denied()); }
        // Chromium accepts -, -- and / switch prefixes on Windows. Reject
        // an option terminator/loose argument instead of interpreting it
        // differently from the actual browser command-line parser.
        let switch = text.strip_prefix("--").or_else(|| text.strip_prefix('-')).or_else(|| text.strip_prefix('/'))
            .filter(|value| !value.is_empty()).ok_or_else(denied)?;
        let (name, value) = switch.split_once('=').unwrap_or((switch, ""));
        let name = name.to_ascii_lowercase();
        if name.starts_with("remote-debugging") || name.starts_with("remote-allow-origins")
            || name.starts_with("ignore-certificate-errors") || name.contains("sandbox")
            || matches!(name.as_str(), "disable-web-security" | "disable-site-isolation-trials" | "single-process"
                | "in-process-gpu" | "allow-file-access" | "allow-file-access-from-files" | "allow-running-insecure-content"
                | "unsafely-treat-insecure-origin-as-secure" | "auto-open-devtools-for-tabs" | "load-extension"
                | "disable-extensions-except" | "browser-subprocess-path" | "renderer-cmd-prefix" | "utility-cmd-prefix"
                | "gpu-launcher" | "type") {
            return Err(denied());
        }
        if name == "disable-features" {
            let features = value.to_ascii_lowercase();
            if ["security", "sandbox", "isolation", "siteperprocess", "isolateorigins", "codeintegrity"]
                .iter().any(|blocked| features.contains(blocked)) { return Err(denied()); }
        }
        if name == "embedded-browser-webview" {
            if embedded || value != "1" { return Err(denied()); } embedded = true;
        }
        if name == "user-data-dir" {
            if data || !(same_path(Path::new(value), expected_udf) || same_path(Path::new(value), &expected_udf.join("EBWebView"))) {
                return Err(denied());
            }
            data = true;
        }
    }
    if !embedded || !data { return Err(denied()); }
    Ok(())
}

/// Pins every existing UDF ancestor without delete sharing. These handles do
/// not authorize database access and do not claim control over browser-created
/// cache files. An alternate/replaced UDF cannot inherit this observation.
struct DirectoryPin { file: File, path: PathBuf, identity: (u32, [u32; 2]) }
impl DirectoryPin {
    fn check(&self) -> R<()> {
        let mut info = Info::default();
        let mut out = [0u16; 32768];
        let n = unsafe { GetFinalPathNameByHandleW(self.file.as_raw_handle(), out.as_mut_ptr(), out.len() as u32, 0) } as usize;
        if unsafe { GetFileInformationByHandle(self.file.as_raw_handle(), &mut info) } == 0
            || info.attrs & 0x10 == 0 || info.attrs & 0x400 != 0 || (info.volume, info.index) != self.identity
            || n == 0 || n >= out.len()
            || !std::ffi::OsString::from_wide(&out[..n]).eq_ignore_ascii_case(format!(r"\\?\{}", self.path.display())) {
            return Err("protected directory object changed or became indirect".into());
        }
        Ok(())
    }
}
struct Udf { path: PathBuf, pins: Vec<DirectoryPin> }
impl Udf {
    fn pin(path: &Path) -> R<Self> {
        let text = path.to_str().ok_or("protected UDF encoding invalid")?;
        let bytes = text.as_bytes();
        if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\"
            || text[2..].contains(['/', ':']) || path.components().any(|c| matches!(c, Component::CurDir | Component::ParentDir)) {
            return Err("native direct protected UDF required".into());
        }
        let mut pins = Vec::new();
        for ancestor in path.ancestors() {
            let file = OpenOptions::new().read(true).share_mode(1)
                .custom_flags(0x02000000 | 0x00200000).open(ancestor)
                .map_err(|_| "protected UDF ancestor unavailable")?;
            let mut info = Info::default();
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
                || info.attrs & 0x10 == 0 || info.attrs & 0x400 != 0 {
                return Err("indirect protected UDF denied".into());
            }
            let mut out = [0u16; 32768];
            let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), out.as_mut_ptr(), out.len() as u32, 0) } as usize;
            if n == 0 || n >= out.len() { return Err("protected UDF identity unknown".into()); }
            let actual = std::ffi::OsString::from_wide(&out[..n]);
            if !actual.to_string_lossy().eq_ignore_ascii_case(&format!(r"\\?\{}", ancestor.display())) {
                return Err("protected UDF identity mismatch".into());
            }
            let pin = DirectoryPin { file, path: ancestor.into(), identity: (info.volume, info.index) };
            pin.check()?;
            pins.push(pin);
        }
        let value = Self { path: path.into(), pins };
        value.check()?;
        Ok(value)
    }
    fn check(&self) -> R<()> {
        for pin in &self.pins { pin.check()?; }
        Ok(())
    }
}

fn local(url: &tauri::Url) -> bool {
    matches!((url.scheme(), url.host_str()), ("http" | "https", Some("tauri.localhost")) | ("tauri", Some("localhost")))
        && url.port().is_none() && url.username().is_empty() && url.password().is_none()
}
pub(crate) fn protected_source(url: &tauri::Url) -> bool {
    local(url) && url.path() == "/second-brain.html" && url.query().is_none() && url.fragment().is_none()
}
fn resource(url: &tauri::Url) -> bool {
    if local(url) && url.query().is_none() && url.fragment().is_none() {
        static RESOURCES: std::sync::OnceLock<R<std::collections::BTreeSet<String>>> = std::sync::OnceLock::new();
        #[cfg(not(test))]
        const MANIFEST: &str = include_str!("../../dist/protected-workspace-manifest.json");
        // Source controls use fixed synthetic assets. Shipping builds must
        // compile the build-generated transitive graph manifest above.
        #[cfg(test)]
        const MANIFEST: &str = r#"{"version":1,"entry":"second-brain.html","resources":["/second-brain.html","/assets/second-brain-fixture.js"],"modules":[]}"#;
        return RESOURCES.get_or_init(|| resource_manifest(MANIFEST)).as_ref()
            .is_ok_and(|files| files.contains(url.path()));
    }
    // Wry's native IPC endpoint is distinct from network content. App/plugin
    // dispatch permissions still apply to every request sent to this endpoint.
    url.scheme() == "http" && url.host_str() == Some("ipc.localhost") && url.port().is_none()
        && url.username().is_empty() && url.password().is_none()
}
fn resource_manifest(text: &str) -> R<std::collections::BTreeSet<String>> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Manifest { version: u32, entry: String, resources: Vec<String>, modules: Vec<String> }
    let manifest: Manifest = serde_json::from_str(text).map_err(|_| "protected build resource manifest invalid")?;
    if manifest.version != 1 || manifest.entry != "second-brain.html" || manifest.resources.is_empty()
        || manifest.resources.len() > 128 || manifest.modules.len() > 256 {
        return Err("protected build resource manifest contract invalid".into());
    }
    let mut resources = std::collections::BTreeSet::new();
    for path in manifest.resources {
        if !path.is_ascii() || path.contains(['\\', '%', '?', '#', ':']) || path.contains("..")
            || path.chars().any(char::is_control) || path.len() > 256
            || !(path == "/second-brain.html" || (path.starts_with("/assets/") && !path[8..].contains('/')))
            || !resources.insert(path) {
            return Err("protected build resource manifest path invalid".into());
        }
    }
    if !resources.contains("/second-brain.html") { return Err("protected bootstrap missing from manifest".into()); }
    Ok(resources)
}
unsafe fn string(result: windows::core::Result<()>, value: PWSTR) -> R<String> {
    let text = if value.is_null() { None } else { Some(value.to_string()) };
    if !value.is_null() { CoTaskMemFree(Some(value.0.cast())); }
    result.map_err(|_| "actual browser string unavailable")?;
    text.ok_or("actual browser returned NULL")?.map_err(|_| "actual browser UTF16 invalid".into())
}
unsafe fn source(core: &ICoreWebView2) -> R<String> {
    let mut value = PWSTR::null();
    let result = core.Source(&mut value);
    string(result, value)
}
unsafe fn udf(environment: &ICoreWebView2Environment) -> R<PathBuf> {
    let environment: ICoreWebView2Environment7 = environment.cast().map_err(|_| "actual WebView2 environment7 unavailable")?;
    let mut value = PWSTR::null();
    let result = environment.UserDataFolder(&mut value);
    Ok(PathBuf::from(string(result, value)?))
}

struct Proof { browser: Process, udf: Udf, hwnd: usize }
struct State {
    trace_window: u64,
    generation: AtomicU64, ended: AtomicBool, ready: AtomicBool, proof: Mutex<Option<Proof>>,
    revoke: Arc<dyn Fn() + Send + Sync>,
}
impl State {
    fn end(&self) {
        // Revoke is deliberately a one-way native callback. It must only lock,
        // clear data and cancel work; it must never authorize an operation.
        if !self.ended.swap(true, Ordering::AcqRel) {
            self.generation.fetch_add(1, Ordering::AcqRel);
            lu_memory_pilot::diagnostics::Operation::new(0).for_window(self.trace_window)
                .event(lu_memory_pilot::diagnostics::Event::BrowserRevoked);
            // COM callbacks and authority checks may run while a worker owns
            // the repository/auth mutex. Never wait for that worker from the
            // UI thread: it may itself be awaiting native UI dispatch. Atomic
            // proof loss denies commit/delivery immediately; key closing and
            // UI clearing execute off the event/authority call stack.
            let revoke = Arc::clone(&self.revoke);
            tauri::async_runtime::spawn_blocking(move || revoke());
        }
    }
}
#[derive(Clone)]
pub(crate) struct NativeBrowser { state: Arc<State>, window: WebviewWindow }
#[derive(Clone, Copy)]
pub(crate) struct BrowserStamp(u64);
impl NativeBrowser {
    /// Called only by the native builder after its own navigation/new-window/
    /// download restrictions are installed. The expected path comes from the
    /// admitted native storage layout, never command JSON or an environment.
    pub(crate) fn install(window: WebviewWindow, expected_udf: PathBuf, trace_window: u64, revoke: Arc<dyn Fn() + Send + Sync>) -> R<Self> {
        startup_policy()?;
        if window.config().identifier != APPLICATION || window.label() != WINDOW {
            return Err("dedicated native production window required".into());
        }
        let state = Arc::new(State { trace_window, generation: AtomicU64::new(1), ended: AtomicBool::new(false), ready: AtomicBool::new(false), proof: Mutex::new(None), revoke });
        let output = Self { state: Arc::clone(&state), window: window.clone() };
        let hwnd = window.hwnd().map_err(|_| "protected native HWND unavailable")?.0 as usize;
        let failed = Arc::clone(&state);
        window.with_webview(move |platform| {
            let observed: R<()> = (|| unsafe {
                let core = platform.controller().CoreWebView2().map_err(|_| "actual protected WebView unavailable")?;
                let environment = platform.environment();
                let actual_udf = udf(&environment)?;
                if !actual_udf.as_os_str().to_string_lossy().eq_ignore_ascii_case(&expected_udf.as_os_str().to_string_lossy()) {
                    return Err("actual protected UDF differs from native layout".into());
                }
                let udf = Udf::pin(&actual_udf)?;
                let mut pid = 0;
                core.BrowserProcessId(&mut pid).map_err(|_| "actual protected browser PID unavailable")?;
                let browser = Process::observe(pid, &actual_udf)?;
                install_policy(&core, &environment, &state)?;
                let mut proof = state.proof.lock().map_err(|_| "native browser proof unavailable")?;
                if state.ended.load(Ordering::Acquire) { return Err("native browser admission revoked".into()); }
                *proof = Some(Proof { browser, udf, hwnd });
                drop(proof);
                // The builder begins at about:blank with no authority. Native
                // navigation starts only after all COM guards and exact
                // process/UDF handles are in place, avoiding a missed initial
                // NavigationCompleted event or a bootstrap network race.
                core.Navigate(w!("http://tauri.localhost/second-brain.html"))
                    .map_err(|_| "protected local bootstrap navigation failed")?;
                Ok(())
            })();
            if observed.is_err() { failed.end(); }
        }).map_err(|_| "actual protected browser callback unavailable")?;
        let closing = Arc::downgrade(&output.state);
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed) {
                if let Some(state) = closing.upgrade() { state.end(); }
            }
        });
        Ok(output)
    }
    pub(crate) fn require_live(&self) -> R<BrowserStamp> {
        let checked: R<BrowserStamp> = (|| {
            if self.state.ended.load(Ordering::Acquire) { return Err("protected browser generation revoked".into()); }
            if !self.state.ready.load(Ordering::Acquire) { return Err("protected local document not yet loaded".into()); }
            let proof = self.state.proof.lock().map_err(|_| "protected browser proof unavailable")?;
            let proof = proof.as_ref().ok_or("actual protected browser not yet observed")?;
            proof.browser.check()?;
            proof.udf.check()?;
            window_live(proof.hwnd)?;
            if self.window.config().identifier != APPLICATION || self.window.label() != WINDOW {
                return Err("protected native window/source changed".into());
            }
            Ok(BrowserStamp(self.state.generation.load(Ordering::Acquire)))
        })();
        // A pre-bootstrap call can observe not-ready without ending the
        // generation; every failure after admission permanently revokes it.
        if checked.is_err() && self.state.ready.load(Ordering::Acquire) { self.state.end(); }
        checked
    }
    /// Cheap prompt-lifetime probe: it reads only the terminal generation
    /// atomics. Full process/UDF/browser verification remains mandatory before
    /// and after the native human decision and before installation.
    pub(crate) fn approval_live(&self, stamp: BrowserStamp) -> R<()> {
        if self.state.ended.load(Ordering::Acquire)
            || self.state.generation.load(Ordering::Acquire) != stamp.0 {
            return Err("protected browser approval lifetime revoked".into());
        }
        Ok(())
    }
    /// Actual COM source/PID/UDF are queried again after waits, rather than
    /// treating requested data_directory or a previous observation as proof.
    pub(crate) async fn recheck(&self) -> R<BrowserStamp> {
        let stamp = self.require_live()?;
        let state = Arc::clone(&self.state);
        let (send, recv) = tokio::sync::oneshot::channel();
        self.window.with_webview(move |platform| {
            let checked: R<()> = (|| unsafe {
                let core = platform.controller().CoreWebView2().map_err(|_| "protected WebView unavailable")?;
                let current_source = source(&core)?;
                if !tauri::Url::parse(&current_source).is_ok_and(|url| protected_source(&url)) {
                    return Err("actual protected source changed".into());
                }
                let mut pid = 0;
                core.BrowserProcessId(&mut pid).map_err(|_| "actual browser PID unknown")?;
                let actual_udf = udf(&platform.environment())?;
                let proof = state.proof.lock().map_err(|_| "protected browser proof unavailable")?;
                let proof = proof.as_ref().ok_or("protected browser not admitted")?;
                if pid != proof.browser.pid || !actual_udf.as_os_str().to_string_lossy().eq_ignore_ascii_case(&proof.udf.path.as_os_str().to_string_lossy()) {
                    return Err("actual protected browser/environment changed".into());
                }
                proof.browser.browser_configuration(&proof.udf.path)
            })();
            if checked.is_err() { state.end(); }
            let _ = send.send(checked);
        }).map_err(|_| "protected browser recheck unavailable")?;
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), recv).await;
        match result {
            Ok(Ok(Ok(()))) => self.validate(stamp),
            _ => { self.state.end(); Err("actual protected browser recheck failed".into()) }
        }
    }
    pub(crate) fn validate(&self, stamp: BrowserStamp) -> R<BrowserStamp> {
        let current = self.require_live()?;
        if stamp.0 != current.0 { return Err("stale protected browser result".into()); }
        Ok(current)
    }
    pub(crate) fn revoke(&self) { self.state.end(); }
    pub(crate) fn weak_revoke(&self) -> Arc<dyn Fn() + Send + Sync> {
        let state = Arc::downgrade(&self.state);
        Arc::new(move || { if let Some(state) = state.upgrade() { state.end(); } })
    }
    /// The ordinary owner's actual document lifetime is native input too.
    /// A navigation/reload revokes this protected lifetime without changing
    /// ordinary LU navigation behavior. Weak callbacks do not retain old UDFs.
    pub(crate) async fn watch_owner_source(&self, owner: &WebviewWindow,
        invalidate: Arc<dyn Fn() + Send + Sync>) -> R<()> {
        let expected = owner.url().map_err(|_| "native main source unavailable")?.to_string();
        let state = Arc::downgrade(&self.state);
        let (send, recv) = tokio::sync::oneshot::channel();
        owner.with_webview(move |platform| {
            let checked: R<()> = (|| unsafe {
                let core = platform.controller().CoreWebView2().map_err(|_| "native main WebView unavailable")?;
                if source(&core)? != expected { return Err("native main document changed".into()); }
                let navigation = state.clone();
                let cancel = Arc::clone(&invalidate);
                let mut token = 0;
                core.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, _| {
                    if let Some(state) = navigation.upgrade() { cancel(); state.end(); }
                    Ok(())
                })), &mut token).map_err(|_| "native main navigation watch unavailable")?;
                core.add_SourceChanged(&SourceChangedEventHandler::create(Box::new(move |_, _| {
                    if let Some(state) = state.upgrade() { invalidate(); state.end(); }
                    Ok(())
                })), &mut token).map_err(|_| "native main source watch unavailable")?;
                if source(&core)? != expected { return Err("native main document changed".into()); }
                Ok(())
            })();
            let _ = send.send(checked);
        }).map_err(|_| "native main document watch unavailable")?;
        match tokio::time::timeout(std::time::Duration::from_secs(5), recv).await {
            Ok(Ok(Ok(()))) => Ok(()),
            _ => { self.revoke(); Err("native main document watch failed".into()) }
        }
    }
    pub(crate) fn ended(&self) -> bool { self.state.ended.load(Ordering::Acquire) }
    pub(crate) fn close_window(&self) -> R<()> {
        self.window.close().map_err(|_| "protected native page closure unavailable".into())
    }
}

unsafe fn install_policy(core: &ICoreWebView2, environment: &ICoreWebView2Environment, state: &Arc<State>) -> R<()> {
    let settings = core.Settings().map_err(|_| "protected settings unavailable")?;
    settings.SetAreHostObjectsAllowed(false).map_err(|_| "protected host-object denial failed")?;
    settings.SetAreDevToolsEnabled(false).map_err(|_| "protected devtools denial failed")?;
    settings.SetAreDefaultContextMenusEnabled(false).map_err(|_| "protected context-menu denial failed")?;
    let settings3: ICoreWebView2Settings3 = settings.cast().map_err(|_| "protected settings3 unavailable")?;
    settings3.SetAreBrowserAcceleratorKeysEnabled(false).map_err(|_| "protected accelerators denial failed")?;
    let settings4: ICoreWebView2Settings4 = settings.cast().map_err(|_| "protected settings4 unavailable")?;
    settings4.SetIsPasswordAutosaveEnabled(false).map_err(|_| "protected password persistence denial failed")?;
    settings4.SetIsGeneralAutofillEnabled(false).map_err(|_| "protected autofill denial failed")?;
    let mut token = 0i64;
    let navigation = Arc::clone(state);
    core.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |_, args| {
        // Any navigation after the local document is loaded ends this
        // lifetime, even a same-page reload. Initial bootstrap is allowed
        // before readiness; it cannot unlock or read repository data.
        if navigation.ready.load(Ordering::Acquire) { navigation.end(); }
        if let Some(args) = args {
            let mut value = PWSTR::null();
            let result = args.Uri(&mut value);
            let allowed = string(result, value).ok().and_then(|v| tauri::Url::parse(&v).ok()).is_some_and(|url| protected_source(&url));
            if !allowed { navigation.end(); }
            args.SetCancel(!allowed)?;
        }
        Ok(())
    })), &mut token).map_err(|_| "protected navigation guard registration failed")?;
    let changed = Arc::clone(state);
    core.add_SourceChanged(&SourceChangedEventHandler::create(Box::new(move |sender, _| {
        let allowed = sender.as_ref().and_then(|core| source(core).ok()).and_then(|value| tauri::Url::parse(&value).ok())
            .is_some_and(|url| protected_source(&url));
        if changed.ready.load(Ordering::Acquire) || !allowed { changed.end(); }
        Ok(())
    })), &mut token)
        .map_err(|_| "protected source guard registration failed")?;
    let loaded = Arc::clone(state);
    core.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
        let mut success = Default::default();
        let success = args.as_ref().is_some_and(|args| args.IsSuccess(&mut success).is_ok() && success.as_bool());
        let allowed = sender.as_ref().and_then(|core| source(core).ok()).and_then(|value| tauri::Url::parse(&value).ok())
            .is_some_and(|url| protected_source(&url));
        if !success || !allowed { loaded.end(); }
        else if !loaded.ended.load(Ordering::Acquire) { loaded.ready.store(true, Ordering::Release); }
        Ok(())
    })), &mut token).map_err(|_| "protected initial navigation observation failed")?;
    let failed = Arc::clone(state);
    core.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new(move |_, _| { failed.end(); Ok(()) })), &mut token)
        .map_err(|_| "protected process guard registration failed")?;
    let popup = Arc::clone(state);
    core.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
        popup.end(); if let Some(args) = args { args.SetHandled(true)?; } Ok(())
    })), &mut token).map_err(|_| "protected popup guard registration failed")?;
    core.add_PermissionRequested(&PermissionRequestedEventHandler::create(Box::new(|_, args| {
        if let Some(args) = args { args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?; } Ok(())
    })), &mut token).map_err(|_| "protected permission guard registration failed")?;
    core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
        .map_err(|_| "protected resource filter registration failed")?;
    let denied = Arc::clone(state);
    let environment = environment.clone();
    core.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { denied.end(); return Ok(()); };
        let allowed = (|| -> R<bool> {
            let request = args.Request().map_err(|_| "protected resource unavailable")?;
            let mut value = PWSTR::null();
            let result = request.Uri(&mut value);
            Ok(tauri::Url::parse(&string(result, value)?).is_ok_and(|url| resource(&url)))
        })().unwrap_or(false);
        if !allowed {
            denied.end();
            let response = environment.CreateWebResourceResponse(None::<&windows::Win32::System::Com::IStream>, 403,
                w!("Forbidden"), w!("Content-Length: 0\r\nCache-Control: no-store\r\n"))?;
            args.SetResponse(&response)?;
        }
        Ok(())
    })), &mut token).map_err(|_| "protected resource guard registration failed")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_startup_overrides_are_denied_without_mutating_process_environment() {
        for name in ["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
            "WEBVIEW2_USER_DATA_FOLDER", "WEBVIEW2_WAIT_FOR_SCRIPT_DEBUGGER", "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER",
            "WEBVIEW2_CHANNEL_SEARCH_KIND", "WEBVIEW2_RELEASE_CHANNELS", "COREWEBVIEW2_MAX_INSTANCES",
            "webview2_unknown_future_override"] {
            assert!(blocked_override(name,true), "{name}");
            assert!(!blocked_override(name,false), "empty {name}");
        }
        assert!(!blocked_override("TAURI_CONFIG",true));
        // Read-only integration observation. No actual WebView or UI starts.
        startup_policy().unwrap();
    }
    #[test]
    fn explicit_aumid_accepts_only_valid_success_or_observed_unset_result() {
        assert_eq!(explicit_aumid_present(0, true).unwrap(), true);
        assert_eq!(explicit_aumid_present(0x80004005u32 as i32, false).unwrap(), false);
        for (status, output) in [(0, false), (1, true), (1, false), (0x80004005u32 as i32, true),
            (0x80070005u32 as i32, false), (0x8007000eu32 as i32, false), (0x80070490u32 as i32, false)] {
            assert!(explicit_aumid_present(status, output).is_err());
        }
    }
    #[test]
    fn browser_configuration_binds_image_role_udf_and_rejects_debug_or_security_bypass_switches() {
        let image = Path::new(r"C:\SyntheticRuntime\msedgewebview2.exe");
        let udf = Path::new(r"C:\SyntheticProfile\webview2");
        let base = vec![image.as_os_str().to_owned(), "--embedded-browser-webview=1".into(),
            r"--user-data-dir=C:\SyntheticProfile\webview2\EBWebView".into(), "--lang=en-US".into(),
            "--disable-features=msEdgeSidebarV2,msPdfOOUI".into()];
        browser_arguments(image, &base, udf).unwrap();
        let mut direct = base.clone(); direct[2] = r"--user-data-dir=c:\syntheticprofile\WEBVIEW2".into();
        browser_arguments(image, &direct, udf).unwrap();
        for switch in ["--remote-debugging-port=9222", "--remote-debugging-pipe", "--remote-debugging-address=127.0.0.1",
            "-remote-debugging-port=0", "/REMOTE-DEBUGGING-PIPE", "--remote-allow-origins=*", "--no-sandbox",
            "--disable-gpu-sandbox", "--disable-web-security", "--disable-site-isolation-trials", "--single-process",
            "--allow-file-access-from-files", "--ignore-certificate-errors", "--ignore-certificate-errors-spki-list=fixture",
            "--allow-running-insecure-content", "--load-extension=C:\\fixture", "--renderer-cmd-prefix=fixture",
            "--type=renderer", "--type=browser", "--disable-features=RendererCodeIntegrity", "--disable-features=SitePerProcess",
            "--disable-features=WebSecurity", "--", "loose argument", "--lang=en\nUS",
            "--user-data-dir=C:\\Other", "--embedded-browser-webview=1"] {
            let mut invalid = base.clone(); invalid.push(switch.into());
            assert!(browser_arguments(image, &invalid, udf).is_err(), "forbidden synthetic switch accepted");
        }
        let mut wrong_image = base.clone(); wrong_image[0] = r"C:\Other\msedgewebview2.exe".into();
        assert!(browser_arguments(image, &wrong_image, udf).is_err());
        assert!(browser_arguments(image, &base[..2], udf).is_err());
        assert!(browser_arguments(image, &[], udf).is_err());
        let mut missing_embedded = base; missing_embedded.remove(1);
        assert!(browser_arguments(image, &missing_embedded, udf).is_err());
    }
    #[test]
    fn protected_source_and_resource_contract_excludes_normal_shell_and_remote_content() {
        for value in ["http://tauri.localhost/second-brain.html", "https://tauri.localhost/second-brain.html", "tauri://localhost/second-brain.html"] {
            let url = tauri::Url::parse(value).unwrap(); assert!(protected_source(&url)); assert!(resource(&url));
        }
        for value in ["http://tauri.localhost/", "http://tauri.localhost/index.html", "http://tauri.localhost/second-brain.html?grant=true",
            "http://tauri.localhost/second-brain.html#route", "http://user@tauri.localhost/second-brain.html", "http://tauri.localhost:5273/second-brain.html",
            "https://example.invalid/second-brain.html", "file:///C:/second-brain.html", "about:blank", "data:text/html,untrusted"] {
            let url = tauri::Url::parse(value).unwrap(); assert!(!protected_source(&url), "{value}"); assert!(!resource(&url), "{value}");
        }
        assert!(resource(&tauri::Url::parse("http://tauri.localhost/assets/second-brain-fixture.js").unwrap()));
        assert!(resource(&tauri::Url::parse("http://ipc.localhost/fixture").unwrap()));
        assert!(!resource(&tauri::Url::parse("https://cdn.example.invalid/assets/fixture.js").unwrap()));
    }
    #[test]
    fn revocation_is_terminal_and_never_reissues_a_generation() {
        let revokes = Arc::new(AtomicU64::new(0)); let count = Arc::clone(&revokes);
        let (send, recv) = std::sync::mpsc::channel();
        let state = State { trace_window: 0, generation: AtomicU64::new(9), ended: AtomicBool::new(false), ready: AtomicBool::new(false), proof: Mutex::new(None),
            revoke: Arc::new(move || { count.fetch_add(1, Ordering::AcqRel); let _ = send.send(()); }) };
        state.end(); state.end();
        assert!(state.ended.load(Ordering::Acquire)); assert_eq!(state.generation.load(Ordering::Acquire), 10);
        recv.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(revokes.load(Ordering::Acquire), 1);
    }
    #[test]
    fn corrupted_or_widened_resource_manifests_fail_closed() {
        for resources in [serde_json::json!([]), serde_json::json!(["/index.html", "/second-brain.html"]),
            serde_json::json!(["/second-brain.html", "/assets/../ordinary.js"]),
            serde_json::json!(["/second-brain.html", "/assets/%2e%2e.js"]),
            serde_json::json!(["/second-brain.html", "/second-brain.html"])] {
            let invalid = serde_json::json!({"version":1,"entry":"second-brain.html","resources":resources,"modules":[]});
            assert!(resource_manifest(&invalid.to_string()).is_err());
        }
        assert!(!resource(&tauri::Url::parse("http://tauri.localhost/assets/ordinary-shell.js").unwrap()));
        let exact = include_str!("../../dist/protected-workspace-manifest.json");
        let files = resource_manifest(exact).unwrap();
        assert!(files.contains("/second-brain.html"));
        assert!(!files.contains("/index.html"));
    }
    #[test]
    fn held_native_process_lifetime_rejects_exit_and_cannot_alias_the_app() {
        use std::{os::windows::process::CommandExt, process::{Command, Stdio}};
        assert!(Process::hold(0).is_err());
        assert!(Process::hold(unsafe { GetCurrentProcessId() }).is_err());
        let mut child = Command::new("cmd.exe").args(["/d", "/q", "/c", "set /p LU_BROWSER_FIXTURE="])
            .creation_flags(0x08000000).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let proof = Process::hold(child.id()).unwrap();
        proof.check().unwrap();
        let arguments = proof.arguments().unwrap();
        assert!(!arguments.is_empty());
        assert!(Path::new(&arguments[0]).file_name().is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe")));
        // A live same-user process is insufficient: its actual held image
        // must be the WebView2 browser before configuration is accepted.
        assert!(proof.browser_configuration(Path::new(r"C:\SyntheticProfile\webview2")).is_err());
        child.kill().unwrap(); child.wait().unwrap();
        assert!(proof.check().is_err());
        assert!(proof.arguments().is_err());
    }
    #[test]
    fn held_executable_object_denies_write_and_replacement_in_synthetic_root() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let root = workspace.join("phase-8c-profile").join("native-browser-fixtures");
        std::fs::create_dir_all(&root).unwrap();
        let fixture = tempfile::tempdir_in(root).unwrap();
        let path = fixture.path().join("synthetic-browser.exe");
        std::fs::write(&path, b"synthetic inert image object").unwrap();
        let held = Image::pin(&path).unwrap(); held.check().unwrap();
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(std::fs::rename(&path, fixture.path().join("replacement.exe")).is_err());
        drop(held);
        OpenOptions::new().write(true).open(&path).unwrap();
        std::fs::rename(&path, fixture.path().join("replacement.exe")).unwrap();
    }
    #[test]
    fn pinned_udf_blocks_directory_replacement_in_synthetic_root() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let root = workspace.join("phase-8c-profile").join("native-browser-fixtures");
        std::fs::create_dir_all(&root).unwrap();
        let fixture = tempfile::tempdir_in(&root).unwrap();
        let udf = fixture.path().join("webview2"); std::fs::create_dir(&udf).unwrap();
        let pinned = Udf::pin(&udf).unwrap();
        pinned.check().unwrap();
        assert!(std::fs::rename(&udf, fixture.path().join("replaced")).is_err());
        assert!(OpenOptions::new().write(true).share_mode(7).custom_flags(0x02000000 | 0x00200000).open(&udf).is_err(),
            "retained directory must deny the write access needed for an in-place reparse change");
        assert!(Udf::pin(&udf.join("..\\webview2")).is_err());
        assert!(Udf::pin(&PathBuf::from(format!("{}:alternate", udf.display()))).is_err());
        drop(pinned);
        OpenOptions::new().write(true).share_mode(7).custom_flags(0x02000000 | 0x00200000).open(&udf).unwrap();
        std::fs::rename(&udf, fixture.path().join("replaced")).unwrap();
    }
    #[test]
    fn protected_hwnd_visibility_is_a_native_lifetime_requirement() {
        #[link(name="user32")]
        extern "system" {
            fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32,
                width: i32, height: i32, parent: H, menu: H, instance: H, parameter: H) -> H;
            fn ShowWindow(hwnd: H, command: i32) -> i32;
            fn DestroyWindow(hwnd: H) -> i32;
        }
        struct Window(H);
        impl Drop for Window { fn drop(&mut self) { unsafe { DestroyWindow(self.0); } } }
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "LU synthetic visibility fixture\0".encode_utf16().collect();
        // An off-screen, non-activating 1px fixture has no Tauri renderer,
        // approval dialog, repository, content or user-interaction behavior.
        let window = Window(unsafe { CreateWindowExW(0x08000000 | 0x80, class.as_ptr(), title.as_ptr(), 0x80000000,
            -32000, -32000, 1, 1, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) });
        assert!(!window.0.is_null());
        assert!(window_live(window.0 as usize).is_err());
        unsafe { ShowWindow(window.0, 4); }
        window_live(window.0 as usize).unwrap();
        unsafe { ShowWindow(window.0, 0); }
        assert!(window_live(window.0 as usize).is_err());
        assert!(window_live(0).is_err());
    }
    #[test]
    fn pinned_directory_rechecks_object_identity_and_rejects_real_junction_ancestors() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let root = workspace.join("phase-8c-profile").join("native-browser-fixtures");
        std::fs::create_dir_all(&root).unwrap();
        let fixture = tempfile::tempdir_in(root).unwrap();
        let direct = fixture.path().join("direct"); std::fs::create_dir(&direct).unwrap();
        let mut held = Udf::pin(&direct).unwrap(); held.check().unwrap();
        held.pins[0].identity.1[0] ^= 1;
        assert!(held.check().is_err(), "a different native object must fail even with the same path");
        held.pins[0].identity.1[0] ^= 1;
        held.pins[0].path = fixture.path().join("different");
        assert!(held.check().is_err());
        drop(held);
        let junction = fixture.path().join("junction");
        use std::os::windows::process::CommandExt;
        let result = std::process::Command::new("cmd.exe").args(["/d", "/c", "mklink", "/J"])
            .arg(&junction).arg(&direct).creation_flags(0x08000000).output().unwrap();
        assert!(result.status.success(), "synthetic junction fixture must exist");
        assert!(Udf::pin(&junction).is_err());
        let image = direct.join("synthetic.exe"); std::fs::write(&image, b"inert fixture").unwrap();
        assert!(Image::pin(&junction.join("synthetic.exe")).is_err());
        std::fs::remove_dir(junction).unwrap();
        let mut image = Image::pin(&image).unwrap(); image.check().unwrap();
        image._parent.pins[0].identity.1[0] ^= 1;
        assert!(image.check().is_err(), "executable proof must recheck its retained ancestors");
    }
}
