//! Scoped synthetic library. All reads and writes pass through the existing native repository.
use crate::{cross_chat::{Room,Retriever},sql::{Db,R},*};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use std::time::{Duration,Instant};

use std::sync::atomic::{AtomicBool, Ordering};
/// Scope is supplied only by native authority. Research rooms retain their old
/// identity encoding; encrypted local profiles never synthesize a research Room.
#[derive(Clone)]
pub(crate) struct LibraryContext { key: String, scope: Scope, research: Option<Room> }
impl LibraryContext {
    pub(crate) fn id(&self) -> &str { &self.key }
    fn scope(&self) -> Scope { self.scope.clone() }
}
impl From<Room> for LibraryContext {
    fn from(room: Room) -> Self { Self { key: room.id().into(), scope: room.scope(), research: Some(room) } }
}
impl From<&LibraryContext> for LibraryContext { fn from(value: &LibraryContext) -> Self { value.clone() } }
impl Serialize for LibraryContext {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.research { Some(room) => room.serialize(serializer), None => self.key.serialize(serializer) }
    }
}
impl Host {
    pub(crate) fn library_tx<T>(&self, c: &Caller, l: &Lease, purpose: Purpose, mutate: bool,
        f: impl FnOnce(&Db, &LibraryContext, &crate::authority::Binding) -> R<T>) -> R<T> {
        if !self.is_encrypted_storage() {
            return self.room_tx(c, l, purpose, mutate, |db, room, binding| f(db, &room.into(), binding));
        }
        self.transaction(c, l, purpose, mutate, |db, binding| {
            let canonical = |value: &str| uuid::Uuid::parse_str(value)
                .is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == value);
            let project = binding.scope.project.as_deref().ok_or("native project required")?;
            // transaction already verifies the issued caller/lease, purpose and
            // native runtime boundary. Admit only the two exact native pairs.
            let native = (c.app == crate::local_identity::CANDIDATE_APP && c.webview == crate::local_identity::CANDIDATE_WINDOW)
                || (c.app == crate::local_identity::PRODUCTION_APP && c.webview == crate::local_identity::PRODUCTION_WINDOW);
            if !native
                || binding.private || binding.scope.kind != "project" || binding.scope.persona.is_some()
                || binding.scope.room.is_some() || !canonical(project)
                || !binding.owner.strip_prefix("local-profile/").is_some_and(canonical) {
                return Err("trusted native library scope required".into());
            }
            let context = LibraryContext { key: format!("local-project/{project}"), scope: binding.scope.clone(), research: None };
            // The v5 foreign-key column is named room for historical reasons.
            // This native storage context is a project, never a conversation or
            // a synthetic Room. No chat indexing/recall authority is issued.
            if mutate {db.rows("INSERT OR IGNORE INTO chat_rooms(id) VALUES(?)", &[context.id()])?;}
            f(db, &context, binding)
        })
    }
    fn library_cancelled(&self, c: &Caller, l: &Lease) -> bool {
        self.auth.guard(c, l, Purpose::Library, |_| Ok(())).is_err()
            || (!self.is_encrypted_storage() && self.auth.room(c, l).is_err())
    }
}
struct IndexPermit<'a>(&'a AtomicBool);
impl Drop for IndexPermit<'_>{fn drop(&mut self){self.0.store(false,Ordering::Release)}}
mod parse;
pub mod selection;
mod graph;
mod retrieve;
pub use graph::{GraphAction,NodeKind,Relation};
pub use retrieve::Bounds;
fn identity(parts:Value)->String{sha(parts.to_string().as_bytes())}
fn first(rows:Vec<Vec<String>>)->R<Vec<String>>{rows.into_iter().next().ok_or_else(||"record unavailable".into())}
fn num(s:&str)->R<u64>{s.parse().map_err(|_|"invalid stored revision".into())}
fn denied(db:&Db,room:&LibraryContext,kind:&str,id:&str)->R<bool>{
    Ok(db.scalar("SELECT EXISTS(SELECT 1 FROM kg_denied WHERE room=? AND kind=? AND id=?)",&[room.id(),kind,id])?=="1")
}
fn history(db:&Db,room:&LibraryContext,id:&str,revision:u64,action:&str)->R<()>{
    db.rows("INSERT INTO kg_history VALUES(?,?,?,?,?)",&[room.id(),id,&revision.to_string(),action,&now().to_string()])?;Ok(())
}
impl Host{
    pub fn library_files(&self,c:&Caller,l:&Lease)->R<Vec<String>>{
        self.library_tx(c,l,Purpose::Library,false,|_,_,_|Ok(parse::catalog().into_iter().map(|v|v.name).collect()))
    }
    pub fn library_import(&self,c:&Caller,l:&Lease,file:&str,expected:u64,size:usize,overlap:usize)->R<String>{
        self.library_tx(c,l,Purpose::Library,false,|_,_,_|Ok(()))?;
        self.library_busy.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).map_err(|_|"indexer busy")?;
        let _permit=IndexPermit(&self.library_busy);
        let epoch=self.dreaming.work_epoch();let start=Instant::now();
        let check=||{
            if self.dreaming.interrupted(epoch)||start.elapsed()>Duration::from_secs(15){return Err("indexing paused or expired".into())}
            self.auth.guard(c,l,Purpose::Library,|_|Ok(()))
        };
        let doc=parse::parse(&self.fixture_dir,file,size,overlap,check)?;
        self.install_document(c,l,&doc,expected,size,overlap,epoch)
    }
    fn install_document(&self,c:&Caller,l:&Lease,doc:&parse::Document,expected:u64,size:usize,overlap:usize,epoch:u64)->R<String>{
        self.install_checked(c,l,doc,expected,size,overlap,epoch,||{})
    }
    fn install_checked(&self,c:&Caller,l:&Lease,doc:&parse::Document,expected:u64,size:usize,overlap:usize,epoch:u64,mut after_chunk:impl FnMut())->R<String>{
        self.library_tx(c,l,Purpose::Library,true,|db,room,b|{
            let check=||if self.dreaming.interrupted(epoch){Err("indexing paused for foreground".to_owned())}else{self.auth.guard(c,l,Purpose::Library,|_|Ok(()))};
            check()?;
            let s=&doc.spec;let id=identity(json!([b.owner,b.scope,room,"document",s.slot]));
            if db.scalar("SELECT EXISTS(SELECT 1 FROM lib_forgotten WHERE room=? AND ((kind='slot' AND digest=?) OR(kind='hash' AND digest=?)))",
                &[room.id(),&id,&s.digest])?=="1"{return Err("forgotten document".into())}
            let old=db.rows("SELECT revision,hash,archived,chunk_size,overlap FROM lib_docs WHERE room=? AND id=?",&[room.id(),&id])?;
            let current=old.first().map(|r|num(&r[0])).transpose()?.unwrap_or(0);
            if let Some(other)=db.rows("SELECT id,archived,chunk_size,overlap FROM lib_docs WHERE room=? AND hash=?",&[room.id(),&s.digest])?.first(){
                if other[1]!="0"{return Err("document archived".into())}
                if (other[0]==id || current==0) && (expected==0 || expected==current) && num(&other[2])?==size as u64 && num(&other[3])?==overlap as u64{return Ok(other[0].clone())}
                if other[0]!=id{return Err("conflicting document identity".into())}
            }
            if expected!=current{return Err("document revision changed".into())}
            let rev=(current+1).to_string();let at=now().to_string();
            if let Some(old)=old.first(){
                if old[2]!="0"{return Err("document archived".into())}
                if old[1]!=s.digest{db.rows("INSERT OR IGNORE INTO lib_forgotten VALUES(?,'hash',?)",&[room.id(),&old[1]])?;}
                db.rows("DELETE FROM lib_chunks WHERE doc=?",&[&id])?;
                db.rows("UPDATE lib_docs SET name=?,mime=?,hash=?,size=?,revision=?,parser=?,updated=?,chunk_size=?,overlap=? WHERE id=?",
                    &[&s.name,&s.mime,&s.digest,&s.size.to_string(),&rev,&doc.parser,&at,&size.to_string(),&overlap.to_string(),&id])?;
            }else{
                db.rows("INSERT INTO lib_docs(id,room,slot,name,mime,hash,size,revision,parser,created,updated,chunk_size,overlap) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    &[&id,room.id(),&s.slot,&s.name,&s.mime,&s.digest,&s.size.to_string(),&rev,&doc.parser,&at,&at,&size.to_string(),&overlap.to_string()])?;
            }
            for (seq,ch) in doc.chunks.iter().enumerate(){
                check()?;let digest=sha(ch.text.as_bytes());let chunk=identity(json!([id,rev,seq,digest,"split/1"]));
                db.rows("INSERT INTO lib_chunks VALUES(?,?,?,?,?,?,?,?,?,NULLIF(?,''))",
                    &[&chunk,&id,&rev,&seq.to_string(),&ch.text,&digest,&ch.start.to_string(),&ch.end.to_string(),&ch.section,&ch.page.map(|n|n.to_string()).unwrap_or_default()])?;
                graph::extract(db,room,&chunk,&digest,current+1,ch)?;
                after_chunk();
            }
            db.rows("INSERT INTO lib_history VALUES(?,?,?,?,?,?)",&[room.id(),&id,&rev,&s.digest,if current==0{"import"}else{"replace"},&at])?;
            check()?;Ok(id)
        })
    }
    pub fn library_change(&self,c:&Caller,l:&Lease,id:&str,revision:u64,action:DocAction)->R<()>{
        let epoch=self.dreaming.work_epoch();
        self.library_tx(c,l,Purpose::Library,true,|db,room,_|{
            let r=first(db.rows("SELECT hash,archived FROM lib_docs WHERE room=? AND id=? AND revision=?",&[room.id(),id,&revision.to_string()])?)?;
            let next=(revision+1).to_string();let at=now().to_string();
            if matches!(action,DocAction::Reindex){
                if r[1]!="0"{return Err("document archived".into())}
                db.rows("DELETE FROM lib_fts WHERE rowid IN(SELECT rowid FROM lib_chunks WHERE doc=?)",&[id])?;
                db.rows("INSERT INTO lib_fts(rowid,body,name,section,metadata) SELECT c.rowid,c.body,d.name,c.section,d.mime||' '||d.parser FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc WHERE d.id=?",&[id])?;
                if self.dreaming.interrupted(epoch){return Err("indexing paused".into())}
                return Ok(())
            }
            db.rows("DELETE FROM lib_chunks WHERE doc=?",&[id])?;
            let action=match action{
                DocAction::Archive=>{if r[1]!="0"{return Err("already archived".into())}
                    db.rows("UPDATE lib_docs SET archived=1,revision=?,updated=? WHERE id=?",&[&next,&at,id])?;"archive"},
                DocAction::Delete=>{
                    for (k,v) in [("slot",id),("hash",&r[0])]{db.rows("INSERT OR IGNORE INTO lib_forgotten VALUES(?,?,?)",&[room.id(),k,v])?;}
                    db.rows("DELETE FROM lib_docs WHERE id=?",&[id])?;"delete"},
                DocAction::Reindex=>unreachable!(),
            };
            db.rows("INSERT INTO lib_history VALUES(?,?,?,?,?,?)",&[room.id(),id,&next,&r[0],action,&at])?;Ok(())
        })
    }
    pub fn library_list(&self,c:&Caller,l:&Lease)->R<Value>{
        self.library_tx(c,l,Purpose::Library,false,|db,room,b|{
            let rows=db.rows("SELECT id,name,revision,mime,hash,size,parser,archived,created,updated,(SELECT count(*) FROM lib_chunks WHERE doc=d.id) FROM lib_docs d WHERE room=? ORDER BY name,id LIMIT 64",&[room.id()])?;
            let docs:Vec<_>=rows.iter().map(|r|json!({"id":r[0],"name":r[1],"revision":r[2],"mime":r[3],"hash":r[4],"bytes":r[5],"parser":r[6],"status":if r[7]=="1"{"archived"}else{"indexed"},"created":r[8],"updated":r[9],"chunks":r[10]})).collect();
            Ok(json!({"scope":b.scope,"room":room.id(),"owner":b.owner,"documents":docs,"bytes":db.scalar("SELECT coalesce(sum(size),0) FROM lib_docs WHERE room=?",&[room.id()])?}))
        })
    }
    pub fn dashboard_library_evidence(&self,c:&Caller,l:&Lease,id:&str,revision:u64,edge:bool)->R<Value>{
        self.library_tx(c,l,Purpose::Library,false,|db,room,_|{
            let revision = revision.to_string();
            let row = if edge {
                first(db.rows("SELECT a.label||' → '||b.label,e.kind,e.chunk,e.proposal FROM kg_visible_edges e
                    JOIN kg_active a ON a.id=e.src JOIN kg_active b ON b.id=e.dst
                    WHERE e.room=? AND e.id=? AND e.revision=? AND e.state='pending'", &[room.id(), id, &revision])?)?
            } else {
                first(db.rows("SELECT n.label,n.kind,r.chunk,'' FROM kg_sources r JOIN kg_nodes n ON n.id=r.node
                    WHERE n.room=? AND r.id=? AND n.revision=? AND r.state='pending' AND r.chunk IS NOT NULL",
                    &[room.id(),id,&revision])?)?
            };
            let proof = if row[2].is_empty() { json!({"reviewed_dream":row[3]}) }
                        else { citation(db,room,&row[2])? };
            Ok(json!({"label":row[0],"kind":row[1],"proof":proof,"verification":"pending-review"}))
        })
    }
    pub fn library_detail(&self,c:&Caller,l:&Lease,id:&str,rev:u64)->R<Value>{
        self.library_tx(c,l,Purpose::Library,false,|db,room,_|{
            let doc=first(db.rows("SELECT id,name,revision FROM lib_docs WHERE room=? AND id=? AND revision=? AND archived=0",&[room.id(),id,&rev.to_string()])?)?;
            let chunks=db.rows("SELECT id FROM lib_chunks WHERE doc=? AND rev=? ORDER BY seq LIMIT 128",&[id,&rev.to_string()])?;
            let mut items=vec![];for r in chunks{items.push(citation(db,room,&r[0])?);}
            let refs=db.rows("SELECT r.id,n.id,n.label,n.kind,r.state,n.revision,r.start,r.end FROM kg_sources r JOIN kg_nodes n ON n.id=r.node JOIN lib_chunks c ON c.id=r.chunk WHERE c.doc=? AND n.room=? ORDER BY c.seq,r.start,r.id LIMIT 128",&[id,room.id()])?;
            Ok(json!({"id":doc[0],"name":doc[1],"revision":doc[2],"chunks":items,"candidates":refs,"history":db.rows("SELECT revision,digest,action,at FROM lib_history WHERE room=? AND doc=? ORDER BY revision DESC LIMIT 16",&[room.id(),id])?}))
        })
    }
}
#[derive(Clone,Copy,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum DocAction{Archive,Delete,Reindex}
pub(crate) fn citation(db:&Db,room:impl Into<LibraryContext>,id:&str)->R<Value>{
    let room=room.into();
    let r=first(db.rows("SELECT d.id,d.name,d.revision,c.id,c.start,c.end,c.section,c.page,c.digest,c.body,d.parser FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc WHERE c.id=? AND d.room=? AND d.revision=c.rev AND d.archived=0",&[id,room.id()])?)?;
    Ok(json!({"document":r[0],"name":r[1],"revision":num(&r[2])?,"chunk":r[3],"start":num(&r[4])?,"end":num(&r[5])?,"section":r[6],"page":r[7].parse::<u64>().ok(),"hash":r[8],"text":r[9],"parser":r[10],"chunker":"utf8-boundary/1","verification":"document-assertion"}))
}

#[cfg(test)]
mod tests;

#[cfg(all(test,feature="benchmark-fixture"))]
mod bench;
