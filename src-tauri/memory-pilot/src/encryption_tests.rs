use crate::{*,authority::Binding,sql::Db};
use std::path::PathBuf;
fn root(name:&str)->PathBuf{let p=PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").unwrap()).join(format!("encrypted-{name}-{}",uuid::Uuid::new_v4()));std::fs::create_dir_all(&p).unwrap();p}
fn owner()->String{format!("local-profile/{}",uuid::Uuid::new_v4())}
fn caller()->Caller{Caller{app:APP.into(),webview:WINDOW.into()}}
fn grant(host:&Host,owner:&str)->Lease{host.auth.approve(host.auth.ticket().unwrap(),caller(),Binding{owner:owner.into(),scope:Scope{kind:"project".into(),project:Some("synthetic-encrypted".into()),persona:None,room:None},private:false,purposes:vec![Purpose::Read,Purpose::Write,Purpose::Review,Purpose::Delete,Purpose::Index,Purpose::Backup,Purpose::Restore]},std::time::Duration::from_secs(300)).unwrap()}
fn entry(id:&str)->Entry{Entry{id:id.into(),title:"Synthetic encryption fixture".into(),content:format!("PHASE8B_NATIVE_CANARY_{id}_V1"),evidence:"synthetic:test/native".into(),kind:"user-fact".into(),tags:vec![],keywords:vec![],confidence:1.0,pinned:false,sensitive:false}}
#[test]
fn codec_identity_correct_wrong_missing_key_and_fts(){
    let root=root("codec");let path=root.join("cipher.sqlite");let key=keys::KeyMaterial::generate().unwrap();
    {let db=Db::open_keyed(&path,false,&key).unwrap();
    assert_eq!(sql::version(),"3.54.1");assert_eq!(db.scalar("PRAGMA cipher_provider",&[]).unwrap(),"openssl");
    let options=db.rows("PRAGMA compile_options",&[]).unwrap().into_iter().flatten().collect::<Vec<_>>();
    for expected in ["HAS_CODEC","THREADSAFE=1","TEMP_STORE=3","ENABLE_FTS5","OMIT_LOAD_EXTENSION"]{assert!(options.iter().any(|x|x==expected),"missing compiled option {expected}")}
    let identity=serde_json::json!({"cipher":db.scalar("PRAGMA cipher_version",&[]).unwrap(),"sqlite":sql::version(),"source_id":db.scalar("SELECT sqlite_source_id()",&[]).unwrap(),"provider":db.scalar("PRAGMA cipher_provider",&[]).unwrap(),"provider_version":db.scalar("PRAGMA cipher_provider_version",&[]).unwrap(),"compile_options":options,"key_initialization":"native sqlite3_key binary API, then actual sqlite_schema read; no secret SQL","protected_plaintext_fallback":false});
    std::fs::write(crate::tests::artifacts().join(format!("encryption-backend-identity-{}.json",uuid::Uuid::new_v4())),serde_json::to_vec_pretty(&identity).unwrap()).unwrap();
    db.script("CREATE VIRTUAL TABLE f USING fts5(body); INSERT INTO f VALUES('NATIVE_ENCRYPTED_CANARY_CODEC');").unwrap();
    assert_eq!(db.scalar("SELECT body FROM f WHERE f MATCH 'CANARY'",&[]).unwrap(),"NATIVE_ENCRYPTED_CANARY_CODEC");}
    assert!(Db::open_keyed(&path,true,&keys::KeyMaterial::generate().unwrap()).is_err());
    assert!(Db::open(&path,true).unwrap().rows("SELECT count(*) FROM sqlite_schema",&[]).is_err());
    assert!(Db::open_keyed(&path,true,&key).is_ok());
    let bytes=std::fs::read(&path).unwrap();assert!(!bytes.windows(16).any(|w|w==b"SQLite format 3\0"));assert!(!bytes.windows(12).any(|w|w==b"NATIVE_ENCRYP"));
}
#[test]
fn protected_wrapper_and_windows_sdk_sqlite_coexist_without_symbol_interposition(){
    use std::ffi::{c_char,c_int,c_void,CStr,CString};
    type Raw=*mut c_void;
    // These are the real journal's unprefixed WinSDK ABI, intentionally linked
    // alongside the owning Db wrapper's namespaced static SQLCipher calls.
    #[link(name="winsqlite3")]
    extern "C"{
        #[link_name="sqlite3_open_v2"]fn sdk_open(p:*const c_char,out:*mut Raw,flags:c_int,vfs:*const c_char)->c_int;
        #[link_name="sqlite3_close"]fn sdk_close(db:Raw)->c_int;
        #[link_name="sqlite3_exec"]fn sdk_exec(db:Raw,sql:*const c_char,callback:Raw,arg:Raw,msg:Raw)->c_int;
        #[link_name="sqlite3_prepare_v2"]fn sdk_prepare(db:Raw,sql:*const c_char,n:c_int,out:*mut Raw,tail:*mut *const c_char)->c_int;
        #[link_name="sqlite3_step"]fn sdk_step(stmt:Raw)->c_int;
        #[link_name="sqlite3_finalize"]fn sdk_finalize(stmt:Raw)->c_int;
        #[link_name="sqlite3_column_text"]fn sdk_text(stmt:Raw,column:c_int)->*const c_char;
        #[link_name="sqlite3_libversion"]fn sdk_version()->*const c_char;
    }
    struct Sdk(Raw);
    impl Drop for Sdk{fn drop(&mut self){assert_eq!(unsafe{sdk_close(self.0)},0)}}
    impl Sdk{
        fn open(path:&std::path::Path,flags:c_int)->Self{
            let name=CString::new(path.to_str().unwrap()).unwrap();let mut raw=std::ptr::null_mut();
            assert_eq!(unsafe{sdk_open(name.as_ptr(),&mut raw,flags,std::ptr::null())},0);assert!(!raw.is_null());Self(raw)
        }
        fn script(&self,text:&str){let sql=CString::new(text).unwrap();assert_eq!(unsafe{sdk_exec(self.0,sql.as_ptr(),std::ptr::null_mut(),std::ptr::null_mut(),std::ptr::null_mut())},0)}
        fn scalar(&self,text:&str)->Result<Option<String>,()>{
            let sql=CString::new(text).unwrap();let mut stmt=std::ptr::null_mut();
            if unsafe{sdk_prepare(self.0,sql.as_ptr(),-1,&mut stmt,std::ptr::null_mut())}!=0{
                if !stmt.is_null(){unsafe{sdk_finalize(stmt)};}
                return Err(())
            }
            let result=match unsafe{sdk_step(stmt)}{
                100=>{let text=unsafe{sdk_text(stmt,0)};Ok(Some(if text.is_null(){String::new()}else{unsafe{CStr::from_ptr(text)}.to_str().unwrap().to_owned()}))},
                101=>Ok(None),_=>Err(())};
            unsafe{sdk_finalize(stmt)};result
        }
    }
    let root=root("sdk-coexistence");let encrypted=root.join("protected.sqlite");let plaintext=root.join("sdk-journal.sqlite");
    let key=keys::KeyMaterial::generate().unwrap();let db=Db::open_keyed(&encrypted,false,&key).unwrap();
    assert_eq!(db.scalar("PRAGMA cipher_provider",&[]).unwrap(),"openssl");
    assert!(db.scalar("PRAGMA cipher_version",&[]).unwrap().starts_with("4.20.0"));
    db.script("CREATE VIRTUAL TABLE marker USING fts5(body); INSERT INTO marker VALUES('SYNTHETIC_RUST_NAMESPACE_CANARY_8B');").unwrap();
    let sdk=Sdk::open(&plaintext,2|4);sdk.script("CREATE TABLE journal(body TEXT); INSERT INTO journal VALUES('SYNTHETIC_SDK_RUST_JOURNAL_8B');");
    assert_eq!(sdk.scalar("SELECT body FROM journal").unwrap().as_deref(),Some("SYNTHETIC_SDK_RUST_JOURNAL_8B"));
    assert_eq!(sdk.scalar("PRAGMA cipher_version").unwrap(),None);
    assert_eq!(db.scalar("SELECT body FROM marker WHERE marker MATCH 'CANARY'",&[]).unwrap(),"SYNTHETIC_RUST_NAMESPACE_CANARY_8B");
    let sdk_probe=Sdk::open(&encrypted,1);assert!(sdk_probe.scalar("SELECT count(*) FROM sqlite_schema").is_err());drop(sdk_probe);
    assert!(Db::open(&encrypted,true).unwrap().scalar("SELECT count(*) FROM sqlite_schema",&[]).is_err());
    assert!(Db::open_keyed(&encrypted,true,&keys::KeyMaterial::generate().unwrap()).is_err());
    let reopened=Db::open_keyed(&encrypted,true,&key).unwrap();
    assert_eq!(reopened.scalar("SELECT body FROM marker",&[]).unwrap(),"SYNTHETIC_RUST_NAMESPACE_CANARY_8B");
    assert_eq!(sdk.scalar("SELECT count(*) FROM journal").unwrap().as_deref(),Some("1"));
    let sdk_sqlite=unsafe{CStr::from_ptr(sdk_version())}.to_str().unwrap().to_owned();
    drop(reopened);drop(db);drop(sdk);
    let cipher_bytes=std::fs::read(&encrypted).unwrap();let plain_bytes=std::fs::read(&plaintext).unwrap();
    assert!(!cipher_bytes.starts_with(b"SQLite format 3\0"));
    assert!(!cipher_bytes.windows(34).any(|w|w==b"SYNTHETIC_RUST_NAMESPACE_CANARY_8B"));
    assert!(plain_bytes.starts_with(b"SQLite format 3\0"));
    let receipt=serde_json::json!({"scope":"synthetic Rust owning wrapper plus direct WinSDK SQLite in one linked process","status":"PASS","protected_sqlite":sql::version(),"sdk_sqlite":sdk_sqlite,"same_process_live_handles":true,"sdk_plaintext_control":true,"sdk_encrypted_schema_rejected":true,"unkeyed_and_wrong_key_rejected":true,"correct_key_and_fts5":true,"raw_keys_exported":false});
    std::fs::write(crate::tests::artifacts().join(format!("encryption-sdk-coexistence-{}.json",uuid::Uuid::new_v4())),serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
}
#[test]
fn protected_repository_pending_crud_lock_reopen_keyloss_and_owner_binding(){
    let root=root("repository");let own=owner();let host=Host::open_encrypted_candidate(&root,&own).unwrap();let l=grant(&host,&own);let c=caller();let mut e=entry("memory-one");
    host.create(&c,&l,&e).unwrap();assert!(host.get(&c,&l,&e.id).is_err());
    host.review(&c,&l,&e.id,1,"synthetic:explicit-review","verified",None).unwrap();assert_eq!(host.search(&c,&l,"PHASE8B",10).unwrap().len(),1);
    e.content.push_str(" updated");e.kind="preference".into();host.update(&c,&l,&e,2).unwrap();
    assert!(!host.history(&c,&l,&e.id).unwrap().is_empty());assert!(!host.provenance(&c,&l,&e.id).unwrap().is_empty());
    host.lock_profile().unwrap();assert!(host.is_profile_locked());assert!(host.get(&c,&l,&e.id).is_err());host.unlock_profile().unwrap();assert!(host.get(&c,&l,&e.id).is_err());let l=grant(&host,&own);assert!(host.get(&c,&l,&e.id).is_ok());
    let foreign=grant(&host,&owner());assert!(host.get(&c,&foreign,&e.id).is_err());drop(host);
    assert!(Host::open_encrypted_candidate(&root,&owner()).is_err());
    let host=Host::open_encrypted_candidate(&root,&own).unwrap();let l=grant(&host,&own);assert!(host.get(&c,&l,&e.id).is_ok());host.delete(&c,&l,&e.id,3).unwrap();assert!(host.create(&c,&l,&e).is_err());drop(host);
    // Simulated loss moves only a synthetic DPAPI blob; no raw key leaves native memory.
    std::fs::rename(root.join("profile-key.dpapi.json"),root.join("synthetic-lost-key.dpapi")).unwrap();assert!(Host::open_encrypted_candidate(&root,&own).is_err());assert!(!root.join("profile-key.dpapi.json").exists());
    std::fs::rename(root.join("synthetic-lost-key.dpapi"),root.join("profile-key.dpapi.json")).unwrap();assert!(Host::open_encrypted_candidate(&root,&own).is_ok());
}
fn scan(p:&std::path::Path,canary:&[u8])->Vec<(String,u64,String)>{
    let mut found=vec![];
    for e in std::fs::read_dir(p).unwrap(){let p=e.unwrap().path();if p.is_dir(){found.extend(scan(&p,canary));}else{
        // host.lock is an exclusively held zero-byte coordination file, not a
        // content-bearing artifact; its live handle deliberately denies reads.
        if p.file_name().unwrap()=="host.lock"{assert_eq!(std::fs::metadata(&p).unwrap().len(),0);found.push(("host.lock".into(),0,"exclusive-zero-byte-coordination".into()));continue}
        let data=std::fs::read(&p).unwrap();assert!(!data.windows(canary.len()).any(|w|w==canary),"plaintext canary in {}",p.display());
        found.push((p.file_name().unwrap().to_string_lossy().into_owned(),data.len() as u64,sha(&data)));
    }}found
}
#[test]
fn live_wal_rollback_journal_concurrency_interrupt_corruption_and_auxiliary_canaries(){
    let root=root("wal");let p=root.join("cipher.sqlite");let key=keys::KeyMaterial::generate().unwrap();let db=Db::open_keyed(&p,false,&key).unwrap();
    db.script("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE t(value TEXT);").unwrap();
    let canary="SYNTHETIC_PHASE8B_WAL_LIVE_7e8e71f83c2c4d29";
    db.rows("INSERT INTO t VALUES(?)",&[canary]).unwrap();
    assert!(root.join("cipher.sqlite-wal").is_file());assert!(root.join("cipher.sqlite-shm").is_file());
    let reader=Db::open_keyed(&p,true,&key).unwrap();assert_eq!(reader.scalar("SELECT value FROM t",&[]).unwrap(),canary);
    db.script("BEGIN IMMEDIATE; INSERT INTO t VALUES('SYNTHETIC_UNCOMMITTED');").unwrap();assert_eq!(reader.scalar("SELECT count(*) FROM t",&[]).unwrap(),"1");db.script("ROLLBACK;").unwrap();
    let interrupted=db.interruptible(||true,||db.scalar("SELECT count(*) FROM t",&[]));assert!(interrupted.is_err());
    db.script("CREATE TEMP TABLE scratch(body TEXT);").unwrap();db.rows("INSERT INTO scratch VALUES(?)",&[canary]).unwrap();assert_eq!(db.scalar("PRAGMA temp_store",&[]).unwrap(),"2");
    let provider_version = db.scalar("PRAGMA cipher_provider_version", &[]).unwrap();
    let live=scan(&root,canary.as_bytes());drop(reader);drop(db);
    assert_eq!(Db::open_keyed(&p,true,&key).unwrap().scalar("SELECT count(*) FROM t",&[]).unwrap(),"1");
    let rollback=root.join("rollback.sqlite");let r=Db::open_keyed(&rollback,false,&key).unwrap();r.script("PRAGMA journal_mode=DELETE; PRAGMA cache_size=1; CREATE TABLE t(value TEXT);").unwrap();
    r.rows("INSERT INTO t VALUES(?)",&[canary]).unwrap();r.script("BEGIN IMMEDIATE; UPDATE t SET value='replacement';").unwrap();assert!(root.join("rollback.sqlite-journal").exists());let _=scan(&root,canary.as_bytes());r.script("ROLLBACK;").unwrap();drop(r);
    let corrupt=root.join("corrupt.sqlite");let mut damaged=std::fs::read(&p).unwrap();damaged[100]^=0x20;std::fs::write(&corrupt,damaged).unwrap();assert!(Db::open_keyed(&corrupt,true,&key).is_err());
    let evidence=serde_json::json!({"scope":"synthetic native SQLCipher live artifacts, bounded byte scan; not forensic proof","cipher":"4.20.0","sqlite":sql::version(),"provider":provider_version,"live_artifacts":live,"plaintext_canary_hits":0,"temp_store":"MEMORY compile TEMP_STORE3/runtime2","raw_key_exported":false});
    std::fs::write(crate::tests::artifacts().join(format!("encryption-artifacts-{}.json",uuid::Uuid::new_v4())),serde_json::to_vec_pretty(&evidence).unwrap()).unwrap();
}
#[test]
fn encrypted_v5_consistent_backup_restore_and_external_witness_reject_stale_snapshot(){
    let root=root("snapshot");let own=owner();let host=Host::open_encrypted_candidate(&root,&own).unwrap();let c=caller();let l=grant(&host,&own);let mut e=entry("backup-memory");e.kind="semantic".into();host.create(&c,&l,&e).unwrap();
    host.transaction(&c,&l,Purpose::Read,false,|db,_|{assert_eq!(db.scalar("PRAGMA user_version",&[])?,"5");for table in ["memories","versions","sources","lexical","lib_docs","lib_chunks","lib_fts","kg_nodes","kg_refs","kg_edges","embeddings","learning_events","tombstones","learning_forgotten","lib_forgotten","kg_denied","dream_proposals"]{assert_eq!(db.scalar("SELECT count(*) FROM sqlite_schema WHERE name=?",&[table])?,"1","missing {table}")}Ok(())}).unwrap();
    let snapshot=host.backup(&c,&l).unwrap();let saved=std::fs::read(root.join("snapshots").join(format!("{snapshot}.sqlite"))).unwrap();assert!(!saved.windows(e.content.len()).any(|w|w==e.content.as_bytes()));
    host.restore(&c,&l,&snapshot).unwrap();assert_eq!(host.get(&c,&l,&e.id).unwrap().content,e.content);
    host.delete(&c,&l,&e.id,1).unwrap();assert!(host.restore(&c,&l,&snapshot).is_err());assert!(host.get(&c,&l,&e.id).is_err());
    host.lock_profile().unwrap();host.unlock_profile().unwrap();let l=grant(&host,&own);assert!(host.restore(&c,&l,&snapshot).is_err());assert!(host.create(&c,&l,&e).is_err());
    let _=scan(&root,e.content.as_bytes());
}
// A child exits without Rust/SQLite destructors after a committed WAL record
// and an uncommitted write. Only its own synthetic database is ever opened.
fn encrypted_native_process_crash_child(){
    let Some(path)=std::env::var_os("LU_ENCRYPTION_CRASH_ROOT")else{return};
    let p=PathBuf::from(path);let own=std::env::var("LU_ENCRYPTION_CRASH_OWNER").unwrap();keys::candidate_root(&p,&own).unwrap();
    let key=keys::open_or_create(&p,&own).unwrap();let db=Db::open_keyed(&p.join("wal-recovery.sqlite"),false,&key).unwrap();
    db.script("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE committed(body TEXT); INSERT INTO committed VALUES('PHASE8B_CRASH_WAL_CANARY_20f269b1'); BEGIN IMMEDIATE; INSERT INTO committed VALUES('uncommitted');").unwrap();
    std::process::exit(73);
}
#[test]
fn actual_native_process_wal_recovery_without_key_export(){
    if std::env::var_os("LU_ENCRYPTION_CRASH_ROOT").is_some(){encrypted_native_process_crash_child();unreachable!()}
    let root=root("crash");let own=owner();let key=keys::open_or_create(&root,&own).unwrap();drop(key);
    let output=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","encryption_tests::actual_native_process_wal_recovery_without_key_export","--nocapture"])
        .env("LU_ENCRYPTION_CRASH_ROOT",&root).env("LU_ENCRYPTION_CRASH_OWNER",&own).output().unwrap();
    assert_eq!(output.status.code(),Some(73));assert!(root.join("wal-recovery.sqlite-wal").exists());
    let _=scan(&root,b"PHASE8B_CRASH_WAL_CANARY_20f269b1");let key=keys::open_or_create(&root,&own).unwrap();let db=Db::open_keyed(&root.join("wal-recovery.sqlite"),false,&key).unwrap();
    assert_eq!(db.scalar("SELECT count(*) FROM committed",&[]).unwrap(),"1");assert_eq!(db.scalar("SELECT body FROM committed",&[]).unwrap(),"PHASE8B_CRASH_WAL_CANARY_20f269b1");assert_eq!(db.scalar("PRAGMA integrity_check",&[]).unwrap(),"ok");
}
