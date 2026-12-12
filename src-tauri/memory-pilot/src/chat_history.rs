use crate::{
    cross_chat::Room,
    repository::{check, erase, insert, markers, row, version},
    sql::{Db, R},
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum Role { User, Assistant, Tool, }
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub room: Room,
    pub id: String,
    pub revision: u64,
    pub timestamp: u64,
    pub role: Role,
    pub content: String,
    pub private: bool,
    pub deleted: bool,
    pub rejected: bool,
    pub attachment_authorized: bool,
}
impl Message {
    pub fn user(room: Room, id: String, content: String) -> Self {
        Self {
            room,
            id,
            revision: 1,
            timestamp: now(),
            role: Role::User,
            content,
            private: false,
            deleted: false,
            rejected: false,
            attachment_authorized: true,
        }
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum Class {
    Preference,
    Fact,
    Decision,
    Goal,
    Summary,
    Solution,
    Error,
    Procedure,
    Correction,
    Question,
    Hypothesis,
}
impl Class {
    fn from_tag(s: &str) -> Option<Self> {
        Some(match s {
                "preference" => Self::Preference,
                "fact" => Self::Fact,
                "decision" => Self::Decision,
                "goal" => Self::Goal,
                "summary" => Self::Summary,
                "solution" => Self::Solution,
                "error" => Self::Error,
                "procedure" => Self::Procedure,
                "correction" => Self::Correction,
                "question" => Self::Question,
                "hypothesis" => Self::Hypothesis,
                _ => return None,
            })
    }
    fn kind(self) -> &'static str {
        match self {
            Self::Preference => "preference",
            Self::Fact => "user-fact",
            Self::Decision => "project",
            Self::Goal => "progress",
            Self::Summary => "semantic",
            Self::Solution | Self::Error => "error-solution",
            Self::Procedure => "procedural",
            Self::Question | Self::Correction => "unverified",
            Self::Hypothesis => "hypothesis",
        }
    }
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub enum WriteKind { Automatic, Explicit, Correction, }
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct Candidate {
    pub id: String,
    pub class: String,
    pub topic: String,
    pub content: String,
    pub status: String,
    pub review: String,
    pub revision: u64,
    pub timestamp: u64,
    pub confidence: f64,
    pub owner: String,
    pub scope: Scope,
    pub sources: Vec<String>,
    pub previous: Option<String>,
    pub origin: String,
}
fn source(room: &str, msg: &str, rev: u64) -> String {
    format!("chat/{room}/{msg}/{rev}")
}
pub(crate) fn detach(db: &Db, room: &str, msg: Option<&str>) -> R<()> {
    let ids =
        if let Some(msg) = msg {
            db.rows("SELECT memory,msg,rev FROM chat_links WHERE room=? AND msg=?",
                    &[room, msg])?
        } else {
            db.rows("SELECT memory,msg,rev FROM chat_links WHERE room=?",
                    &[room])?
        };
    for r in ids {
        db.rows("DELETE FROM chat_links WHERE room=? AND msg=? AND memory=?",
                &[room, &r[1], &r[0]])?;
        db.rows("DELETE FROM sources WHERE id=? AND evidence=?",
                &[&r[0], &format!("chat/{room}/{}/{}",r[1],r[2])])?;
        if db.rows("SELECT 1 FROM chat_links WHERE memory=? LIMIT 1",
                        &[&r[0]])?.is_empty() {
            erase(db, &r[0])?;
        } else if db.scalar("SELECT status FROM memories WHERE id=?",
                        &[&r[0]])? == "verified" {
            // A duplicate, including a model hypothesis, cannot inherit verification from a removed source.
            db.rows("UPDATE memories SET status='pending',revision=revision+1,updated=? WHERE id=?",
                    &[&now().to_string(), &r[0]])?;
            version(db, &r[0], "source-withdrawal",
                    "review/remaining-sources")?;
        }
    }
    Ok(())
}
pub(crate) fn index_one(db: &Db, room: Room, m: &Message) -> R<bool> {
    if m.room != room { return Err("conversation not authorized".into()) }
    if !valid_id(&m.id) || m.id.contains('/') || m.revision == 0 ||
                    m.revision > i64::MAX as u64 || m.timestamp == 0 ||
            m.timestamp > i64::MAX as u64 {
        return Err("invalid source identity".into())
    }
    text(&m.id, 120)?;
    let valid =
        !m.private && !m.deleted && !m.rejected && m.attachment_authorized &&
                m.role != Role::Tool && text(&m.content, 8000).is_ok();
    let old =
        db.rows("SELECT rev,hash,deleted,role,stamp FROM chat_messages WHERE room=? AND msg=?",
                &[room.id(), &m.id])?;
    let role = if m.role == Role::User { "user" } else { "assistant" };
    let hash = if valid { sha(m.content.as_bytes()) } else { String::new() };
    if let Some(o) = old.first() {
        let rev = o[0].parse::<u64>().map_err(|_| "invalid source revision")?;
        if o[2] == "1" || m.revision < rev { return Ok(false) }
        if m.revision == rev && valid {
            if hash != o[1] || role != o[3] || m.timestamp.to_string() != o[4]
                {
                return Err("source revision collision".into())
            }
            return Ok(false)
        }
        detach(db, room.id(), Some(&m.id))?;
    } else if !valid && !m.deleted { return Ok(false) }
    db.rows("INSERT INTO chat_messages(room,msg,rev,generation,stamp,role,hash,body,deleted) VALUES(?,?,?,1,?,?,?,?,?) ON CONFLICT(room,msg) DO UPDATE SET rev=excluded.rev,generation=generation+1,stamp=excluded.stamp,role=excluded.role,hash=excluded.hash,body=excluded.body,deleted=excluded.deleted",
            &[room.id(), &m.id, &m.revision.to_string(),
                        &m.timestamp.to_string(), role, &hash,
                        if valid { &m.content } else { "" },
                        if valid { "0" } else { "1" }])?;
    Ok(true)
}
fn classify(body: &str) -> Option<(Class, String, String)> {
    // Deterministic fixture grammar: "preference | editor | I prefer the dark editor."
    let mut parts = body.splitn(3, '|').map(str::trim);
    let class = Class::from_tag(parts.next()?)?;
    let topic = normalized(parts.next()?).ok()?;
    let claim = parts.next()?.trim();
    if topic.is_empty() || topic.len() > 96 || text(claim, 4000).is_err() {
        return None
    }
    Some((class, topic, claim.into()))
}
fn view(db: &Db, id: &str, b: &crate::authority::Binding) -> R<Candidate> {
    let r = row(db, id, false)?;
    if r.sensitive || matches!(r.status.as_str(),"obsolete"|"superseded") {
        return Err("unavailable".into())
    }
    let rows =
        db.rows("SELECT class,topic,previous,origin FROM chat_claims WHERE memory=?",
                &[id])?;
    let m = rows.first().ok_or("unavailable claim")?;
    let sources =
        db.rows("SELECT room,msg,rev FROM chat_links WHERE memory=? ORDER BY room,msg LIMIT 16",
                            &[id])?.iter().map(|v|
                    format!("chat/{}/{}/{}",v[0],v[1],v[2])).collect();
    Ok(Candidate {
            id: id.into(),
            class: m[0].clone(),
            topic: m[1].clone(),
            previous: (!m[2].is_empty()).then(|| m[2].clone()),
            content: r.content,
            status: r.status.clone(),
            review: if r.status == "verified" {
                    "confirmed"
                } else { "pending" }.into(),
            origin: m[3].clone(),
            revision: r.revision,
            timestamp: r.updated,
            confidence: r.confidence,
            owner: b.owner.clone(),
            scope: b.scope.clone(),
            sources,
        })
}
impl Host {
    pub fn history_matches(&self, c: &Caller, l: &Lease, query: &str)
        -> R<Vec<String>> {
        text(query, 256)?;
        let normalized = normalized(query)?;
        let expr =
            normalized.split_whitespace().take(8).map(|s|
                            format!("\"{s}\"")).collect::<Vec<_>>().join(" AND ");
        self.room_tx(c, l, Purpose::ChatIndex, false,
            |db, room, _|
                {
                    if expr.is_empty() { return Ok(vec![]) }
                    Ok(db.rows("SELECT m.msg FROM chat_text JOIN chat_messages m ON m.rowid=chat_text.rowid WHERE chat_text MATCH ? AND m.room=? AND m.deleted=0 ORDER BY rank,m.msg LIMIT 20",
                                            &[&expr,
                                                        room.id()])?.into_iter().map(|r| r[0].clone()).collect())
                })
    }
    pub fn index_history(&self, c: &Caller, l: &Lease, messages: &[Message])
        -> R<usize> {
        if messages.len() > 128 {
            return Err("index batch exceeds limit".into())
        }
        self.room_tx(c, l, Purpose::ChatIndex, true,
            |db, room, _|
                {
                    let mut changed = 0;
                    for m in messages {
                        changed += usize::from(index_one(db, room, m)?)
                    }
                    Ok(changed)
                })
    }
    pub fn extract_chat(&self, c: &Caller, l: &Lease, msg: &str, rev: u64,
        mode: WriteKind) -> R<Option<Candidate>> {
        if mode == WriteKind::Automatic {
            self.require_capability(crate::capability::Capability::AutomaticExtraction)?;
        }
        // The app selects the operation. A source row or model response cannot elevate its own status.
        self.room_tx(c, l, Purpose::ChatIndex, true,
            |db, room, b| extract(db, room, b, msg, rev, mode,
                self.product_profile() == crate::capability::Profile::ManualFirstC))
    }
    pub(crate) fn capture_turn(&self, c: &Caller, l: &Lease, source: &Message,
        mode: WriteKind, current: impl Fn() -> bool) -> R<Option<Candidate>> {
        self.require_capability(crate::capability::Capability::AutomaticExtraction)?;
        self.room_tx(c, l, Purpose::ChatIndex, true,
            |db, room, b|
                {
                    if !current() { return Err("turn cancelled".into()) }
                    index_one(db, room, source)?;
                    let candidate =
                        extract(db, room, b, &source.id, source.revision, mode, false)?;
                    if !current() { return Err("turn cancelled".into()) }
                    Ok(candidate)
                })
    }
    pub fn correct_chat(&self, c: &Caller, l: &Lease, id: &str, revision: u64,
        content: &str) -> R<Candidate> {
        text(content, 3000)?;
        self.room_tx(c, l, Purpose::ChatIndex, true,
            |db, room, b|
                {
                    check(db, id, revision)?;
                    let original = view(db, id, b)?;
                    if original.status != "verified" {
                        return Err("select a verified claim".into())
                    }
                    let msg =
                        Message::user(room, uuid::Uuid::new_v4().to_string(),
                            format!("correction | {} | {}",original.topic,content));
                    index_one(db, room, &msg)?;
                    let next =
                        extract(db, room, b, &msg.id, 1,
                                        WriteKind::Correction, false)?.ok_or("unavailable correction")?;
                    if next.previous.as_deref() != Some(id) {
                        return Err("correction did not identify the selected record".into())
                    }
                    Ok(next)
                })
    }

    pub fn pending_chat(&self, c: &Caller, l: &Lease) -> R<Vec<Candidate>> {
        self.room_tx(c, l, Purpose::ChatManage, false,
            |db, _, b|
                {
                    db.rows("SELECT m.id FROM memories m JOIN chat_claims t ON m.id=t.memory WHERE m.status IN('pending','conflict') AND m.sensitive=0 ORDER BY m.updated DESC,m.id LIMIT 50",
                                        &[])?.iter().map(|r| view(db, &r[0], b)).collect()
                })
    }
    pub fn confirm_chat(&self, c: &Caller, l: &Lease, id: &str, rev: u64)
        -> R<Candidate> {
        self.room_tx(c, l, Purpose::ChatManage, true,
            |db, room, b|
                {
                    confirm(db,room,b,id,rev)
                })
    }
}

fn extract(db: &Db, room: Room, b: &crate::authority::Binding, msg: &str,
    rev: u64, mode: WriteKind, require_review: bool) -> R<Option<Candidate>> {
    if !db.rows("SELECT 1 FROM chat_forgotten_sources WHERE room=? AND msg=?",
                        &[room.id(), msg])?.is_empty() {
        return Ok(None)
    }
    let raw =
        db.rows("SELECT body,role,hash FROM chat_messages WHERE room=? AND msg=? AND rev=? AND deleted=0",
                &[room.id(), msg, &rev.to_string()])?;
    let Some(m) = raw.first() else { return Ok(None) };
    let Some((mut class, topic, claim)) =
        classify(&m[0]) else { return Ok(None) };
    if m[1] != "user" {
        if mode != WriteKind::Automatic {
            return Err("user source required".into())
        }
        class = Class::Hypothesis;
    }
    if mode == WriteKind::Correction && class != Class::Correction {
        return Err("correction source required".into())
    }
    if class == Class::Correction && mode == WriteKind::Explicit {
        return Err("review correction first".into())
    }
    persist_claim_policy(db,room,b,msg,rev,mode,class,topic,claim,&m[2],&m[1],"mock-extractor",require_review)
}

pub(crate) fn persist_claim(db:&Db,room:Room,b:&crate::authority::Binding,msg:&str,rev:u64,mode:WriteKind,
    class:Class,topic:String,claim:String,source_hash:&str,role:&str)->R<Option<Candidate>>{
    persist_claim_from(db,room,b,msg,rev,mode,class,topic,claim,source_hash,role,"mock-extractor")
}
pub(crate) fn persist_claim_from(db:&Db,room:Room,b:&crate::authority::Binding,msg:&str,rev:u64,mode:WriteKind,
    class:Class,topic:String,claim:String,source_hash:&str,role:&str,automatic_origin:&str)->R<Option<Candidate>>{
    persist_claim_policy(db,room,b,msg,rev,mode,class,topic,claim,source_hash,role,automatic_origin,false)
}
fn persist_claim_policy(db:&Db,room:Room,b:&crate::authority::Binding,msg:&str,rev:u64,mode:WriteKind,
    class:Class,topic:String,claim:String,source_hash:&str,role:&str,automatic_origin:&str,require_review:bool)->R<Option<Candidate>>{
    let source = source(room.id(), msg, rev);
    let id = format!("claim-{}",sha(source.as_bytes()));
    let e =
        Entry {
            id,
            title: format!("{} [{}]",topic,&sha(normalized(&claim)?.as_bytes())[..12]),
            content: claim,
            evidence: source.clone(),
            kind: class.kind().into(),
            tags: vec![],
            keywords: vec![],
            confidence: 0.5,
            pinned: false,
            sensitive: false,
        };
    // The normalized body and legacy identity markers also cover imports with a new source ID.
    for (k, v) in markers(&e)? {
        if !db.rows("SELECT 1 FROM tombstones WHERE kind=? AND digest=?",
                            &[k, &v])?.is_empty() {
            return Ok(None)
        }
    }
    let same =
        db.rows("SELECT id,status,sensitive FROM memories WHERE fingerprint=?",
                &[&sha(normalized(&e.content)?.as_bytes())])?;
    if let Some(v) = same.first() {
        if v[2] == "1" || matches!(v[1].as_str(),"obsolete"|"superseded") ||
                db.rows("SELECT 1 FROM chat_claims WHERE memory=?",
                            &[&v[0]])?.is_empty() {
            return Ok(None)
        }
        db.rows("INSERT OR IGNORE INTO chat_links VALUES(?,?,?,?,?)",
                &[&v[0], room.id(), msg, &rev.to_string(), source_hash])?;
        db.rows("INSERT OR IGNORE INTO sources SELECT id,revision,?,?,? FROM memories WHERE id=?",
                &[&source, "indexed-source", &now().to_string(), &v[0]])?;
        return view(db, &v[0], b).map(Some)
    }
    let prev =
        db.rows("SELECT m.id,m.revision FROM chat_claims t JOIN memories m ON m.id=t.memory WHERE t.topic=? AND m.status='verified' AND m.sensitive=0 ORDER BY m.updated DESC,m.id LIMIT 1",
                &[&topic])?;
    let status =
        if !prev.is_empty() {
            "conflict"
        } else if !require_review && mode == WriteKind::Explicit &&
                !matches!(class,Class::Hypothesis|Class::Question) {
            "verified"
        } else { "pending" };
    let origin =
        if role == "assistant" {
            "model-hypothesis"
        } else {
            match mode {
                WriteKind::Explicit => "explicit-user",
                WriteKind::Correction => "user-correction",
                WriteKind::Automatic => automatic_origin,
            }
        };
    let t = now();
    insert(db, &e, status, origin, t, t)?;
    db.rows("INSERT INTO chat_claims VALUES(?,?,?,NULLIF(?,''),NULLIF(?,''),?)",
            &[&e.id, json!(class).as_str().unwrap_or("hypothesis"), &topic,
                        prev.first().map(|v| v[0].as_str()).unwrap_or(""),
                        prev.first().map(|v| v[1].as_str()).unwrap_or(""),
                        origin])?;
    db.rows("INSERT INTO chat_links VALUES(?,?,?,?,?)",
            &[&e.id, room.id(), msg, &rev.to_string(), source_hash])?;
    view(db, &e.id, b).map(Some)

}

pub(crate) fn confirm(db:&Db, room:Room, b:&crate::authority::Binding,id:&str,rev:u64)->R<Candidate>{
                    let current = check(db, id, rev)?;
                    let candidate = view(db, id, b)?;
                    if !matches!(current.status.as_str(),"pending"|"conflict") {
                        return Err("candidate changed".into())
                    }
                    let known =
                        db.rows("SELECT m.id,m.revision FROM memories m JOIN chat_claims t ON m.id=t.memory WHERE t.topic=? AND m.status='verified' AND m.sensitive=0",
                                &[&candidate.topic])?;
                    let previous =
                        db.rows("SELECT previous,previous_rev FROM chat_claims WHERE memory=?",
                                &[id])?;
                    let receipt = format!("room/{}/confirm",room.id());
                    if !previous[0][0].is_empty() || !known.is_empty() {
                        if known.len() != 1 || known[0] != previous[0] {
                            return Err("competing claim changed; review a new correction".into())
                        }
                        let old = &known[0][0];
                        db.rows("UPDATE memories SET status='superseded',revision=revision+1,updated=? WHERE id=?",
                                &[&now().to_string(), old])?;
                        version(db, old, "user", &receipt)?;
                        db.rows("INSERT INTO relationships VALUES(?,?,'superseded-by')",
                                &[old, id])?;
                    }
                    db.rows("UPDATE memories SET status='verified',revision=revision+1,updated=? WHERE id=?",
                            &[&now().to_string(), id])?;
                    version(db, id, "user", &receipt)?;
                    view(db, id, b)
}
