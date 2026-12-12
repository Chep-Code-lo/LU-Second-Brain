//! Bounded, exclusive SQLCipher VFS. No callback delegates filesystem work to
//! the default VFS. Directory and leaf handles remain pinned even when SQLite
//! closes/reopens a sidecar. This is a storage primitive, not app authorization.
//!
//! WAL uses SQLite's supported exclusive-locking heap index. Disk SHM, temp
//! files, ATTACH, alternate filenames, dynamic libraries and multi-connection
//! sharing are deliberately unsupported and fail closed. Existing application
//! repository/restore activation is NOT switched to this experimental opener.
use super::path_authority::{DatabaseDisposition, DirectoryAuthority, PinnedDatabaseFile};
use crate::{keys::KeyMaterial, sql::{Db, R}};
use crate::diagnostics::{current_resource_event, current_event, Event};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ffi::{c_char, c_int, c_void, CStr, CString},
    os::windows::fs::FileExt, ptr, sync::{Arc, Mutex, Weak}};

type Raw = *mut c_void;
const OK: c_int = 0;
const ERROR: c_int = 10; // SQLITE_IOERR
const CANTOPEN: c_int = 14;
const NOTFOUND: c_int = 12;
const BUSY: c_int = 5;
const READONLY: c_int = 8;

#[repr(C)]
struct Methods {
    version: c_int,
    close: unsafe extern "C" fn(*mut View)->c_int,
    read: unsafe extern "C" fn(*mut View, Raw,c_int,i64)->c_int,
    write: unsafe extern "C" fn(*mut View,*const c_void,c_int,i64)->c_int,
    truncate: unsafe extern "C" fn(*mut View,i64)->c_int,
    sync: unsafe extern "C" fn(*mut View,c_int)->c_int,
    size: unsafe extern "C" fn(*mut View,*mut i64)->c_int,
    lock: unsafe extern "C" fn(*mut View,c_int)->c_int,
    unlock: unsafe extern "C" fn(*mut View,c_int)->c_int,
    reserved: unsafe extern "C" fn(*mut View,*mut c_int)->c_int,
    control: unsafe extern "C" fn(*mut View,c_int,Raw)->c_int,
    sector: unsafe extern "C" fn(*mut View)->c_int,
    characteristics: unsafe extern "C" fn(*mut View)->c_int,
}
#[repr(C)]
struct Vfs {
    version:c_int, file_size:c_int, max_path:c_int, next:*mut Vfs, name:*const c_char, data:Raw,
    open:unsafe extern "C" fn(*mut Vfs,*const c_char,*mut View,c_int,*mut c_int)->c_int,
    delete:unsafe extern "C" fn(*mut Vfs,*const c_char,c_int)->c_int,
    access:unsafe extern "C" fn(*mut Vfs,*const c_char,c_int,*mut c_int)->c_int,
    full:unsafe extern "C" fn(*mut Vfs,*const c_char,c_int,*mut c_char)->c_int,
    dl_open:unsafe extern "C" fn(*mut Vfs,*const c_char)->Raw,
    dl_error:unsafe extern "C" fn(*mut Vfs,c_int,*mut c_char),
    dl_sym:unsafe extern "C" fn(*mut Vfs,Raw,*const c_char)->Raw,
    dl_close:unsafe extern "C" fn(*mut Vfs,Raw),
    randomness:unsafe extern "C" fn(*mut Vfs,c_int,*mut c_char)->c_int,
    sleep:unsafe extern "C" fn(*mut Vfs,c_int)->c_int,
    time:unsafe extern "C" fn(*mut Vfs,*mut f64)->c_int,
    last_error:unsafe extern "C" fn(*mut Vfs,c_int,*mut c_char)->c_int,
}
#[link(name="sqlcipher")]
extern "C" {
    #[link_name="lu_phase8b_cipher_sqlite3_vfs_find"] fn vfs_find(name:*const c_char)->*mut Vfs;
    #[link_name="lu_phase8b_cipher_sqlite3_vfs_register"] fn vfs_register(vfs:*mut Vfs, default:c_int)->c_int;
    #[link_name="lu_phase8b_cipher_sqlite3_vfs_unregister"] fn vfs_unregister(vfs:*mut Vfs)->c_int;
}
struct Slot { file: Option<Arc<PinnedDatabaseFile>> }
struct State { files:BTreeMap<String,Slot>, failed:bool, sealed:bool }
/// Only constructed with native directory authority; no renderer constructor,
/// environment switch, receipt or serialization. Db retains an Arc until close.
pub(crate) struct SqliteAuthority {
    directory:DirectoryAuthority, physical:String, logical:CString, registration:CString,
    state:Mutex<State>, vfs:std::cell::UnsafeCell<Vfs>, clock:*mut Vfs,
    weak:Weak<Self>,
}
// Callbacks touch state only under its mutex; filesystem handles support
// concurrent offset I/O. The C registration is stable until the last Db closes.
unsafe impl Send for SqliteAuthority {}
unsafe impl Sync for SqliteAuthority {}
impl Drop for SqliteAuthority {
    fn drop(&mut self) { unsafe { vfs_unregister(self.vfs.get()); } }
}
#[derive(Clone, Copy)]
pub(super) enum MainAdmission { Existing, CreateNew }

impl SqliteAuthority {
    pub(super) fn admit(directory:DirectoryAuthority, database_leaf:&str, mode: MainAdmission) -> R<Arc<Self>> {
        Self::admit_files(directory, database_leaf, mode, false)
    }

    fn admit_files(directory: DirectoryAuthority, database_leaf: &str, mode: MainAdmission, snapshot: bool) -> R<Arc<Self>> {
        directory.verify().inspect_err(|_| current_event(Event::DirectoryDenied))?;
        current_event(Event::DirectoryVerified);
        let clock=unsafe{vfs_find(ptr::null())};
        if clock.is_null(){return Err("SQLCipher default clock unavailable".into())}
        let registration=CString::new(format!("lu-bound-{}",uuid::Uuid::new_v4())).unwrap();
        let logical=CString::new(format!("{}.sqlite",uuid::Uuid::new_v4())).unwrap();
        let mut files=BTreeMap::new();
        // Admission pins existing sidecars or atomically creates missing ones
        // using NtCreateFile relative to the retained directory. No check/open
        // gap, path-based default VFS open or directory existence fallback.
        for &suffix in &["", "-wal", "-journal", "-shm"] {
            let disposition = match mode {
                MainAdmission::CreateNew => DatabaseDisposition::CreateNew,
                MainAdmission::Existing if snapshot || suffix.is_empty() => DatabaseDisposition::Existing,
                MainAdmission::Existing => DatabaseDisposition::RecoverSidecar,
            };
            let file = directory.database_file(&format!("{database_leaf}{suffix}"), disposition)?;
            let event = match suffix {
                "" => Event::MainPinned,
                "-wal" => Event::WalPinned,
                "-shm" => Event::ShmPinned,
                _ => Event::JournalPinned,
            };
            current_resource_event(event, file.trace_id());
            files.insert(suffix.into(),Slot{file:Some(Arc::new(file))});
        }
        let authority=Arc::new_cyclic(|weak|Self { directory,physical:database_leaf.into(),logical,registration,state:Mutex::new(State{files,failed:false,sealed:false}),clock,weak:weak.clone(),
            vfs:std::cell::UnsafeCell::new(Vfs { version:1,file_size:std::mem::size_of::<View>() as c_int,
                max_path:255,next:ptr::null_mut(),name:ptr::null(),data:ptr::null_mut(),
                open:vopen,delete:vdelete,access:vaccess,full:vfull,dl_open:dlopen,dl_error:dlerror,
                dl_sym:dlsym,dl_close:dlclose,randomness:randomness,sleep:sleep,time:time,last_error:last_error }) });
        unsafe {
            (*authority.vfs.get()).name=authority.registration.as_ptr();
            (*authority.vfs.get()).data=Arc::as_ptr(&authority).cast_mut().cast();
            if vfs_register(authority.vfs.get(),0)!=OK{return Err("bound VFS registration failed".into())}
        }
        Ok(authority)
    }
    pub(super) fn main_binding(&self) -> R<String> {
        self.with(|state| state.files[""].file.as_ref().ok_or("main file unavailable")?.binding())
    }

    pub(crate) fn name(&self)->&CStr{&self.registration}
    pub(crate) fn logical_name(&self)->&CStr{&self.logical}
    pub(crate) fn verify(&self)->R<()>{self.with(|_|Ok(()))}
    /// Deny-only terminal state for pure SQL parser callbacks. This is never
    /// object admission: every SQLite call and VFS operation retains its full
    /// native verification. A failure cannot be cleared or revived here.
    pub(crate) fn require_live(&self)->R<()>{
        if self.state.lock().map_err(|_|"bound SQLite state unavailable")?.failed {
            Err("bound SQLite authority invalidated".into())
        } else { Ok(()) }
    }
    pub(super) fn verify_private(&self)->R<()>{self.with(|state|{for slot in state.files.values(){if let Some(file)=&slot.file{file.verify_private()?;}}Ok(())})}
    fn suffix<'a>(&self,name:&'a CStr)->R<&'a str>{
        let name=name.to_str().map_err(|_|"bound SQLite name encoding invalid")?;
        let logical=self.logical.to_str().unwrap();
        let suffix=name.strip_prefix(logical).ok_or("foreign SQLite path denied")?;
        if !["","-wal","-journal"].contains(&suffix){return Err("unadmitted SQLite sidecar/temp/SHM denied".into())}
        Ok(suffix)
    }
    fn with<T>(&self,f:impl FnOnce(&mut State)->R<T>)->R<T>{
        let mut state=self.state.lock().map_err(|_|"bound SQLite state unavailable")?;
        if state.failed{return Err("bound SQLite authority invalidated".into())}
        if let Err(e)=self.directory.verify(){state.failed=true;current_event(Event::DirectoryDenied);return Err(e)}
        // Revalidate every retained leaf, including sidecars not currently open
        // in SQLite. Identity loss poisons this authority for all future calls.
        for file in state.files.values().filter_map(|slot| slot.file.as_ref()) {
            if let Err(error) = file.verify() {
                let resource = file.trace_id();
                state.failed = true;
                current_resource_event(Event::StorageInvalidated, resource);
                return Err(error);
            }
        }
        f(&mut state)
    }
}
/// A sealed ciphertext image retains the same main and sidecar handles through
/// verification and every subsequent read. The repository's encrypted witness
/// must supply the expected digest when an existing image is admitted.
pub(super) struct SealedSnapshot {
    authority: Arc<SqliteAuthority>,
    digest: [u8; 32],
}

impl SealedSnapshot {
    pub(super) fn from_backup(directory: DirectoryAuthority, leaf: &str, source: &Db, key: &KeyMaterial) -> R<Self> {
        let authority = SqliteAuthority::admit_files(directory, leaf, MainAdmission::CreateNew, true)?;
        {
            let db = Db::open_authoritative(&authority, false, key)?;
            source.backup_to(&db)?;
            if db.scalar("PRAGMA journal_mode=DELETE", &[])? != "delete" {
                return Err("snapshot journal canonicalization failed".into());
            }
            crate::repository::integrity(&db)?;
        }
        Self::seal(authority)
    }

    pub(super) fn reopen(directory: DirectoryAuthority, leaf: &str, expected: &[u8; 32]) -> R<Self> {
        let authority = SqliteAuthority::admit_files(directory, leaf, MainAdmission::Existing, true)?;
        let snapshot = Self::seal(authority)?;
        if &snapshot.digest != expected { return Err("snapshot digest mismatch".into()) }
        Ok(snapshot)
    }

    pub(super) fn digest(&self) -> &[u8; 32] { &self.digest }

    pub(super) fn reader(&self, key: &KeyMaterial) -> R<Db> {
        let db = Db::open_authoritative(&self.authority, true, key)?;
        if db.scalar("PRAGMA journal_mode", &[])? != "delete" {
            return Err("snapshot journal mode is not canonical".into());
        }
        crate::repository::integrity(&db)?;
        Ok(db)
    }

    fn seal(authority: Arc<SqliteAuthority>) -> R<Self> {
        let digest = authority.with(|state| {
            if !state.files.contains_key("-shm") { return Err("snapshot SHM sentinel missing".into()) }
            // xOpen clones its pin under this same mutex. Outstanding SQLite
            // views, including deferred-close statements, prevent sealing.
            for (suffix, slot) in &state.files {
                let pin = slot.file.as_ref().ok_or("snapshot file unavailable")?;
                if Arc::strong_count(pin) != 1 { return Err("snapshot is busy".into()) }
                if !suffix.is_empty() && pin.file.metadata().map_err(|_| "snapshot metadata unavailable")?.len() != 0 {
                    return Err("snapshot sidecar contains data".into());
                }
                pin.file.sync_all().map_err(|_| "snapshot synchronization failed")?;
            }
            let main = state.files[""].file.as_ref().ok_or("snapshot main unavailable")?;
            let size = main.file.metadata().map_err(|_| "snapshot metadata unavailable")?.len();
            if size == 0 { return Err("snapshot is empty".into()) }
            let mut hash = Sha256::new();
            let mut offset = 0;
            let mut buffer = [0u8; 32768];
            while offset < size {
                let limit = (size - offset).min(buffer.len() as u64) as usize;
                let n = main.file.seek_read(&mut buffer[..limit], offset).map_err(|_| "snapshot read failed")?;
                if n == 0 { return Err("snapshot read ended early".into()) }
                hash.update(&buffer[..n]);
                offset += n as u64;
            }
            main.verify()?;
            state.sealed = true;
            Ok(hash.finalize().into())
        })?;
        Ok(Self { authority, digest })
    }
}
/// A copied, canonical generation remains physically sealed until the caller
/// has committed its encrypted witness mapping. Unlike SealedSnapshot this
/// capability may become the writable active database exactly once.
pub(crate) struct PreparedGeneration { sealed: SealedSnapshot }
impl PreparedGeneration {
    pub(crate) fn binding(&self)->R<String>{self.sealed.authority.main_binding()}
    pub(super) fn copy(directory: DirectoryAuthority, leaf: &str, source: &Db, key: &KeyMaterial) -> R<Self> {
        Ok(Self { sealed: SealedSnapshot::from_backup(directory, leaf, source, key)? })
    }
    pub(crate) fn reader(&self, key: &KeyMaterial) -> R<Db> { self.sealed.reader(key) }
    pub(super) fn activate(self) -> R<Arc<SqliteAuthority>> {
        self.sealed.authority.with(|state| { state.sealed=false; Ok(()) })?;
        Ok(self.sealed.authority)
    }
}
#[repr(C)]
struct View { methods:*const Methods, open:*mut OpenFile }
struct OpenFile { file:Arc<PinnedDatabaseFile>, authority:Arc<SqliteAuthority>, readonly:bool, lock:c_int }
static METHODS:Methods=Methods { version:1,close:close,read:read,write:write,truncate:truncate,sync:sync,
    size:size,lock:lock,unlock:unlock,reserved:reserved,control:control,sector:sector,characteristics:characteristics };
fn guarded(f:impl FnOnce()->R<c_int>)->c_int{
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok().and_then(Result::ok).unwrap_or(ERROR)
}
unsafe fn auth<'a>(v:*mut Vfs)->&'a SqliteAuthority {&*(*v).data.cast()}
unsafe fn opened<'a>(v:*mut View)->R<&'a mut OpenFile>{
    if v.is_null()||(*v).open.is_null(){return Err("SQLite file not open".into())}
    let file=&mut *(*v).open;file.authority.verify()?;file.file.verify()?;Ok(file)
}
unsafe extern "C" fn vopen(v:*mut Vfs,name:*const c_char,view:*mut View,flags:c_int,out:*mut c_int)->c_int{
    if view.is_null(){return CANTOPEN}
    (*view).methods=ptr::null();(*view).open=ptr::null_mut();
    // No temp/anonymous, URI, delete-on-close, super-journal or other database.
    if name.is_null()|| flags & (0x8|0x10|0x40)!=0{return CANTOPEN}
    guarded(||{
        let a=auth(v);let suffix=a.suffix(CStr::from_ptr(name))?;
        let expected=if suffix.is_empty(){0x100}else if suffix=="-wal"{0x80000}else{0x800};
        if flags & 0x00ff_ff00 != expected{return Ok(CANTOPEN)}
        a.with(|state|{
            if state.sealed && (flags & 7 != 1 || !suffix.is_empty()) { return Ok(CANTOPEN) }
            let slot=state.files.get_mut(suffix).ok_or("SQLite file not admitted")?;
            let file=slot.file.as_ref().ok_or("deleted SQLite slot cannot be reopened by name")?;
            if Arc::strong_count(file)!=1{return Ok(BUSY)}
            let authority=a.weak.upgrade().ok_or("SQLite authority lifetime unavailable")?;
            (*view).open=Box::into_raw(Box::new(OpenFile{file:Arc::clone(file),authority,readonly:flags&1!=0,lock:0}));
            (*view).methods=&METHODS;if !out.is_null(){*out=flags}
            let event = match suffix { "" => Event::MainViewOpened, "-wal" => Event::WalViewOpened, _ => Event::JournalViewOpened };
            current_resource_event(event, file.trace_id());
            Ok(OK)
        })
    })
}
unsafe extern "C" fn vdelete(v:*mut Vfs,name:*const c_char,_sync:c_int)->c_int{
    if name.is_null(){return ERROR}
    guarded(||{let a=auth(v);let suffix=a.suffix(CStr::from_ptr(name))?;
        if suffix.is_empty(){return Err("live main database deletion denied".into())}
        a.with(|s|{
            if s.sealed { return Ok(READONLY) }
            let slot=s.files.get_mut(suffix).ok_or("unadmitted delete")?;
            if slot.file.as_ref().is_some_and(|file|Arc::strong_count(file)!=1){return Ok(BUSY)}
            if let Some(file)=slot.file.take(){
                let file=Arc::try_unwrap(file).map_err(|_|"SQLite sidecar still open")?;
                let id = file.trace_id();
                if let Err(e)=file.delete(){s.failed=true;current_resource_event(Event::StorageInvalidated,id);return Err(e)}
                current_resource_event(Event::SidecarDeleted, id);
            }
            // Explicitly recreate a new exclusive zero-length object now. If
            // another process wins the name, CREATE fails and authority poisons.
            let leaf=suffix; // original physical leaf is retained below
            let physical=physical_leaf(a,leaf)?;
            match a.directory.database_file(&physical,DatabaseDisposition::CreateNew){
                Ok(file)=>{
                    current_resource_event(if suffix == "-wal" { Event::WalPinned } else { Event::JournalPinned }, file.trace_id());
                    slot.file=Some(Arc::new(file));
                },
                Err(e)=>{s.failed=true;return Err(e)}
            }
            Ok(OK)
        })})
}
// The physical leaf is native-only and stored in the main object's handle name.
// Added below as an explicit authority field rather than accepting VFS paths.
fn physical_leaf(a:&SqliteAuthority,suffix:&str)->R<String>{Ok(format!("{}{suffix}",a.physical))}
unsafe extern "C" fn vaccess(v:*mut Vfs,name:*const c_char,flags:c_int,out:*mut c_int)->c_int{
    if name.is_null()||out.is_null(){return ERROR}*out=0;
    guarded(||{let a=auth(v);let suffix=a.suffix(CStr::from_ptr(name))?;
        if flags!=0{return Err("nonexistence VFS path access denied".into())}
        a.with(|s|{let file=s.files[suffix].file.as_ref().ok_or("SQLite slot missing")?;
            *out=(file.file.metadata().map_err(|_|"SQLite file size unavailable")?.len()!=0) as c_int;Ok(OK)})})
}
unsafe extern "C" fn vfull(v:*mut Vfs,name:*const c_char,n:c_int,out:*mut c_char)->c_int{
    if name.is_null()||out.is_null()||n<=0{return CANTOPEN}
    guarded(||{let a=auth(v);a.verify()?;let name=CStr::from_ptr(name);a.suffix(name)?;
        let bytes=name.to_bytes_with_nul();if bytes.len()>n as usize{return Ok(CANTOPEN)}
        ptr::copy_nonoverlapping(bytes.as_ptr(),out.cast(),bytes.len());Ok(OK)})
}
unsafe extern "C" fn close(v:*mut View)->c_int{guarded(||{
    if !(*v).open.is_null(){
        let view = Box::from_raw((*v).open);
        let id = view.file.trace_id();
        drop(view);
        (*v).open=ptr::null_mut();
        current_resource_event(Event::ViewClosed, id);
    }
    (*v).methods=ptr::null();Ok(OK)})}
unsafe extern "C" fn read(v:*mut View,out:Raw,n:c_int,offset:i64)->c_int{guarded(||{
    if out.is_null()||n<0||offset<0{return Err("invalid SQLite read".into())}
    let f=opened(v)?;let bytes=std::slice::from_raw_parts_mut(out.cast::<u8>(),n as usize);let mut done=0;
    while done<bytes.len(){let count=f.file.file.seek_read(&mut bytes[done..],offset as u64+done as u64).map_err(|_|"bound SQLite read failed")?;
        if count==0{bytes[done..].fill(0);return Ok(10|(2<<8))}done+=count;}
    f.file.verify()?;Ok(OK)})}
unsafe extern "C" fn write(v:*mut View,data:*const c_void,n:c_int,offset:i64)->c_int{guarded(||{
    if data.is_null()||n<0||offset<0{return Err("invalid SQLite write".into())}
    let f=opened(v)?;if f.readonly{return Ok(READONLY)}let bytes=std::slice::from_raw_parts(data.cast::<u8>(),n as usize);let mut done=0;
    while done<bytes.len(){let count=f.file.file.seek_write(&bytes[done..],offset as u64+done as u64).map_err(|_|"bound SQLite write failed")?;
        if count==0{return Err("short SQLite write".into())}done+=count;}f.file.verify()?;Ok(OK)})}
unsafe extern "C" fn truncate(v:*mut View,n:i64)->c_int{guarded(||{let f=opened(v)?;
    if f.readonly{return Ok(READONLY)}if n<0{return Err("negative SQLite truncate".into())}
    f.file.file.set_len(n as u64).map_err(|_|"bound SQLite truncate failed")?;f.file.verify()?;Ok(OK)})}
unsafe extern "C" fn sync(v:*mut View,_flags:c_int)->c_int{guarded(||{let f=opened(v)?;
    f.file.file.sync_all().map_err(|_|"bound SQLite synchronization failed")?;f.file.verify()?;Ok(OK)})}
unsafe extern "C" fn size(v:*mut View,out:*mut i64)->c_int{guarded(||{
    if out.is_null(){return Err("missing SQLite size output".into())}*out=opened(v)?.file.file.metadata().map_err(|_|"bound SQLite metadata failed")?.len() as i64;Ok(OK)})}
unsafe extern "C" fn lock(v:*mut View,level:c_int)->c_int{guarded(||{let f=opened(v)?;
    if !(0..=4).contains(&level){return Err("invalid SQLite lock".into())}f.lock=level;Ok(OK)})}
unsafe extern "C" fn unlock(v:*mut View,level:c_int)->c_int{lock(v,level)}
unsafe extern "C" fn reserved(v:*mut View,out:*mut c_int)->c_int{guarded(||{
    if out.is_null(){return Err("missing SQLite lock output".into())}*out=(opened(v)?.lock>=2) as c_int;Ok(OK)})}
unsafe extern "C" fn control(v:*mut View,op:c_int,arg:Raw)->c_int{guarded(||{
    let f=opened(v)?;if op==1&&!arg.is_null(){*arg.cast::<c_int>()=f.lock;return Ok(OK)}Ok(NOTFOUND)})}
unsafe extern "C" fn sector(_v:*mut View)->c_int{4096}
unsafe extern "C" fn characteristics(_v:*mut View)->c_int{0}
unsafe extern "C" fn dlopen(_v:*mut Vfs,_name:*const c_char)->Raw{ptr::null_mut()}
unsafe extern "C" fn dlerror(_v:*mut Vfs,n:c_int,out:*mut c_char){if n>0&&!out.is_null(){*out=0}}
unsafe extern "C" fn dlsym(_v:*mut Vfs,_h:Raw,_name:*const c_char)->Raw{ptr::null_mut()}
unsafe extern "C" fn dlclose(_v:*mut Vfs,_h:Raw){}
unsafe extern "C" fn randomness(v:*mut Vfs,n:c_int,out:*mut c_char)->c_int{let c=auth(v).clock;((*c).randomness)(c,n,out)}
unsafe extern "C" fn sleep(v:*mut Vfs,n:c_int)->c_int{let c=auth(v).clock;((*c).sleep)(c,n)}
unsafe extern "C" fn time(v:*mut Vfs,out:*mut f64)->c_int{let c=auth(v).clock;((*c).time)(c,out)}
unsafe extern "C" fn last_error(_v:*mut Vfs,n:c_int,out:*mut c_char)->c_int{if n>0&&!out.is_null(){*out=0}ERROR}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{keys::KeyMaterial,sql::Db};
    use std::{fs,fs::OpenOptions,path::{Path,PathBuf},process::Command};
    fn fixture()->PathBuf{
        let workspace=Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let root=workspace.join("phase-8c-profile").join("native-sqlite-authority-fixtures").join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();root
    }
    fn admit(root:&Path,leaf:&str)->Arc<SqliteAuthority>{
        SqliteAuthority::admit(DirectoryAuthority::open_existing(root).unwrap(),leaf,MainAdmission::CreateNew).unwrap()
    }
    fn bytes(a:&SqliteAuthority,suffix:&str)->Vec<u8>{
        a.with(|state|{
            let file=&state.files[suffix].file.as_ref().unwrap().file;
            let mut bytes=vec![0;file.metadata().unwrap().len() as usize];
            let mut done=0;
            while done<bytes.len(){let n=file.seek_read(&mut bytes[done..],done as u64).unwrap();assert_ne!(n,0);done+=n;}
            Ok(bytes)
        }).unwrap()
    }
    #[test]
    fn snapshot_seal_reopens_same_ciphertext_and_denies_every_writable_alias() {
        let root = fixture();
        let directory = || DirectoryAuthority::open_existing(&root).unwrap();
        let key = KeyMaterial::generate().unwrap();
        let source = admit(&root, "partition.sqlite");
        let db = Db::open_authoritative(&source, false, &key).unwrap();
        db.script("PRAGMA journal_mode=WAL; CREATE TABLE notes(id INTEGER); INSERT INTO notes VALUES(17)").unwrap();
        let snapshot = SealedSnapshot::from_backup(directory(), "copy.sqlite", &db, &key).unwrap();
        let digest = *snapshot.digest();
        assert!(Db::open_authoritative(&snapshot.authority, false, &key).is_err());
        let reader = snapshot.reader(&key).unwrap();
        assert_eq!(reader.scalar("SELECT id FROM notes", &[]).unwrap(), "17");
        assert!(reader.script("DELETE FROM notes").is_err());
        drop(snapshot);
        assert!(SealedSnapshot::reopen(directory(), "copy.sqlite", &digest).is_err());
        drop(reader);
        assert!(SealedSnapshot::reopen(directory(), "copy.sqlite", &[0; 32]).is_err());
        let reopened = SealedSnapshot::reopen(directory(), "copy.sqlite", &digest).unwrap();
        assert!(reopened.reader(&KeyMaterial::generate().unwrap()).is_err());
        assert_eq!(reopened.reader(&key).unwrap().scalar("SELECT id FROM notes", &[]).unwrap(), "17");
        drop(reopened);
        fs::write(root.join("copy.sqlite-shm"), b"residual").unwrap();
        assert!(SealedSnapshot::reopen(directory(), "copy.sqlite", &digest).is_err());
        fs::remove_file(root.join("copy.sqlite-shm")).unwrap();
        assert!(SealedSnapshot::reopen(directory(), "copy.sqlite", &digest).is_err());
        assert!(!root.join("copy.sqlite-shm").exists());
        drop(db); drop(source); fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn snapshot_seal_requires_sqlite_quiescence_and_rejects_pending_sidecars() {
        let root = fixture();
        let dir = DirectoryAuthority::open_existing(&root).unwrap();
        let a = SqliteAuthority::admit_files(dir, "copy.sqlite", MainAdmission::CreateNew, true).unwrap();
        let key = KeyMaterial::generate().unwrap();
        let db = Db::open_authoritative(&a, false, &key).unwrap();
        db.script("CREATE TABLE t(v INTEGER)").unwrap();
        assert!(SealedSnapshot::seal(a.clone()).is_err());
        drop(db);
        a.with(|state| {
            let wal = state.files["-wal"].file.as_ref().unwrap();
            wal.file.seek_write(b"pending", 0).unwrap();
            Ok(())
        }).unwrap();
        assert!(SealedSnapshot::seal(a.clone()).is_err());
        drop(a); fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_and_create_new_do_not_adopt_or_reinitialize_main() {
        let root = fixture();
        let open = |mode| SqliteAuthority::admit(DirectoryAuthority::open_existing(&root).unwrap(), "witness.sqlite", mode);
        assert!(open(MainAdmission::Existing).is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        let authority = open(MainAdmission::CreateNew).unwrap();
        let key = KeyMaterial::generate().unwrap();
        let db = Db::open_authoritative(&authority, false, &key).unwrap();
        db.script("CREATE TABLE witness(value); INSERT INTO witness VALUES(7)").unwrap();
        drop(db);
        drop(authority);
        assert!(open(MainAdmission::CreateNew).is_err());
        let existing = open(MainAdmission::Existing).unwrap();
        let db = Db::open_authoritative(&existing, true, &key).unwrap();
        assert_eq!(db.scalar("SELECT value FROM witness", &[]).unwrap(), "7");
        drop(db);
        drop(existing);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn actual_sqlcipher_wal_is_encrypted_and_reopens_under_the_same_native_authority(){
        let root=fixture();let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&authority,false,&key).unwrap();
        assert_eq!(db.scalar("PRAGMA journal_mode=WAL",&[]).unwrap(),"wal");
        db.script("PRAGMA wal_autocheckpoint=0; CREATE TABLE canary(value TEXT); INSERT INTO canary VALUES('unique-protected-canary-saffron');").unwrap();
        assert_eq!(db.scalar("SELECT value FROM canary",&[]).unwrap(),"unique-protected-canary-saffron");
        assert!(!bytes(&authority,"").starts_with(b"SQLite format 3"));
        let wal=bytes(&authority,"-wal");assert!(wal.len()>32);
        assert!(!wal.windows(b"unique-protected-canary-saffron".len()).any(|s|s==b"unique-protected-canary-saffron"));
        assert!(bytes(&authority,"-shm").is_empty(),"exclusive WAL must leave the native SHM sentinel empty");
        assert!(fs::write(root.join("partition.sqlite-shm"),b"substitution").is_err(),"the native sentinel blocks SHM substitution");
        assert!(Db::open_authoritative(&authority,false,&key).is_err(),"same authority cannot open concurrent connections");
        drop(db);
        let db=Db::open_authoritative(&authority,false,&key).unwrap();
        assert_eq!(db.scalar("SELECT value FROM canary",&[]).unwrap(),"unique-protected-canary-saffron");
        drop(db);
        let wrong=KeyMaterial::generate().unwrap();
        assert!(Db::open_authoritative(&authority,false,&wrong).is_err());
        let reopened=Db::open_authoritative(&authority,false,&key).unwrap();
        assert_eq!(reopened.scalar("SELECT count(*) FROM canary",&[]).unwrap(),"1");
        drop(reopened);drop(authority);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn database_and_sidecar_objects_remain_exclusive_through_engine_close_and_reopen(){
        let root=fixture();let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&authority,false,&key).unwrap();
        db.script("PRAGMA journal_mode=WAL; CREATE TABLE t(x); INSERT INTO t VALUES(7);").unwrap();
        for leaf in ["partition.sqlite","partition.sqlite-wal","partition.sqlite-journal"]{
            assert!(fs::rename(root.join(leaf),root.join(format!("{leaf}.moved"))).is_err(),"held file rename {leaf}");
            assert!(fs::remove_file(root.join(leaf)).is_err(),"held file delete {leaf}");
            assert!(OpenOptions::new().write(true).open(root.join(leaf)).is_err(),"held file writer {leaf}");
            assert!(fs::hard_link(root.join(leaf),root.join(format!("{leaf}.alias"))).is_err(),"held file hardlink {leaf}");
        }
        assert!(fs::rename(&root,root.with_extension("moved")).is_err());
        assert!(SqliteAuthority::admit(DirectoryAuthority::open_existing(&root).unwrap(),"partition.sqlite",MainAdmission::Existing).is_err(),"independent authority cannot obtain an already pinned database");
        drop(db);
        assert!(fs::rename(root.join("partition.sqlite"),root.join("replacement")).is_err(),"engine close must not release the authority's main leaf");
        let db=Db::open_authoritative(&authority,false,&key).unwrap();assert_eq!(db.scalar("SELECT x FROM t",&[]).unwrap(),"7");
        drop(db);drop(authority);
        fs::rename(root.join("partition.sqlite"),root.join("replacement")).unwrap(); // real positive control
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn all_vfs_filesystem_callbacks_deny_foreign_paths_shm_temp_and_default_fallback(){
        let root=fixture();let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&authority,false,&key).unwrap();db.script("CREATE TABLE t(x);").unwrap();
        let outside=root.join("not-admitted.sqlite");
        assert!(db.script(&format!("ATTACH '{}' AS foreign_db;",outside.display())).is_err());
        assert!(db.script(&format!("VACUUM INTO '{}';",outside.display())).is_err());assert!(!outside.exists());
        for suffix in ["-shm","-super-journal","-wal:ads","/../foreign","-journal/child"]{
            let name=CString::new(format!("{}{suffix}",authority.logical.to_str().unwrap())).unwrap();
            let mut output=0;let mut view=View{methods:ptr::null(),open:ptr::null_mut()};let mut full=[0i8;256];
            unsafe{
                assert_ne!(vopen(authority.vfs.get(),name.as_ptr(),&mut view,2|4|0x800,&mut output),OK);
                assert!(view.methods.is_null());
                assert_ne!(vaccess(authority.vfs.get(),name.as_ptr(),0,&mut output),OK);assert_eq!(output,0);
                assert_ne!(vdelete(authority.vfs.get(),name.as_ptr(),0),OK);
                assert_ne!(vfull(authority.vfs.get(),name.as_ptr(),256,full.as_mut_ptr()),OK);
            }
        }
        let mut view=View{methods:ptr::null(),open:ptr::null_mut()};
        assert_ne!(unsafe{vopen(authority.vfs.get(),ptr::null(),&mut view,2|4|0x200,ptr::null_mut())},OK);
        assert_eq!(db.scalar("SELECT count(*) FROM t",&[]).unwrap(),"0");
        drop(db);drop(authority);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn keyed_backup_and_readonly_reopen_keep_both_database_objects_bound(){
        let root=fixture();let source=admit(&root,"source.sqlite");let snapshot=admit(&root,"snapshot.sqlite");let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&source,false,&key).unwrap();db.script("PRAGMA journal_mode=WAL;CREATE TABLE t(x); INSERT INTO t VALUES('snapshot-canary');").unwrap();
        let out=Db::open_authoritative(&snapshot,false,&key).unwrap();db.backup_to(&out).unwrap();drop(out);
        let read=Db::open_authoritative(&snapshot,true,&key).unwrap();
        assert_eq!(read.scalar("SELECT x FROM t",&[]).unwrap(),"snapshot-canary");
        assert!(read.script("INSERT INTO t VALUES('unauthorized')").is_err());
        assert!(!bytes(&snapshot,"").windows(15).any(|v|v==b"snapshot-canary"));
        drop(read);drop(db);drop(snapshot);drop(source);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn initial_admission_rejects_real_hardlinks_and_junctions(){
        let root=fixture();fs::write(root.join("hard.sqlite"),b"synthetic").unwrap();
        fs::hard_link(root.join("hard.sqlite"),root.join("alias.sqlite")).unwrap();
        assert!(SqliteAuthority::admit(DirectoryAuthority::open_existing(&root).unwrap(),"hard.sqlite",MainAdmission::Existing).is_err());
        let target=root.join("target");let junction=root.join("junction");fs::create_dir(&target).unwrap();
        assert!(Command::new("cmd.exe").args(["/C","mklink","/J"]).arg(&junction).arg(&target).output().unwrap().status.success());
        assert!(DirectoryAuthority::open_existing(&junction).is_err());
        fs::remove_dir(junction).unwrap();fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn concurrent_replacement_attempts_cannot_redirect_real_encrypted_wal_commits(){
        use std::sync::{Barrier,atomic::{AtomicBool,Ordering}};
        let root=fixture();let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&authority,false,&key).unwrap();
        db.script("PRAGMA journal_mode=WAL; CREATE TABLE t(x INTEGER);").unwrap();
        let start=Arc::new(Barrier::new(2));let done=Arc::new(AtomicBool::new(false));
        let thread_start=Arc::clone(&start);let thread_done=Arc::clone(&done);let thread_root=root.clone();
        let attacker=std::thread::spawn(move||{
            thread_start.wait();let mut attempts=0;
            while !thread_done.load(Ordering::Acquire)||attempts<32 {
                for leaf in ["partition.sqlite","partition.sqlite-wal"] {
                    assert!(fs::rename(thread_root.join(leaf),thread_root.join(format!("{leaf}.substituted"))).is_err());
                    assert!(fs::remove_file(thread_root.join(leaf)).is_err());
                    assert!(OpenOptions::new().write(true).open(thread_root.join(leaf)).is_err());
                }
                assert!(fs::rename(&thread_root,thread_root.with_extension("substituted")).is_err());
                attempts+=1;std::thread::yield_now();
            }
            attempts
        });
        start.wait();
        for number in 0..24{db.script(&format!("INSERT INTO t VALUES({number});")).unwrap();}
        drop(db);
        let reopened=Db::open_authoritative(&authority,false,&key).unwrap();
        assert_eq!(reopened.scalar("SELECT count(*) FROM t",&[]).unwrap(),"24");
        done.store(true,Ordering::Release);assert!(attacker.join().unwrap()>=32);
        drop(reopened);drop(authority);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn real_process_crash_recovers_committed_encrypted_wal_without_default_vfs(){
        const CHILD:&str="LU_SQLITE_AUTHORITY_CRASH_CHILD";
        const OWNER:&str="local-profile/67be24cf-01bc-419a-bac2-8016cde5ecac";
        let workspace=Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let base=workspace.join("phase-8c-profile").join("native-sqlite-crash-fixtures").join("phase-8b-profile").join("data");
        if let Some(id)=std::env::var_os(CHILD){
            let id=id.to_str().unwrap();assert!(uuid::Uuid::parse_str(id).is_ok_and(|u|u.to_string()==id));
            let root=base.join(id);assert!(root.is_dir());
            std::env::set_var("LU_PILOT_TEST_ROOT",&base);
            let key=crate::keys::open_or_create(&root,OWNER).unwrap();
            let authority=admit(&root,"crash.sqlite");let db=Db::open_authoritative(&authority,false,&key).unwrap();
            db.script("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA wal_autocheckpoint=0; CREATE TABLE committed(x); INSERT INTO committed VALUES('durable-before-crash');").unwrap();
            assert!(bytes(&authority,"-wal").len()>32);
            println!("ENCRYPTED_WAL_COMMIT_COMPLETE_BEFORE_PROCESS_EXIT");
            // Kernel tears down handles without running SQLite/Db Drop. This
            // is an intentional test child exit, not a Sandbox/LU termination.
            std::process::exit(73);
        }
        let id=uuid::Uuid::new_v4().to_string();let root=base.join(&id);fs::create_dir_all(&root).unwrap();
        let previous=std::env::var_os("LU_PILOT_TEST_ROOT");std::env::set_var("LU_PILOT_TEST_ROOT",&base);
        let key=crate::keys::open_or_create(&root,OWNER).unwrap();
        match previous {Some(value)=>std::env::set_var("LU_PILOT_TEST_ROOT",value),None=>std::env::remove_var("LU_PILOT_TEST_ROOT")}
        let result=Command::new(std::env::current_exe().unwrap()).args(["--exact",
            "production_runtime::sqlite_authority::tests::real_process_crash_recovers_committed_encrypted_wal_without_default_vfs","--nocapture"])
            .env(CHILD,&id).output().unwrap();
        assert_eq!(result.status.code(),Some(73),"crash child did not reach committed state: {} {}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
        assert!(String::from_utf8_lossy(&result.stdout).contains("ENCRYPTED_WAL_COMMIT_COMPLETE_BEFORE_PROCESS_EXIT"));
        assert!(fs::metadata(root.join("crash.sqlite-wal")).unwrap().len()>32);
        let authority=SqliteAuthority::admit(DirectoryAuthority::open_existing(&root).unwrap(),"crash.sqlite",MainAdmission::Existing).unwrap();let recovered=Db::open_authoritative(&authority,false,&key).unwrap();
        assert_eq!(recovered.scalar("SELECT x FROM committed",&[]).unwrap(),"durable-before-crash");
        assert_eq!(recovered.scalar("PRAGMA integrity_check",&[]).unwrap(),"ok");
        drop(recovered);drop(authority);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn uri_vfs_overrides_cannot_attach_vacuum_or_export_through_the_default_vfs(){
        let root=fixture();let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&authority,false,&key).unwrap();db.script("CREATE TABLE t(x);INSERT INTO t VALUES('protected-uri-canary');").unwrap();
        let foreign=root.join("outside.sqlite");let uri=format!("file:{}?vfs=win32",foreign.display().to_string().replace('\\',"/"));
        for sql in [format!("ATTACH '{uri}' AS leak KEY '';"),format!("ATTACH '{uri}&mode=rwc' AS leak;"),
            format!("VACUUM INTO '{uri}';"),"ATTACH 'file:unadmitted?mode=memory&cache=shared&vfs=memdb' AS leak KEY '';".into(),
            "ATTACH ':memory:' AS leak KEY '';".into(),"DETACH main;".into(),"PRAGMA locking_mode=NORMAL;".into(),
            "PRAGMA temp_store=FILE;".into(),"PRAGMA journal_mode=OFF;".into(),"SELECT load_extension('not-admitted');".into()] {
            assert!(db.script(&sql).is_err(),"URI or unsafe operation must deny: {sql}");
            assert!(!foreign.exists(),"no fallback VFS may create a foreign file");
        }
        assert_eq!(db.scalar("SELECT x FROM t",&[]).unwrap(),"protected-uri-canary");
        assert_eq!(db.rows("PRAGMA database_list",&[]).unwrap().len(),1);
        drop(db);drop(authority);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn deferred_connection_close_retains_registration_and_native_objects_until_the_last_statement(){
        let root=fixture();let authority=admit(&root,"partition.sqlite");let weak=Arc::downgrade(&authority);let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&authority,false,&key).unwrap();
        db.script("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE closing(x); INSERT INTO closing VALUES(1); CREATE TEMP TABLE scratch(x);").unwrap();
        assert!(bytes(&authority,"-wal").len()>32,"deferred close must exercise real encrypted WAL cleanup");
        let pending=unsafe{crate::sql::hold_native_statement(&db)};
        drop(db);drop(authority);
        assert!(weak.upgrade().is_some(),"unfinalized native statement must retain the complete VFS authority");
        assert!(fs::rename(root.join("partition.sqlite"),root.join("swapped.sqlite")).is_err());
        unsafe{crate::sql::finish_native_statement(pending)};
        assert!(weak.upgrade().is_none(),"the last native statement must release authority after deferred close");
        fs::rename(root.join("partition.sqlite"),root.join("swapped.sqlite")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn diagnostic_pragmas_cannot_open_unadmitted_files_or_leak_plaintext_sql(){
        const CHILD:&str="LU_SQLITE_DIAGNOSTIC_CONTROL_CHILD";
        const CANARY:&str="synthetic-diagnostic-plaintext-canary";
        let workspace=Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let base=workspace.join("phase-8c-profile").join("native-sqlite-authority-fixtures");
        if let Some(id)=std::env::var_os(CHILD){
            let id=id.to_str().unwrap();assert!(uuid::Uuid::parse_str(id).is_ok_and(|u|u.to_string()==id));
            let root=base.join(id);assert!(root.is_dir());let key=KeyMaterial::generate().unwrap();
            // Real positive control on the unchanged legacy connection proves
            // these exact linked SQLCipher diagnostics are compiled and active.
            // A test child ensures C stdio buffers flush without retaining a
            // global logger or a leaked profile FILE in the parent test process.
            let legacy=Db::open_keyed(&root.join("legacy.sqlite"),false,&key).unwrap();
            legacy.script(&format!("PRAGMA cipher_profile='{}'; SELECT '{CANARY}'; PRAGMA cipher_profile=off; PRAGMA cipher_log_level=DEBUG; PRAGMA cipher_log='{}'; PRAGMA cipher_log=off;",
                root.join("legacy-profile.log").display(),root.join("legacy-diagnostic.log").display())).unwrap();
            println!("LEGACY_DIAGNOSTIC_FILE_CONTROL_COMPLETE");std::process::exit(0);
        }
        let root=fixture();let outside=fixture();let id=outside.file_name().unwrap();
        let control=Command::new(std::env::current_exe().unwrap()).args(["--exact",
            "production_runtime::sqlite_authority::tests::diagnostic_pragmas_cannot_open_unadmitted_files_or_leak_plaintext_sql","--nocapture"])
            .env(CHILD,id).output().unwrap();
        assert!(control.status.success(),"legacy diagnostic control failed: {} {}",String::from_utf8_lossy(&control.stdout),String::from_utf8_lossy(&control.stderr));
        assert!(String::from_utf8_lossy(&control.stdout).contains("LEGACY_DIAGNOSTIC_FILE_CONTROL_COMPLETE"));
        assert!(fs::read_to_string(outside.join("legacy-profile.log")).unwrap().contains(CANARY),"compiled profile must emit real plaintext SQL on the legacy positive control");
        assert!(!fs::read(outside.join("legacy-diagnostic.log")).unwrap().is_empty(),"compiled global logger must write on the legacy positive control");
        let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&authority,false,&key).unwrap();
        let profile=outside.join("denied-profile.log");let log=outside.join("denied-diagnostic.log");
        for sql in [format!("PRAGMA cipher_profile='{}'; SELECT '{CANARY}';",profile.display()),
            format!("PRAGMA main.CIPHER_PROFILE('{}');",profile.display()),
            format!("PRAGMA cipher_log='{}';",log.display()),format!("PRAGMA main.CIPHER_LOG('{}');",log.display()),
            "PRAGMA cipher_log_level=TRACE;".into(),"PRAGMA cipher_log_source=ANY;".into(),
            "PRAGMA cipher_log_level;".into(),"PRAGMA cipher_log_source;".into(),
            "PRAGMA cipher_default_plaintext_header_size=32;".into(),"PRAGMA cipher_use_hmac=OFF;".into(),
            "PRAGMA writable_schema=ON;".into(),"PRAGMA unknown_future_pragma='unadmitted';".into()] {
            assert!(db.prepare(&sql).is_err(),"unsafe pragma must fail during native preparation: {sql}");
            assert!(db.script(&sql).is_err(),"unsafe pragma must fail through native exec: {sql}");
            assert!(!profile.exists() && !log.exists(),"diagnostic paths must never be opened outside admitted objects");
        }
        db.script("PRAGMA cipher_memory_security=ON; PRAGMA cipher_plaintext_header_size=0; PRAGMA locking_mode=EXCLUSIVE; PRAGMA temp_store=MEMORY; PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON; PRAGMA busy_timeout=2000; PRAGMA synchronous=FULL; PRAGMA wal_autocheckpoint=0; PRAGMA journal_mode=WAL; CREATE TABLE t(x); INSERT INTO t VALUES(7);").unwrap();
        assert_eq!(db.scalar("SELECT x FROM t",&[]).unwrap(),"7");assert_eq!(db.scalar("PRAGMA integrity_check",&[]).unwrap(),"ok");
        assert!(db.rows("PRAGMA foreign_key_check",&[]).unwrap().is_empty());
        assert_eq!(db.rows("PRAGMA table_info(t)",&[]).unwrap().len(),1);
        assert_eq!(db.scalar("PRAGMA cipher_provider",&[]).unwrap(),"openssl");
        let databases=db.rows("PRAGMA database_list",&[]).unwrap();
        assert_eq!(databases.iter().filter(|row|row[1]=="main").count(),1);
        assert!(databases.iter().all(|row|row[1]=="main" || (row[1]=="temp" && row[2].is_empty())),"metadata may open only the in-memory TEMP database");
        assert!(!bytes(&authority,"").windows(CANARY.len()).any(|s|s==CANARY.as_bytes()));
        assert!(!bytes(&authority,"-wal").windows(CANARY.len()).any(|s|s==CANARY.as_bytes()));
        drop(db);drop(authority);fs::remove_dir_all(root).unwrap();fs::remove_dir_all(outside).unwrap();
    }
    #[test]
    fn terminal_authority_invalidation_denies_cached_queries_and_every_live_io_callback(){
        let root=fixture();let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
        let db=Db::open_authoritative(&authority,false,&key).unwrap();db.script("CREATE TABLE t(x);INSERT INTO t VALUES('cached-secret');").unwrap();
        assert_eq!(db.hot_rows("SELECT x FROM t",&[]).unwrap(),vec![vec!["cached-secret"]]);
        let mut view=View{methods:ptr::null(),open:ptr::null_mut()};let name=CString::new(format!("{}-wal",authority.logical.to_str().unwrap())).unwrap();
        assert_eq!(unsafe{vopen(authority.vfs.get(),name.as_ptr(),&mut view,2|4|0x80000,ptr::null_mut())},OK);
        // Deterministic native fault injection, never a shipping override: a
        // prior observed object failure permanently invalidates this authority.
        authority.state.lock().unwrap().failed=true;
        assert!(db.hot_rows("SELECT x FROM t",&[]).is_err(),"cached statements must not evade authority invalidation");
        assert!(db.scalar("SELECT x FROM t",&[]).is_err());assert!(db.script("INSERT INTO t VALUES('late');").is_err());
        let mut byte=0u8;let mut size_out=0;let mut lock_out=0;
        unsafe {
            assert_ne!(read(&mut view,(&mut byte as *mut u8).cast(),1,0),OK);
            assert_ne!(write(&mut view,(&byte as *const u8).cast(),1,0),OK);
            assert_ne!(truncate(&mut view,0),OK);assert_ne!(sync(&mut view,0),OK);
            assert_ne!(size(&mut view,&mut size_out),OK);assert_ne!(lock(&mut view,1),OK);
            assert_ne!(unlock(&mut view,0),OK);assert_ne!(reserved(&mut view,&mut lock_out),OK);
            assert_ne!(control(&mut view,1,(&mut lock_out as *mut c_int).cast()),OK);
            assert_eq!(close(&mut view),OK,"close must release resources even on terminal authority failure");
        }
        drop(db);drop(authority);fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn preparation_rechecks_terminal_authority_on_success_and_compile_error(){
        use crate::sql::prepare_fault::{self,Point};
        for (point,sql) in [(Point::BeforePrepare,"SELECT 1"),(Point::AfterPrepare,"SELECT 1"),
            (Point::AfterPrepare,"SELECT FROM"),(Point::ReadAuthorizer,"SELECT 1")] {
            let root=fixture();let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
            let db=Db::open_authoritative(&authority,false,&key).unwrap();
            assert_eq!(db.scalar("SELECT 1",&[]).unwrap(),"1");
            let failed=Arc::clone(&authority);
            let fired=std::rc::Rc::new(std::cell::Cell::new(false));let observed=fired.clone();
            let pending=prepare_fault::once(point,move||{
                failed.state.lock().unwrap().failed=true;observed.set(true);
            });
            match db.prepare(sql) {
                Err(error)=>assert_eq!(error,"bound SQLite authority invalidated"),
                Ok(_)=>panic!("a prepared statement escaped terminal authority failure"),
            }
            assert!(fired.get(),"the selected native compilation boundary must have executed");
            drop(pending);
            assert!(db.scalar("SELECT 1",&[]).is_err());
            drop(db);drop(authority);
            // Partial or rejected statements must not leave a zombie native
            // connection retaining the directory or encrypted file objects.
            fs::remove_dir_all(root).unwrap();
        }
    }
    #[test]
    fn automatic_reprepare_and_script_callbacks_cannot_publish_after_poison(){
        use crate::sql::prepare_fault::{self,Point};
        for script in [false,true] {
            let root=fixture();let authority=admit(&root,"partition.sqlite");let key=KeyMaterial::generate().unwrap();
            let db=Db::open_authoritative(&authority,false,&key).unwrap();
            db.script("CREATE TABLE t(x);INSERT INTO t VALUES('held-row');").unwrap();
            assert_eq!(db.hot_rows("SELECT x FROM t",&[]).unwrap(),vec![vec!["held-row"]]);
            db.script("ALTER TABLE t ADD COLUMN y;").unwrap();
            assert_eq!(db.hot_rows("SELECT x FROM t",&[]).unwrap(),vec![vec!["held-row"]],"healthy cached statement must automatically recompile");
            db.script("ALTER TABLE t ADD COLUMN z;").unwrap();
            let failed=Arc::clone(&authority);
            let fired=std::rc::Rc::new(std::cell::Cell::new(false));let observed=fired.clone();
            let pending=prepare_fault::once(Point::ReadAuthorizer,move||{
                failed.state.lock().unwrap().failed=true;observed.set(true);
            });
            if script {
                assert!(db.script("SELECT x FROM t;INSERT INTO t VALUES('late-row',NULL,NULL);").is_err());
            } else {
                assert!(db.hot_rows("SELECT x FROM t",&[]).is_err(),"auto-reprepare must deny a terminal authority");
            }
            assert!(fired.get(),"the native authorizer must run during exec or auto-reprepare");
            drop(pending);
            assert!(db.hot_rows("SELECT x FROM t",&[]).is_err());
            drop(db);drop(authority);
            let reopened=SqliteAuthority::admit(DirectoryAuthority::open_existing(&root).unwrap(),"partition.sqlite",MainAdmission::Existing).unwrap();
            let db=Db::open_authoritative(&reopened,true,&key).unwrap();
            assert_eq!(db.scalar("SELECT count(*) FROM t",&[]).unwrap(),"1","denied multi-statement execution cannot publish a later write");
            drop(db);drop(reopened);fs::remove_dir_all(root).unwrap();
        }
    }
    #[test]
    fn keyed_backup_cannot_cross_between_bound_and_default_vfs_connections_in_either_direction(){
        let root=fixture();let authority=admit(&root,"bound.sqlite");let key=KeyMaterial::generate().unwrap();
        let bound=Db::open_authoritative(&authority,false,&key).unwrap();
        bound.script("CREATE TABLE bound_canary(value);INSERT INTO bound_canary VALUES('must-not-cross-authority');").unwrap();
        let legacy_a=Db::open_keyed(&root.join("legacy-a.sqlite"),false,&key).unwrap();
        let legacy_b=Db::open_keyed(&root.join("legacy-b.sqlite"),false,&key).unwrap();
        legacy_a.script("CREATE TABLE legacy_canary(value);INSERT INTO legacy_canary VALUES('legacy-copy-control');").unwrap();
        assert!(bound.backup_to(&legacy_a).is_err());
        assert!(legacy_a.backup_to(&bound).is_err());
        assert_eq!(bound.scalar("SELECT value FROM bound_canary",&[]).unwrap(),"must-not-cross-authority");
        assert_eq!(legacy_a.scalar("SELECT count(*) FROM sqlite_schema WHERE name='bound_canary'",&[]).unwrap(),"0");
        legacy_a.backup_to(&legacy_b).unwrap();
        assert_eq!(legacy_b.scalar("SELECT value FROM legacy_canary",&[]).unwrap(),"legacy-copy-control");
        drop(legacy_b);drop(legacy_a);drop(bound);drop(authority);fs::remove_dir_all(root).unwrap();
    }
}
