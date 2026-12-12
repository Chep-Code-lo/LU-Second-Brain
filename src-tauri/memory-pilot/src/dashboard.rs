//! Read-only projections for the isolated desktop dashboard. Each optional domain
//! is selected from the native binding. All rows come from one partition snapshot.
use crate::{authority::Binding, cross_chat::Room, sql::{Db, R}, Caller, Host, Lease, Purpose};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const PAGE: usize = 20;
const EVENT_SOURCE: &str = " JOIN chat_messages cm
 ON cm.room=e.room AND cm.msg=e.msg AND cm.deleted=0 AND cm.rev=e.src_rev AND cm.hash=e.digest
 WHERE e.room=?1 AND NOT EXISTS(SELECT 1 FROM chat_forgotten_sources fs WHERE fs.room=e.room AND fs.msg=e.msg) AND NOT EXISTS (SELECT 1 FROM memories t
 WHERE t.id IN(e.memory,e.target,e.previous) AND t.sensitive=1)";
const MEMORY: &str = " FROM memories m LEFT JOIN chat_claims cc ON cc.memory=m.id
 WHERE m.sensitive=0 AND NOT EXISTS(SELECT 1 FROM memories prev WHERE prev.id=cc.previous AND prev.sensitive=1)
 AND (m.status IN('active','verified','obsolete','superseded') OR (NOT EXISTS (SELECT 1 FROM learning_events le WHERE le.memory=m.id) AND EXISTS (
 SELECT 1 FROM chat_links cl JOIN chat_messages msg ON msg.room=cl.room AND msg.msg=cl.msg
 WHERE cl.memory=m.id AND cl.room=?1 AND msg.deleted=0 AND msg.rev=cl.rev)))";

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Page {
    pub offset: usize,
    pub head: Option<String>,
    pub query: String,
    pub class: String,
    pub status: String,
    pub since: u64,
    pub until: u64,
}
impl Page {
    fn validate(&self, head: &str) -> R<()> {
        if self.offset > 1_000_000 || self.query.len() > 192 || self.class.len() > 48 ||
           self.status.len() > 32 || (self.until != 0 && self.until < self.since) {
            return Err("invalid page filter".into());
        }
        if self.offset != 0 && self.head.is_none() || self.head.as_deref().is_some_and(|v| v != head) {
            return Err("page changed; refresh".into());
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all="kebab-case")]
pub enum Feed { Activity, Review }

fn batch(mut rows: Vec<Value>, head: &str, offset: usize) -> Value {
    let more = rows.len() > PAGE;
    rows.truncate(PAGE);
    json!({"rows":rows,"head":head,"next":more.then_some(offset+PAGE)})
}
fn integer(s: &str) -> R<u64> { s.parse().map_err(|_|"invalid repository counter".into()) }
fn count(db: &Db, stmt: &str, args: &[&str]) -> R<u64> { integer(&db.scalar(stmt,args)?) }
fn schema(db:&Db)->R<u64>{count(db,"PRAGMA user_version",&[])}
fn memory_row(r: &[String]) -> R<Value> {
    Ok(json!({"id":r[0],"revision":integer(&r[1])?,"title":r[2],"class":r[3],"status":r[4],
        "updated":integer(&r[5])?,"pinned":r[6]=="1","editable":r[7]=="1"}))
}
const MEMORY_FIELDS:&str="SELECT m.id,m.revision,m.title,coalesce(cc.class,m.kind),m.status,m.updated,m.pinned,(cc.memory IS NOT NULL)";

// These are ordinary indexes, not a summary cache. Install them only as a native
// schema-witnessed upgrade; a dashboard read must never mutate schema itself.
pub(crate) fn ensure_indexes(db:&Db)->R<()> {
    db.script(include_str!("../migrations/006_dashboard_indexes.sql"))
}

fn library_counts(db:&Db,room:&str)->R<[u64;3]> {
    // One snapshot-local set of live, reviewed endpoints replaces repeated source
    // verification for both ends of every edge. kg_active remains the authority
    // for node visibility. The two edge source predicates match kg_visible_edges:
    // current unarchived document revision, or an accepted relationship proposal.
    // Nothing survives this read transaction, so revoke/source changes cannot
    // reuse counts or endpoint identities from an earlier head/room/partition.
    // CROSS JOIN deliberately fixes edges before endpoint lookups. Two IN lists
    // against the (room,state,src,dst) index make SQLite probe every possible
    // src/dst pair rather than each existing edge, which is quadratic in nodes.
    let rows=db.rows("WITH active AS MATERIALIZED (SELECT id FROM kg_active WHERE room=?1)
        SELECT (SELECT count(*) FROM lib_docs WHERE room=?1 AND archived=0),
            (SELECT count(*) FROM active),
            (SELECT count(*) FROM kg_edges e CROSS JOIN active a CROSS JOIN active b
             WHERE e.room=?1 AND e.state='reviewed'
             AND a.id=e.src AND b.id=e.dst
             AND ((e.chunk IS NOT NULL AND e.chunk IN (
                 SELECT c.id FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc
                 WHERE d.room=?1 AND c.rev=d.revision AND d.archived=0))
               OR (e.proposal IS NOT NULL AND e.proposal IN (
                 SELECT p.id FROM dream_proposals p WHERE p.room=?1
                 AND p.state='accepted' AND p.kind='relationship'))))",&[room])?;
    let r=rows.first().ok_or("missing library counters")?;
    Ok([integer(&r[0])?,integer(&r[1])?,integer(&r[2])?])
}

const FEED_COLUMNS:&str="channel,id,revision,action,label,stamp,source,source_revision,state,existing";
const FEED_ORDER:&str="stamp DESC,channel,id,action,revision";
const FEED_BRANCH_ORDER:&str="stamp DESC,id,action,revision";
fn feed_sql(parts:&[String])->String {
    // Apply all visibility predicates and the channel filter before limiting a
    // branch. No branch can contribute a row ranked after offset+PAGE+1 to that
    // global prefix. This preserves OFFSET/head semantics while bounding the
    // final merge. Timestamp indexes let a branch stop once enough live rows
    // are found; invisible/deleted sources never consume that allowance.
    // Every branch emits a constant channel. Leave it out of the branch sort:
    // keeping it between stamp and id prevents SQLite from matching the rest
    // of the time/id index, so one shared timestamp can sort the entire domain.
    // The global merge still orders by channel before id.
    let limited=parts.iter().map(|part|format!("SELECT * FROM (
        WITH entry({FEED_COLUMNS}) AS ({part})
        SELECT * FROM entry WHERE (?2='' OR channel=?2)
        ORDER BY {FEED_BRANCH_ORDER} LIMIT ?4)")).collect::<Vec<_>>();
    format!("SELECT * FROM ({}) ORDER BY {FEED_ORDER} LIMIT 21 OFFSET ?3",limited.join(" UNION ALL "))
}

impl Host {
    fn dashboard_read<T>(&self,c:&Caller,l:&Lease,work:impl FnOnce(&Db,Room,&Binding)->R<T>)->R<T>{
        let _priority=self.dreaming.foreground();
        self.room_tx(c,l,Purpose::ChatRecall,false,|db,room,binding|{
            let start=Instant::now();
            db.interruptible(||start.elapsed()>Duration::from_secs(8)||self.auth.room(c,l).is_err(),
                ||work(db,room,binding))
        })
    }
    pub fn dashboard_session(&self,c:&Caller,l:&Lease)->R<Value>{
        let ttl=self.auth.remaining(c,l)?;
        self.dashboard_read(c,l,|db,room,b|{
            Ok(json!({"owner":b.owner,"scope":b.scope,"room":room.id(),"generation":l.generation,
                "remainingMs":ttl,"schema":schema(db)?,"purposes":{
                    "memory":b.purposes.contains(&Purpose::ChatManage),"index":b.purposes.contains(&Purpose::ChatIndex),
                    "learn":b.purposes.contains(&Purpose::Learn),"dream":b.purposes.contains(&Purpose::Dream),
                    "library":b.purposes.contains(&Purpose::Library)},"private":b.private,
                "fts":db.scalar("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='lexical' AND type='table')",&[])?=="1"}))
        })
    }
    pub fn dashboard_overview(&self,c:&Caller,l:&Lease)->R<Value>{
        self.dashboard_read(c,l,|db,room,b|{
            let room_id=room.id(); let version=schema(db)?;
            let mut totals=json!({"memories":count(db,"SELECT count(*) FROM memories m WHERE sensitive=0 AND status IN('active','verified') AND NOT EXISTS(SELECT 1 FROM chat_claims c JOIN memories p ON p.id=c.previous WHERE c.memory=m.id AND p.sensitive=1)",&[])?,
                "learning":null,"library":null,"dream":null});
            if b.purposes.contains(&Purpose::Learn) {
                let r=&db.rows(&format!("SELECT count(CASE WHEN e.state='confirmed' AND coalesce((SELECT status FROM memories WHERE id=e.memory),'')='verified' THEN 1 END),
                    count(CASE WHEN e.state='pending' THEN 1 END),count(CASE WHEN e.state='conflict' THEN 1 END),
                    count(CASE WHEN e.kind IN('experience','error','solution') THEN 1 END) FROM learning_events e{EVENT_SOURCE}"),&[room_id])?[0];
                let recent = db.rows(&format!("SELECT e.topic,a.decision,a.stamp FROM learning_audit a JOIN learning_events e ON e.id=a.event{EVENT_SOURCE}
                    AND a.actor='explicit-user-review' ORDER BY a.stamp DESC,e.id,a.revision DESC LIMIT 4"), &[room_id])?;
                totals["learning"]=json!({"confirmed":integer(&r[0])?,"pending":integer(&r[1])?,"conflicts":integer(&r[2])?,"experiences":integer(&r[3])?,"recent":recent});
            }
            if b.purposes.contains(&Purpose::Dream) {
                let rows=if version>=4 {db.rows("SELECT state,count(*) FROM dream_jobs WHERE room=? GROUP BY state ORDER BY state",&[room_id])?} else {vec![]};
                totals["dream"]=json!(rows);
            }
            if b.purposes.contains(&Purpose::Library) {
                let mut counts=[0;3];
                if version>=5 {
                    counts=library_counts(db,room_id)?;
                }
                totals["library"]=json!({"documents":counts[0],"nodes":counts[1],"edges":counts[2]});
            }
            Ok(totals)
        })
    }
    pub fn dashboard_memories(&self,c:&Caller,l:&Lease,page:&Page)->R<Value>{
        self.dashboard_read(c,l,|db,room,_|{
            let head=db.scalar("SELECT head FROM partition",&[])?;page.validate(&head)?;
            let sql=format!("{MEMORY_FIELDS}{MEMORY}
                AND (?2='' OR instr(lower(m.title),lower(?2))>0 OR instr(lower(m.content),lower(?2))>0)
                AND (?3='' OR coalesce(cc.class,m.kind)=?3) AND (?4='' OR m.status=?4)
                AND m.updated>=CAST(?5 AS INTEGER) AND (?6='0' OR m.updated<=CAST(?6 AS INTEGER))
                ORDER BY m.updated DESC,m.id LIMIT 21 OFFSET ?7");
            let rows=db.rows(&sql,&[room.id(),&page.query,&page.class,&page.status,&page.since.to_string(),&page.until.to_string(),&page.offset.to_string()])?;
            Ok(batch(rows.iter().map(|r|memory_row(r)).collect::<R<Vec<_>>>()?,&head,page.offset))
        })
    }
    pub fn dashboard_memory(&self,c:&Caller,l:&Lease,id:&str,revision:u64)->R<Value>{
        self.dashboard_read(c,l,|db,room,_|{
            let stmt=format!("{MEMORY_FIELDS},m.content{MEMORY} AND m.id=?2 AND m.revision=?3");
            let rows=db.rows(&stmt,&[room.id(),id,&revision.to_string()])?;
            let r=rows.first().ok_or("record changed or unavailable")?;let mut item=memory_row(r)?;
            item["content"]=json!(r[8]);
            // Only metadata from nonsensitive historical snapshots. No raw transcript or other room source identifiers.
            item["versions"]=json!(db.rows("SELECT revision,at FROM versions WHERE id=? AND json_valid(snapshot)
                AND json_extract(snapshot,'$.sensitive')=0 ORDER BY revision DESC LIMIT 24",&[id])?);
            item["sources"]=json!(db.rows("SELECT x.msg,x.rev,m.hash FROM chat_links x JOIN chat_messages m ON m.room=x.room AND m.msg=x.msg
                WHERE x.room=? AND x.memory=? AND m.deleted=0 AND m.rev=x.rev ORDER BY x.msg LIMIT 16",&[room.id(),id])?);
            Ok(item)
        })
    }
    pub fn dashboard_feed(&self,c:&Caller,l:&Lease,kind:Feed,page:&Page)->R<Value>{
        self.dashboard_read(c,l,|db,room,b|{
            let head=db.scalar("SELECT head FROM partition",&[])?;page.validate(&head)?;
            let parts=feed_queries(kind,b,schema(db)?);
            let sql=feed_sql(&parts);
            let rows=db.rows(&sql,&[room.id(),&page.class,&page.offset.to_string(),&(page.offset+PAGE+1).to_string()])?;
            let values=rows.iter().map(|r|Ok(json!({"channel":r[0],"id":r[1],"revision":integer(&r[2])?,"action":r[3],"label":r[4],
                "stamp":integer(&r[5])?,"source":r[6],"sourceRevision":r[7],"state":r[8],"existing":r[9]}))).collect::<R<Vec<_>>>()?;
            Ok(batch(values,&head,page.offset))
        })
    }
}

fn feed_queries(kind:Feed,b:&Binding,version:u64)->Vec<String>{
    // First projection fixes the union schema even if optional domains are unavailable.
    let mut q=vec!["SELECT '' channel,'' id,0 revision,'' action,'' label,0 stamp,'' source,'' source_revision,'' state,'' existing WHERE 0 AND ?1 IS NULL".into()];
    if kind==Feed::Activity {
        q.push(format!("SELECT 'memory',m.id,m.revision,'created',m.title,m.created,'','',m.status,''{MEMORY}"));
        q.push(format!("SELECT 'memory',m.id,v.revision,'corrected',m.title,v.at,'','',m.status,'' FROM versions v JOIN memories m ON m.id=v.id JOIN chat_claims cc ON cc.memory=m.id
            WHERE v.evidence='room/'||?1||'/confirm' AND cc.previous IS NOT NULL AND json_extract(v.snapshot,'$.status')='verified'
            AND json_extract(v.snapshot,'$.sensitive')=0 AND m.sensitive=0 AND NOT EXISTS(SELECT 1 FROM memories p WHERE p.id=cc.previous AND p.sensitive=1)"));
        if b.purposes.contains(&Purpose::Learn){
            q.push(format!("SELECT 'learning',e.id,a.revision,a.decision,e.topic,a.stamp,e.msg,CAST(e.src_rev AS TEXT),e.state,coalesce(e.memory,'')
                FROM learning_audit a JOIN learning_events e ON e.id=a.event JOIN chat_messages cm ON cm.room=e.room AND cm.msg=e.msg AND cm.rev=e.src_rev AND cm.deleted=0 AND cm.hash=e.digest
                WHERE e.room=?1 AND NOT EXISTS(SELECT 1 FROM chat_forgotten_sources fs WHERE fs.room=e.room AND fs.msg=e.msg) AND NOT EXISTS(SELECT 1 FROM memories t WHERE t.id IN(e.memory,e.target,e.previous) AND t.sensitive=1)"));
        }
        if b.purposes.contains(&Purpose::Dream)&&version>=4 {
            q.push("SELECT 'dream',id,revision,'started',task,started,'','','running','' FROM dream_jobs WHERE room=?1 AND started>0".into());
            q.push("SELECT 'dream',id,revision,state,task,ended,'','',state,'' FROM dream_jobs WHERE room=?1 AND ended>0".into());
        }
        if b.purposes.contains(&Purpose::Library)&&version>=5{
            q.push("SELECT 'document',doc,revision,action,'',at,digest,'',action,'' FROM lib_history WHERE room=?1".into());
            q.push("SELECT 'graph',id,revision,action,'',at,'','',action,'' FROM kg_history h WHERE room=?1 AND (EXISTS(SELECT 1 FROM kg_active n WHERE n.id=h.id AND n.room=h.room) OR EXISTS(SELECT 1 FROM kg_visible_edges e WHERE e.id=h.id AND e.room=h.room))".into());
        }
    }else{
        q.push(format!("SELECT 'memory',m.id,m.revision,'candidate',m.content,m.updated,'','',m.status,coalesce(cc.previous,''){MEMORY} AND cc.memory IS NOT NULL AND m.status IN('pending','conflict') AND NOT EXISTS(SELECT 1 FROM learning_events e WHERE e.memory=m.id)"));
        if b.purposes.contains(&Purpose::Learn){
            q.push(format!("SELECT 'learning',e.id,e.revision,e.kind,e.topic,e.stamp,e.msg,CAST(e.src_rev AS TEXT),e.state,coalesce(e.target,e.previous,'') FROM learning_events e{EVENT_SOURCE} AND e.state IN('pending','conflict')"));
        }
        if b.purposes.contains(&Purpose::Dream)&&version>=4{
            q.push("SELECT 'dream',id,revision,kind,reason,created,job,'',state,'' FROM dream_proposals WHERE room=?1 AND state='pending'".into());
        }
        if b.purposes.contains(&Purpose::Library)&&version>=5{
            q.push("SELECT 'document',r.id,n.revision,'candidate',n.label,n.updated,c.doc,CAST(c.rev AS TEXT),r.state,'' FROM kg_sources r JOIN kg_nodes n ON n.id=r.node JOIN lib_chunks c ON c.id=r.chunk WHERE n.room=?1 AND r.state='pending'".into());
            q.push("SELECT 'graph',e.id,e.revision,e.kind,a.label||' → '||b.label,e.updated,coalesce(e.chunk,e.proposal),'',e.state,e.src FROM kg_visible_edges e JOIN kg_active a ON a.id=e.src JOIN kg_active b ON b.id=e.dst WHERE e.room=?1 AND e.state='pending'".into());
        }
    }
    q
}

#[cfg(test)]
mod tests;
#[cfg(all(test,feature="encrypted-storage",feature="benchmark-fixture"))]
mod encryption_bench;
