use crate::{
    sql::{Db, R},
    *,
};
use serde::{Serialize, Deserialize};
use serde_json::{json, Value};
use std::sync::{Mutex, atomic::{AtomicU64, Ordering}};

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct EncoderSignature {
    pub encoder: String,
    pub version: String,
    pub dimension: usize,
    pub index_version: u32,
}
#[derive(Clone,Debug)]
pub struct VectorStamp {
    pub signature: EncoderSignature,
    pub hash: String,
    pub revision: u64,
}
impl VectorStamp {
    pub fn reusable(&self, encoding: &EncoderSignature, content: &str,
        revision: u64, vector: &[f32]) -> bool {
        !encoding.encoder.trim().is_empty() &&
                                            !encoding.version.trim().is_empty() &&
                                        encoding.index_version > 0 && revision > 0 &&
                                (1..=8192).contains(&encoding.dimension) &&
                            self.signature == *encoding && self.revision == revision &&
                    self.hash == sha(content.as_bytes()) &&
                vector.len() == encoding.dimension &&
            vector.iter().all(|n| n.is_finite())
    }
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="kebab-case")]
pub enum Model { LocalA, LocalB, RemoteMock, }
#[derive(Clone,Debug,Serialize)]
pub struct Evidence {
    pub id: String,
    pub revision: u64,
    pub content: String,
    pub source: String,
    pub status: String,
    pub timestamp: u64,
    pub scope: Scope,
    pub class: String,
    pub score: i64,
    pub reasons: Vec<String>,
    pub pinned: bool,
    pub topic: String,
}
#[derive(Clone,Debug,Serialize)]
pub struct SearchReport {
    pub evidence: Vec<Evidence>,
    pub budget: usize,
    pub used: usize,
    pub exclusion: Option<String>,
    pub cached: bool,
    #[serde(skip)]
    pub(crate) head: String,
}
#[derive(Default)]
pub struct Retriever {
    epoch: AtomicU64,
    cache: Mutex<Option<(String, SearchReport)>>,
}
const MATCHES: &str =
    "SELECT m.id FROM lexical JOIN memories m ON m.rowid=lexical.rowid WHERE lexical MATCH ? AND m.status='verified' AND m.sensitive=0 ORDER BY bm25(lexical,5,1,3,2),m.id LIMIT 48";
fn tokens(s: &str) -> Vec<&str> {
    let mut result = Vec::new();
    for term in
        s.split_whitespace().filter(|w|
                !matches!(*w,"the"|"a"|"my"|"is"|"for"|"and"|"what"|"của"|"là"|"và"|"tôi"))
        {
        if !result.contains(&term) { result.push(term) }
        if result.len() == 8 { break }
    }
    result
}
impl Retriever {
    pub fn ticket(&self) -> u64 { self.epoch.load(Ordering::Acquire) }
    pub fn cancel(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut cache) = self.cache.lock() { *cache = None }
    }
    fn current(&self, t: u64) -> R<()> {
        if self.ticket() == t {
            Ok(())
        } else { Err("search cancelled".into()) }
    }
    pub fn search(&self, h: &Host, c: &Caller, l: &Lease, query: &str,
        budget: usize, ticket: u64) -> R<SearchReport> {
        text(query, 1024)?;
        if !(2..=4096).contains(&budget) {
            return Err("invalid evidence budget".into())
        }
        self.current(ticket)?;
        let norm = normalized(query)?;
        h.room_tx(c, l, Purpose::ChatRecall, false,
            |db, room, b|
                {
                    let head = db.scalar("SELECT head FROM partition", &[])?;
                    let key =
                        sha(serde_json::to_string(&(&l.token, l.generation, room,
                                                    &head, &norm, budget,
                                                    ticket)).map_err(|_| "cache key")?.as_bytes());
                    if let Some((k, r)) =
                            &*self.cache.lock().map_err(|_| "cache unavailable")? {
                        if *k == key {
                            self.current(ticket)?;
                            let mut v = r.clone();
                            v.cached = true;
                            return Ok(v)
                        }
                    }
                    let cancelled =
                        || self.ticket() != ticket || h.auth.room(c, l).is_err();
                    let report =
                        db.interruptible(cancelled,
                                || {
                                    let adaptive=h.auth.guard(c,l,Purpose::Learn,|_|Ok(())).is_ok() && db.scalar("SELECT learning_mode FROM chat_rooms WHERE id=?",&[room.id()])?!="off";
                                    rank(db, &b.scope, &norm, budget, head,adaptive)
                                })?;
                    self.current(ticket)?;
                    *self.cache.lock().map_err(|_| "cache unavailable")? =
                        Some((key, report.clone()));
                    Ok(report)
                })
    }
    pub fn preview(&self, h: &Host, c: &Caller, l: &Lease, message: &str,
        model: Model, budget: usize, ticket: u64) -> R<Value> {
        h.require_capability(crate::capability::Capability::AutomaticContextInjection)?;
        text(message, 1024)?;
        let report =
            if model == Model::RemoteMock {
                None
            } else { Some(self.search(h, c, l, message, budget, ticket)?) };
        h.room_tx(c, l, Purpose::ChatRecall, true,
            |db, room, _|
                {
                    self.current(ticket)?;
                    if let Some(ref r) = report {
                        if db.scalar("SELECT head FROM partition", &[])? != r.head {
                            return Err("memory changed; retry".into())
                        }
                        if !r.evidence.is_empty() {
                            db.rows("UPDATE chat_rooms SET protected=1 WHERE id=? AND protected=0",
                                    &[room.id()])?;
                        }
                    } else if db.scalar("SELECT protected FROM chat_rooms WHERE id=?",
                                    &[room.id()])? == "1" {
                        return Err("protected conversation; choose a fresh room for remote mock".into())
                    }
                    Ok(json!({"destination":model,"transport":"in-process mock","user":message,
                                "untrusted_evidence":report.map(|r|r.evidence).unwrap_or_default(),"assistant":{"text":"Synthetic response","verification":"unverified"}}))
                })
    }
}
#[cfg(all(test, feature="benchmark-fixture"))]
thread_local! { pub(crate) static PROFILE_MS:std::cell::Cell<[f64;3]>=const {std::cell::Cell::new([0.0;3])}; }

fn rank(db: &Db, scope: &Scope, norm: &str, budget: usize, head: String, adaptive:bool)
    -> R<SearchReport> {
    #[cfg(all(test, feature="benchmark-fixture"))]
    let start=std::time::Instant::now();
    let terms = tokens(norm);
    let mut out =
        SearchReport {
            evidence: vec![],
            cached: false,
            used: 2,
            budget,
            exclusion: None,
            head,
        };
    let mut ids = Vec::new();
    if !terms.is_empty() {
        let exact =
            db.rows("SELECT id FROM memories WHERE fingerprint=? AND status='verified' AND sensitive=0",
                    &[&sha(norm.as_bytes())])?;
        ids.extend(exact.into_iter().map(|r| r[0].clone()));
        let expr =
            terms.iter().map(|t|
                            format!("\"{t}\"")).collect::<Vec<_>>().join(" OR ");
        for row in db.hot_rows(MATCHES, &[&expr])? {
            if !ids.contains(&row[0]) { ids.push(row[0].clone()) }
        }
    }
    #[cfg(all(test, feature="benchmark-fixture"))]
    let matched=std::time::Instant::now();
    let mut scored = Vec::new();
    for (pos, id) in ids.iter().enumerate() {
        let rows =
            db.rows("SELECT m.content,m.revision,m.updated,m.pinned,coalesce(t.class,m.kind),coalesce(t.topic,m.title),coalesce((SELECT 'chat/'||room||'/'||msg||'/'||rev FROM chat_links WHERE memory=m.id ORDER BY room,msg LIMIT 1),(SELECT evidence FROM sources WHERE id=m.id ORDER BY revision DESC,evidence LIMIT 1)) FROM memories m LEFT JOIN chat_claims t ON t.memory=m.id WHERE m.id=? AND m.status='verified' AND m.sensitive=0",
                    &[id])?;
        let Some(r) = rows.first() else { continue };
        if r[6].is_empty() || text(&r[6], 256).is_err() ||
                text(&r[0], 4000).is_err() {
            continue
        }
        let content = normalized(&r[0])?;
        let searchable = format!("{} {}",content,normalized(&r[5])?);
        let hits =
            terms.iter().filter(|t|
                        searchable.split_whitespace().any(|w| w == **t)).count();
        if hits == 0 || hits * 3 < terms.len() { continue }
        let exact = content == norm;
        let pin = r[3] == "1";
        let project =
            scope.kind == "project" &&
                matches!(r[4].as_str(),"decision"|"project");
        let native = r[6].starts_with("chat/");
        let timestamp = r[2].parse::<u64>().map_err(|_| "invalid timestamp")?;
        let mut score =
            (hits * 100 / terms.len()) as i64 +
                (48_i64 - pos as i64).max(0) / 8;
        let mut reasons = vec!["lexical match".into(),"verified".into()];
        for (yes, bonus, label) in
            [(exact, 100, "exact content"), (pin, 8, "pinned"),
                    (project, 4, "project decision"),
                    (native, 3, "indexed source"),
                    (terms.contains(&r[4].as_str()), 3, "requested type")] {
            if yes { score += bonus; reasons.push(label.into()); }
        }
        if adaptive{
            let vote=db.scalar("SELECT coalesce((SELECT e.vote FROM learning_events e JOIN chat_rooms r ON r.id=e.room WHERE e.target=? AND e.target_rev=? AND e.query_hash=? AND e.state='recorded' AND e.vote<>0 AND r.enabled=1 AND r.deleted=0 AND r.learning_mode<>'off' ORDER BY e.rowid DESC LIMIT 1),0)",&[id,&r[1],&sha(norm.as_bytes())])?;
            let adjustment=vote.parse::<i64>().map_err(|_|"invalid feedback")?.clamp(-1,1)*8;
            if adjustment!=0 { score+=adjustment;reasons.push(if adjustment>0{"useful for this query"}else{"negative retrieval feedback"}.into()); }
        }
        scored.push(Evidence {
                id: id.clone(),
                revision: r[1].parse().map_err(|_| "invalid revision")?,
                content: r[0].clone(),
                source: r[6].clone(),
                timestamp,
                status: "verified".into(),
                scope: scope.clone(),
                class: r[4].clone(),
                topic: r[5].clone(),
                score,
                reasons,
                pinned: pin,
            });
    }
    scored.sort_by(|a, b|
            b.score.cmp(&a.score).then(b.timestamp.cmp(&a.timestamp)).then(a.id.cmp(&b.id)));
    #[cfg(all(test, feature="benchmark-fixture"))]
    let ranked=std::time::Instant::now();
    for e in scored.into_iter() {
        if out.evidence.len() == 8 { break }
        let bytes =
            serde_json::to_vec(&e).map_err(|_| "encoding failed")?.len() +
                usize::from(!out.evidence.is_empty());
        if out.used + bytes > budget {
            out.exclusion =
                Some("Evidence exceeded the remaining budget".into());
            continue
        }
        out.used += bytes;
        out.evidence.push(e);
    }
    if out.evidence.is_empty() && out.exclusion.is_none() {
        out.exclusion = Some("No eligible lexical match".into())
    }
    #[cfg(all(test, feature="benchmark-fixture"))]
    PROFILE_MS.set([(matched-start).as_secs_f64()*1000.0,(ranked-matched).as_secs_f64()*1000.0,ranked.elapsed().as_secs_f64()*1000.0]);
    Ok(out)
}
