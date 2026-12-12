//! Repository-wide native objects. Construction is private to the native
//! production admission module; fixture admission is separately cfg(test).
//! No key, path, boolean or renderer receipt substitutes for this capability.
use super::{path_authority::{AuthoritativeFile,DirectoryAuthority},
    sqlite_authority::{MainAdmission,PreparedGeneration,SealedSnapshot,SqliteAuthority}};
use crate::{keys::KeyMaterial,sql::{Db,R}};
use crate::diagnostics::{current_event, current_resource_event, next_resource_id, Event};
use serde::{Deserialize,Serialize};
use std::{collections::BTreeMap,path::Path,sync::{Arc,Mutex}};
use uuid::Uuid;

pub(super) enum ProfileAdmission { Existing, CreateNew }
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile { version:u32,mode:String,device:String,profile:String,project:String }
impl Profile {
    fn new()->Self {Self{version:1,mode:"local-device-only".into(),device:Uuid::new_v4().to_string(),profile:Uuid::new_v4().to_string(),project:Uuid::new_v4().to_string()}}
    fn validate(&self)->R<()> {
        if self.version!=1 || self.mode!="local-device-only" ||
            ![&self.device,&self.profile,&self.project].iter().all(|id|Uuid::parse_str(id).is_ok_and(|v|v.get_version_num()==4&&v.to_string()==**id)) ||
            self.device==self.profile || self.device==self.project || self.profile==self.project {
            return Err("native profile identity invalid".into())
        } Ok(())
    }
}
const PROFILE:&str="local-profile.json";
const KEY:&str="profile-key.dpapi";
const INTENT:&str="profile-intent";
const READY:&str="ready";
const WITNESS:&str="witness.sqlite";
const LOCK:&str="host.lock";
#[cfg(test)] thread_local! {static RESTORE_INTERRUPTION:std::cell::Cell<u8>=const{std::cell::Cell::new(0)};}
#[cfg(test)]
pub(crate) fn restore_checkpoint(stage:u8)->R<()> {RESTORE_INTERRUPTION.with(|at|if at.get()==stage{at.set(0);Err("synthetic interrupted restore".into())}else{Ok(())})}

/// Metadata handles and directory chains outlive every locked/unlocked codec
/// session. Database arenas retain object identities through close/reopen.
pub(crate) struct RepositoryAuthority {
    root:DirectoryAuthority, partitions:DirectoryAuthority,snapshots:DirectoryAuthority,
    lock:AuthoritativeFile,intent:AuthoritativeFile,registry:AuthoritativeFile,
    envelope:Mutex<AuthoritativeFile>,envelope_id:u64,ready:AuthoritativeFile,
    profile:Profile,profile_bytes:Vec<u8>,owner:String,nonce:String,binding:String,envelope_hash:String,
    witness:Arc<SqliteAuthority>,
    databases:Mutex<BTreeMap<String,Arc<SqliteAuthority>>>,
    images:Mutex<BTreeMap<String,Arc<SealedSnapshot>>>,
}
impl RepositoryAuthority {
    /// The native parent selects a real KnownFolder and exact leaf only after
    /// artifact/browser admission. Existing mode never creates missing state.
    pub(super) fn open(parent:&Path,leaf:&str,mode:ProfileAdmission)->R<Arc<Self>> {
        Self::open_at(DirectoryAuthority::open_existing(parent)?,leaf,mode, |_|Ok(()))
    }
    pub(super) fn open_or_initialize(parent:&Path,leaf:&str,validate:impl Fn()->R<()>)->R<Arc<Self>> {
        Self::transactional_open(parent,leaf,|_|validate())
    }
    fn transactional_open(parent:&Path,leaf:&str,checkpoint:impl Fn(u8)->R<()>)->R<Arc<Self>> {
        checkpoint(0)?;
        let parent=DirectoryAuthority::open_existing(parent)?;
        if let Some(root)=parent.existing_private_directory(leaf)?{
            return Self::open_root(root,false,checkpoint);
        }
        // A crash before publication leaves an unpublished private orphan.
        // A retry creates another exact draft; it never adopts, deletes or
        // rewrites residue, keys or a database from an earlier attempt.
        let draft=format!(".initializing-{}",Uuid::new_v4().simple());
        let root=parent.create_private_directory(&draft)?;
        let prepared=Self::open_root(root,true,&checkpoint)?;
        let binding=prepared.root.binding()?;
        drop(prepared);
        checkpoint(5)?;
        parent.publish_private_directory(&draft,leaf,&binding)?;
        current_event(Event::ProfilePublished);
        checkpoint(6)?;
        let published=parent.open_directory(leaf)?;
        if published.binding()?!=binding{return Err("native published profile object changed".into())}
        Self::open_root(published,false,checkpoint)
    }
    fn open_at(parent:DirectoryAuthority,leaf:&str,mode:ProfileAdmission, checkpoint:impl Fn(u8)->R<()>)->R<Arc<Self>> {
        let fresh=matches!(mode,ProfileAdmission::CreateNew);
        let root=if fresh{parent.create_private_directory(leaf)?}else{parent.open_directory(leaf)?};
        Self::open_root(root,fresh,checkpoint)
    }
    fn open_root(root:DirectoryAuthority,fresh:bool,checkpoint:impl Fn(u8)->R<()>)->R<Arc<Self>> {
        root.verify_private()?;
        current_event(if fresh { Event::ProfileCreate } else { Event::ProfileExisting });
        checkpoint(0)?;
        let file=|name|if fresh{root.create_file(name)}else{root.open_file(name)};
        let lock=file(LOCK)?;
        let mut intent=file(INTENT)?;
        let nonce=if fresh {let v=Uuid::new_v4().to_string();intent.write_new(v.as_bytes())?;v}
            else {String::from_utf8(intent.read_bytes(36)?).map_err(|_|"invalid initialization intent")?};
        if !Uuid::parse_str(&nonce).is_ok_and(|v|v.get_version_num()==4&&v.to_string()==nonce){return Err("invalid initialization intent".into())}
        checkpoint(1)?;
        let mut registry=file(PROFILE)?;
        let profile_bytes=if fresh {let bytes=serde_json::to_vec(&Profile::new()).map_err(|_|"native identity encoding failed")?;registry.write_new(&bytes)?;bytes}
            else {registry.read_bytes(4096)?};
        let profile:Profile=serde_json::from_slice(&profile_bytes).map_err(|_|"native identity invalid")?;profile.validate()?;
        let owner=format!("local-profile/{}",profile.profile);
        let key_context=format!("lu-production-key-v1/{owner}/{nonce}");
        let mut envelope=file(KEY)?;
        // This process-local ID names only this retained handle, never the key or profile.
        let envelope_id = next_resource_id();
        let wrapped = if fresh {
            let key = KeyMaterial::generate()?;
            let bytes = key.wrap(&key_context).inspect_err(|_| current_resource_event(Event::KeyDenied, envelope_id))?;
            current_resource_event(Event::KeyWrapped, envelope_id);
            envelope.write_new(&bytes)?;
            bytes
        } else {
            envelope.read_bytes(8192).inspect_err(|_| current_resource_event(Event::EnvelopeDenied, envelope_id))?
        };
        checkpoint(2)?;
        let partitions=if fresh{root.create_directory("partitions")?}else{root.open_directory("partitions")?};
        let snapshots=if fresh{root.create_directory("snapshots")?}else{root.open_directory("snapshots")?};
        let witness=SqliteAuthority::admit(root.retained()?,WITNESS,if fresh{MainAdmission::CreateNew}else{MainAdmission::Existing})?;
        let mut ready=file(READY)?;
        let binding=crate::sha(&serde_json::to_vec(&[
            String::from("lu-bound-production-profile-v1"),owner.clone(),nonce.clone(),crate::sha(&profile_bytes),crate::sha(&wrapped),
            root.binding()?,partitions.binding()?,snapshots.binding()?,lock.binding()?,intent.binding()?,registry.binding()?,
            envelope.binding()?,witness.main_binding()?,ready.binding()?
        ]).map_err(|_|"native profile binding encoding failed")?);
        if !fresh && ready.read_bytes(64)?!=binding.as_bytes(){current_event(Event::ProfileBindingDenied);return Err("quarantine: incomplete or replaced native initialization".into())}
        let key=Self::unwrap(&mut wrapped.clone(), &key_context, envelope_id)?;
        let db=Db::open_authoritative(&witness,false,&key)?;
        db.script("PRAGMA synchronous=FULL")?;
        if fresh {
            db.script("BEGIN IMMEDIATE;
                CREATE TABLE profile(singleton INTEGER PRIMARY KEY CHECK(singleton=1),binding TEXT NOT NULL);
                CREATE TABLE heads(key TEXT PRIMARY KEY,head TEXT NOT NULL,schemahash TEXT NOT NULL,active_leaf TEXT NOT NULL,active_object TEXT NOT NULL);
                CREATE TABLE pending_commits(key TEXT PRIMARY KEY,old_head TEXT NOT NULL,new_head TEXT NOT NULL,leaf TEXT NOT NULL,schemahash TEXT NOT NULL,object TEXT NOT NULL);
                CREATE TABLE receipts(id TEXT PRIMARY KEY,key TEXT NOT NULL,head TEXT NOT NULL,digest TEXT NOT NULL);
                CREATE TABLE native_projects(id TEXT PRIMARY KEY,deleted INTEGER NOT NULL CHECK(deleted IN(0,1)));
                CREATE TABLE native_project_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),current TEXT NOT NULL REFERENCES native_projects(id));")?;
            db.rows("INSERT INTO profile VALUES(1,?)",&[&binding])?;
            db.rows("INSERT INTO native_projects VALUES(?,0)",&[&profile.project])?;
            db.rows("INSERT INTO native_project_state VALUES(1,?)",&[&profile.project])?;
            checkpoint(3)?;
            db.script("COMMIT")?;
            crate::repository::integrity(&db)?;
            checkpoint(4)?;
            ready.write_new(binding.as_bytes())?;
        }
        Self::validate_witness(&db,&binding)?;
        drop(db);drop(key);
        let result=Arc::new(Self {root,partitions,snapshots,lock,intent,registry,envelope:Mutex::new(envelope),envelope_id,ready,
            profile,profile_bytes,owner,nonce,binding,envelope_hash:crate::sha(&wrapped),witness,
            databases:Default::default(),images:Default::default()});
        result.verify()?;Ok(result)
    }
    fn unwrap(bytes: &mut [u8], context: &str, envelope_id: u64) -> R<KeyMaterial> {
        let result = KeyMaterial::unwrap(bytes, context);
        current_resource_event(if result.is_ok() { Event::KeyUnwrapped } else { Event::KeyDenied }, envelope_id);
        result
    }
    fn validate_witness(db:&Db,binding:&str)->R<()> {
        if db.rows("SELECT singleton,binding FROM profile",&[]).inspect_err(|_| current_resource_event(Event::WitnessDenied, db.trace_id()))?!=vec![vec!["1".to_owned(),binding.to_owned()]]{
            current_resource_event(Event::WitnessDenied, db.trace_id());
            return Err("quarantine: native witness binding mismatch".into())
        }
        let result = crate::repository::integrity(db);
        current_resource_event(if result.is_ok() { Event::WitnessMatched } else { Event::WitnessDenied }, db.trace_id());
        result
    }
    pub(crate) fn profile_bytes(&self)->Vec<u8>{self.profile_bytes.clone()}
    pub(crate) fn owner(&self)->&str{&self.owner}
    pub(crate) fn initial_project(&self)->&str{&self.profile.project}
    pub(crate) fn verify(&self)->R<()> {
        self.root.verify_private()?;self.partitions.verify_private()?;self.snapshots.verify_private()?;
        self.lock.verify_private()?;self.intent.verify_private()?;self.registry.verify_private()?;self.ready.verify_private()?;self.witness.verify_private()?;
        self.envelope.lock().map_err(|_|"native key handle unavailable")?.verify_private()?;Ok(())
    }
    pub(crate) fn session(&self)->R<(Db,KeyMaterial)> {
        self.verify()?;
        let mut wrapped=self.envelope.lock().map_err(|_|"native key handle unavailable")?
            .read_bytes(8192).inspect_err(|_| current_resource_event(Event::EnvelopeDenied, self.envelope_id))?;
        if crate::sha(&wrapped)!=self.envelope_hash {current_resource_event(Event::EnvelopeDenied,self.envelope_id);return Err("native key envelope changed".into())}
        let key=Self::unwrap(&mut wrapped,&format!("lu-production-key-v1/{}/{}",self.owner,self.nonce),self.envelope_id)?;
        let db=Db::open_authoritative(&self.witness,false,&key)?;
        db.script("PRAGMA synchronous=FULL")?;
        Self::validate_witness(&db,&self.binding)?;self.verify()?;Ok((db,key))
    }
    fn generation_leaf(leaf:&str)->R<()> {
        let stem=leaf.strip_suffix(".sqlite").ok_or("invalid database generation")?;
        if stem.len()!=32 || !stem.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)) {return Err("invalid database generation".into())}Ok(())
    }
    pub(crate) fn partition(&self,leaf:&str,create:bool)->R<Arc<SqliteAuthority>> {
        Self::generation_leaf(leaf)?;self.verify()?;
        let mut arena=self.databases.lock().map_err(|_|"native database arena unavailable")?;
        if let Some(authority)=arena.get(leaf){if create{return Err("database generation already exists".into())}authority.verify()?;return Ok(authority.clone())}
        if arena.len()>=256{return Err("native database authority limit".into())}
        let authority=SqliteAuthority::admit(self.partitions.retained()?,leaf,if create{MainAdmission::CreateNew}else{MainAdmission::Existing})?;
        arena.insert(leaf.to_owned(),authority.clone());Ok(authority)
    }
    pub(crate) fn partition_binding(&self,leaf:&str)->R<String>{self.partition(leaf,false)?.main_binding()}
    pub(crate) fn snapshot_create(&self,id:&str,source:&Db,key:&KeyMaterial)->R<String> {
        Self::generation_leaf(&format!("{id}.sqlite"))?;self.verify()?;
        let mut arena=self.images.lock().map_err(|_|"native snapshot arena unavailable")?;
        if arena.len()>=128 || arena.contains_key(id){return Err("native snapshot authority limit or duplicate".into())}
        let image=Arc::new(SealedSnapshot::from_backup(self.snapshots.retained()?,&format!("{id}.sqlite"),source,key)?);
        let digest=image.digest().iter().map(|b|format!("{b:02x}")).collect();
        arena.insert(id.to_owned(),image);self.verify()?;Ok(digest)
    }
    pub(crate) fn snapshot_reader(&self,id:&str,digest:&str,key:&KeyMaterial)->R<Db> {
        Self::generation_leaf(&format!("{id}.sqlite"))?;self.verify()?;
        if digest.len()!=64{return Err("invalid snapshot receipt digest".into())}
        if !digest.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err("invalid snapshot receipt digest".into())}
        let expected=(0..32).map(|i|u8::from_str_radix(&digest[2*i..2*i+2],16).map_err(|_|"invalid snapshot receipt digest".to_owned())).collect::<R<Vec<_>>>()?;
        let expected:[u8;32]=expected.try_into().map_err(|_|"invalid snapshot receipt digest")?;
        let mut arena=self.images.lock().map_err(|_|"native snapshot arena unavailable")?;
        if !arena.contains_key(id) {
            if arena.len()>=128{return Err("native snapshot authority limit".into())}
            arena.insert(id.into(),Arc::new(SealedSnapshot::reopen(self.snapshots.retained()?,&format!("{id}.sqlite"),&expected)?));
        }
        let image=&arena[id];if image.digest()!=&expected{return Err("quarantine: snapshot digest mismatch".into())}
        image.reader(key)
    }
    pub(crate) fn prepare_restore(&self,source:&Db,key:&KeyMaterial)->R<(String,PreparedGeneration)> {
        self.verify()?;
        if self.databases.lock().map_err(|_|"native database arena unavailable")?.len()>=256{return Err("native database authority limit".into())}
        let leaf=format!("{}.sqlite",Uuid::new_v4().simple());
        Ok((leaf.clone(),PreparedGeneration::copy(self.partitions.retained()?,&leaf,source,key)?))
    }
    pub(crate) fn retain_installed(&self,leaf:String,prepared:PreparedGeneration)->R<()> {
        self.verify()?;let mut arena=self.databases.lock().map_err(|_|"native database arena unavailable")?;
        if arena.contains_key(&leaf){return Err("native database authority duplicate".into())}
        arena.insert(leaf,prepared.activate()?);Ok(())
    }
    #[cfg(test)]
    pub(crate) fn fixture(parent:&Path,leaf:&str,create:bool)->R<Arc<Self>>{
        let allowed=std::path::PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").ok_or("synthetic test root required")?);
        if !parent.starts_with(&allowed)||parent==allowed{return Err("synthetic fixture directory required".into())}
        Self::open(parent,leaf,if create{ProfileAdmission::CreateNew}else{ProfileAdmission::Existing})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Host,Entry,tests::{binding,project,caller,issue}};
    fn parent()->std::path::PathBuf{let p=crate::tests::dir();std::fs::create_dir_all(&p).unwrap();p}
    fn note(id:&str)->Entry{Entry{id:id.into(),title:format!("Synthetic {id}"),content:format!("Synthetic bound memory {id}"),evidence:"manual/fixture".into(),kind:"semantic".into(),tags:vec![],keywords:vec![],confidence:0.0,pinned:false,sensitive:false}}
    #[test]
    fn full_host_bound_memory_snapshot_restore_forget_lock_and_restart(){
        let parent=parent();let authority=RepositoryAuthority::fixture(&parent,"repository",true).unwrap();
        let owner=authority.owner().to_owned();let scope=project(authority.initial_project());
        let host=Host::open_bound(authority.clone()).unwrap();let c=caller();
        let lease=issue(&host,binding(&owner,scope.clone()));
        host.create(&c,&lease,&note("alpha")).unwrap();
        let snapshot=host.backup(&c,&lease).unwrap();
        host.restore(&c,&lease,&snapshot).unwrap();
        assert_eq!(host.get(&c,&lease,"alpha").unwrap().id,"alpha");
        let other=issue(&host,binding(&owner,project("other-project")));
        assert!(host.get(&c,&other,"alpha").is_err());host.create(&c,&other,&note("beta")).unwrap();
        let foreign=issue(&host,binding("local-profile/00000000-0000-4000-8000-000000000001",scope.clone()));
        assert!(host.get(&c,&foreign,"alpha").is_err());
        let lease=issue(&host,binding(&owner,scope.clone()));assert!(host.get(&c,&lease,"beta").is_err());
        host.lock_profile().unwrap();assert!(host.get(&c,&lease,"alpha").is_err());
        host.unlock_profile().unwrap();assert!(host.get(&c,&lease,"alpha").is_err(),"unlock cannot resurrect grant");
        let lease=issue(&host,binding(&owner,scope.clone()));
        host.delete(&c,&lease,"alpha",1).unwrap();
        assert!(host.restore(&c,&lease,&snapshot).is_err(),"forget invalidates prior head receipt");
        drop(host);drop(authority);
        let authority=RepositoryAuthority::fixture(&parent,"repository",false).unwrap();
        let host=Host::open_bound(authority.clone()).unwrap();
        let lease=issue(&host,binding(&owner,scope));
        assert!(host.get(&c,&lease,"alpha").is_err());
        assert!(host.restore(&c,&lease,&snapshot).is_err());
        assert!(host.create(&c,&lease,&note("alpha")).is_err(),"forgotten identity retained after restart");
        drop(host);drop(authority);std::fs::remove_dir_all(parent).unwrap();
    }
    #[test]
    fn initialized_native_objects_reject_partial_publication_key_loss_and_replacement(){
        for stage in 0..=4 {
            let parent=parent();
            let native=DirectoryAuthority::open_existing(&parent).unwrap();
            assert!(RepositoryAuthority::open_at(native,"repository",ProfileAdmission::CreateNew,|at|if stage==at{Err("interruption".into())}else{Ok(())}).is_err());
            assert!(RepositoryAuthority::fixture(&parent,"repository",false).is_err());
            assert!(RepositoryAuthority::fixture(&parent,"repository",true).is_err());
            std::fs::remove_dir_all(parent).unwrap();
        }
        for leaf in [KEY,WITNESS,READY,PROFILE] {
            let parent=parent();let a=RepositoryAuthority::fixture(&parent,"repository",true).unwrap();
            assert!(RepositoryAuthority::fixture(&parent,"repository",false).is_err(),"concurrent profile ownership denied");
            let path=parent.join("repository").join(leaf);drop(a);
            let original=std::fs::read(&path).unwrap();std::fs::rename(&path,parent.join("retained-original")).unwrap();
            assert!(RepositoryAuthority::fixture(&parent,"repository",false).is_err());
            assert!(!path.exists(),"missing material must not be created");
            std::fs::write(&path,original).unwrap();
            assert!(RepositoryAuthority::fixture(&parent,"repository",false).is_err(),"same bytes on new object rejected");
            std::fs::remove_dir_all(parent).unwrap();
        }
    }
    #[test]
    fn restore_install_is_atomic_at_witness_commit_and_can_recover_missing_primary(){
        for stage in [1,2] {
            let parent=parent();let a=RepositoryAuthority::fixture(&parent,"repository",true).unwrap();
            let owner=a.owner().to_owned();let scope=project(a.initial_project());
            let host=Host::open_bound(a.clone()).unwrap();let c=caller();let lease=issue(&host,binding(&owner,scope.clone()));
            host.create(&c,&lease,&note("alpha")).unwrap();let snapshot=host.backup(&c,&lease).unwrap();
            RESTORE_INTERRUPTION.with(|at|at.set(stage));assert!(host.restore(&c,&lease,&snapshot).is_err());
            host.lock_profile().unwrap();host.unlock_profile().unwrap();let lease=issue(&host,binding(&owner,scope.clone()));
            assert_eq!(host.get(&c,&lease,"alpha").unwrap().id,"alpha");
            drop(host);
            let (witness,key)=a.session().unwrap();
            let leaf=witness.scalar("SELECT active_leaf FROM heads",&[]).unwrap();drop(witness);drop(key);drop(a);
            // A failed old primary is not opened to restore the receipt from
            // the independently authenticated witness. Only fixture bytes move.
            std::fs::remove_file(parent.join("repository").join("partitions").join(&leaf)).unwrap();
            let a=RepositoryAuthority::fixture(&parent,"repository",false).unwrap();let host=Host::open_bound(a.clone()).unwrap();
            let lease=issue(&host,binding(&owner,scope));
            assert!(host.get(&c,&lease,"alpha").is_err());
            host.restore(&c,&lease,&snapshot).unwrap();assert_eq!(host.get(&c,&lease,"alpha").unwrap().id,"alpha");
            drop(host);drop(a);std::fs::remove_dir_all(parent).unwrap();
        }
    }
    #[test]
    fn corrupt_envelope_on_same_object_fails_closed_without_reseed_or_witness_changes(){
        let parent=parent();let a=RepositoryAuthority::fixture(&parent,"repository",true).unwrap();drop(a);
        let root=parent.join("repository");let envelope=root.join(KEY);
        let ready=std::fs::read(root.join(READY)).unwrap();let witness=std::fs::read(root.join(WITNESS)).unwrap();
        let mut corrupt=std::fs::read(&envelope).unwrap();corrupt[0]^=1;std::fs::write(&envelope,&corrupt).unwrap();
        assert!(RepositoryAuthority::fixture(&parent,"repository",false).is_err());
        assert!(RepositoryAuthority::fixture(&parent,"repository",true).is_err());
        assert_eq!(std::fs::read(&envelope).unwrap(),corrupt);
        assert_eq!(std::fs::read(root.join(READY)).unwrap(),ready);assert_eq!(std::fs::read(root.join(WITNESS)).unwrap(),witness);
        std::fs::remove_dir_all(parent).unwrap();
    }
    #[test]
    fn interrupted_partition_commit_recovers_only_the_active_object_and_never_rolls_back_committed_forget(){
        for stage in [1,2] {
            let parent=parent();let a=RepositoryAuthority::fixture(&parent,"repository",true).unwrap();
            let owner=a.owner().to_owned();let scope=project(a.initial_project());
            let host=Host::open_bound(a.clone()).unwrap();let c=caller();let lease=issue(&host,binding(&owner,scope.clone()));
            host.create(&c,&lease,&note("alpha")).unwrap();let snapshot=host.backup(&c,&lease).unwrap();
            crate::repository::BOUND_COMMIT_INTERRUPTION.with(|at|at.set(stage));
            assert!(host.delete(&c,&lease,"alpha",1).is_err());
            assert!(host.restore(&c,&lease,&snapshot).is_err(),"a snapshot cannot reconcile an unverified interrupted primary");
            drop(host);drop(a);
            let a=RepositoryAuthority::fixture(&parent,"repository",false).unwrap();let host=Host::open_bound(a.clone()).unwrap();
            let foreign=issue(&host,binding(&owner,project("wrong-scope")));
            assert!(host.get(&c,&foreign,"alpha").is_err());
            let lease=issue(&host,binding(&owner,scope));
            let actual=host.get(&c,&lease,"alpha");
            if stage==1 {
                assert_eq!(actual.unwrap().id,"alpha","rolled-back partition keeps the previous committed revision");
                host.restore(&c,&lease,&snapshot).unwrap();
            } else {
                assert!(actual.is_err(),"committed Forget survives interrupted witness cleanup and restart");
                assert!(host.restore(&c,&lease,&snapshot).is_err(),"old snapshot remains stale after recovery");
                assert!(host.create(&c,&lease,&note("alpha")).is_err(),"tombstone remains effective");
            }
            drop(host);
            let (witness,key)=a.session().unwrap();
            assert_eq!(witness.scalar("SELECT count(*) FROM pending_commits",&[]).unwrap(),"0");
            drop(witness);drop(key);drop(a);std::fs::remove_dir_all(parent).unwrap();
        }
    }
    #[test]
    fn interrupted_commit_missing_or_replaced_primary_cannot_be_reconciled_from_a_snapshot(){
        for replace in [false,true] {
            let parent=parent();let a=RepositoryAuthority::fixture(&parent,"repository",true).unwrap();
            let owner=a.owner().to_owned();let scope=project(a.initial_project());
            let host=Host::open_bound(a.clone()).unwrap();let c=caller();let lease=issue(&host,binding(&owner,scope.clone()));
            host.create(&c,&lease,&note("alpha")).unwrap();let snapshot=host.backup(&c,&lease).unwrap();
            crate::repository::BOUND_COMMIT_INTERRUPTION.with(|at|at.set(1));assert!(host.delete(&c,&lease,"alpha",1).is_err());
            drop(host);
            let (witness,key)=a.session().unwrap();let leaf=witness.scalar("SELECT active_leaf FROM heads",&[]).unwrap();drop(witness);drop(key);drop(a);
            let path=parent.join("repository").join("partitions").join(leaf);
            std::fs::rename(&path,parent.join("retained-primary")).unwrap();
            if replace{std::fs::copy(parent.join("retained-primary"),&path).unwrap();}
            let a=RepositoryAuthority::fixture(&parent,"repository",false).unwrap();let host=Host::open_bound(a.clone()).unwrap();let lease=issue(&host,binding(&owner,scope));
            assert!(host.get(&c,&lease,"alpha").is_err());assert!(host.restore(&c,&lease,&snapshot).is_err());
            drop(host);drop(a);std::fs::remove_dir_all(parent).unwrap();
        }
    }
    #[test]
    fn real_process_crash_at_partition_commit_recovers_without_forget_resurrection(){
        const ROOT:&str="LU_BOUND_COMMIT_CRASH_FIXTURE";
        const STAGE:&str="LU_BOUND_COMMIT_CRASH_STAGE";
        if let Some(path)=std::env::var_os(ROOT) {
            let parent=std::path::PathBuf::from(path);
            let stage: u8=std::env::var(STAGE).unwrap().parse().unwrap();
            assert!([1,2].contains(&stage));
            let a=RepositoryAuthority::fixture(&parent,"repository",false).unwrap();
            let owner=a.owner().to_owned();let scope=project(a.initial_project());
            let host=Host::open_bound(a).unwrap();let c=caller();let lease=issue(&host,binding(&owner,scope));
            crate::repository::BOUND_COMMIT_INTERRUPTION.with(|at|at.set(10+stage));
            host.delete(&c,&lease,"alpha",1).unwrap();
            panic!("native crash cut was not reached");
        }
        for stage in [1,2] {
            let parent=parent();let a=RepositoryAuthority::fixture(&parent,"repository",true).unwrap();
            let owner=a.owner().to_owned();let scope=project(a.initial_project());
            let host=Host::open_bound(a.clone()).unwrap();let c=caller();let lease=issue(&host,binding(&owner,scope.clone()));
            host.create(&c,&lease,&note("alpha")).unwrap();let snapshot=host.backup(&c,&lease).unwrap();drop(host);drop(a);
            let child=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","production_runtime::repository_authority::tests::real_process_crash_at_partition_commit_recovers_without_forget_resurrection","--test-threads=1"])
                .env(ROOT,&parent).env(STAGE,stage.to_string()).output().unwrap();
            assert_eq!(child.status.code(),Some(79),"actual process must exit at COMMIT cut: {}",String::from_utf8_lossy(&child.stderr));
            let a=RepositoryAuthority::fixture(&parent,"repository",false).unwrap();let host=Host::open_bound(a.clone()).unwrap();let lease=issue(&host,binding(&owner,scope));
            assert!(host.restore(&c,&lease,&snapshot).is_err(),"snapshot is not crash-reconciliation evidence");
            if stage==1 {assert_eq!(host.get(&c,&lease,"alpha").unwrap().id,"alpha");}
            else {assert!(host.get(&c,&lease,"alpha").is_err());assert!(host.restore(&c,&lease,&snapshot).is_err());assert!(host.create(&c,&lease,&note("alpha")).is_err());}
            drop(host);drop(a);std::fs::remove_dir_all(parent).unwrap();
        }
    }
    #[test]
    fn hardening_transcript_survives_only_durable_publication_after_process_exit() {
        const ROOT: &str = "LU_HARDEN_CHAT_CRASH";
        const STAGE: &str = "LU_HARDEN_CHAT_STAGE";
        const ID: &str = "95cba6b5-6b0d-44af-a775-9b360af360ab";
        const CANARY: &str = "SYNTHETIC_WAL_CHAT_CANARY_D753";
        let open = |root: &Path, create| {
            let authority = RepositoryAuthority::fixture(root,"hardening-store",create).unwrap();
            let grant = binding(authority.owner(),project(authority.initial_project()));
            let host = Host::open_bound(authority).unwrap();
            let lease = issue(&host,grant);
            (host,lease)
        };
        if let Some(root) = std::env::var_os(ROOT) {
            let (host,lease) = open(Path::new(&root),false);
            let stage: u8 = std::env::var(STAGE).unwrap().parse().unwrap();
            assert!((1..=4).contains(&stage));
            crate::repository::BOUND_COMMIT_INTERRUPTION.with(|cut|cut.set(10+stage));
            host.store_turn(&caller(),&lease,ID,None,"synthetic crash test",CANARY,&[],||Ok(())).unwrap();
            panic!("expected process termination at the publication cut");
        }
        fn check_files(dir:&Path,marker:&str) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path=entry.unwrap().path();
                if path.is_dir() {check_files(&path,marker);continue}
                let bytes=std::fs::read(path).unwrap();
                assert!(!bytes.windows(marker.len()).any(|part|part==marker.as_bytes()));
                let wide=marker.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
                assert!(!bytes.windows(wide.len()).any(|part|part==wide));
            }
        }
        for stage in 1..=4 {
            let root=parent();
            let (host,l)=open(&root,true);
            host.create(&caller(),&l,&note("keeper")).unwrap();
            if stage>=3 {host.fixture_legacy_chat_schema().unwrap();}
            drop(host);
            let status=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","production_runtime::repository_authority::tests::hardening_transcript_survives_only_durable_publication_after_process_exit"])
                .env(ROOT,&root).env(STAGE,stage.to_string()).status().unwrap();
            assert_eq!(status.code(),Some(79));
            check_files(&root,CANARY);
            let (host,l)=open(&root,false);
            assert_eq!(host.get(&caller(),&l,"keeper").unwrap().id,"keeper");
            if stage==2 {
                let turns=host.transcript(&caller(),&l,ID).unwrap();
                assert_eq!(turns.len(),1);
                assert_eq!(turns[0].answer,CANARY);
            } else {
                assert!(host.conversations(&caller(),&l).unwrap().is_empty());
                host.store_turn(&caller(),&l,ID,None,"retry","synthetic result",&[],||Ok(())).unwrap();
                assert_eq!(host.transcript(&caller(),&l,ID).unwrap().len(),1);
            }
        }
    }

    #[test]
    fn hardening_credentials_block_legacy_replay_and_citation_persistence() {
        let root=parent();
        let authority=RepositoryAuthority::fixture(&root,"legacy-credential",true).unwrap();
        let b=binding(authority.owner(),project(authority.initial_project()));
        let host=Host::open_bound(authority).unwrap();
        let c=caller();
        let lease=issue(&host,b);
        let id=uuid::Uuid::new_v4().to_string();
        let first=host.store_turn(&c,&lease,&id,None,"fixture question","fixture response",&[],||Ok(())).unwrap();
        let source=serde_json::json!({"kind":"memory","source":"AWS_SECRET_ACCESS_KEY=synthetic","excerpt":"safe","revision":2});
        let bad=host.store_turn(&c,&lease,&id,Some(&first),"fixture","safe",&[source],||Ok(()));
        assert_eq!(bad.unwrap_err(),"invalid or protected text");
        host.transaction(&c,&lease,crate::Purpose::Write,true,|db,_| {
            db.rows("UPDATE protected_turns SET answer=? WHERE id=?",&["https://synthetic:example@invalid.test",&first])?;
            Ok(())
        }).unwrap();
        assert!(host.transcript(&c,&lease,&id).is_err());
        assert!(host.propose_turn(&c,&lease,&first).is_err());
        host.forget_conversation(&c,&lease,&id).unwrap();
        assert!(host.conversations(&c,&lease).unwrap().is_empty());
    }
    #[test]
    fn hardening_cancel_at_last_check_after_witness_prepare_does_not_store_turn() {
        let root=parent();
        let authority=RepositoryAuthority::fixture(&root,"late-cancel",true).unwrap();
        let b=binding(authority.owner(),project(authority.initial_project()));
        let host=Host::open_bound(authority).unwrap();
        let c=caller();
        let l=issue(&host,b);
        host.create(&c,&l,&note("keeper")).unwrap();
        let snap=host.backup(&c,&l).unwrap();
        let calls=std::cell::Cell::new(0);
        let id=uuid::Uuid::new_v4().to_string();
        let result=host.store_turn(&c,&l,&id,None,"synthetic prompt","synthetic answer",&[],||{
            calls.set(calls.get()+1);
            if calls.get()==3 {Err("synthetic final cancellation".into())} else {Ok(())}
        });
        assert_eq!(result.unwrap_err(),"synthetic final cancellation");
        assert_eq!(calls.get(),3);
        assert!(host.conversations(&c,&l).unwrap().is_empty());
        host.restore(&c,&l,&snap).unwrap();
        assert!(host.conversations(&c,&l).unwrap().is_empty());
    }
    #[test]
    fn restart_rejects_byte_identical_partition_replacement_and_requires_explicit_verified_restore(){
        let parent=parent();let a=RepositoryAuthority::fixture(&parent,"repository",true).unwrap();
        let owner=a.owner().to_owned();let scope=project(a.initial_project());
        let host=Host::open_bound(a.clone()).unwrap();let c=caller();let lease=issue(&host,binding(&owner,scope.clone()));
        host.create(&c,&lease,&note("alpha")).unwrap();let snapshot=host.backup(&c,&lease).unwrap();drop(host);
        let (witness,key)=a.session().unwrap();let leaf=witness.scalar("SELECT active_leaf FROM heads",&[]).unwrap();
        let identity=witness.scalar("SELECT active_object FROM heads",&[]).unwrap();assert_eq!(identity,a.partition_binding(&leaf).unwrap());
        drop(witness);drop(key);drop(a);
        let path=parent.join("repository").join("partitions").join(leaf);
        std::fs::rename(&path,parent.join("retained-primary")).unwrap();std::fs::copy(parent.join("retained-primary"),&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(),std::fs::read(parent.join("retained-primary")).unwrap());
        let a=RepositoryAuthority::fixture(&parent,"repository",false).unwrap();let host=Host::open_bound(a.clone()).unwrap();let lease=issue(&host,binding(&owner,scope));
        assert!(host.get(&c,&lease,"alpha").is_err(),"byte equality cannot replace native object authority");
        host.restore(&c,&lease,&snapshot).unwrap();assert_eq!(host.get(&c,&lease,"alpha").unwrap().id,"alpha");
        drop(host);drop(a);std::fs::remove_dir_all(parent).unwrap();
    }
    #[test]
    fn transactional_initialization_retries_without_adopting_or_overwriting_interrupted_drafts(){
        for stage in 0..=6 {
            let parent=parent();
            assert!(RepositoryAuthority::transactional_open(&parent,"repository",|at|if at==stage{Err("synthetic interrupted initialization".into())}else{Ok(())}).is_err());
            if stage<6 {assert!(!parent.join("repository").exists(),"incomplete state must never become the active profile");}
            let mut retained=Vec::new();
            for entry in std::fs::read_dir(&parent).unwrap().map(Result::unwrap){
                if entry.file_name().to_string_lossy().starts_with(".initializing-"){
                    for file in std::fs::read_dir(entry.path()).unwrap().map(Result::unwrap){
                        if file.file_type().unwrap().is_file(){retained.push((file.path(),crate::sha(&std::fs::read(file.path()).unwrap())));}
                    }
                }
            }
            let a=RepositoryAuthority::transactional_open(&parent,"repository",|_|Ok(())).unwrap();
            let identity=a.owner().to_owned();drop(a);
            for (path,hash) in retained{assert_eq!(crate::sha(&std::fs::read(path).unwrap()),hash,"retry never modifies an orphan");}
            let a=RepositoryAuthority::transactional_open(&parent,"repository",|_|Ok(())).unwrap();assert_eq!(a.owner(),identity);drop(a);
            std::fs::remove_dir_all(parent).unwrap();
        }
    }
    #[test]
    fn real_process_crash_during_initial_publication_recovers_the_exact_complete_profile(){
        const ROOT:&str="LU_BOUND_INIT_CRASH_FIXTURE";const STAGE:&str="LU_BOUND_INIT_CRASH_STAGE";
        if let Some(path)=std::env::var_os(ROOT){
            let path=std::path::PathBuf::from(path);let allowed=std::path::PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").unwrap());
            assert!(path.starts_with(&allowed)&&path!=allowed);
            let stage:u8=std::env::var(STAGE).unwrap().parse().unwrap();assert!([5,6].contains(&stage));
            let _=RepositoryAuthority::transactional_open(&path,"repository",|at|if at==stage{std::process::exit(80)}else{Ok(())});
            panic!("native initialization crash cut not reached");
        }
        for stage in [5,6]{
            let parent=parent();let child=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","production_runtime::repository_authority::tests::real_process_crash_during_initial_publication_recovers_the_exact_complete_profile","--test-threads=1"])
                .env(ROOT,&parent).env(STAGE,stage.to_string()).output().unwrap();
            assert_eq!(child.status.code(),Some(80),"{}",String::from_utf8_lossy(&child.stderr));
            assert_eq!(parent.join("repository").is_dir(),stage==6);
            let a=RepositoryAuthority::transactional_open(&parent,"repository",|_|Ok(())).unwrap();let owner=a.owner().to_owned();
            let scope=project(a.initial_project());let host=Host::open_bound(a.clone()).unwrap();let c=caller();let lease=issue(&host,binding(&owner,scope));
            host.create(&c,&lease,&note("after-recovery")).unwrap();assert_eq!(host.get(&c,&lease,"after-recovery").unwrap().id,"after-recovery");
            drop(host);drop(a);let a=RepositoryAuthority::transactional_open(&parent,"repository",|_|Ok(())).unwrap();assert_eq!(a.owner(),owner);drop(a);
            std::fs::remove_dir_all(parent).unwrap();
        }
    }
}
