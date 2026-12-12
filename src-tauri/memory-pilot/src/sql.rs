//! Owning SQLite C ABI wrapper. Protected opens require the statically linked
//! SQLCipher build and binary keying before any schema read. No runtime DLL choice.
//! The encrypted feature binds only the isolated SQLCipher symbol namespace;
//! the application's independent Windows SQLite journal keeps its SDK ABI.
use std::{
    ffi::{c_char, c_int, c_void, CString},
    path::Path, ptr,
};
type Raw = *mut c_void;
#[cfg_attr(not(feature="encrypted-storage"),link(name="winsqlite3"))]
extern "C" {
    #[cfg(feature="encrypted-storage")]
    #[link_name="lu_phase8b_cipher_sqlite3_close_v2"]
    fn sqlite3_close_v2(db:Raw)->c_int;
    #[cfg(feature="encrypted-storage")]
    #[link_name="lu_phase8b_cipher_sqlite3_limit"]
    fn sqlite3_limit(db:Raw,category:c_int,value:c_int)->c_int;
    #[cfg(feature="encrypted-storage")]
    #[link_name="lu_phase8b_cipher_sqlite3_set_authorizer"]
    fn sqlite3_set_authorizer(db:Raw,callback:Option<unsafe extern "C" fn(Raw,c_int,*const c_char,*const c_char,*const c_char,*const c_char)->c_int>,context:Raw)->c_int;
    #[cfg(feature="encrypted-storage")]
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_key")]
    fn sqlite3_key(db: Raw, key: *const c_void, len: c_int) -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_threadsafe")]
    fn sqlite3_threadsafe() -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_progress_handler")]
    fn sqlite3_progress_handler(db:Raw,n:c_int,callback:Option<unsafe extern "C" fn(Raw)->c_int>,context:Raw);
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_total_changes64")]
    fn sqlite3_total_changes64(db: Raw)
    -> i64;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_open_v2")]
    fn sqlite3_open_v2(path: *const c_char, out: *mut Raw, flags: c_int,
    vfs: *const c_char)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_close")]
    fn sqlite3_close(db: Raw)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_exec")]
    fn sqlite3_exec(db: Raw, sql: *const c_char, callback: Raw, arg: Raw,
    msg: Raw)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_prepare_v2")]
    fn sqlite3_prepare_v2(db: Raw, sql: *const c_char, n: c_int,
    out: *mut Raw, tail: *mut *const c_char)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_bind_text")]
    fn sqlite3_bind_text(stmt: Raw, i: c_int, text: *const c_char, n: c_int,
    dtor: Option<unsafe extern "C" fn(*mut c_void)>)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_step")]
    fn sqlite3_step(stmt: Raw)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_finalize")]
    fn sqlite3_finalize(stmt: Raw)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_column_text")]
    fn sqlite3_column_text(stmt: Raw, i: c_int)
    -> *const u8;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_column_bytes")]
    fn sqlite3_column_bytes(stmt: Raw, i: c_int)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_column_count")]
    fn sqlite3_column_count(stmt: Raw)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_column_type")]
    fn sqlite3_column_type(stmt: Raw, i: c_int)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_reset")]
    fn sqlite3_reset(stmt: Raw)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_clear_bindings")]
    fn sqlite3_clear_bindings(stmt: Raw)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_backup_init")]
    fn sqlite3_backup_init(dst: Raw, name: *const c_char, src: Raw,
    srcname: *const c_char)
    -> Raw;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_backup_step")]
    fn sqlite3_backup_step(backup: Raw, pages: c_int)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_backup_finish")]
    fn sqlite3_backup_finish(backup: Raw)
    -> c_int;
    #[cfg_attr(feature="encrypted-storage",link_name="lu_phase8b_cipher_sqlite3_libversion")]
    fn sqlite3_libversion()
    -> *const c_char;
}
pub type R<T> = Result<T, String>;
// Deterministic fault points are compiled only into the synthetic native test
// binary. A one-shot event can deny authority; it never issues a grant.
#[cfg(all(test,feature="encrypted-storage"))]
pub(crate) mod prepare_fault {
    #[derive(Clone,Copy,PartialEq,Eq)]
    pub(crate) enum Point { BeforePrepare, AfterPrepare, ReadAuthorizer }
    type Event = (Point, Box<dyn FnOnce()>);
    thread_local! {
        static EVENT: std::cell::RefCell<Option<Event>> = const { std::cell::RefCell::new(None) };
    }
    pub(crate) struct Pending;
    impl Drop for Pending {
        fn drop(&mut self) { EVENT.with(|event| { event.borrow_mut().take(); }); }
    }
    pub(crate) fn once(point:Point, action:impl FnOnce()+'static)->Pending {
        EVENT.with(|event| {
            assert!(event.borrow().is_none(), "one native prepare event per test thread");
            *event.borrow_mut()=Some((point,Box::new(action)));
        });
        Pending
    }
    pub(super) fn checkpoint(point:Point) {
        let action=EVENT.with(|event| {
            let mut event=event.borrow_mut();
            if event.as_ref().is_some_and(|(expected,_)| *expected==point) { event.take().map(|(_,action)|action) } else { None }
        });
        if let Some(action)=action { action(); }
    }
}
fn ok(code: i32) -> R<()> {
    if code == 0 { Ok(()) } else { Err(format!("SQLite status {code}")) }
}
fn cstr(s: &str) -> R<CString> {
    CString::new(s).map_err(|_| "invalid NUL".into())
}
pub fn version() -> String {
    unsafe {
        std::ffi::CStr::from_ptr(sqlite3_libversion()).to_string_lossy().into_owned()
    }
}
pub struct Db {
    raw: Raw,
    cached: std::cell::RefCell<Option<(&'static str, Raw)>>,
    encrypted: bool,
    _file_pin:Option<std::fs::File>,
    #[cfg(feature="encrypted-storage")]
    _authority:Option<std::sync::Arc<crate::production_runtime::sqlite_authority::SqliteAuthority>>,
    #[cfg(feature="encrypted-storage")]
    connection_id: u64,
}
fn pin_protected_file(path:&Path,readonly:bool)->R<std::fs::File>{
    use std::os::windows::{fs::OpenOptionsExt,io::AsRawHandle};
    crate::repository::safe(path)?;
    let file=std::fs::OpenOptions::new().read(true).write(!readonly).create(!readonly)
        .share_mode(3).custom_flags(0x00200000).open(path).map_err(|_|"protected file unavailable")?;
    #[repr(C)]struct Info{attrs:u32,times:[u32;6],volume:u32,size:[u32;2],links:u32,index:[u32;2]}
    #[link(name="kernel32")]extern "system"{fn GetFileInformationByHandle(h:Raw,i:*mut Info)->i32;fn GetFinalPathNameByHandleW(h:Raw,p:*mut u16,n:u32,f:u32)->u32;}
    let mut i=Info{attrs:0,times:[0;6],volume:0,size:[0;2],links:0,index:[0;2]};let mut p=vec![0u16;32768];
    if unsafe{GetFileInformationByHandle(file.as_raw_handle(),&mut i)}==0 || i.links!=1 || i.attrs&(0x400|0x10)!=0{return Err("indirect protected file denied".into())}
    let n=unsafe{GetFinalPathNameByHandleW(file.as_raw_handle(),p.as_mut_ptr(),p.len() as u32,0)} as usize;
    if n==0 || n>=p.len() || String::from_utf16_lossy(&p[..n])!=format!(r"\\?\{}",path.display()){return Err("protected file containment failed".into())}
    // Retained until after sqlite3_close: a checked main/snapshot path cannot
    // be renamed or replaced between verification and SQLite access.
    Ok(file)
}
// A connection has a single owner and is only accessed under the repository writer lock.
unsafe impl Send for Db {}
impl Drop for Db {
    fn drop(&mut self) {
        unsafe {
            if let Some((_, stmt)) = self.cached.get_mut().take() {
                sqlite3_finalize(stmt);
            }
            #[cfg(feature="encrypted-storage")]
            if self._authority.is_some(){
                // Zombie/deferred close retains outstanding native statements.
                // Every open VFS view independently retains the full authority
                // until the engine actually closes its last backing object.
                use crate::diagnostics::{current_resource_event, Event};
                let status = sqlite3_close_v2(self.raw);
                current_resource_event(if status == 0 { Event::ConnectionCloseAccepted } else { Event::ConnectionCloseDenied }, self.connection_id);
            } else {sqlite3_close(self.raw);}
            #[cfg(not(feature="encrypted-storage"))]
            sqlite3_close(self.raw);
        }
    }
}
pub type Rows = Vec<Vec<String>>;
impl Db {
    #[cfg(feature="encrypted-storage")]
    pub(crate) fn trace_id(&self) -> u64 { self.connection_id }

    pub fn open(path: &Path, readonly: bool) -> R<Self> {
        Self::open_inner(path,readonly,None)
    }
    pub(crate) fn open_keyed(path:&Path, readonly:bool, key:&crate::keys::KeyMaterial)->R<Self>{
        #[cfg(not(feature="encrypted-storage"))]
        {let _=(path,readonly,key);Err("encrypted backend unavailable".into())}
        #[cfg(feature="encrypted-storage")]
        {Self::open_inner(path,readonly,Some(key))}
    }
    fn open_inner(path:&Path, readonly:bool, key:Option<&crate::keys::KeyMaterial>)->R<Self>{
        let pin=if key.is_some(){Some(pin_protected_file(path,readonly)?)}else{None};
        let name = cstr(path.to_str().ok_or("invalid path")?)?;
        Self::open_named(&name,readonly,key,pin,
            #[cfg(feature="encrypted-storage")] None)
    }
    /// A separate native object-bound opener. Existing synthetic repository
    /// paths are intentionally unchanged; no production admission is implied.
    #[cfg(feature="encrypted-storage")]
    pub(crate) fn open_authoritative(authority:&std::sync::Arc<crate::production_runtime::sqlite_authority::SqliteAuthority>,
        readonly:bool,key:&crate::keys::KeyMaterial)->R<Self>{
        Self::open_named(authority.logical_name(),readonly,Some(key),None,Some(std::sync::Arc::clone(authority)))
    }
    fn open_named(name:&std::ffi::CStr,readonly:bool,key:Option<&crate::keys::KeyMaterial>,pin:Option<std::fs::File>,
        #[cfg(feature="encrypted-storage")] authority:Option<std::sync::Arc<crate::production_runtime::sqlite_authority::SqliteAuthority>>)->R<Self>{
        let vfs = {
            #[cfg(feature="encrypted-storage")]
            { authority.as_ref().map_or(ptr::null(),|a|a.name().as_ptr()) }
            #[cfg(not(feature="encrypted-storage"))]
            { ptr::null() }
        };
        let mut raw = ptr::null_mut();
        let status =
            unsafe {
                sqlite3_open_v2(name.as_ptr(), &mut raw,
                    if readonly { 1 } else { 2 | 4 }, vfs)
            };
        if raw.is_null() { return Err("cannot open SQLite".into()) }
        let db = Self { raw, cached: Default::default(), encrypted:key.is_some(), _file_pin:pin,
            #[cfg(feature="encrypted-storage")] connection_id: if authority.is_some() { crate::diagnostics::next_resource_id() } else { 0 },
            #[cfg(feature="encrypted-storage")] _authority:authority };
        ok(status)?;
        #[cfg(feature="encrypted-storage")]
        if db._authority.is_some(){
            let authority=db._authority.as_ref().unwrap();
            authority.verify()?;
            // URI vfs= is resolved by SQLite BEFORE our xOpen. Native parser
            // authorization and a connection limit therefore reject ATTACH
            // (including VACUUM INTO's internal ATTACH), not just foreign xOpen.
            unsafe {sqlite3_limit(db.raw,7,0);}
            ok(unsafe {sqlite3_set_authorizer(db.raw,Some(bound_authorizer),
                std::sync::Arc::as_ptr(authority).cast_mut().cast())})?;
            // This VFS pins every database exclusively. SQLite's exclusive WAL
            // mode keeps the index in heap memory; no disk SHM fallback exists.
            db.script("PRAGMA locking_mode=EXCLUSIVE;")?;
        }
        if let Some(key)=key {
            #[cfg(not(feature="encrypted-storage"))]
            {let _=key; return Err("encrypted backend unavailable".into())}
            #[cfg(feature="encrypted-storage")]
            {
                // This binary C API call is deliberately never SQL or a logged command.
                ok(unsafe{sqlite3_key(db.raw,key.bytes().as_ptr().cast(),key.bytes().len() as c_int)})?;
                let cipher=db.scalar("PRAGMA cipher_version",&[])?;
                let provider=db.scalar("PRAGMA cipher_provider",&[])?;
                let crypto=db.scalar("PRAGMA cipher_provider_version",&[])?;
                if !cipher.starts_with("4.20.0") || provider!="openssl" || !crypto.starts_with("OpenSSL 3.5.10 ")
                    || version()!="3.54.1" || unsafe{sqlite3_threadsafe()}!=1 {
                    return Err("protected backend identity mismatch".into());
                }
                // PRAGMA key success is insufficient. An actual read validates the key/HMAC.
                db.scalar("SELECT count(*) FROM sqlite_schema",&[]).map_err(|_|"protected database key or integrity rejected")?;
                db.script("PRAGMA cipher_memory_security=ON; PRAGMA cipher_plaintext_header_size=0;")?;
            }
        }
        db.script("PRAGMA foreign_keys=ON; PRAGMA busy_timeout=2000; PRAGMA temp_store=MEMORY; PRAGMA secure_delete=ON;")?;
        #[cfg(feature="encrypted-storage")]
        if db._authority.is_some() {
            crate::diagnostics::current_resource_event(crate::diagnostics::Event::ConnectionReady, db.connection_id);
        }
        Ok(db)
    }
    pub fn script(&self, sql: &str) -> R<()> {
        self.verify_authority()?;
        let sql = cstr(sql)?;
        let result=unsafe {
            ok(sqlite3_exec(self.raw, sql.as_ptr(), ptr::null_mut(),
                    ptr::null_mut(), ptr::null_mut()))
        };
        self.verify_authority()?;result
    }
    // SQLite calls synchronously on the owning worker. Remove the borrowed context on every exit.
    pub fn interruptible<T,F:Fn()->bool>(&self, cancelled:F, work:impl FnOnce()->R<T>)->R<T>{
        unsafe extern "C" fn check<F:Fn()->bool>(ptr:Raw)->c_int{
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (&*ptr.cast::<F>())())).unwrap_or(true) as c_int
        }
        struct Reset(Raw);
        impl Drop for Reset{fn drop(&mut self){unsafe{sqlite3_progress_handler(self.0,0,None,ptr::null_mut())}}}
        if cancelled(){return Err("search cancelled".into())}
        unsafe{sqlite3_progress_handler(self.raw,256,Some(check::<F>),(&cancelled as *const F).cast_mut().cast())}
        let _reset=Reset(self.raw);
        work()
    }
    pub fn prepare(&self, sql: &str) -> R<Statement<'_>> {
        self.verify_authority()?;
        let sql = cstr(sql)?;
        let mut raw = ptr::null_mut();
        #[cfg(all(test,feature="encrypted-storage"))]
        prepare_fault::checkpoint(prepare_fault::Point::BeforePrepare);
        let result = unsafe {
            ok(sqlite3_prepare_v2(self.raw, sql.as_ptr(), -1, &mut raw, ptr::null_mut()))
        };
        // SQL compilation can invoke the authorizer without accessing any file.
        // Revalidate the retained objects after it on success AND failure, before
        // a prepared statement can escape. Own partial statements for cleanup.
        let statement = Statement { raw, _db: self };
        #[cfg(all(test,feature="encrypted-storage"))]
        prepare_fault::checkpoint(prepare_fault::Point::AfterPrepare);
        self.verify_authority()?;
        result?;
        Ok(statement)
    }
    pub fn rows(&self, sql: &str, args: &[&str]) -> R<Rows> {
        self.prepare(sql)?.run(args)
    }
    pub fn hot_rows(&self, sql: &'static str, args: &[&str]) -> R<Rows> {
        self.verify_authority()?;
        let prior = self.cached.borrow_mut().take();
        let mut stmt =
            match prior {
                Some((key, raw)) if key == sql =>
                    Statement { raw, _db: self },
                other => {
                    if let Some((_, raw)) = other {
                        unsafe { sqlite3_finalize(raw); }
                    }
                    self.prepare(sql)?
                }
            };
        let result = stmt.run(args);
        if result.is_ok() {
            let raw = stmt.raw;
            std::mem::forget(stmt);
            *self.cached.borrow_mut() = Some((sql, raw));
        }
        result
    }
    pub fn scalar(&self, sql: &str, args: &[&str]) -> R<String> {
        self.rows(sql,
                                args)?.first().and_then(|r|
                        r.first()).cloned().ok_or_else(|| "unavailable".into())
    }
    pub fn changes(&self) -> i64 {
        unsafe { sqlite3_total_changes64(self.raw) }
    }
    pub fn backup_to(&self, dst: &Db) -> R<()> {
        self.verify_authority()?;dst.verify_authority()?;
        if self.encrypted != dst.encrypted { return Err("mixed protection snapshot denied".into()); }
        #[cfg(feature="encrypted-storage")]
        if self._authority.is_some() != dst._authority.is_some(){
            return Err("mixed filesystem authority snapshot denied".into());
        }
        let main = b"main\0".as_ptr().cast();
        unsafe {
            let b = sqlite3_backup_init(dst.raw, main, self.raw, main);
            if b.is_null() { return Err("backup unavailable".into()) }
            let code = sqlite3_backup_step(b, -1);
            let finish = sqlite3_backup_finish(b);
            if code != 101 { return Err(format!("backup status {code}")) }
            self.verify_authority()?;dst.verify_authority()?;ok(finish)
        }
    }
    fn verify_authority(&self)->R<()>{
        #[cfg(feature="encrypted-storage")]
        if let Some(authority)=&self._authority{authority.verify()?;}
        Ok(())
    }
}
#[cfg(feature="encrypted-storage")]
unsafe extern "C" fn bound_authorizer(context:Raw,action:c_int,first:*const c_char,second:*const c_char,
    _db:*const c_char,_source:*const c_char)->c_int{
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        if context.is_null(){return 1}
        let authority=&*context.cast::<crate::production_runtime::sqlite_authority::SqliteAuthority>();
        #[cfg(test)]
        if matches!(action,20|21) { prepare_fault::checkpoint(prepare_fault::Point::ReadAuthorizer); }
        // READ/SELECT are parser callbacks, often repeated for every column of
        // an expanded view. The owning prepare/exec/step and all native VFS I/O
        // verify the actual retained objects before and after using them. These
        // pure callbacks still reject terminal poison; PRAGMA and every other
        // action retain full verification because SQLCipher can do file I/O
        // during preparation (for example its diagnostic logging pragmas).
        let admitted = if matches!(action,20|21) { authority.require_live() } else { authority.verify() };
        if admitted.is_err(){return 1}
        let text=|value:*const c_char|if value.is_null(){String::new()}else{std::ffi::CStr::from_ptr(value).to_string_lossy().to_ascii_lowercase()};
        if matches!(action,24|25){return 1} // native SQLITE_ATTACH/DETACH
        if action==31 && text(second)=="load_extension"{return 1}
        if action==19 {
            let name=text(first);let value=text(second);
            // SQLCipher diagnostic pragmas can call fopen directly while SQL is
            // being prepared, bypassing every VFS callback. Admit only the
            // bounded opener's settings and side-effect-free metadata reads;
            // unknown pragmas, global logger/default changes and codec tuning
            // are denied before SQLCipher dispatch. Legacy Db opens are unchanged.
            let query=second.is_null();
            let allowed=match name.as_str(){
                "cipher_version"|"cipher_provider"|"cipher_provider_version"|
                "cipher_integrity_check"|"integrity_check"|"foreign_key_check"|
                "database_list"|"compile_options"|
                "page_count"|"page_size"|"schema_version"|"data_version" => query,
                "application_id" => query || value=="1280658242",
                "user_version" => query || matches!(value.as_str(),"1"|"2"|"3"|"4"|"5"|"6"),
                "table_info" => true, // Its argument is a table name, never a destination.
                "quick_check" => true, // SQLite/FTS table or max-error argument; read-only.
                "locking_mode" => query || value=="exclusive",
                "temp_store" => query || matches!(value.as_str(),"memory"|"2"),
                "journal_mode" => query || matches!(value.as_str(),"wal"|"delete"),
                "cipher_plaintext_header_size" => query || value=="0",
                "cipher_memory_security"|"foreign_keys"|"secure_delete" =>
                    query || matches!(value.as_str(),"on"|"1"),
                "busy_timeout" => query || value=="2000",
                "synchronous" => query || matches!(value.as_str(),"full"|"2"),
                "wal_autocheckpoint" => query || value=="0",
                _ => false,
            };
            if !allowed{return 1}
        }
        0
    })).unwrap_or(1)
}
pub struct Statement<'a> {
    raw: Raw,
    _db: &'a Db,
}
impl Drop for Statement<'_> {
    fn drop(&mut self) { unsafe { sqlite3_finalize(self.raw); } }
}
impl Statement<'_> {
    pub fn run(&mut self, args: &[&str]) -> R<Rows> {
        self._db.verify_authority()?;
        // Strings remain allocated until all SQLITE_STATIC bindings are cleared, on every exit path.
        let values = args.iter().map(|s| cstr(s)).collect::<R<Vec<_>>>()?;
        let result =
            (||
                        unsafe {
                            for (i, v) in values.iter().enumerate() {
                                ok(sqlite3_bind_text(self.raw, (i + 1) as i32, v.as_ptr(),
                                            -1, None))?
                            }
                            let mut rows = Vec::new();
                            loop {
                                match sqlite3_step(self.raw) {
                                    101 => return Ok(rows),
                                    100 => {
                                        let mut row = Vec::new();
                                        for i in 0..sqlite3_column_count(self.raw) {
                                            if sqlite3_column_type(self.raw, i) == 5 {
                                                row.push(String::new());
                                                continue
                                            }
                                            let p = sqlite3_column_text(self.raw, i);
                                            if p.is_null() {
                                                return Err("text conversion failed".into())
                                            }
                                            let n = sqlite3_column_bytes(self.raw, i) as usize;
                                            row.push(std::str::from_utf8(std::slice::from_raw_parts(p,
                                                                    n)).map_err(|_| "invalid UTF8")?.to_owned());
                                        }
                                        rows.push(row)
                                    }
                                    code => return Err(format!("SQLite status {code}")),
                                }
                            }
                        })();
        unsafe { sqlite3_reset(self.raw); sqlite3_clear_bindings(self.raw); }
        self._db.verify_authority()?;
        result
    }
}

#[cfg(all(test,feature="encrypted-storage"))]
mod authoritative_lifetime_tests {
    use super::*;
    // This deliberately bypasses the safe Statement borrow only to reproduce
    // the native SQLITE_BUSY/deferred-close edge the owning wrapper must keep
    // safe. It cannot be invoked by a renderer or shipping adapter.
    pub(crate) unsafe fn hold_native_statement(db:&Db)->Raw {
        let mut statement=ptr::null_mut();let query=cstr("SELECT 1").unwrap();
        ok(sqlite3_prepare_v2(db.raw,query.as_ptr(),-1,&mut statement,ptr::null_mut())).unwrap();statement
    }
    pub(crate) unsafe fn finish_native_statement(statement:Raw){
        assert_eq!(sqlite3_step(statement),100);assert_eq!(sqlite3_finalize(statement),0);
    }
}
#[cfg(all(test,feature="encrypted-storage"))]
pub(crate) use authoritative_lifetime_tests::{hold_native_statement,finish_native_statement};
