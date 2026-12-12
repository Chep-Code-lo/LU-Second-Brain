use crate::{
    authority::{Authority, Binding, CommitCheck},
    sql::{Db, R, Rows},
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::{self, File, OpenOptions},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
};
use uuid::Uuid;

const SCHEMA: &str = include_str!("../migrations/001.sql");
pub(crate) const EMPTY_PARTITION: &str = "no memory in this partition";
const VISIBLE: &str = "status IN ('active','verified') AND sensitive=0";
#[cfg(test)] thread_local! {pub(crate) static BOUND_COMMIT_INTERRUPTION:std::cell::Cell<u8>=const{std::cell::Cell::new(0)};}
#[cfg(test)] fn bound_commit_checkpoint(stage:u8)->R<()> {
    BOUND_COMMIT_INTERRUPTION.with(|at|{
        // Child-process crash controls skip every Rust/SQLite destructor.
        if at.get()==stage+10 {std::process::exit(79)}
        if at.get()==stage{at.set(0);Err("synthetic interrupted bound commit".into())}else{Ok(())}
    })
}
pub(crate) const FIELDS: &str =
    "id,title,content,kind,revision,status,sensitive,pinned,tags,keywords,confidence,created,updated";
const KINDS: [&str; 12] =
    ["preference", "user-fact", "semantic", "project", "episodic",
            "procedural", "error-solution", "progress", "hypothesis",
            "unverified", "conflicting", "obsolete"];
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub content: String,
    pub evidence: String,
    pub kind: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub sensitive: bool,
}
impl Entry {
    pub(crate) fn validate(&self) -> R<()> {
        if !valid_id(&self.id) || !KINDS.contains(&self.kind.as_str()) ||
                        !(0.0..=1.0).contains(&self.confidence) ||
                    self.tags.len() > 32 || self.keywords.len() > 32 {
            return Err("invalid entry".into())
        }
        text(&self.id, 120)?;
        text(&self.title, 512)?;
        text(&self.content, 32000)?;
        text(&self.evidence, 512)?;
        for s in self.tags.iter().chain(&self.keywords) { text(s, 128)? }
        if normalized(&self.content)?.is_empty() {
            return Err("empty normalized content".into())
        }
        Ok(())
    }
}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct Record {
    pub id: String,
    pub title: String,
    pub content: String,
    pub kind: String,
    pub revision: u64,
    pub status: String,
    pub sensitive: bool,
    pub pinned: bool,
    pub tags: Vec<String>,
    pub keywords: Vec<String>,
    pub confidence: f64,
    pub created: u64,
    pub updated: u64,
}
/// Opaque, bounded witness metadata. Freshness is checked again on restore;
/// listing a receipt does not assert that the snapshot file is intact.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct SnapshotReceipt {
    pub id: String,
    pub head: String,
    pub fresh: bool,
}
pub(crate) fn parse(r: &[String]) -> R<Record> {
    if r.len() < 13 { return Err("invalid record".into()) }
    Ok(Record {
            id: r[0].clone(),
            title: r[1].clone(),
            content: r[2].clone(),
            kind: r[3].clone(),
            revision: r[4].parse().map_err(|_| "revision")?,
            status: r[5].clone(),
            sensitive: r[6] == "1",
            pinned: r[7] == "1",
            tags: serde_json::from_str(&r[8]).map_err(|_| "tags")?,
            keywords: serde_json::from_str(&r[9]).map_err(|_| "keywords")?,
            confidence: r[10].parse().map_err(|_| "confidence")?,
            created: r[11].parse().map_err(|_| "timestamp")?,
            updated: r[12].parse().map_err(|_| "timestamp")?,
        })
}
pub(crate) fn row(db: &Db, id: &str, visible: bool) -> R<Record> {
    let sql =
        if visible {
            format!("SELECT {FIELDS} FROM memories WHERE id=? AND {VISIBLE}")
        } else { format!("SELECT {FIELDS} FROM memories WHERE id=?") };
    parse(db.rows(&sql, &[id])?.first().ok_or("unavailable record")?)
}
pub(crate) fn check(db: &Db, id: &str, rev: u64) -> R<Record> {
    let r = row(db, id, false)?;
    if r.revision != rev { return Err("stale revision".into()) }
    Ok(r)
}
pub(crate) fn version(db: &Db, id: &str, actor: &str, evidence: &str)
    -> R<()> {
    let r = row(db, id, false)?;
    let rev = r.revision.to_string();
    let stamp = r.updated.to_string();
    db.rows("INSERT INTO versions VALUES(?,?,?,?,?,?)",
            &[id, &rev, &json!(r).to_string(), actor, evidence, &stamp])?;
    db.rows("INSERT INTO sources VALUES(?,?,?,?,?)",
            &[id, &rev, evidence, actor, &stamp])?;
    db.rows("DELETE FROM versions WHERE id=? AND revision<=CAST(? AS INTEGER)-16",
            &[id, &rev])?;
    Ok(())
}
pub(crate) fn markers(e: &Entry) -> R<Vec<(&'static str, String)>> {
    Ok(vec![("id",e.id.clone()),("body",sha(normalized(&e.content)?.as_bytes())),("v3-body",fnv(&e.content)?),("v3-title",fnv(&e.title)?)])
}
pub(crate) fn attach_markers(db: &Db, e: &Entry) -> R<()> {
    for (k, v) in markers(e)? {
        if v.is_empty() { continue }
        if !db.rows("SELECT 1 FROM tombstones WHERE kind=? AND digest=?",
                            &[k, &v])?.is_empty() {
            return Err("forgotten".into())
        }
        db.rows("INSERT OR IGNORE INTO identities VALUES(?,?,?)",
                &[&e.id, k, &v])?;
    }
    Ok(())
}
pub(crate) fn insert(db: &Db, e: &Entry, status: &str, actor: &str,
    created: u64, updated: u64) -> R<()> {
    e.validate()?;
    db.rows("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint) VALUES(?,1,?,?,?,?,?,?,?,?,?,?,?,?)",
            &[&e.id, &e.kind, &e.title, &e.content,
                        &json!(e.tags).to_string(), &json!(e.keywords).to_string(),
                        &e.confidence.to_string(), bit(e.pinned), bit(e.sensitive),
                        status, &created.to_string(), &updated.to_string(),
                        &sha(normalized(&e.content)?.as_bytes())])?;
    attach_markers(db, e)?;
    version(db, &e.id, actor, &e.evidence)
}
fn bit(v: bool) -> &'static str { if v { "1" } else { "0" } }
fn initial(kind: &str) -> &'static str {
    match kind {
        "hypothesis" | "unverified" | "user-fact" => "pending",
        "conflicting" => "conflict",
        "obsolete" => "obsolete",
        _ => "active",
    }
}
pub(crate) fn erase(db: &Db, id: &str) -> R<()> {
    db.rows("INSERT OR IGNORE INTO tombstones SELECT kind,digest,? FROM identities WHERE id=?",
            &[&now().to_string(), id])?;
    db.rows("DELETE FROM memories WHERE id=?", &[id])?;
    Ok(())
}
pub(crate) fn safe(path: &Path) -> R<()> {
    for p in path.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(m) if m.file_attributes() & 0x400 != 0 =>
                return Err("indirect pilot path".into()),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound =>
                return Err("cannot verify pilot path".into()),
            _ => (),
        }
    }
    Ok(())
}
fn dbpath(p: &Path) -> R<()> {
    safe(p)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut n = p.as_os_str().to_owned();
        n.push(suffix);
        safe(Path::new(&n))?;
        let aux=Path::new(&n);
        if aux.try_exists().map_err(|_|"auxiliary database path unverifiable")?{
            use std::os::windows::io::AsRawHandle;
            let file=OpenOptions::new().read(true).share_mode(3).custom_flags(0x00200000).open(aux).map_err(|_|"auxiliary database unavailable")?;
            #[repr(C)]struct Info{attrs:u32,times:[u32;6],volume:u32,size:[u32;2],links:u32,index:[u32;2]}
            #[link(name="kernel32")]extern "system"{fn GetFileInformationByHandle(h:*mut std::ffi::c_void,i:*mut Info)->i32;}
            let mut i=Info{attrs:0,times:[0;6],volume:0,size:[0;2],links:0,index:[0;2]};
            if unsafe{GetFileInformationByHandle(file.as_raw_handle(),&mut i)}==0 || i.links!=1 || i.attrs&(0x400|0x10)!=0{return Err("indirect auxiliary database denied".into())}
        }
    }
    Ok(())
}
fn pathkey(b: &Binding) -> R<(String, String)> {
    let scope = b.scope.key()?;
    Ok((sha(json!([b.owner,scope]).to_string().as_bytes()), scope))
}
struct Storage {
    root: PathBuf,
    witness: Db,
    cached: Option<(String, Db)>,
    _lock: Option<File>,
    key: Option<crate::keys::KeyMaterial>,
    #[cfg(feature="encrypted-storage")]
    bound: Option<std::sync::Arc<crate::production_runtime::repository_authority::RepositoryAuthority>>,
}
impl Storage {
    fn open(root: &Path) -> R<Self> {
        Self::open_mode(root,None)
    }
    fn open_mode(root:&Path, owner:Option<&str>)->R<Self>{
        if !root.is_absolute() {
            return Err("absolute pilot path required".into())
        }
        safe(root)?;
        fs::create_dir_all(root).map_err(|_| "pilot root")?;
        let lock = root.join("host.lock");
        safe(&lock)?;
        let lock =
            OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(lock).map_err(|_|
                        "pilot root already owned")?;
        for leaf in ["partitions", "snapshots"] {
            let p = root.join(leaf);
            safe(&p)?;
            fs::create_dir_all(p).map_err(|_| "storage directory")?;
        }
        let wp = root.join("witness.sqlite");
        dbpath(&wp)?;
        let key=owner.map(|owner|crate::keys::open_or_create(root,owner)).transpose()?;
        let witness=match &key{Some(k)=>Db::open_keyed(&wp,false,k)?,None=>Db::open(&wp,false)?};
        if key.is_some(){witness.script("PRAGMA journal_mode=WAL;")?;}
        witness.script("CREATE TABLE IF NOT EXISTS heads(key TEXT PRIMARY KEY,head TEXT NOT NULL,schemahash TEXT NOT NULL); CREATE TABLE IF NOT EXISTS receipts(id TEXT PRIMARY KEY,key TEXT,head TEXT,digest TEXT);")?;
        Ok(Self { root: root.into(), witness, cached: None, _lock: Some(lock), key,
            #[cfg(feature="encrypted-storage")] bound:None })
    }
    #[cfg(feature="encrypted-storage")]
    fn open_bound(authority:std::sync::Arc<crate::production_runtime::repository_authority::RepositoryAuthority>)->R<Self>{
        let (witness,key)=authority.session()?;
        Ok(Self{root:PathBuf::new(),witness,cached:None,_lock:None,key:Some(key),bound:Some(authority)})
    }
    fn connection(&self,path:&Path,readonly:bool)->R<Db>{
        dbpath(path)?;
        if path.exists(){
            let m=fs::symlink_metadata(path).map_err(|_|"database unavailable")?;
            // No existing hardlink may redirect protected writes into another artifact.
            if m.file_attributes() & 0x400 != 0 {return Err("indirect database denied".into())}
            let f=OpenOptions::new().read(true).custom_flags(0x00200000).open(path).map_err(|_|"database unavailable")?;
            #[repr(C)]struct Info{attrs:u32,times:[u32;6],volume:u32,size:[u32;2],links:u32,index:[u32;2]}
            #[link(name="kernel32")]extern "system"{fn GetFileInformationByHandle(h:*mut std::ffi::c_void,i:*mut Info)->i32;}
            use std::os::windows::io::AsRawHandle;
            let mut i=Info{attrs:0,times:[0;6],volume:0,size:[0;2],links:0,index:[0;2]};
            if unsafe{GetFileInformationByHandle(f.as_raw_handle(),&mut i)}==0 || i.links!=1{return Err("hardlinked database denied".into())}
        }
        match &self.key{Some(k)=>Db::open_keyed(path,readonly,k),None=>Db::open(path,readonly)}
    }
    fn path(&self, key: &str) -> PathBuf {
        self.root.join("partitions").join(format!("{key}.sqlite"))
    }
    fn schema(db: &Db) -> R<String> {
        Ok(sha(json!(db.rows("SELECT type,name,sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY type,name",&[])?).to_string().as_bytes()))
    }
    fn validate(&self, db: &Db, key: &str, b: &Binding, scope: &str)
        -> R<String> {
        #[cfg(feature="encrypted-storage")]
        if self.bound.is_some() && !self.witness.rows("SELECT 1 FROM pending_commits WHERE key=?",&[key])?.is_empty(){
            return Err("native partition commit recovery required".into());
        }
        let head =
            self.witness.rows("SELECT head,schemahash FROM heads WHERE key=?",
                    &[key])?;
        let expected = head.first().ok_or("missing freshness witness")?;
        Self::validate_identity(db,b,scope,&expected[0],&expected[1])?;
        Ok(expected[0].clone())
    }
    fn validate_identity(db:&Db,b:&Binding,scope:&str,head:&str,schema:&str)->R<()> {
        let schema_version=db.scalar("PRAGMA user_version",&[])?;
        let expected_version=db.scalar("SELECT CASE WHEN EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='protected_turns') THEN '6' WHEN EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='kg_nodes') THEN '5' WHEN EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='dream_jobs') THEN '4' WHEN EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='learning_events') THEN '3' WHEN EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='chat_rooms') THEN '2' ELSE '1' END",&[])?;
        if schema_version!=expected_version ||
                        db.scalar("PRAGMA application_id", &[])? != "1280658242" ||
                    Self::schema(db)? != schema ||
                db.rows("SELECT owner,scope,head FROM partition", &[])? !=
                    vec![vec![b.owner.clone(),scope.to_owned(),head.to_owned()]]
            {
            return Err("quarantine: stale or foreign partition".into())
        }
        Ok(())
    }
    #[cfg(feature="encrypted-storage")]
    fn reconcile_bound_commit(&self,db:&Db,key:&str,b:&Binding,scope:&str,leaf:&str,commit:&CommitCheck<'_>)->R<()> {
        let pending=self.witness.rows("SELECT old_head,new_head,leaf,schemahash,object FROM pending_commits WHERE key=?",&[key])?;
        if pending.is_empty(){return Ok(())}
        crate::diagnostics::current_event(crate::diagnostics::Event::CommitJournalFound);
        if pending.len()!=1 || pending[0].len()!=5{return Err("quarantine: ambiguous native commit journal".into())}
        let p=&pending[0];
        if p[2]!=leaf || self.bound.as_ref().ok_or("native repository required")?.partition_binding(leaf)?!=p[4]
            || ![&p[0],&p[1]].iter().all(|head|Uuid::parse_str(head).is_ok_and(|v|v.to_string()==**head))
            || self.witness.rows("SELECT head,schemahash,active_leaf,active_object FROM heads WHERE key=?",&[key])?!=vec![vec![p[1].clone(),p[3].clone(),p[2].clone(),p[4].clone()]] {
            return Err("quarantine: native commit journal binding mismatch".into());
        }
        let actual=db.scalar("SELECT head FROM partition",&[])?;
        if actual!=p[0] && actual!=p[1]{return Err("quarantine: ambiguous native partition commit".into())}
        // Only the admitted active partition can reconcile. A snapshot, foreign
        // scope, missing primary or changed schema is never recovery evidence.
        Self::validate_identity(db,b,scope,&actual,&p[3])?;
        integrity(db)?;
        self.witness.script("BEGIN IMMEDIATE")?;
        let result=(||{
            self.witness.rows("UPDATE heads SET head=? WHERE key=? AND head=? AND active_leaf=? AND schemahash=?",&[&actual,key,&p[1],leaf,&p[3]])?;
            if self.witness.scalar("SELECT changes()",&[])?!="1"{return Err("native commit recovery changed".into())}
            self.witness.rows("DELETE FROM pending_commits WHERE key=? AND old_head=? AND new_head=? AND leaf=? AND schemahash=?",&[key,&p[0],&p[1],leaf,&p[3]])?;
            commit.require()?;
            self.witness.script("COMMIT")
        })();
        if result.is_err(){let _=self.witness.script("ROLLBACK");}
        else {
            use crate::diagnostics::{current_event, Event};
            current_event(if actual == p[0] { Event::CommitRecoveredPrevious } else { Event::CommitRecoveredCurrent });
        }
        result
    }
    fn select(&mut self, b: &Binding, can_create: bool, chat: bool, dream: bool, library: bool, commit: &CommitCheck<'_>) -> R<String> {
        #[cfg(feature="encrypted-storage")]
        if self.bound.is_some(){return self.select_bound(b,can_create,commit)}
        let (key, scope) = pathkey(b)?;
        let path = self.path(&key);
        dbpath(&path)?;
        if !path.exists() {
            self.cached = None;
            if !self.witness.rows("SELECT 1 FROM heads WHERE key=?", &[&key])?.is_empty() {
                return Err("quarantine: missing partition".into());
            }
            if !can_create {
                return Err(EMPTY_PARTITION.into());
            }
            let db = self.connection(&path, false)?;
            db.script("PRAGMA journal_mode=WAL;")?;
            db.script(SCHEMA)?;
            if self.key.is_some(){
                // One encrypted owner/scope partition retains the complete supported
                // schema, including presently unavailable research-derived tables.
                // Creating tables does not grant room/library/model capabilities.
                for migration in [include_str!("../migrations/002.sql"),include_str!("../migrations/003.sql"),include_str!("../migrations/004.sql"),include_str!("../migrations/005.sql")]{db.script(migration)?;}
                crate::dashboard::ensure_indexes(&db)?;
            }
            let head = Uuid::new_v4().to_string();
            db.rows("INSERT INTO partition VALUES(?,?,?)",
                    &[&b.owner, &scope, &head])?;
            commit.require()?;
            self.witness.rows("INSERT INTO heads VALUES(?,?,?)",
                    &[&key, &head, &Self::schema(&db)?])?;
            self.cached = Some((key.clone(), db));
        } else if self.cached.as_ref().map(|x| &x.0) != Some(&key) {
            let db = self.connection(&path, false)?;
            self.validate(&db, &key, b, &scope)?;
            db.script("PRAGMA journal_mode=WAL")?;
            self.cached = Some((key.clone(), db));
        }
        self.validate(&self.cached.as_ref().unwrap().1, &key, b, &scope)?;
        let db = &self.cached.as_ref().unwrap().1;
        let revision=db.scalar("PRAGMA user_version",&[])?;
        // Install the sealed synthetic vector schema through the same schema witness as other upgrades.
        let vectors = cfg!(any(test,feature="model-evaluation")) && library &&
            db.scalar("SELECT count(*) FROM sqlite_schema WHERE name='eval_vectors'", &[])?=="0";
        let dashboard_indexes = library && db.scalar("SELECT count(*) FROM sqlite_schema WHERE name='dashboard_graph_time'", &[])? == "0";
        if dashboard_indexes || vectors || (chat && matches!(revision.as_str(), "1" | "2")) || (dream && matches!(revision.as_str(),"1"|"2"|"3")) || (library && revision != "5") {
            db.script("BEGIN IMMEDIATE")?;
            let upgrade = (|| -> R<()> {
                if revision=="1" { db.script(include_str!("../migrations/002.sql"))?; }
                if matches!(revision.as_str(), "1" | "2") { db.script(include_str!("../migrations/003.sql"))?; }
                if (dream || library) && matches!(revision.as_str(),"1"|"2"|"3") { db.script(include_str!("../migrations/004.sql"))?; }
                if library && revision != "5" { db.script(include_str!("../migrations/005.sql"))?; }
                if vectors { db.script(include_str!("../evaluation/vectors.sql"))?; }
                if library { crate::dashboard::ensure_indexes(db)?; }
                let head = Uuid::new_v4().to_string();
                db.rows("UPDATE partition SET head=?", &[&head])?;
                commit.require()?;
                self.witness.rows("UPDATE heads SET head=?, schemahash=? WHERE key=?", &[&head,&Self::schema(db)?,&key])?;
                commit.require()?;
                db.script("COMMIT")
            })();
            if let Err(e) = upgrade { let _ = db.script("ROLLBACK"); return Err(e); }
        }
        Ok(key)
    }
    #[cfg(feature="encrypted-storage")]
    fn select_bound(&mut self,b:&Binding,can_create:bool,commit:&CommitCheck<'_>)->R<String>{
        let authority=self.bound.as_ref().ok_or("native repository authority required")?;
        authority.verify()?;
        if authority.owner()!=b.owner{return Err("native repository owner mismatch".into())}
        let (key,scope)=pathkey(b)?;
        let rows=self.witness.rows("SELECT active_leaf,active_object FROM heads WHERE key=?",&[&key])?;
        if rows.is_empty(){
            self.cached=None;
            if !self.witness.rows("SELECT 1 FROM pending_commits WHERE key=?",&[&key])?.is_empty(){return Err("quarantine: missing native commit witness".into())}
            if !can_create{return Err(EMPTY_PARTITION.into())}
            let leaf=format!("{}.sqlite",Uuid::new_v4().simple());
            let object=authority.partition(&leaf,true)?;
            let db=Db::open_authoritative(&object,false,self.key.as_ref().ok_or("native key unavailable")?)?;
            db.script("PRAGMA synchronous=FULL; PRAGMA journal_mode=WAL;")?;
            // 001 owns its BEGIN/COMMIT. The remaining schema and binding are
            // committed and validated before the external witness publishes it.
            db.script(SCHEMA)?;
            db.script("BEGIN IMMEDIATE")?;
            for migration in [include_str!("../migrations/002.sql"),include_str!("../migrations/003.sql"),include_str!("../migrations/004.sql"),include_str!("../migrations/005.sql")]{db.script(migration)?;}
            db.script(include_str!("../migrations/006.sql"))?;
            crate::dashboard::ensure_indexes(&db)?;
            let head=Uuid::new_v4().to_string();
            db.rows("INSERT INTO partition VALUES(?,?,?)",&[&b.owner,&scope,&head])?;
            commit.require()?;
            db.script("COMMIT")?;
            integrity(&db)?;let schema=Self::schema(&db)?;
            authority.verify()?;
            commit.require()?;
            self.witness.rows("INSERT INTO heads(key,head,schemahash,active_leaf,active_object) VALUES(?,?,?,?,?)",&[&key,&head,&schema,&leaf,&authority.partition_binding(&leaf)?])?;
            self.cached=Some((key.clone(),db));
        }else if rows.len()!=1||rows[0].len()!=2{return Err("quarantine: ambiguous native partition".into())}
        else if self.cached.as_ref().map(|entry|&entry.0)!=Some(&key){
            let object=authority.partition(&rows[0][0],false)?;
            if authority.partition_binding(&rows[0][0])?!=rows[0][1]{return Err("quarantine: replaced native partition object".into())}
            let db=Db::open_authoritative(&object,false,self.key.as_ref().ok_or("native key unavailable")?)?;
            self.reconcile_bound_commit(&db,&key,b,&scope,&rows[0][0],commit)?;
            self.validate(&db,&key,b,&scope)?;
            db.script("PRAGMA synchronous=FULL; PRAGMA journal_mode=WAL")?;
            self.cached=Some((key.clone(),db));
        }
        if let Some((_,db))=&self.cached {
            let active=self.witness.scalar("SELECT active_leaf FROM heads WHERE key=?",&[&key])?;
            if authority.partition_binding(&active)?!=self.witness.scalar("SELECT active_object FROM heads WHERE key=?",&[&key])?{return Err("quarantine: replaced native partition object".into())}
            self.reconcile_bound_commit(db,&key,b,&scope,&active,commit)?;
        }
        self.validate(&self.cached.as_ref().ok_or("native partition unavailable")?.1,&key,b,&scope)?;
        let current = &self.cached.as_ref().ok_or("partition unavailable")?.1;
        if can_create && current.scalar("PRAGMA user_version", &[])? == "5" {
            // Publish only a complete encrypted generation. A crash before the witness
            // update leaves the old partition and its snapshot receipts authoritative.
            let previous = current.scalar("SELECT head FROM partition", &[])?;
            let leaf = format!("{}.sqlite", Uuid::new_v4().simple());
            let object = authority.partition(&leaf, true)?;
            let upgraded = Db::open_authoritative(&object, false, self.key.as_ref().ok_or("key unavailable")?)?;
            current.backup_to(&upgraded)?;
            upgraded.script("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
            upgraded.script(include_str!("../migrations/006.sql"))?;
            let next = Uuid::new_v4().to_string();
            upgraded.rows("UPDATE partition SET head=?", &[&next])?;
            upgraded.script("COMMIT")?;
            integrity(&upgraded)?;
            let schema = Self::schema(&upgraded)?;
            Self::validate_identity(&upgraded,b,&scope,&next,&schema)?;
            upgraded.script("PRAGMA journal_mode=WAL")?;
            let binding = authority.partition_binding(&leaf)?;
            authority.verify()?;
            commit.require()?;
            #[cfg(test)] bound_commit_checkpoint(3)?;
            commit.publish(|| self.witness.rows("UPDATE heads SET head=?, schemahash=?, active_leaf=?, active_object=? WHERE key=? AND head=? AND active_leaf=? AND active_object=?",
                &[&next,&schema,&leaf,&binding,&key,&previous,&rows[0][0],&rows[0][1]]).map(|_| ()))?;
            if self.witness.scalar("SELECT changes()", &[])? != "1" {return Err("partition migration changed".into())}
            #[cfg(test)] bound_commit_checkpoint(4)?;
            self.cached = Some((key.clone(), upgraded));
        }
        authority.verify()?;Ok(key)
    }
}
pub struct Host {
    pub(crate) profile: crate::capability::Profile,
    pub(crate) auth: authority::Authority,
    storage: Mutex<Option<Storage>>,
    protected: Option<(PathBuf,String)>,
    #[cfg(feature="encrypted-storage")]
    bound: Option<std::sync::Arc<crate::production_runtime::repository_authority::RepositoryAuthority>>,
    pub(crate) library_busy:std::sync::atomic::AtomicBool,
    pub(crate) fixture_dir: std::path::PathBuf,
    pub(crate) dreaming: crate::dreaming::Engine,
}
impl Host {
    // The embedding native host supplies the root. No command accepts a path.
    pub fn open(root: &Path) -> R<Self> {
        Self::open_with_profile(root, crate::capability::Profile::ManualFirstC)
    }
    #[cfg(any(test, feature="model-evaluation"))]
    pub fn open_research(root: &Path) -> R<Self> {
        Self::open_with_profile(root, crate::capability::Profile::AdaptiveResearch)
    }
    fn open_with_profile(root: &Path, profile: crate::capability::Profile) -> R<Self> {
        Ok(Self {
                profile,
                auth: Authority::default(),
                library_busy:Default::default(),
                fixture_dir: root.parent().and_then(Path::parent).unwrap_or(root).join("synthetic-documents"),
                dreaming: Default::default(),
                storage: Mutex::new(Some(Storage::open(root)?)),
                protected: None,
                #[cfg(feature="encrypted-storage")] bound:None,
            })
    }
    /// Supported only for the isolated Phase8B local-device candidate; never a live profile.
    pub fn open_encrypted_candidate(root:&Path,owner:&str)->R<Self>{
        #[cfg(not(feature="encrypted-storage"))]
        {let _=(root,owner);Err("encrypted candidate backend unavailable".into())}
        #[cfg(feature="encrypted-storage")]
        {
            crate::keys::candidate_root(root,owner)?;
            Ok(Self{profile:crate::capability::Profile::ManualFirstC,auth:Authority::default(),
                storage:Mutex::new(Some(Storage::open_mode(root,Some(owner))?)),protected:Some((root.into(),owner.into())),
                bound:None,
                library_busy:Default::default(),fixture_dir:root.join("unsupported-document-selection"),dreaming:Default::default()})
        }
    }
    #[cfg(feature="encrypted-storage")]
    pub(crate) fn open_bound(authority:std::sync::Arc<crate::production_runtime::repository_authority::RepositoryAuthority>)->R<Self>{
        let owner=authority.owner().to_owned();
        let storage=Storage::open_bound(authority.clone())?;
        Ok(Self{profile:crate::capability::Profile::ManualFirstC,auth:Authority::default(),storage:Mutex::new(Some(storage)),
            protected:Some((PathBuf::new(),owner)),bound:Some(authority),library_busy:Default::default(),
            fixture_dir:PathBuf::from("production-selection-requires-native-picker"),dreaming:Default::default()})
    }
    pub fn is_encrypted_storage(&self)->bool{self.protected.is_some()}
    pub fn is_profile_locked(&self)->bool{self.storage.lock().map(|s|s.is_none()).unwrap_or(true)}
    /// Close every codec connection and release/zeroize the native key on explicit lock.
    pub fn lock_profile(&self)->R<()>{
        self.auth.revoke();
        if self.protected.is_none(){return Err("protected profile required".into())}
        self.storage.lock().map_err(|_|"storage unavailable")?.take();Ok(())
    }
    /// Unlock loads only this profile's DPAPI key; it never restores an old grant.
    pub fn unlock_profile(&self)->R<()>{
        self.auth.revoke();let (root,owner)=self.protected.as_ref().ok_or("protected profile required")?;
        #[cfg(feature="encrypted-storage")]
        if let Some(authority)=&self.bound{
            let mut state=self.storage.lock().map_err(|_|"storage unavailable")?;
            if state.is_none(){*state=Some(Storage::open_bound(authority.clone())?)}return Ok(())
        }
        crate::keys::candidate_root(root,owner)?;
        let mut state=self.storage.lock().map_err(|_|"storage unavailable")?;
        if state.is_none(){*state=Some(Storage::open_mode(root,Some(owner))?)}Ok(())
    }
    // Only the native local-profile issuer calls this metadata registry. Its
    // tombstones live in the encrypted external witness, never inside a restored
    // partition. These methods issue no grant and expose no renderer setter.
    pub(crate) fn native_projects(&self, initial:&str)->R<Vec<Vec<String>>> {
        let commit=self.auth.native_commit_check()?;
        let mut state=self.storage.lock().map_err(|_|"storage unavailable")?;
        let s=state.as_mut().ok_or("protected profile locked")?;
        let exists=s.witness.scalar("SELECT count(*) FROM sqlite_schema WHERE name='native_projects'",&[])?=="1";
        if !exists {s.witness.script("BEGIN IMMEDIATE; CREATE TABLE native_projects(id TEXT PRIMARY KEY,deleted INTEGER NOT NULL CHECK(deleted IN(0,1))); CREATE TABLE native_project_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),current TEXT NOT NULL REFERENCES native_projects(id));")?;
            let result=(||{s.witness.rows("INSERT INTO native_projects VALUES(?,0)",&[initial])?;s.witness.rows("INSERT INTO native_project_state VALUES(1,?)",&[initial])?;commit.require()?;s.witness.script("COMMIT")})();
            if result.is_err(){let _=s.witness.script("ROLLBACK");}result?;}
        s.witness.rows("SELECT p.id,p.deleted,CASE WHEN p.id=s.current THEN 1 ELSE 0 END FROM native_projects p CROSS JOIN native_project_state s WHERE s.singleton=1 ORDER BY p.id LIMIT 33",&[])
    }
    pub(crate) fn native_project_change(&self, id:&str, action:&str, approved:impl Fn()->R<()>)->R<String> {
        let commit=self.auth.native_commit_check()?;
        if !uuid::Uuid::parse_str(id).is_ok_and(|v|v.get_version_num()==4 && v.to_string()==id){return Err("native project identity invalid".into());}
        let mut state=self.storage.lock().map_err(|_|"storage unavailable")?;let s=state.as_mut().ok_or("protected profile locked")?;
        s.witness.script("BEGIN IMMEDIATE")?;
        let result=(||{let mut selected=id.to_string();match action {
            "delete"=>{
                if s.witness.scalar("SELECT count(*) FROM native_projects WHERE deleted=0",&[])?.parse::<u32>().map_err(|_|"native project registry invalid")?<2 {return Err("last local project cannot be removed".into());}
                if s.witness.scalar("SELECT deleted FROM native_projects WHERE id=?",&[id])?!="0"{return Err("native project unavailable".into());}
                s.witness.rows("UPDATE native_projects SET deleted=1 WHERE id=? AND deleted=0",&[id])?;
                let old=s.witness.scalar("SELECT current FROM native_project_state WHERE singleton=1",&[])?;
                selected=if old==id{s.witness.scalar("SELECT id FROM native_projects WHERE deleted=0 ORDER BY id LIMIT 1",&[])?}else{old};
            },
            "create"=>{
                if s.witness.scalar("SELECT count(*) FROM native_projects",&[])?.parse::<u32>().map_err(|_|"native project registry invalid")?>=32{return Err("native project registry limit".into());}
                s.witness.rows("INSERT INTO native_projects VALUES(?,0)",&[id])?;
            },
            "switch"=>{if s.witness.scalar("SELECT deleted FROM native_projects WHERE id=?",&[id])?!="0"{return Err("native project unavailable".into());}},
            _=>return Err("native project action invalid".into()),
        }
        s.witness.rows("UPDATE native_project_state SET current=? WHERE singleton=1",&[&selected])?;
        if s.witness.scalar("SELECT count(*) FROM native_project_state WHERE singleton=1 AND current=?",&[&selected])?!="1"{return Err("quarantine: native project state unavailable".into());}
        approved()?;commit.require()?;
        s.witness.script("COMMIT")?;Ok(selected)})();
        if result.is_err(){let _=s.witness.script("ROLLBACK");}result
    }
    // Reconstruct the preceding schema on an isolated encrypted test repository
    // without moving its authority or changing any real profile.
    #[cfg(all(test,feature="encrypted-storage"))]
    pub(crate) fn fixture_legacy_chat_schema(&self) -> R<()> {
        let guard=self.storage.lock().map_err(|_|"fixture unavailable")?;
        let storage=guard.as_ref().ok_or("fixture locked")?;
        let (key,db)=storage.cached.as_ref().ok_or("fixture not selected")?;
        db.script("BEGIN IMMEDIATE; DROP VIEW protected_invalid; DROP TABLE protected_inputs; DROP TABLE protected_suggestions; DROP TABLE protected_turns; PRAGMA user_version=5; COMMIT")?;
        storage.witness.rows("UPDATE heads SET schemahash=? WHERE key=?",&[&Storage::schema(db)?,key])?;
        Ok(())
    }
    pub(crate) fn transaction<T>(&self, c: &Caller, l: &Lease, p: Purpose,
        mutate: bool, f: impl FnOnce(&Db, &Binding) -> R<T>) -> R<T> {
        self.transaction_checked(c,l,p,mutate,||Ok(()),f)
    }
    pub(crate) fn transaction_checked<T,G>(&self,c:&Caller,l:&Lease,p:Purpose,mutate:bool,
        final_check:impl Fn()->R<G>,f:impl FnOnce(&Db,&Binding)->R<T>)->R<T> {
        self.require_purpose(p)?;
        let b = self.auth.guard(c, l, p, |b| Ok(b.clone()))?;
        if self.protected.as_ref().is_some_and(|(_,owner)|owner!=&b.owner){return Err("protected profile owner mismatch".into())}
        let mut state = self.storage.lock().map_err(|_| "storage unavailable")?;
        let s=state.as_mut().ok_or("protected profile locked")?;
        let key =
            self.auth.guard_commit(c, l, p,
                    |_,commit|
                        s.select(&b, (matches!(p,Purpose::Write|Purpose::Migrate|Purpose::ChatManage|Purpose::ChatIndex) || (p == Purpose::Library && mutate && self.is_encrypted_storage())), matches!(p,Purpose::ChatManage|Purpose::ChatIndex|Purpose::ChatRecall|Purpose::Learn|Purpose::Dream), p == Purpose::Dream, p == Purpose::Library,commit))?;
        let db = &s.cached.as_ref().unwrap().1;
        db.script(if mutate { "BEGIN IMMEDIATE" } else { "BEGIN" })?;
        let start = db.changes();
        let result =
            (||
                        {
                            let value = f(db, &b)?;
                            if mutate && db.changes()!=start && db.scalar("PRAGMA user_version",&[])?=="6" {
                                crate::protected_chat::remove_stale(db)?;
                            }
                            self.auth.guard_commit(c, l, p,
                                |_,commit|
                                    {
                                        #[cfg(feature="encrypted-storage")]
                                        if let Some(authority)=&s.bound{authority.verify()?;}
                                        if mutate && db.changes() != start {
                                            let next = Uuid::new_v4().to_string();
                                            #[cfg(feature="encrypted-storage")]
                                            let previous=if s.bound.is_some(){Some(db.scalar("SELECT head FROM partition",&[])?)}else{None};
                                            db.rows("UPDATE partition SET head=?", &[&next])?;
                                            commit.require()?;
                                            #[cfg(feature="encrypted-storage")]
                                            if let Some(authority)=&s.bound {
                                                let old=previous.as_ref().ok_or("native previous revision required")?;
                                                let record=s.witness.rows("SELECT schemahash,active_leaf,active_object FROM heads WHERE key=? AND head=?",&[&key,old])?;
                                                let record=record.first().ok_or("native commit witness changed")?;
                                                let object=authority.partition_binding(&record[1])?;
                                                if object!=record[2]{return Err("quarantine: native partition object changed".into())}
                                                s.witness.script("BEGIN IMMEDIATE")?;
                                                let prepared=(||{
                                                    s.witness.rows("INSERT INTO pending_commits VALUES(?,?,?,?,?,?)",&[&key,old,&next,&record[1],&record[0],&object])?;
                                                    s.witness.rows("UPDATE heads SET head=? WHERE key=? AND head=?",&[&next,&key,old])?;
                                                    if s.witness.scalar("SELECT changes()",&[])?!="1"{return Err("native commit witness changed".into())}
                                                    commit.require()?;
                                                    s.witness.script("COMMIT")
                                                })();
                                                if prepared.is_err(){let _=s.witness.script("ROLLBACK");}prepared?;
                                                #[cfg(test)] bound_commit_checkpoint(1)?;
                                            } else {
                                                s.witness.rows("UPDATE heads SET head=? WHERE key=?",&[&next,&key])?;
                                            }
                                            #[cfg(not(feature="encrypted-storage"))]
                                            s.witness.rows("UPDATE heads SET head=? WHERE key=?",&[&next,&key])?;

                                            #[cfg(test)]
                                            if crate::tests::FAIL_AFTER_WITNESS.with(|f|
                                                        f.replace(false)) {
                                                return Err("synthetic interrupted commit".into())
                                            }
                                        }
                                        if mutate {
                                            commit.publish(|| {
                                                let _publication_guard = final_check()?;
                                                db.script("COMMIT")
                                            })?;
                                        } else {
                                            commit.require()?;
                                            db.script("COMMIT")?;
                                        }
                                        #[cfg(feature="encrypted-storage")]
                                        if mutate && db.changes()!=start && s.bound.is_some(){
                                            #[cfg(test)] bound_commit_checkpoint(2)?;
                                            commit.require()?;
                                            s.witness.rows("DELETE FROM pending_commits WHERE key=?",&[&key])?;
                                        }
                                        Ok(value)
                                    })
                        })();
        if result.is_err() { let _ = db.script("ROLLBACK"); }
        result
    }
    pub fn create(&self, c: &Caller, l: &Lease, e: &Entry) -> R<String> {
        self.batch(c, l, std::slice::from_ref(e))?;
        Ok(e.id.clone())
    }
    pub fn batch(&self, c: &Caller, l: &Lease, rows: &[Entry]) -> R<()> {
        if rows.is_empty() || rows.len() > 512 {
            return Err("invalid batch".into())
        }
        self.transaction(c, l, Purpose::Write, true,
            |db, _|
                {
                    for e in rows {
                        let t = now();
                        insert(db, e, initial(&e.kind), "user", t, t)?
                    }
                    Ok(())
                })
    }
    pub fn get(&self, c: &Caller, l: &Lease, id: &str) -> R<Record> {
        self.transaction(c, l, Purpose::Read, false,
            |db, _| row(db, id, true))
    }
    pub fn list(&self, c: &Caller, l: &Lease, limit: u32) -> R<Vec<Record>> {
        bounds(limit)?;
        self.transaction(c, l, Purpose::Read, false,
            |db, _|
                {
                    db.rows(&format!("SELECT {FIELDS} FROM memories WHERE {VISIBLE} ORDER BY updated DESC,id LIMIT ?"),
                                        &[&limit.to_string()])?.iter().map(|r| parse(r)).collect()
                })
    }
    pub fn search(&self, c: &Caller, l: &Lease, query: &str, limit: u32)
        -> R<Vec<Record>> {
        self.query(c, l, Purpose::Read, query, limit)
    }
    pub(crate) fn query(&self, c: &Caller, l: &Lease, p: Purpose, query: &str,
        limit: u32) -> R<Vec<Record>> {
        bounds(limit)?;
        text(query, 256)?;
        let expr =
            query.split(|c: char|
                                        !c.is_alphanumeric()).filter(|s|
                                    !s.is_empty()).take(12).map(|s|
                            format!("\"{s}\"")).collect::<Vec<_>>().join(" AND ");
        self.transaction(c, l, p, false,
            |db, _|
                {
                    if expr.is_empty() { return Ok(Vec::new()) }
                    let rows =
                        db.hot_rows(SEARCH, &[&expr, &limit.to_string()])?;
                    db.rows("INSERT INTO retrieval_audit(count,at) VALUES(?,?)",
                            &[&rows.len().to_string(), &now().to_string()])?;
                    db.script("DELETE FROM retrieval_audit WHERE seq<=(SELECT max(seq)-256 FROM retrieval_audit)")?;
                    rows.iter().map(|r| parse(r)).collect()
                })
    }
    pub fn update(&self, c: &Caller, l: &Lease, e: &Entry, rev: u64)
        -> R<u64> {
        self.transaction(c, l, Purpose::Write, true,
            |db, _|
                {
                    e.validate()?;
                    let old = check(db, &e.id, rev)?;
                    if (old.sensitive && !e.sensitive) ||
                            !matches!(old.status.as_str(),"active"|"verified") {
                        return Err("edit denied".into())
                    }
                    attach_markers(db, e)?;
                    db.rows("UPDATE memories SET title=?,content=?,kind=?,status=?,sensitive=?,pinned=?,tags=?,keywords=?,confidence=?,updated=?,revision=revision+1,fingerprint=? WHERE id=?",
                            &[&e.title, &e.content, &e.kind, initial(&e.kind),
                                        bit(e.sensitive), bit(e.pinned), &json!(e.tags).to_string(),
                                        &json!(e.keywords).to_string(), &e.confidence.to_string(),
                                        &now().to_string(),
                                        &sha(normalized(&e.content)?.as_bytes()), &e.id])?;
                    version(db, &e.id, "user", &e.evidence)?;
                    Ok(rev + 1)
                })
    }
    pub fn delete(&self, c: &Caller, l: &Lease, id: &str, rev: u64) -> R<()> {
        self.transaction(c, l, Purpose::Delete, true,
            |db, _| { check(db, id, rev)?; erase(db, id) })
    }
    pub fn history(&self, c: &Caller, l: &Lease, id: &str) -> R<Rows> {
        self.transaction(c, l, Purpose::Read, false,
            |db, _|
                {
                    row(db, id, true)?;
                    db.rows("SELECT revision,snapshot,actor,evidence,at FROM versions WHERE id=? ORDER BY revision",
                        &[id])
                })
    }
    pub fn provenance(&self, c: &Caller, l: &Lease, id: &str) -> R<Rows> {
        self.transaction(c, l, Purpose::Read, false,
            |db, _|
                {
                    row(db, id, true)?;
                    db.rows("SELECT revision,evidence,actor,at FROM sources WHERE id=? ORDER BY revision,evidence",
                        &[id])
                })
    }
    pub fn add_source(&self, c: &Caller, l: &Lease, id: &str, rev: u64,
        evidence: &str) -> R<()> {
        text(evidence, 512)?;
        self.transaction(c, l, Purpose::Write, true,
            |db, _|
                {
                    check(db, id, rev)?;
                    db.rows("INSERT OR IGNORE INTO sources VALUES(?,?,?,'user',?)",
                            &[id, &rev.to_string(), evidence, &now().to_string()])?;
                    Ok(())
                })
    }
    pub fn review(&self, c: &Caller, l: &Lease, id: &str, rev: u64,
        evidence: &str, status: &str, target: Option<&str>) -> R<u64> {
        text(evidence, 512)?;
        self.transaction(c, l, Purpose::Review, true,
            |db, _|
                {
                    let old = check(db, id, rev)?;
                    if !matches!(status,"verified"|"obsolete"|"superseded") ||
                            (status == "verified" &&
                                    (old.sensitive ||
                                            matches!(old.status.as_str(),"obsolete"|"superseded"))) {
                        return Err("review denied".into())
                    }
                    if status == "superseded" {
                        let t = target.ok_or("missing replacement")?;
                        row(db, t, true)?;
                        db.rows("INSERT INTO relationships VALUES(?,?,'superseded-by')",
                                &[id, t])?;
                    }
                    let kind =
                        if status == "verified" &&
                                matches!(old.kind.as_str(),"hypothesis"|"unverified"|"conflicting"|"obsolete")
                            {
                            "user-fact"
                        } else { &old.kind };
                    db.rows("UPDATE memories SET revision=revision+1,status=?,kind=?,updated=? WHERE id=?",
                            &[status, kind, &now().to_string(), id])?;
                    version(db, id, "user", evidence)?;
                    Ok(rev + 1)
                })
    }
    pub fn suggest(&self, c: &Caller, l: &Lease, e: &Entry) -> R<String> {
        self.transaction(c, l, Purpose::Suggest, true,
            |db, _|
                {
                    if e.pinned ||
                            !matches!(e.kind.as_str(),"hypothesis"|"unverified") {
                        return Err("unreviewed suggestion".into())
                    }
                    let t = now();
                    insert(db, e, "pending", "model", t, t)?;
                    Ok(e.id.clone())
                })
    }
    pub fn create_version(&self, c: &Caller, l: &Lease, id: &str, rev: u64,
        evidence: &str) -> R<u64> {
        text(evidence, 512)?;
        self.transaction(c, l, Purpose::Write, true,
            |db, _|
                {
                    check(db, id, rev)?;
                    db.rows("UPDATE memories SET revision=revision+1,updated=? WHERE id=?",
                            &[&now().to_string(), id])?;
                    version(db, id, "user", evidence)?;
                    Ok(rev + 1)
                })
    }
    pub fn feedback(&self, c: &Caller, l: &Lease, id: &str, rev: u64,
        kind: &str, evidence: &str) -> R<()> {
        let confirmed = matches!(kind,"confirmed-solution"|"confirmed-error");
        let channel =
            match kind {
                "helpful" | "incorrect" | "correction" => "feedback",
                "candidate" | "pending-validation" | "conflict" | "obsolete" |
                    "confirmed-solution" | "confirmed-error" => "learning",
                _ =>
                    return Err("disabled event or independent verifier required".into()),
            };
        text(evidence, 512)?;
        self.transaction(c, l,
            if confirmed { Purpose::VerifyOutcome } else { Purpose::Review },
            true,
            |db, _|
                {
                    let r = check(db, id, rev)?;
                    if confirmed && r.status != "verified" {
                        return Err("verified evidence required".into())
                    }
                    db.rows("INSERT INTO events(id,revision,channel,kind,evidence,at) VALUES(?,?,?,?,?,?)",
                            &[id, &rev.to_string(), channel, kind, evidence,
                                        &now().to_string()])?;
                    Ok(())
                })
    }
    pub fn rebuild(&self, c: &Caller, l: &Lease) -> R<()> {
        self.transaction(c, l, Purpose::Index, true,
            |db, _|
                db.script("DELETE FROM lexical; INSERT INTO lexical(rowid,title,content,tags,keywords) SELECT rowid,title,content,tags,keywords FROM memories WHERE status IN ('active','verified') AND sensitive=0;"))
    }
    pub(crate) fn snapshot_catalog(&self, c: &Caller, l: &Lease) -> R<Vec<SnapshotReceipt>> {
        self.require_purpose(Purpose::Read)?;
        let state = self.storage.lock().map_err(|_| "storage unavailable")?;
        let s = state.as_ref().ok_or("protected profile locked")?;
        let binding = self.auth.guard(c, l, Purpose::Read, |b| Ok(b.clone()))?;
        if s.key.is_none() || !self.protected.as_ref().is_some_and(|(_, owner)| owner == &binding.owner) {
            return Err("encrypted local profile required".into());
        }
        // The encrypted witness is independent of the snapshot and primary
        // partition. Do not open a corrupt/missing primary merely to list its
        // same-profile receipts: that would make safe recovery unreachable.
        let (key, _) = pathkey(&binding)?;
        #[cfg(feature="encrypted-storage")]
        if s.bound.is_some() && !s.witness.rows("SELECT 1 FROM pending_commits WHERE key=?",&[&key])?.is_empty(){return Err("native partition commit recovery required".into())}
        let rows = s.witness.rows("SELECT receipts.id,receipts.head,CASE WHEN receipts.head=heads.head THEN 1 ELSE 0 END FROM receipts JOIN heads USING(key) WHERE key=? ORDER BY receipts.rowid DESC LIMIT 100", &[&key])?;
        let receipts = rows.into_iter().map(|row| {
            if row.len() != 3 || row[0].len() != 32 || !row[0].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || !Uuid::parse_str(&row[1]).is_ok_and(|id| id.to_string() == row[1]) || !matches!(row[2].as_str(), "0" | "1") {
                return Err("snapshot receipt unavailable".into());
            }
            Ok(SnapshotReceipt { id: row[0].clone(), head: row[1].clone(), fresh: row[2] == "1" })
        }).collect::<R<Vec<_>>>()?;
        self.auth.guard(c, l, Purpose::Read, |_| Ok(receipts))
    }
    pub fn backup(&self, c: &Caller, l: &Lease) -> R<String> {
        self.require_purpose(Purpose::Backup)?;
        let mut state = self.storage.lock().map_err(|_| "storage unavailable")?;
        let s=state.as_mut().ok_or("protected profile locked")?;
        let binding =
            self.auth.guard(c, l, Purpose::Backup, |b| Ok(b.clone()))?;
        if self.protected.as_ref().is_some_and(|(_,owner)|owner!=&binding.owner){return Err("protected profile owner mismatch".into())}
        let key = self.auth.guard_commit(c,l,Purpose::Backup,|_,commit|s.select(&binding, false, false, false, false,commit))?;
        let db = &s.cached.as_ref().unwrap().1;
        if db.scalar("PRAGMA user_version",&[])?=="5" && s.key.is_none() {return Err("room-scoped library export unsupported".into())}
        if s.key.is_none() && !db.rows("SELECT 1 FROM memories WHERE sensitive=1 LIMIT 1",
                            &[])?.is_empty() {
            return Err("sensitive partition".into())
        }
        let id = Uuid::new_v4().simple().to_string();
        #[cfg(feature="encrypted-storage")]
        if let Some(authority)=&s.bound {
            let head=s.validate(db,&key,&binding,&binding.scope.key()?)?;
            let digest=authority.snapshot_create(&id,db,s.key.as_ref().ok_or("native key unavailable")?)?;
            self.auth.guard_commit(c,l,Purpose::Backup,|_,commit|{
                authority.verify()?;
                if s.witness.scalar("SELECT head FROM heads WHERE key=?",&[&key])?!=head{return Err("snapshot revision changed".into())}
                commit.require()?;
                s.witness.rows("INSERT INTO receipts VALUES(?,?,?,?)",&[&id,&key,&head,&digest])?;Ok(())
            })?;return Ok(id)
        }
        let path = s.root.join("snapshots").join(format!("{id}.sqlite"));
        dbpath(&path)?;
        let temp = Draft(path.clone());
        {
            let out = s.connection(&path, false)?;
            db.backup_to(&out)?;
            out.script("PRAGMA journal_mode=DELETE;")?;
            integrity(&out)?;
        }
        let hash = file_hash(&path)?;
        let head = db.scalar("SELECT head FROM partition", &[])?;
        self.auth.guard_commit(c, l, Purpose::Backup,
                |_,commit|
                    {
                        commit.require()?;
                        s.witness.rows("INSERT INTO receipts VALUES(?,?,?,?)",
                                &[&id, &key, &head, &hash])?;
                        Ok(())
                    })?;
        temp.keep();
        Ok(id)
    }
    pub fn restore(&self, c: &Caller, l: &Lease, id: &str) -> R<()> {
        self.require_purpose(Purpose::Restore)?;
        let mut state = self.storage.lock().map_err(|_| "storage unavailable")?;
        let s=state.as_mut().ok_or("protected profile locked")?;
        let b = self.auth.guard(c, l, Purpose::Restore, |b| Ok(b.clone()))?;
        if self.protected.as_ref().is_some_and(|(_,owner)|owner!=&b.owner){return Err("protected profile owner mismatch".into())}
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid artifact".into())
        }
        let (key, scope) = pathkey(&b)?;
        let receipts =
            s.witness.rows("SELECT digest FROM receipts JOIN heads USING(key) WHERE receipts.id=? AND key=? AND receipts.head=heads.head",
                    &[id, &key])?;
        let expected =
            receipts.first().ok_or("quarantine: missing or stale receipt")?;
        #[cfg(feature="encrypted-storage")]
        if let Some(authority)=s.bound.clone(){
            let crypt=s.key.as_ref().ok_or("native key unavailable")?;
            let snapshot=authority.snapshot_reader(id,&expected[0],crypt)?;
            let head=s.validate(&snapshot,&key,&b,&scope)?;
            let old=s.witness.scalar("SELECT active_leaf FROM heads WHERE key=? AND head=?",&[&key,&head])?;
            let old_object=s.witness.scalar("SELECT active_object FROM heads WHERE key=? AND head=?",&[&key,&head])?;
            let (leaf,prepared)=authority.prepare_restore(&snapshot,crypt)?;
            let new_object=prepared.binding()?;
            {let verified=prepared.reader(crypt)?;s.validate(&verified,&key,&b,&scope)?;integrity(&verified)?;}
            s.cached=None;
            self.auth.guard_commit(c,l,Purpose::Restore,|_,commit|{
                authority.verify()?;s.witness.script("BEGIN IMMEDIATE")?;
                let result=(||{
                    if s.witness.scalar("SELECT count(*) FROM receipts JOIN heads USING(key) WHERE receipts.id=? AND key=? AND receipts.head=heads.head AND heads.head=? AND receipts.digest=?",&[id,&key,&head,&expected[0]])?!="1"{
                        return Err("quarantine: restore receipt is stale".into())
                    }
                    s.witness.rows("UPDATE heads SET active_leaf=?,active_object=? WHERE key=? AND head=? AND active_leaf=? AND active_object=?",&[&leaf,&new_object,&key,&head,&old,&old_object])?;
                    if s.witness.scalar("SELECT changes()",&[])?!="1"{return Err("restore generation changed".into())}
                    #[cfg(test)] crate::production_runtime::repository_authority::restore_checkpoint(1)?;
                    commit.require()?;
                    s.witness.script("COMMIT")
                })();
                if result.is_err(){let _=s.witness.script("ROLLBACK");}result?;
                #[cfg(test)] crate::production_runtime::repository_authority::restore_checkpoint(2)?;
                // The witness COMMIT is installation. A crash before selects
                // the old generation, after selects the synced new generation.
                authority.retain_installed(leaf,prepared)
            })?;return Ok(())
        }
        let path = s.root.join("snapshots").join(format!("{id}.sqlite"));
        dbpath(&path)?;
        no_sidecars(&path)?;
        if file_hash(&path)? != expected[0] {
            return Err("quarantine: digest mismatch".into())
        }
        let snapshot = s.connection(&path, true)?;
        s.validate(&snapshot, &key, &b, &scope)?;
        if snapshot.scalar("PRAGMA user_version",&[])?=="5" && s.key.is_none(){return Err("room-scoped library restore unsupported".into())}
        integrity(&snapshot)?;
        let draft =
            Draft(s.root.join("partitions").join(format!("{}.pending",Uuid::new_v4())));
        {
            let dst = s.connection(&draft.0, false)?;
            snapshot.backup_to(&dst)?;
            dst.script("PRAGMA journal_mode=DELETE")?;
            integrity(&dst)?;
        }
        s.cached = None;
        let dest = s.path(&key);
        dbpath(&dest)?;
        no_sidecars(&dest)?;
        self.auth.guard_commit(c, l, Purpose::Restore,
            |_,commit| {
                commit.require()?;
                fs::rename(&draft.0,&dest).map_err(|_|"cannot install verified snapshot".into())
            })

    }
}
struct Draft(PathBuf);
impl Draft {
    fn keep(mut self) { self.0.clear(); }
}
impl Drop for Draft {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}
fn no_sidecars(p: &Path) -> R<()> {
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut name = p.as_os_str().to_owned();
        name.push(suffix);
        if Path::new(&name).exists() {
            return Err("unexpected SQLite sidecar; recovery review required".into())
        }
    }
    Ok(())
}
pub(crate) fn integrity(db: &Db) -> R<()> {
    if db.scalar("PRAGMA integrity_check", &[])? != "ok" ||
            !db.rows("PRAGMA foreign_key_check", &[])?.is_empty() {
        Err("invalid snapshot".into())
    } else { Ok(()) }
}
fn file_hash(p: &Path) -> R<String> {
    use std::io::Read;
    let mut file = File::open(p).map_err(|_| "missing artifact")?;
    let mut h = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|_| "artifact read")?;
        if n == 0 { break }
        h.update(&buf[..n])
    }
    Ok(format!("{:x}",h.finalize()))
}
fn bounds(n: u32) -> R<()> {
    if (1..=100).contains(&n) { Ok(()) } else { Err("invalid limit".into()) }
}
pub(crate) const SEARCH: &str =
    "SELECT m.id,m.title,m.content,m.kind,m.revision,m.status,m.sensitive,m.pinned,m.tags,m.keywords,m.confidence,m.created,m.updated FROM lexical JOIN memories m ON m.rowid=lexical.rowid WHERE lexical MATCH ? AND m.status IN ('active','verified') AND m.sensitive=0 ORDER BY bm25(lexical,5,1,3,2),m.pinned DESC,(m.status='verified') DESC,m.updated DESC,m.id LIMIT ?";
