//! Native-selected synthetic text, separate from the fixed research catalog.
//! The renderer receives an opaque one-use receipt, never a filesystem grant.
//! Selected PDF/DOCX remain unavailable until an OS parser boundary is proven.
use super::{parse, IndexPermit};
use crate::{sql::R, Caller, Host, Lease, Purpose, Scope};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf},
    sync::{atomic::Ordering, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_BYTES: usize = 128 * 1024;
const MAX_TICKETS: usize = 8;
const SELECTION_TTL: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Serialize)]
pub struct SelectionReceipt {
    pub selection_id: String,
    pub name: String,
    pub mime: String,
    pub bytes: usize,
    pub digest: String,
    pub expires_in_ms: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity { volume: u32, index: [u32; 2], size: [u32; 2], modified: [u32; 2] }
struct Ticket {
    file: File,
    path: PathBuf,
    identity: FileIdentity,
    receipt: SelectionReceipt,
    caller: Caller,
    lease: Lease,
    owner: String,
    scope: Scope,
    until: Instant,
}
struct PreparedSelection {
    document: parse::Document,
    // Hold the same read-only, no-write/no-delete-sharing object through the
    // repository transaction, not merely until text extraction returns.
    _held_source: Ticket,
}

/// Native adapter state. No deserialization or caller-provided permission flags.
pub struct SelectedFiles { root: Option<PathBuf>, tickets: Mutex<HashMap<String, Ticket>> }

fn absolute_direct(path: &Path) -> R<()> {
    if !path.is_absolute() || path.components().any(|p| match p {
        Component::CurDir | Component::ParentDir => true,
        Component::Normal(name) => name.to_str().is_none_or(|s| s.contains(':')),
        Component::Prefix(prefix) => !matches!(prefix.kind(), std::path::Prefix::Disk(_)),
        _ => false,
    }) { return Err("absolute local selected path required".into()); }
    crate::repository::safe(path)
}

fn handle_identity(file: &File, expected: &Path) -> R<FileIdentity> {
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)] struct Info { attrs: u32, times: [u32; 6], volume: u32, size: [u32; 2], links: u32, index: [u32; 2] }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFinalPathNameByHandleW(handle: *mut std::ffi::c_void, out: *mut u16, size: u32, flags: u32) -> u32;
        fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, info: *mut Info) -> i32;
    }
    let mut info = Info { attrs: 0, times: [0; 6], volume: 0, size: [0; 2], links: 0, index: [0; 2] };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.attrs & (0x400 | 0x10) != 0 || info.links != 1 {
        return Err("indirect selected object denied".into());
    }
    let mut name = vec![0u16; 32768];
    let n = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, 0) } as usize;
    if n == 0 || n >= name.len() { return Err("selected object identity unavailable".into()); }
    let actual = PathBuf::from(std::ffi::OsString::from_wide(&name[..n]));
    if actual != PathBuf::from(format!(r"\\?\{}", expected.display())) {
        return Err("selected object containment failed".into());
    }
    // Access-time bookkeeping may change on a legitimate read; bind identity,
    // size and write time, then independently verify the selected content digest.
    Ok(FileIdentity { volume: info.volume, index: info.index, size: info.size, modified: [info.times[4], info.times[5]] })
}

fn read_bounded(file: &mut File, check: &impl Fn() -> R<()>) -> R<Vec<u8>> {
    check()?;
    if file.metadata().map_err(|_| "selected file metadata unavailable")?.len() > MAX_BYTES as u64 {
        return Err("selected file size limit".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| "selected file unavailable")?;
    let mut bytes = Vec::new();
    let mut block = [0u8; 4096];
    loop {
        check()?;
        let n = file.read(&mut block).map_err(|_| "selected file read failed")?;
        if n == 0 { break; }
        if bytes.len() + n > MAX_BYTES { return Err("selected file size limit".into()); }
        bytes.extend_from_slice(&block[..n]);
    }
    check()?;
    Ok(bytes)
}

impl SelectedFiles {
    /// Production construction stays unavailable: this does not infer account
    /// ownership or grant arbitrary filesystem access from renderer paths.
    pub fn open_production(_root: &Path) -> R<Self> {
        Err("selected-file production adapter unavailable: parser OS isolation and native document persistence pending".into())
    }

    /// Only the admitted native adapter constructs the shipping text picker.
    /// It grants no directory and receives no renderer-supplied path.
    pub(crate) fn from_production(runtime: &crate::production_runtime::ApprovedProductionRuntime) -> R<Self> {
        runtime.revalidate()?;
        Ok(Self { root: None, tickets: Mutex::new(HashMap::new()) })
    }

    pub fn isolated_synthetic(root: &Path) -> R<Self> {
        if root.components().any(|part| matches!(part, Component::Normal(name)
            if name.to_str().is_some_and(|s| s.eq_ignore_ascii_case("LU-Phase8B-Candidate")))) {
            crate::runtime_isolation::native_verified_profile_path(root)?;
            if root != crate::runtime_isolation::candidate_profile_root()?.join("selected-files") {
                return Err("exact native guest selection root required".into());
            }
            absolute_direct(root)?;
            if !root.is_dir() { return Err("synthetic selected directory unavailable".into()); }
            return Ok(Self { root: Some(root.into()), tickets: Mutex::new(HashMap::new()) });
        }
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).ok_or("workspace unavailable")?;
        let base = workspace.join("phase-8b-profile/data");
        if std::env::var_os("LU_PILOT_TEST_ROOT").as_deref().map(Path::new) != Some(base.as_path())
            || root == base || !root.starts_with(&base) || root.file_name().and_then(|v| v.to_str()) != Some("selected-files") {
            return Err("isolated synthetic selection root required".into());
        }
        absolute_direct(root)?;
        if !root.is_dir() { return Err("synthetic selected directory unavailable".into()); }
        Ok(Self { root: Some(root.into()), tickets: Mutex::new(HashMap::new()) })
    }

    /// Invoke the path-producing callback only from a trusted native picker.
    /// IPC adapters must not accept a path or SelectionReceipt from JSON.
    pub fn select_from_native(&self, host: &Host, caller: &Caller, lease: &Lease,
                              native_picker: impl FnOnce() -> R<Option<PathBuf>>,
                              current_caller: impl Fn() -> R<Caller>) -> R<SelectionReceipt> {
        host.require_purpose(Purpose::Library)?;
        let binding = host.auth.guard(caller, lease, Purpose::Library, |b| Ok(b.clone()))?;
        let path = native_picker()?.ok_or("native file selection cancelled")?;
        if current_caller()? != *caller { return Err("selected caller changed".into()); }
        absolute_direct(&path)?;
        let leaf = if let Some(root) = &self.root {
            let leaf = path.strip_prefix(root).map_err(|_| "selected file outside approved synthetic root")?;
            if leaf.components().count() != 1 { return Err("only explicitly selected direct files are supported".into()); }
            leaf
        } else {
            if caller.app != crate::local_identity::PRODUCTION_APP || caller.webview != crate::local_identity::PRODUCTION_WINDOW {
                return Err("admitted native document caller required".into());
            }
            Path::new(path.file_name().ok_or("selected filename unavailable")?)
        };
        let name = leaf.to_str().ok_or("selected filename unavailable")?.to_owned();
        let mime = match path.extension().and_then(|v| v.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("txt") => "text/plain", Some("md") => "text/markdown", Some("rs") if self.root.is_some() => "text/x-rust",
            Some("pdf" | "docx") => return Err("selected binary parser OS isolation unavailable".into()),
            _ => return Err("selected format unavailable".into()),
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        let check = || {
            if Instant::now() >= deadline { return Err("selected input deadline".into()); }
            host.auth.guard(caller, lease, Purpose::Library, |_| Ok(()))
        };
        check()?;
        // Deny write/delete sharing from selection through consumption. Open the
        // final component itself, not a followed reparse target.
        let mut file = OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000)
            .open(&path).map_err(|_| "selected file unavailable")?;
        let identity = handle_identity(&file, &path)?;
        let bytes = read_bounded(&mut file, &check)?;
        if handle_identity(&file, &path)? != identity { return Err("selected source changed".into()); }
        let receipt = SelectionReceipt { selection_id: Uuid::new_v4().to_string(), name,
            mime: mime.into(), bytes: bytes.len(), digest: crate::sha(&bytes), expires_in_ms: SELECTION_TTL.as_millis() as u64 };
        check()?;
        if current_caller()? != *caller { return Err("selected caller changed".into()); }
        let mut tickets = self.tickets.lock().map_err(|_| "selection state unavailable")?;
        tickets.retain(|_, t| t.until > Instant::now() && t.lease.generation == lease.generation && t.lease.token == lease.token);
        if tickets.len() >= MAX_TICKETS { return Err("native selection limit".into()); }
        // Recheck after the native picker and I/O; the picker cannot renew a lease.
        host.auth.guard(caller, lease, Purpose::Library, |b| {
            if b.owner != binding.owner || b.scope != binding.scope { return Err("selected scope changed".into()); }
            tickets.insert(receipt.selection_id.clone(), Ticket { file, path, identity,
                receipt: receipt.clone(), caller: caller.clone(), lease: lease.clone(),
                owner: b.owner.clone(), scope: b.scope.clone(), until: Instant::now() + SELECTION_TTL });
            Ok(())
        })?;
        Ok(receipt)
    }

    pub fn cancel_all(&self) {
        if let Ok(mut tickets) = self.tickets.lock() { tickets.clear(); }
    }

    /// Source adapter for an actual native picker. It is unreachable while GUI
    /// isolation is HOLD; native tests inject synthetic choices instead.
    #[cfg(feature = "pilot-ipc")]
    pub(crate) fn pick_from_window<Rt: tauri::Runtime>(&self, window: &tauri::WebviewWindow<Rt>) -> R<Option<PathBuf>> {
        use tauri::Manager;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        if let Some(root) = &self.root {
            crate::runtime_isolation::require_launch(&window.config().identifier)?;
            absolute_direct(root)?;
        } else if window.config().identifier != crate::local_identity::PRODUCTION_APP
            || window.label() != crate::local_identity::PRODUCTION_WINDOW {
            return Err("admitted native document window required".into());
        }
        #[repr(C)]
        struct OpenFileName {
            size: u32, owner: *mut std::ffi::c_void, instance: *mut std::ffi::c_void,
            filter: *const u16, custom_filter: *mut u16, max_custom: u32, filter_index: u32,
            file: *mut u16, max_file: u32, file_title: *mut u16, max_file_title: u32,
            initial_dir: *const u16, title: *const u16, flags: u32,
            file_offset: u16, file_extension: u16, default_extension: *const u16,
            custom_data: isize, hook: *mut std::ffi::c_void, template: *const u16,
            reserved: *mut std::ffi::c_void, reserved2: u32, flags_ex: u32,
        }
        #[link(name = "comdlg32")]
        extern "system" {
            fn GetOpenFileNameW(options: *mut OpenFileName) -> i32;
            fn CommDlgExtendedError() -> u32;
        }
        let filter: Vec<u16> = if self.root.is_some() { "Bounded UTF-8 text\0*.txt;*.md;*.rs\0\0" }
            else { "Bounded UTF-8 text\0*.txt;*.md\0\0" }.encode_utf16().collect();
        let title: Vec<u16> = if self.root.is_some() { "Select one synthetic Second Brain document\0" }
            else { "Select one Second Brain text document\0" }.encode_utf16().collect();
        let initial: Option<Vec<u16>> = self.root.as_ref().map(|root| root.as_os_str().encode_wide().chain(Some(0)).collect());
        let mut name = vec![0u16; 32768];
        let mut options: OpenFileName = unsafe { std::mem::zeroed() };
        options.size = std::mem::size_of::<OpenFileName>() as u32;
        options.owner = window.hwnd().map_err(|_| "native selection window unavailable")?.0 as _;
        options.filter = filter.as_ptr(); options.filter_index = 1;
        options.file = name.as_mut_ptr(); options.max_file = name.len() as u32;
        options.initial_dir = initial.as_ref().map_or(std::ptr::null(), |path| path.as_ptr()); options.title = title.as_ptr();
        // No changed cwd, no recent-file persistence, exactly one existing path,
        // no shortcut dereference. The returned path is still independently
        // revalidated by select_from_native before opening a file handle.
        options.flags = 0x8 | 0x800 | 0x1000 | 0x80000 | 0x100000 | 0x02000000;
        if unsafe { GetOpenFileNameW(&mut options) } == 0 {
            return if unsafe { CommDlgExtendedError() } == 0 { Ok(None) } else { Err("native file selection unavailable".into()) };
        }
        let length = name.iter().position(|c| *c == 0).ok_or("native selected path limit")?;
        Ok(Some(PathBuf::from(std::ffi::OsString::from_wide(&name[..length]))))
    }

    fn take(&self, host: &Host, caller: &Caller, lease: &Lease, selection_id: &str,
            size: usize, overlap: usize, check: &impl Fn() -> R<()>) -> R<PreparedSelection> {
        host.require_purpose(Purpose::Library)?;
        host.auth.guard(caller, lease, Purpose::Library, |_| Ok(()))?;
        let mut ticket = {
            let mut tickets = self.tickets.lock().map_err(|_| "selection state unavailable")?;
            let t = tickets.get(selection_id).ok_or("native selection unavailable")?;
            // An unauthorized attempt must not consume another window's ticket.
            if t.caller != *caller || t.lease.token != lease.token || t.lease.generation != lease.generation {
                return Err("native selection unavailable".into());
            }
            tickets.remove(selection_id).unwrap()
        };
        let deadline = Instant::now() + Duration::from_secs(8);
        let valid = || {
            if Instant::now() >= deadline || Instant::now() >= ticket.until { return Err("native selection expired".into()); }
            host.auth.guard(caller, lease, Purpose::Library, |b| {
                if b.owner != ticket.owner || b.scope != ticket.scope { Err("selected scope changed".into()) } else { Ok(()) }
            })?;
            check()?;
            host.auth.guard(caller, lease, Purpose::Library, |_| Ok(()))
        };
        valid()?;
        absolute_direct(&ticket.path)?;
        if handle_identity(&ticket.file, &ticket.path)? != ticket.identity { return Err("selected source changed".into()); }
        let bytes = read_bounded(&mut ticket.file, &valid)?;
        if bytes.len() != ticket.receipt.bytes || crate::sha(&bytes) != ticket.receipt.digest
            || handle_identity(&ticket.file, &ticket.path)? != ticket.identity { return Err("selected source changed".into()); }
        let doc = parse::selected_text(parse::Spec { name: ticket.receipt.name.clone(),
            slot: format!("selected/{}", crate::sha(ticket.path.to_string_lossy().as_bytes())),
            mime: ticket.receipt.mime.clone(), size: bytes.len(), digest: ticket.receipt.digest.clone(), parsed_digest: None },
            &bytes, size, overlap, &valid)?;
        valid()?;
        Ok(PreparedSelection { document: doc, _held_source: ticket })
    }
}

impl Host {
    /// Synthetic repository adapter only. room_tx still independently validates
    /// the current native scope at commit; production code must not invent a Room.
    pub fn library_import_selected(&self, selected: &SelectedFiles, caller: &Caller, lease: &Lease,
                                   selection_id: &str, expected: u64, size: usize, overlap: usize) -> R<String> {
        match self.library_tx(caller, lease, Purpose::Library, false, |_, _, _| Ok(())) {
            Err(e) if self.is_encrypted_storage() && e==crate::repository::EMPTY_PARTITION => {
                self.auth.guard(caller,lease,Purpose::Library, |_|Ok(()))?;
            }, result=>result?,
        }
        self.library_busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).map_err(|_| "indexer busy")?;
        let _permit = IndexPermit(&self.library_busy);
        let epoch = self.dreaming.work_epoch();
        let started = Instant::now();
        let check = || {
            if self.dreaming.interrupted(epoch) || started.elapsed() > Duration::from_secs(15) { return Err("indexing paused or expired".into()); }
            self.auth.guard(caller, lease, Purpose::Library, |_| Ok(()))
        };
        let doc = selected.take(self, caller, lease, selection_id, size, overlap, &check)?;
        check()?;
        self.install_document(caller, lease, &doc.document, expected, size, overlap, epoch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cross_chat::Room, library::tests::{grant, setup}, tests::{caller, dir}};
    use std::{cell::Cell, fs};
    fn selected() -> (Host, Lease, SelectedFiles, PathBuf) {
        let (host, lease) = setup();
        let root = dir().join("selected-files"); fs::create_dir_all(&root).unwrap();
        let selection = SelectedFiles::isolated_synthetic(&root).unwrap();
        (host, lease, selection, root)
    }
    fn choose(s: &SelectedFiles, h: &Host, l: &Lease, path: &Path) -> R<SelectionReceipt> {
        s.select_from_native(h, &caller(), l, || Ok(Some(path.into())), || Ok(caller()))
    }
    #[test]
    fn selected_text_uses_native_receipt_citations_and_single_consumption() {
        let (h, l, s, root) = selected(); let file = root.join("user-choice.md");
        fs::write(&file, "# Selected synthetic\nA bounded explicit choice.\n<script>inert</script>\nhttps://invalid.example/no-fetch").unwrap();
        let receipt = choose(&s, &h, &l, &file).unwrap();
        assert_eq!(receipt.mime, "text/markdown");
        assert!(!serde_json::to_string(&receipt).unwrap().contains(root.to_str().unwrap()));
        assert!(fs::write(&file, "replaced").is_err(), "selected handle must deny concurrent writes");
        assert!(fs::rename(&file, root.join("moved.md")).is_err(), "selected handle must deny replacement");
        let id = h.library_import_selected(&s, &caller(), &l, &receipt.selection_id, 0, 512, 0).unwrap();
        let detail = h.library_detail(&caller(), &l, &id, 1).unwrap();
        assert_eq!(detail["chunks"][0]["name"], "user-choice.md");
        assert!(detail["chunks"][0]["text"].as_str().unwrap().contains("<script>inert</script>"));
        assert_eq!(detail["chunks"][0]["parser"], "selected-utf8/1");
        assert!(h.library_import_selected(&s, &caller(), &l, &receipt.selection_id, 0, 512, 0).is_err());
        h.library_change(&caller(), &l, &id, 1, super::super::DocAction::Delete).unwrap();
        let again = choose(&s, &h, &l, &file).unwrap();
        assert!(h.library_import_selected(&s, &caller(), &l, &again.selection_id, 0, 512, 0).is_err());
    }
    #[test]
    fn selected_paths_formats_size_and_hard_links_fail_closed() {
        let (h, l, s, root) = selected();
        for (name, bytes) in [("sample.pdf", b"%PDF-".as_slice()), ("sample.docx", b"PK\x03\x04"), ("run.exe", b"MZ")] {
            let file = root.join(name); fs::write(&file, bytes).unwrap(); assert!(choose(&s, &h, &l, &file).is_err());
        }
        let outside = root.parent().unwrap().join("outside.txt"); fs::write(&outside, "outside synthetic scope").unwrap();
        assert!(choose(&s, &h, &l, &outside).is_err());
        assert!(choose(&s, &h, &l, &root.join("../outside.txt")).is_err());
        let file = root.join("huge.txt"); fs::write(&file, vec![b'x'; MAX_BYTES + 1]).unwrap();
        assert!(choose(&s, &h, &l, &file).is_err());
        let a = root.join("linked.txt"); fs::write(&a, "hard linked synthetic").unwrap();
        fs::hard_link(&a, root.join("alias.txt")).unwrap(); assert!(choose(&s, &h, &l, &a).is_err());
        assert!(SelectedFiles::open_production(&root).is_err());
    }
    #[test]
    fn selected_mime_extraction_chunk_limits_and_cancellation() {
        let (h, l, s, root) = selected();
        for (name, bytes) in [("pdf-in-text.txt", b"%PDF-1.7".to_vec()), ("zip-in-text.txt", b"PK\x03\x04".to_vec()),
                              ("invalid.txt", vec![0xff]), ("control.txt", b"a\0b".to_vec()),
                              ("extract.txt", vec![b'x'; parse::MAX_EXTRACT + 1])] {
            let file = root.join(name); fs::write(&file, bytes).unwrap(); let receipt = choose(&s, &h, &l, &file).unwrap();
            assert!(s.take(&h, &caller(), &l, &receipt.selection_id, 512, 0, &|| Ok(())).is_err());
        }
        let file = root.join("chunks.txt"); fs::write(&file, "word ".repeat(5000)).unwrap();
        let receipt = choose(&s, &h, &l, &file).unwrap();
        assert!(s.take(&h, &caller(), &l, &receipt.selection_id, 128, 0, &|| Ok(())).is_err());
        let receipt = choose(&s, &h, &l, &file).unwrap();
        let checks = Cell::new(0);
        assert!(s.take(&h, &caller(), &l, &receipt.selection_id, 512, 0, &|| {
            checks.set(checks.get() + 1); if checks.get() == 4 { h.auth.revoke(); } Ok(())
        }).is_err());
        assert!(checks.get() >= 4);
    }
    #[test]
    fn native_selection_scope_expiry_dialog_and_revoke_are_bound() {
        let (h, l, s, root) = selected(); let file = root.join("scope.txt"); fs::write(&file, "scoped synthetic choice").unwrap();
        assert!(s.select_from_native(&h, &caller(), &l, || Ok(None), || Ok(caller())).is_err());
        let receipt = choose(&s, &h, &l, &file).unwrap();
        let (other_host, _) = setup(); let other_owner = grant(&other_host, Room::OtherOwner);
        assert!(s.take(&other_host, &caller(), &other_owner, &receipt.selection_id, 512, 0, &|| Ok(())).is_err());
        let mut wrong = caller(); wrong.webview = "other".into();
        assert!(s.take(&h, &wrong, &l, &receipt.selection_id, 512, 0, &|| Ok(())).is_err());
        assert!(s.take(&h, &caller(), &l, &receipt.selection_id, 512, 0, &|| Ok(())).is_ok());
        let receipt = choose(&s, &h, &l, &file).unwrap();
        s.tickets.lock().unwrap().get_mut(&receipt.selection_id).unwrap().until = Instant::now() - Duration::from_secs(1);
        assert!(s.take(&h, &caller(), &l, &receipt.selection_id, 512, 0, &|| Ok(())).is_err());
        let receipt = choose(&s, &h, &l, &file).unwrap(); let other = grant(&h, Room::Beta);
        assert!(s.take(&h, &caller(), &other, &receipt.selection_id, 512, 0, &|| Ok(())).is_err());
        assert!(s.take(&h, &caller(), &l, &receipt.selection_id, 512, 0, &|| Ok(())).is_err());
        let receipt = choose(&s, &h, &other, &file).unwrap(); s.cancel_all();
        assert!(s.take(&h, &caller(), &other, &receipt.selection_id, 512, 0, &|| Ok(())).is_err());
        assert!(s.select_from_native(&h, &caller(), &other, || { h.auth.revoke(); Ok(Some(file)) }, || Ok(caller())).is_err());
    }

    #[test]
    fn actual_reparse_root_and_alternate_data_stream_are_denied() {
        // Create only an NTFS junction fixture in the isolated synthetic area;
        // do not change Windows privileges, developer mode, ACLs or policies.
        let base = dir(); let target = base.join("target");
        let alias = base.join("selected-files");
        fs::create_dir_all(&target).unwrap(); fs::create_dir(&alias).unwrap();
        let handle = OpenOptions::new().write(true).share_mode(7)
            .custom_flags(0x00200000 | 0x02000000).open(&alias).unwrap();
        use std::os::windows::ffi::OsStrExt;
        let substitute = format!(r"\??\{}", target.display()).encode_utf16().collect::<Vec<_>>();
        let print = target.as_os_str().encode_wide().collect::<Vec<_>>();
        let bytes_len = 8 + (substitute.len() + 1 + print.len() + 1) * 2;
        let mut buffer = Vec::new();
        buffer.extend_from_slice(&0xa0000003u32.to_le_bytes());
        buffer.extend_from_slice(&(bytes_len as u16).to_le_bytes()); buffer.extend_from_slice(&0u16.to_le_bytes());
        buffer.extend_from_slice(&0u16.to_le_bytes()); buffer.extend_from_slice(&((substitute.len() * 2) as u16).to_le_bytes());
        buffer.extend_from_slice(&(((substitute.len() + 1) * 2) as u16).to_le_bytes());
        buffer.extend_from_slice(&((print.len() * 2) as u16).to_le_bytes());
        for unit in substitute.into_iter().chain(Some(0)).chain(print).chain(Some(0)) { buffer.extend_from_slice(&unit.to_le_bytes()); }
        #[link(name = "kernel32")]
        extern "system" {
            fn DeviceIoControl(handle: *mut std::ffi::c_void, code: u32, input: *mut std::ffi::c_void, input_len: u32,
                output: *mut std::ffi::c_void, output_len: u32, returned: *mut u32, overlapped: *mut std::ffi::c_void) -> i32;
        }
        let mut returned = 0;
        assert_ne!(unsafe { DeviceIoControl(handle.as_raw_handle(), 0x900a4, buffer.as_mut_ptr().cast(), buffer.len() as u32,
            std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut()) }, 0, "isolated NTFS junction fixture creation failed");
        drop(handle);
        assert!(SelectedFiles::isolated_synthetic(&alias).is_err());
        fs::remove_dir(&alias).unwrap();
        let (h, l, s, root) = selected(); let file = root.join("ordinary.txt"); fs::write(&file, "bounded synthetic").unwrap();
        assert!(choose(&s, &h, &l, &root.join("ordinary.txt:alternate.txt")).is_err());
        assert!(choose(&s, &h, &l, Path::new(r"\\?\C:\outside.txt")).is_err());
    }
}
