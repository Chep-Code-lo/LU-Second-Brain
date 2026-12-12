//! Native production identity and repository admission.
//!
//! Metadata-only preflight cannot activate storage. The separate, unforgeable
//! approved capability requires native artifact approval and a live protected
//! browser. Repository access retains native object authority throughout its
//! lifetime. Renderer receipts and environment flags cannot construct approval.
mod path_authority;
#[cfg(feature="pilot-ipc")]
pub(crate) mod inference;
#[cfg(all(test, feature="encrypted-storage"))]
mod repository_fixture;
#[cfg(feature="encrypted-storage")]
pub(crate) mod sqlite_authority;
#[cfg(feature="encrypted-storage")]
pub(crate) mod repository_authority;
use crate::sql::R;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::windows::{ffi::OsStringExt, fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(not(feature="phase8c-synthetic-profile"))]
const ROOT_LEAF: &str = "LocallyUncensoredSecondBrain";
#[cfg(feature="phase8c-synthetic-profile")]
const ROOT_LEAF: &str = "LUPhase8CSyntheticSecondBrain";
const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
type H = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileTime { lo: u32, hi: u32 }
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Luid { lo: u32, hi: i32 }
#[repr(C)]
#[derive(Default)]
struct TokenStatistics {
    token: Luid, authentication: Luid, expiration: i64, kind: u32,
    impersonation: u32, dynamic_charged: u32, dynamic_available: u32,
    groups: u32, privileges: u32, modified: Luid,
}
#[repr(C)]
struct SidAndAttributes { sid: H, attributes: u32 }
#[repr(C)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FileIdentity {
    attributes: u32, times: [u32; 6], volume: u32,
    size: [u32; 2], links: u32, index: [u32; 2],
}
impl FileIdentity {
    fn same_object(&self, other: &Self) -> bool {
        // Reads may update last-access time. It is not an executable identity
        // input; creation/write times, volume/index/length and attributes are.
        self.attributes == other.attributes && self.volume == other.volume
            && self.size == other.size && self.links == other.links && self.index == other.index
            && self.times[..2] == other.times[..2] && self.times[4..] == other.times[4..]
    }
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> H;
    fn GetCurrentThread() -> H;
    fn GetCurrentProcessId() -> u32;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: H) -> i32;
    fn LocalFree(memory: H) -> H;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn QueryFullProcessImageNameW(process: H, flags: u32, text: *mut u16, length: *mut u32) -> i32;
    fn GetProcessTimes(process: H, created: *mut FileTime, exited: *mut FileTime,
                       kernel: *mut FileTime, user: *mut FileTime) -> i32;
    fn GetFileInformationByHandle(file: H, info: *mut FileIdentity) -> i32;
    fn GetFinalPathNameByHandleW(file: H, text: *mut u16, length: u32, flags: u32) -> u32;
}
#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: H, access: u32, token: *mut H) -> i32;
    fn OpenThreadToken(thread: H, access: u32, as_self: i32, token: *mut H) -> i32;
    fn GetTokenInformation(token: H, class: u32, data: H, length: u32, needed: *mut u32) -> i32;
    fn ConvertSidToStringSidW(sid: H, text: *mut *mut u16) -> i32;
    fn GetSidSubAuthorityCount(sid: H) -> *mut u8;
    fn GetSidSubAuthority(sid: H, index: u32) -> *mut u32;
    fn IsValidSid(sid: H) -> i32;
}
struct OwnedHandle(H);
impl Drop for OwnedHandle {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}
fn checked(value: bool, reason: &str) -> R<()> {
    if value { Ok(()) } else { Err(format!("{reason}; Win32={}", unsafe { GetLastError() })) }
}
fn luid(value: Luid) -> u64 { ((value.hi as u32 as u64) << 32) | value.lo as u64 }
fn filetime(value: FileTime) -> u64 { ((value.hi as u64) << 32) | value.lo as u64 }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct NativeIdentity {
    sid: String, authentication_id: u64, session_id: u32,
    primary_token: bool, elevated: bool, integrity_rid: u32,
}
impl NativeIdentity {
    fn accepted_context(&self) -> bool {
        self.primary_token && !self.elevated && (0x2000..0x3000).contains(&self.integrity_rid)
            && self.session_id != 0 && self.authentication_id != 0
            && !["S-1-5-18", "S-1-5-19", "S-1-5-20"].contains(&self.sid.as_str())
    }
}
fn token_bytes(token: H, class: u32) -> R<Vec<u64>> {
    let mut needed = 0;
    unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut needed); }
    if needed == 0 || needed > 16384 { return Err("native token information size invalid".into()); }
    let mut data = vec![0u64; (needed as usize + 7) / 8];
    checked(unsafe { GetTokenInformation(token, class, data.as_mut_ptr().cast(), needed, &mut needed) } != 0,
            "native token information unavailable")?;
    Ok(data)
}
fn identity() -> R<NativeIdentity> {
    let mut raw = std::ptr::null_mut();
    // KnownFolder/token observations must describe the executing process, not
    // an impersonated thread borrowing another user's access.
    if unsafe { OpenThreadToken(GetCurrentThread(), 8, 1, &mut raw) } != 0 {
        let _thread = OwnedHandle(raw);
        return Err("production preflight denies an impersonating thread".into());
    }
    if unsafe { GetLastError() } != 1008 { return Err("native thread-token state unknown".into()); }
    checked(unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut raw) } != 0,
            "native process token unavailable")?;
    let token = OwnedHandle(raw);
    let mut needed = 0;
    let mut statistics = TokenStatistics::default();
    checked(unsafe { GetTokenInformation(token.0, 10, (&mut statistics as *mut TokenStatistics).cast(),
                  std::mem::size_of::<TokenStatistics>() as u32, &mut needed) } != 0,
            "native token statistics unavailable")?;
    let mut session = 0u32;
    checked(unsafe { GetTokenInformation(token.0, 12, (&mut session as *mut u32).cast(), 4, &mut needed) } != 0,
            "native token session unavailable")?;
    let mut process_session = 0u32;
    checked(unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut process_session) } != 0,
            "native process session unavailable")?;
    if session != process_session { return Err("native token/process session mismatch".into()); }
    let mut elevated = 0u32;
    checked(unsafe { GetTokenInformation(token.0, 20, (&mut elevated as *mut u32).cast(), 4, &mut needed) } != 0,
            "native token elevation unavailable")?;
    let data = token_bytes(token.0, 1)?;
    let user = unsafe { &*data.as_ptr().cast::<SidAndAttributes>() };
    checked(unsafe { IsValidSid(user.sid) } != 0, "native user SID invalid")?;
    let mut text = std::ptr::null_mut();
    checked(unsafe { ConvertSidToStringSidW(user.sid, &mut text) } != 0 && !text.is_null(), "native SID unavailable")?;
    let sid: R<String> = (|| {
        let mut n = 0;
        while n < 256 && unsafe { *text.add(n) } != 0 { n += 1; }
        if n == 256 { return Err("native SID size invalid".into()); }
        Ok(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, n) }))
    })();
    unsafe { LocalFree(text.cast()); }
    let label = token_bytes(token.0, 25)?;
    let label = unsafe { &*label.as_ptr().cast::<SidAndAttributes>() };
    checked(unsafe { IsValidSid(label.sid) } != 0, "native integrity SID invalid")?;
    let count = unsafe { GetSidSubAuthorityCount(label.sid) };
    if count.is_null() || unsafe { *count } == 0 { return Err("native integrity level unknown".into()); }
    let rid = unsafe { GetSidSubAuthority(label.sid, (*count - 1) as u32) };
    if rid.is_null() { return Err("native integrity level unavailable".into()); }
    Ok(NativeIdentity { sid: sid?, authentication_id: luid(statistics.authentication), session_id: session,
        primary_token: statistics.kind == 1, elevated: elevated != 0, integrity_rid: unsafe { *rid } })
}

/// Exact ordinary local-disk syntax, before any filesystem access. Windows path
/// components normalize `.` away, so inspect the original UTF-16 text as well.
fn direct_local(path: &Path) -> R<()> {
    let text = path.to_str().ok_or("production path must be valid Unicode")?;
    let bytes = text.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\'
        || text.contains('/') || text[2..].contains(':') || text.contains('\0') || text.ends_with('\\') && text.len() > 3 {
        return Err("direct local disk path required".into());
    }
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || !matches!(components.next(), Some(Component::RootDir)) {
        return Err("direct local disk prefix required".into());
    }
    for segment in text[3..].split('\\') {
        if segment.is_empty() && text.len() == 3 { continue; }
        // Windows device aliases are case-insensitive and Win32 path parsing
        // ignores trailing spaces/dots in the device stem as well as at the
        // end of a whole component.  Strip them before checking the reserved
        // DOS device namespace, while still rejecting trailing component
        // punctuation below.
        let stem = segment.split('.').next().unwrap_or("")
            .trim_end_matches(|ch| ch == '.' || ch == ' ')
            .to_ascii_uppercase();
        if segment.is_empty() || segment == "." || segment == ".." || segment.ends_with(['.', ' '])
            || segment.contains(['*', '?', '"', '<', '>', '|']) || segment.chars().any(char::is_control)
            || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"].contains(&stem.as_str())
            || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.get(3..), Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))) {
            return Err("ambiguous production path component denied".into());
        }
    }
    Ok(())
}
fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
}
fn no_reparse_ancestors(path: &Path) -> R<()> {
    direct_local(path)?;
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
                return Err("production reparse path denied".into()),
            Ok(metadata) if ancestor != path && !metadata.is_dir() =>
                return Err("production path ancestor is not a directory".into()),
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err("production path metadata unavailable".into()),
        }
    }
    Ok(())
}
fn checked_file(path: &Path) -> R<(File, FileIdentity)> {
    no_reparse_ancestors(path)?;
    let file = OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path)
        .map_err(|_| "production native image cannot be held read-only")?;
    let mut info = FileIdentity::default();
    checked(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0,
            "production file identity unavailable")?;
    if info.links != 1 || info.attributes & (FILE_ATTRIBUTE_REPARSE_POINT | 0x10) != 0 {
        return Err("production indirect file denied".into());
    }
    let mut text = [0u16; 32768];
    let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), text.as_mut_ptr(), text.len() as u32, 0) } as usize;
    if n == 0 || n >= text.len() { return Err("production native file path unknown".into()); }
    let final_path = PathBuf::from(std::ffi::OsString::from_wide(&text[..n]));
    if !same_path(&final_path, &PathBuf::from(format!(r"\\?\{}", path.display()))) {
        return Err("production native file path mismatch".into());
    }
    Ok((file, info))
}
fn image_path() -> R<PathBuf> {
    let mut text = [0u16; 32768];
    let mut n = text.len() as u32;
    checked(unsafe { QueryFullProcessImageNameW(GetCurrentProcess(), 0, text.as_mut_ptr(), &mut n) } != 0,
            "production process image unavailable")?;
    if n == 0 || n as usize >= text.len() { return Err("production image path size invalid".into()); }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&text[..n as usize])))
}
fn image_hash(file: &mut File) -> R<String> {
    if file.metadata().map_err(|_| "native image metadata unavailable")?.len() > MAX_IMAGE_BYTES {
        return Err("native image size exceeds admitted preflight bound".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| "native image seek failed")?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer).map_err(|_| "native image read failed")?;
        if n == 0 { break; }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ProductionLayout {
    root: PathBuf, identity: PathBuf, encrypted_storage: PathBuf, webview2: PathBuf, scratch: PathBuf,
}
impl ProductionLayout {
    fn from_known(known: &BTreeMap<String, PathBuf>) -> R<Self> {
        for key in ["LocalAppData", "RoamingAppData", "Profile"] {
            direct_local(known.get(key).ok_or("production KnownFolder missing")?)?;
        }
        let local = &known["LocalAppData"];
        if same_path(local, &known["RoamingAppData"]) || same_path(local, &known["Profile"])
            || same_path(&known["RoamingAppData"], &known["Profile"]) {
            return Err("production KnownFolder boundaries overlap".into());
        }
        let root = local.join(ROOT_LEAF);
        Ok(Self { identity: root.join("identity"), encrypted_storage: root.join("encrypted-storage"),
            webview2: root.join("webview2"), scratch: root.join("scratch"), root })
    }
    fn contains_planned(&self, path: &Path) -> R<()> {
        direct_local(path)?;
        if same_path(path, &self.root) { return Ok(()); }
        let text = path.to_str().ok_or("production path encoding invalid")?.to_ascii_lowercase();
        for base in [&self.identity, &self.encrypted_storage, &self.webview2, &self.scratch] {
            let base_text = base.to_str().ok_or("production root encoding invalid")?.to_ascii_lowercase();
            if text == base_text || text.starts_with(&(base_text + "\\")) { return Ok(()); }
        }
        Err("path outside dedicated production namespace".into())
    }
}

/// Safe metadata output only. No Deserialize, grant, key or protected content.
#[derive(Serialize)]
struct IdentityStatus {
    sid_present: bool,
    interactive_session: bool,
    primary_token: bool,
    elevated: bool,
    integrity: &'static str,
}
impl From<&NativeIdentity> for IdentityStatus {
    fn from(value: &NativeIdentity) -> Self {
        Self { sid_present: !value.sid.is_empty(), interactive_session: value.session_id != 0,
            primary_token: value.primary_token, elevated: value.elevated,
            integrity: if value.integrity_rid >= 0x4000 { "system_or_higher" }
                else if value.integrity_rid >= 0x3000 { "high" }
                else if value.integrity_rid >= 0x2000 { "medium" }
                else if value.integrity_rid >= 0x1000 { "low" } else { "untrusted" } }
    }
}
#[derive(Serialize)]
pub(crate) struct ProductionDiagnostics {
    product_profile: &'static str,
    pid: u32, process_created_filetime: u64, identity: IdentityStatus,
    known_folders: BTreeMap<String, PathBuf>, executable: PathBuf, executable_sha256: String,
    planned_layout: ProductionLayout, execution_context_accepted: bool,
    activation_allowed: bool, blockers: [&'static str; 3],
}

/// An observation held inside native code. It is deliberately not Clone,
/// Deserialize or a repository/window authority. Only observe() constructs it.
pub(crate) struct NativeProductionPreflight {
    pid: u32, created: u64, who: NativeIdentity, known: BTreeMap<String, PathBuf>,
    image_path: PathBuf, image_file: File, image_identity: FileIdentity, image_sha256: String,
    layout: ProductionLayout,
}
impl NativeProductionPreflight {
    pub(crate) fn observe() -> R<Self> {
        let who = identity()?;
        let known = crate::runtime_isolation::known_folders()?;
        let layout = ProductionLayout::from_known(&known)?;
        let path = image_path()?;
        let (mut image_file, image_identity) = checked_file(&path)?;
        let image_sha256 = image_hash(&mut image_file)?;
        let mut created = FileTime::default();
        let mut exited = FileTime::default();
        let mut kernel = FileTime::default();
        let mut user = FileTime::default();
        checked(unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) } != 0,
                "production process creation identity unavailable")?;
        Ok(Self { pid: unsafe { GetCurrentProcessId() }, created: filetime(created), who, known,
            image_path: path, image_file, image_identity, image_sha256, layout })
    }
    pub(crate) fn diagnostics(&self) -> ProductionDiagnostics {
        ProductionDiagnostics { product_profile: "MANUAL_FIRST_C", pid: self.pid,
            process_created_filetime: self.created, identity: IdentityStatus::from(&self.who),
            known_folders: self.known.clone(), executable: self.image_path.clone(),
            executable_sha256: self.image_sha256.clone(), planned_layout: self.layout.clone(),
            execution_context_accepted: self.who.accepted_context(), activation_allowed: false,
            blockers: ["trusted_production_artifact_not_admitted", "protected_browser_window_boundary_not_admitted",
                       "transactional_encrypted_initialization_not_admitted"] }
    }
    pub(crate) fn revalidate(&self) -> R<()> {
        if unsafe { GetCurrentProcessId() } != self.pid || identity()? != self.who
            || crate::runtime_isolation::known_folders()? != self.known || !same_path(&image_path()?, &self.image_path) {
            return Err("native production process/token/paths changed".into());
        }
        let (_, current) = checked_file(&self.image_path)?;
        let mut held = FileIdentity::default();
        checked(unsafe { GetFileInformationByHandle(self.image_file.as_raw_handle(), &mut held) } != 0,
                "held native image unavailable")?;
        if !current.same_object(&self.image_identity) || !held.same_object(&self.image_identity) {
            return Err("native production image identity changed".into());
        }
        Ok(())
    }
    /// Read-only planned-path check; this does not create/open a storage object.
    /// A future opener must additionally validate exact held handles/ownership
    /// after creation, under independent artifact/window/initialization proof.
    pub(crate) fn admit_planned_path(&self, path: &Path) -> R<()> {
        self.layout.contains_planned(path)?;
        self.revalidate()?;
        if !self.who.accepted_context() { return Err("production requires an interactive non-elevated medium token".into()); }
        no_reparse_ancestors(path)
    }
    /// Retain the exact native KnownFolder directory objects for a future
    /// handle-relative initializer. This does not create the protected root,
    /// admit an artifact/window, open a repository or authorize SQLite paths.
    fn hold_local_storage_boundary(&self) -> R<path_authority::DirectoryAuthority> {
        self.revalidate()?;
        if !self.who.accepted_context() { return Err("production requires an interactive non-elevated medium token".into()); }
        let local = self.known.get("LocalAppData").ok_or("native LocalAppData unavailable")?;
        let authority = path_authority::DirectoryAuthority::open_existing(local)?;
        self.revalidate()?;
        authority.verify()?;
        Ok(authority)
    }
    pub(crate) fn require_activation(&self) -> R<()> {
        self.revalidate()?;
        Err("production activation HOLD: artifact, protected browser and initialization proofs unavailable".into())
    }
}

/// Native bootstrap observation. This is not a grant and contains no repository
/// handle. In particular neither a renderer flag nor the diagnostics above can
/// be converted into an approved runtime.
pub struct NativeProductionRuntime {
    observation: NativeProductionPreflight,
    browser_directories: Option<(path_authority::DirectoryAuthority, path_authority::DirectoryAuthority)>,
}

/// The app supplies a checker over its retained native browser objects. This
/// callback is registered by the compiled native adapter, never by IPC. Its
/// successful result must describe the same protected window generation.
pub type LiveProductionBrowser = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// Separate artifact enrollment, scoped to this process/image/window lifetime.
/// It grants no repository purpose, unlock, snapshot action or renderer lease.
/// Native per-operation approval remains required by LocalIdentity.
pub struct ApprovedProductionRuntime {
    observation: NativeProductionPreflight,
    owner: isize,
    browser: LiveProductionBrowser,
    pending_alive: LiveProductionBrowser,
    until: Instant,
    _browser_directories: (path_authority::DirectoryAuthority, path_authority::DirectoryAuthority),
}

fn current_owner_window(owner: isize) -> R<()> {
    #[link(name = "user32")]
    extern "system" {
        fn IsWindow(window: H) -> i32;
        fn GetWindowThreadProcessId(window: H, process: *mut u32) -> u32;
    }
    let mut process = 0;
    if owner == 0 || unsafe { IsWindow(owner as H) } == 0
        || unsafe { GetWindowThreadProcessId(owner as H, &mut process) } == 0
        || process != unsafe { GetCurrentProcessId() } {
        return Err("native protected owner window changed".into());
    }
    Ok(())
}

impl NativeProductionRuntime {
    pub fn observe() -> R<Self> {
        Ok(Self { observation: NativeProductionPreflight::observe()?, browser_directories: None })
    }

    /// Native construction input only; this path is never caller-selected.
    pub fn webview2_directory(&self) -> R<PathBuf> {
        self.observation.revalidate()?;
        if !self.observation.who.accepted_context() {
            return Err("production requires an interactive non-elevated medium token".into());
        }
        Ok(self.observation.layout.webview2.clone())
    }

    /// Before WebView2 can write its UDF, create/admit its exact native sibling
    /// namespace and retain every directory handle. No encrypted data is opened.
    pub fn prepare_browser_directory(&mut self) -> R<PathBuf> {
        if self.browser_directories.is_some() { return Err("native browser directory already prepared".into()); }
        let local = self.observation.hold_local_storage_boundary()?;
        let (root, _) = local.open_or_create_private_directory(ROOT_LEAF)?;
        root.verify_private()?;
        let (udf, _) = root.open_or_create_private_directory("webview2")?;
        udf.verify_private()?;
        self.observation.revalidate()?;
        self.browser_directories = Some((root, udf));
        self.webview2_directory()
    }

    /// The operator compares this exact pinned image digest with the sealed
    /// candidate manifest in an OS-owned prompt. An observed digest alone is
    /// not artifact trust. No callback can answer this native prompt.
    pub fn approve(self, owner: isize, browser: LiveProductionBrowser,
        pending_alive: impl Fn() -> R<()> + Send + Sync + 'static) -> R<ApprovedProductionRuntime> {
        self.observation.revalidate()?;
        if !self.observation.who.accepted_context() {
            return Err("production requires an interactive non-elevated medium token".into());
        }
        current_owner_window(owner)?;
        browser()?;
        let directories = self.browser_directories.ok_or("native protected browser directory not prepared")?;
        directories.0.verify_private()?;
        directories.1.verify_private()?;
        #[cfg(test)]
        { return Err("physical artifact enrollment is unavailable in source tests".into()); }
        #[cfg(not(test))]
        {
            // Keep the native adapter's cheap epoch/HWND probe separate from
            // the full browser identity checker used at authority boundaries.
            let pending_alive: LiveProductionBrowser = Arc::new(pending_alive);
            let text = format!("Approve this exact Unified LU application for this protected window?\n\nCompare the SHA-256 below with the reviewed candidate manifest before choosing Yes.\n\nSHA-256: {}\nImage: {}\n\nMANUAL_FIRST_C · local device only\nThis approval expires after 15 minutes and grants no memory access. Unlock and protected actions require separate native approval.",
                self.observation.image_sha256, self.observation.image_path.display());
            // Cancellation is deny-only. Owner/browser/artifact context is
            // polled while pending; post-Yes checks below remain mandatory.
            let alive = || { pending_alive()?; current_owner_window(owner) };
            if !crate::native_approval::approve(owner, "Unified LU · application identity approval", &text, alive)? {
                return Err("native application identity approval denied".into());
            }
            self.observation.revalidate()?;
            current_owner_window(owner)?;
            browser()?;
            #[cfg(feature="pilot-ipc")]
            if let Some(journal) = directories.0.existing_private_directory("inference-staging")? {
                let known = crate::runtime_isolation::known_folders()?;
                inference::staging::recover(&journal, &known["LocalAppData"])?;
                pending_alive()?;
                browser()?;
            }
            Ok(ApprovedProductionRuntime { observation: self.observation, owner, browser, pending_alive,
                until: Instant::now() + Duration::from_secs(900), _browser_directories: directories })
        }
    }
}

impl ApprovedProductionRuntime {
    /// Native lifetime for scheduling terminal revocation. This observation
    /// neither extends approval nor grants repository access.
    pub fn remaining(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }

    /// Lightweight pending-modal check. The browser callback is deliberately
    /// restricted to native epoch/HWND observations and takes no repository,
    /// identity, COM, or UI mutex; it is safe for the dialog timer.
    pub(crate) fn pending_prompt_alive(&self) -> R<()> {
        if Instant::now() >= self.until { return Err("native application identity approval expired".into()); }
        current_owner_window(self.owner)?;
        (self.pending_alive)()
    }

    pub fn revalidate(&self) -> R<()> {
        if Instant::now() >= self.until { return Err("native application identity approval expired".into()); }
        self.observation.revalidate()?;
        self._browser_directories.0.verify_private()?;
        self._browser_directories.1.verify_private()?;
        current_owner_window(self.owner)?;
        (self.browser)()
    }

    #[cfg(feature="encrypted-storage")]
    pub(crate) fn open_repository(&self)
        -> R<Arc<repository_authority::RepositoryAuthority>> {
        self.revalidate()?;
        // The authority reopens and retains the native KnownFolder chain and
        // admits the exact namespace atomically. It never adopts path aliases.
        let repository = repository_authority::RepositoryAuthority::open_or_initialize(
            &self.observation.layout.root, "encrypted-storage", || self.revalidate())?;
        self.revalidate()?;
        Ok(repository)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn known() -> BTreeMap<String, PathBuf> {
        [("LocalAppData".into(), PathBuf::from(r"C:\Synthetic\AppData\Local")),
         ("RoamingAppData".into(), PathBuf::from(r"C:\Synthetic\AppData\Roaming")),
         ("Profile".into(), PathBuf::from(r"C:\Synthetic"))].into()
    }
    #[test]
    fn layout_keeps_new_protected_state_local_and_separate_from_legacy_roots() {
        let layout = ProductionLayout::from_known(&known()).unwrap();
        #[cfg(not(feature="phase8c-synthetic-profile"))]
        assert_eq!(layout.root, Path::new(r"C:\Synthetic\AppData\Local\LocallyUncensoredSecondBrain"));
        #[cfg(feature="phase8c-synthetic-profile")]
        assert_eq!(layout.root, Path::new(r"C:\Synthetic\AppData\Local\LUPhase8CSyntheticSecondBrain"));
        for path in [&layout.identity, &layout.encrypted_storage, &layout.webview2, &layout.scratch] {
            layout.contains_planned(path).unwrap();
            layout.contains_planned(&path.join("synthetic-leaf.bin")).unwrap();
        }
        for foreign in [r"C:\Synthetic\AppData\Roaming\LocallyUncensoredSecondBrain\identity",
                        r"C:\Synthetic\AppData\Local\lu-labs", r"C:\Synthetic\AppData\Local\LocallyUncensoredSecondBrain-other\identity",
                        r"C:\Synthetic\AppData\Local\LocallyUncensoredSecondBrain\unreviewed-leaf"] {
            assert!(layout.contains_planned(Path::new(foreign)).is_err(), "{foreign}");
        }
    }
    #[test]
    fn ambiguous_paths_and_namespace_escapes_deny_before_filesystem_access() {
        let layout = ProductionLayout::from_known(&known()).unwrap();
        for bad in [r"relative\identity", r"C:identity", r"\identity", r"\\server\share\identity",
                    r"\\?\C:\Synthetic\identity", r"\\.\C:\identity", r"C:\Synthetic\..\identity", r"C:\Synthetic\.\identity",
                    r"C:\Synthetic\identity:stream", r"C:\Synthetic\identity.", r"C:\Synthetic\identity ",
                    r"C:\Synthetic\NUL.txt", r"C:\Synthetic\cOn", r"C:\Synthetic\PrN.txt", r"C:\Synthetic\aUx.dat",
                    r"C:\Synthetic\COM1", r"C:\Synthetic\com9.log", r"C:\Synthetic\COM¹.txt", r"C:\Synthetic\COM²",
                    r"C:\Synthetic\COM³", r"C:\Synthetic\LPT1.txt", r"C:\Synthetic\Lpt9", r"C:\Synthetic\LPT¹",
                    r"C:\Synthetic\LPT².log", r"C:\Synthetic\LPT³", r"C:\Synthetic\CON .txt",
                    r"C:\Synthetic\\identity", "C:\\Synthetic\0identity"] {
            assert!(direct_local(Path::new(bad)).is_err(), "{bad}");
            assert!(layout.contains_planned(Path::new(bad)).is_err(), "{bad}");
        }
        assert!(direct_local(Path::new(r"C:\Synthetic\identity")).is_ok());
    }
    #[test]
    fn missing_or_aliased_known_folder_boundaries_cannot_form_layout() {
        let mut values = known(); values.remove("Profile");
        assert!(ProductionLayout::from_known(&values).is_err());
        let mut values = known(); values.insert("LocalAppData".into(), values["RoamingAppData"].clone());
        assert!(ProductionLayout::from_known(&values).is_err());
        let mut values = known(); values.insert("LocalAppData".into(), PathBuf::from(r"C:\Synthetic\..\other"));
        assert!(ProductionLayout::from_known(&values).is_err());
    }
    #[test]
    fn execution_context_admits_only_primary_non_elevated_interactive_medium_token() {
        let valid = NativeIdentity { sid: "S-1-5-21-1-2-3-1001".into(), authentication_id: 41,
            session_id: 1, primary_token: true, elevated: false, integrity_rid: 0x2000 };
        assert!(valid.accepted_context());
        for bad in [NativeIdentity { primary_token: false, ..valid.clone() },
                    NativeIdentity { elevated: true, ..valid.clone() }, NativeIdentity { integrity_rid: 0x3000, ..valid.clone() },
                    NativeIdentity { integrity_rid: 0x1000, ..valid.clone() }, NativeIdentity { session_id: 0, ..valid.clone() },
                    NativeIdentity { authentication_id: 0, ..valid.clone() }, NativeIdentity { sid: "S-1-5-18".into(), ..valid.clone() }] {
            assert!(!bad.accepted_context());
        }
    }
    #[test]
    fn real_native_observation_is_metadata_only_and_cannot_authorize_activation() {
        let observation = NativeProductionPreflight::observe().unwrap();
        observation.revalidate().unwrap();
        let root = &observation.layout.root;
        let before = fs::symlink_metadata(root).ok().map(|m| (m.file_attributes(), m.last_write_time()));
        let diagnostic = serde_json::to_value(observation.diagnostics()).unwrap();
        assert_eq!(diagnostic["activation_allowed"], false);
        assert_eq!(diagnostic["product_profile"], "MANUAL_FIRST_C");
        assert!(diagnostic["executable_sha256"].as_str().unwrap().len() == 64);
        assert_eq!(diagnostic["identity"]["sid_present"], true);
        assert!(diagnostic.to_string().find(&observation.who.sid).is_none(), "do not expose a stable native user identifier");
        assert!(observation.require_activation().is_err());
        assert!(observation.admit_planned_path(Path::new(r"C:\Unrelated\profile-key.dpapi.json")).is_err());
        let after = fs::symlink_metadata(root).ok().map(|m| (m.file_attributes(), m.last_write_time()));
        assert_eq!(before, after, "preflight must not initialize or mutate the planned root");
    }
    #[test]
    fn a_held_native_file_rejects_a_real_hardlink() {
        // Fixture I/O remains inside the separate authorized development root.
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let directory = workspace.join("phase-8c-profile").join("native-policy-fixtures")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&directory).unwrap();
        let original = directory.join("original.exe"); let alias = directory.join("alias.exe");
        fs::write(&original, b"synthetic native image identity fixture").unwrap();
        let (file, _) = checked_file(&original).unwrap(); drop(file);
        fs::hard_link(&original, &alias).unwrap();
        assert!(checked_file(&original).is_err()); assert!(checked_file(&alias).is_err());
        fs::remove_file(alias).unwrap(); fs::remove_file(original).unwrap(); fs::remove_dir(directory).unwrap();
    }
    #[test]
    fn a_reparse_ancestor_is_denied_before_native_file_use() {
        use std::process::Command;
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let directory = workspace.join("phase-8c-profile").join("native-policy-fixtures")
            .join(uuid::Uuid::new_v4().to_string());
        let target = directory.join("target");
        let junction = directory.join("junction");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("image.bin"), b"synthetic reparse target").unwrap();
        let result = Command::new("cmd.exe").args(["/C", "mklink", "/J"])
            .arg(&junction).arg(&target).output().expect("Windows command processor available");
        assert!(result.status.success(), "junction fixture creation failed: {}",
            String::from_utf8_lossy(&result.stderr));
        assert!(no_reparse_ancestors(&junction.join("image.bin")).is_err());
        assert!(checked_file(&junction.join("image.bin")).is_err());
        fs::remove_dir(&junction).unwrap();
        fs::remove_file(target.join("image.bin")).unwrap();
        fs::remove_dir(target).unwrap();
        fs::remove_dir(directory).unwrap();
    }
    #[test]
    fn changed_native_process_identity_or_known_folder_cannot_reuse_an_observation() {
        let mut observation = NativeProductionPreflight::observe().unwrap();
        observation.pid ^= 1;
        assert!(observation.revalidate().unwrap_err().contains("changed"));
        observation.pid ^= 1;
        observation.who.authentication_id ^= 1;
        assert!(observation.revalidate().unwrap_err().contains("changed"));
        observation.who.authentication_id ^= 1;
        observation.known.insert("LocalAppData".into(), PathBuf::from(r"C:\Unrelated"));
        assert!(observation.revalidate().unwrap_err().contains("changed"));
    }
}
