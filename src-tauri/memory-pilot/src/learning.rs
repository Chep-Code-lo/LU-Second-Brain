//! Explicit synthetic learning. The only side effects are transactions in the bound repository.
use crate::{
    chat_history::{self, Class, Message, WriteKind},
    cross_chat::{Retriever, Room},
    repository::{check, erase},
    sql::{Db, R},
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum Mode { Off, Manual, Passive, Review, }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum Kind {
    Explicit,
    Feedback,
    Correction,
    Preference,
    Solution,
    Error,
    Decision,
    Progress,
    Knowledge,
    Imported,
    Conflict,
    Hypothesis,
    Procedure,
    Experience,
}
impl Kind {
    fn class(self) -> Class {
        match self {
            Self::Preference => Class::Preference,
            Self::Solution => Class::Solution,
            Self::Error => Class::Error,
            Self::Decision => Class::Decision,
            Self::Progress => Class::Goal,
            Self::Procedure => Class::Procedure,
            Self::Correction => Class::Correction,
            Self::Hypothesis => Class::Hypothesis,
            Self::Experience | Self::Imported => Class::Summary,
            _ => Class::Fact,
        }
    }
    fn outcome(self) -> bool {
        matches!(self,Self::Solution|Self::Error|Self::Experience)
    }
}
#[derive(Debug,Clone,Copy,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="kebab-case")]
pub enum Reaction {
    Positive,
    Negative,
    Partial,
    Correction,
    Helpful,
    Unhelpful,
    WrongRetrieval,
    Outdated,
    Irrelevant,
    UsefulRetrieval,
}
impl Reaction {
    fn vote(self) -> i8 {
        match self {
            Self::UsefulRetrieval => 1,
            Self::WrongRetrieval | Self::Irrelevant | Self::Outdated => -1,
            _ => 0,
        }
    }
}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub id: String,
    pub revision: u64,
}
#[derive(Debug,Clone,Default,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct Observation {
    pub environment: String,
    pub problem: String,
    pub outcome: String,
    pub approach: String,
    pub constraints: String,
    pub applicability: String,
    pub category: String,
    pub symptom: String,
    pub possible_cause: String,
    pub unsuccessful: String,
    pub limitations: String,
    pub confirmed_cause: String,
    pub proposed_fix: String,
    pub confirmed_fix: String,
    pub validation: String,
}
impl Observation {
    fn fields(&self) -> [(&str, &str); 15] {
        [("Environment", &self.environment), ("Problem", &self.problem),
                ("Observed outcome", &self.outcome),
                ("Approach", &self.approach),
                ("Constraints", &self.constraints),
                ("Applicability", &self.applicability),
                ("Error category", &self.category),
                ("Symptom", &self.symptom),
                ("Possible cause", &self.possible_cause),
                ("User-confirmed cause", &self.confirmed_cause),
                ("Proposed fix", &self.proposed_fix),
                ("User-confirmed fix", &self.confirmed_fix),
                ("Validation", &self.validation),
                ("Unsuccessful approach", &self.unsuccessful),
                ("Limitations", &self.limitations)]
    }
}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub kind: Kind,
    pub topic: String,
    pub statement: String,
    pub evidence: Option<String>,
    pub observation: Option<Observation>,
    pub reaction: Option<Reaction>,
    pub target: Option<Target>,
    pub query: Option<String>,
}
fn label<T: Serialize>(v: T) -> String {
    serde_json::to_value(v).expect("enum serialization").as_str().expect("enum label").into()
}
impl Input {
    pub(crate) fn validate(&self) -> R<()> {
        if let Some(reference) = &self.evidence { text(reference, 160)?; }
        text(&self.topic, 96)?;
        text(&self.statement, 1400)?;
        if normalized(&self.topic)?.is_empty() ||
                normalized(&self.statement)?.is_empty() {
            return Err("missing content".into())
        }
        if (self.kind == Kind::Feedback) != self.reaction.is_some() ||
                self.kind.outcome() != self.observation.is_some() {
            return Err("inconsistent event fields".into())
        }
        if let Some(o) = &self.observation {
            for (_, value) in o.fields() {
                if !value.is_empty() { text(value, 320)?; }
            }
        }
        if let Some(t) = &self.target {
            if !valid_id(&t.id) || t.revision == 0 {
                return Err("invalid target".into())
            }
            text(&t.id, 120)?;
        }
        let retrieval = self.reaction.is_some_and(|r| r.vote() != 0);
        if retrieval != self.query.is_some() ||
                        retrieval && self.target.is_none() ||
                    self.kind == Kind::Correction && self.target.is_none() ||
                self.target.is_some() &&
                    !matches!(self.kind,Kind::Feedback|Kind::Correction) {
            return Err("invalid target binding".into())
        }
        if let Some(q) = &self.query { text(q, 256)?; }
        text(&self.claim(), 3800)
    }
    fn claim(&self) -> String {
        let mut body = self.statement.trim().to_owned();
        if let Some(o) = &self.observation {
            for (label, value) in o.fields() {
                if !value.is_empty() &&
                        !matches!(label,"Possible cause"|"Proposed fix") {
                    body.push_str(&format!("\n{label}: {value}"));
                }
            }
        }
        body
    }
    fn confirmable(&self) -> R<()> {
        if matches!(self.kind,Kind::Hypothesis|Kind::Feedback) {
            return Err("independent user evidence required".into())
        }
        if let Some(o) = &self.observation {
            if [&o.environment, &o.problem, &o.outcome,
                                        &o.validation].iter().any(|s| s.trim().is_empty()) ||
                        self.kind == Kind::Error &&
                            (o.category.trim().is_empty() ||
                                    o.symptom.trim().is_empty()) ||
                    self.kind == Kind::Solution &&
                            o.confirmed_fix.trim().is_empty() &&
                        o.approach.trim().is_empty() {
                return Err("observed outcome and validation evidence required".into())
            }
        }
        Ok(())
    }
}
fn event_id(room: Room, msg: &str, rev: u64) -> String {
    sha(format!("learning/1/{}/{msg}/{rev}",room.id()).as_bytes())
}
fn mode(db: &Db, room: Room) -> R<String> {
    db.scalar("SELECT learning_mode FROM chat_rooms WHERE id=?", &[room.id()])
}
fn current(db: &Db, topic: &str) -> R<(String, String)> {
    let rows =
        db.rows("SELECT m.id,m.revision FROM memories m JOIN chat_claims c ON c.memory=m.id WHERE c.topic=? AND m.status='verified' AND m.sensitive=0 LIMIT 2",
                &[topic])?;
    match rows.as_slice() {
        [] => Ok(Default::default()),
        [row] => Ok((row[0].clone(), row[1].clone())),
        _ => Err("ambiguous current knowledge".into()),
    }
}
fn audit(db: &Db, id: &str, action: &str, actor: &str) -> R<()> {
    db.rows("INSERT INTO learning_audit SELECT id,revision,?,?,? FROM learning_events WHERE id=?",
            &[action, actor, &now().to_string(), id])?;
    Ok(())
}
pub(crate) fn validate_source(db: &Db, room: Room, msg: &str, rev: u64)
    -> R<(Input, String, String)> {
    let rows =
        db.rows("SELECT body,role,hash FROM chat_messages WHERE room=? AND msg=? AND rev=? AND deleted=0 AND NOT EXISTS(SELECT 1 FROM chat_forgotten_sources WHERE room=? AND msg=?)",
                &[room.id(), msg, &rev.to_string(), room.id(), msg])?;
    let r = rows.first().ok_or("source unavailable")?;
    text(&r[0], 8000)?;
    if sha(r[0].as_bytes()) != r[2] {
        return Err("source integrity failed".into())
    }
    let input: Input =
        serde_json::from_str(&r[0]).map_err(|_|
                    "unsupported source contract")?;
    input.validate()?;
    if r[1] != "user" &&
            !(r[1] == "assistant" && input.kind == Kind::Hypothesis) {
        return Err("source role denied".into())
    }
    Ok((input, r[1].clone(), r[2].clone()))
}
fn allowed(db: &Db, room: Room, automatic: bool) -> R<()> {
    match mode(db, room)?.as_str() {
        "review" | "passive" => Ok(()),
        "manual" if !automatic => Ok(()),
        _ => Err("learning mode does not permit this event".into()),
    }
}
fn stage(db: &Db, room: Room, msg: &str, rev: u64, receipt: Option<&str>)
    -> R<String> {
    let (input, role, digest) = validate_source(db, room, msg, rev)?;
    let id = event_id(room, msg, rev);
    if !db.rows("SELECT 1 FROM learning_forgotten WHERE event=?",
                        &[&id])?.is_empty() {
        return Err("event forgotten".into())
    }
    let prior =
        db.rows("SELECT digest FROM learning_events WHERE id=?", &[&id])?;
    if let Some(row) = prior.first() {
        if row[0] != digest { return Err("event identity collision".into()) }
        return Ok(id)
    }
    let fp = sha(normalized(&input.claim())?.as_bytes());
    if input.kind != Kind::Feedback &&
            db.scalar("SELECT EXISTS(SELECT 1 FROM learning_rejections WHERE fingerprint=?)",
                        &[&fp])? == "1" {
        return Err("previously rejected content".into())
    }
    if db.scalar("SELECT EXISTS(SELECT 1 FROM tombstones WHERE kind='body' AND digest=?)",
                    &[&fp])? == "1" {
        return Err("knowledge forgotten".into())
    }
    let topic = normalized(&input.topic)?;
    let (base, base_rev) = current(db, &topic)?;
    let mut state =
        if input.kind == Kind::Feedback {
            "recorded"
        } else if input.kind == Kind::Conflict ||
                !base.is_empty() &&
                    db.scalar("SELECT fingerprint FROM memories WHERE id=?",
                                &[&base])? != fp {
            "conflict"
        } else { "pending" };
    if role != "user" {
        state = if base.is_empty() { "pending" } else { "conflict" }
    }
    let vote = input.reaction.map_or(0, Reaction::vote);
    if let Some(target) = &input.target {
        let r = check(db, &target.id, target.revision)?;
        if r.status != "verified" || r.sensitive {
            return Err("target unavailable".into())
        }
        if input.kind == Kind::Correction &&
                (base != target.id || base_rev != target.revision.to_string())
            {
            return Err("stale correction".into())
        }
    }
    if vote != 0 &&
            Some(db.scalar("SELECT head FROM partition", &[])?.as_str()) !=
                receipt {
        return Err("fresh retrieval receipt required".into())
    }
    let target = input.target.as_ref();
    let query_hash =
        input.query.as_ref().map(|q|
                            normalized(q).map(|s|
                                    sha(s.as_bytes()))).transpose()?.unwrap_or_default();
    db.rows("INSERT INTO learning_events(id,room,msg,src_rev,digest,fingerprint,topic,kind,state,stamp,previous,previous_rev,target,target_rev,query_hash,vote) VALUES(?,?,?,?,?,?,?,?,?,?,NULLIF(?,''),NULLIF(?,''),NULLIF(?,''),NULLIF(?,''),NULLIF(?,''),?)",
            &[&id, room.id(), msg, &rev.to_string(), &digest, &fp, &topic,
                        &label(input.kind), state, &now().to_string(), &base,
                        &base_rev, target.map(|t| t.id.as_str()).unwrap_or(""),
                        &target.map(|t| t.revision.to_string()).unwrap_or_default(),
                        &query_hash, &vote.to_string()])?;
    audit(db, &id, state, &role)?;
    Ok(id)
}
impl Host {
    pub fn learning_mode(&self, c: &Caller, l: &Lease, next: Mode) -> R<()> {
        if next == Mode::Passive {
            self.require_capability(crate::capability::Capability::AutomaticExtraction)?;
        }
        self.room_tx(c, l, Purpose::Learn, true,
            |db, room, _|
                {
                    db.rows("UPDATE chat_rooms SET learning_mode=? WHERE id=? AND learning_mode<>?",
                            &[&label(next), room.id(), &label(next)])?;
                    Ok(())
                })
    }
    // Check authority before a duplicate lookup and revalidate it inside the write transaction.
    pub fn submit_learning(&self, c: &Caller, l: &Lease, key: &str,
        input: &Input) -> R<String> {
        uuid::Uuid::parse_str(key).map_err(|_|
                    "UUID idempotency key required")?;
        input.validate()?;
        let room = self.auth.room(c, l)?;
        self.auth.guard(c, l, Purpose::Learn, |_| Ok(()))?;
        let msg = format!("learn-{}",sha(key.as_bytes()));
        let id = event_id(room, &msg, 1);
        let body = serde_json::to_string(input).map_err(|_| "invalid event")?;
        text(&body, 8000)?;
        let duplicate =
            self.room_tx(c, l, Purpose::Learn, false,
                    |db, r, _|
                        {
                            allowed(db, r, false)?;
                            let rows =
                                db.rows("SELECT digest FROM learning_events WHERE id=?",
                                        &[&id])?;
                            match rows.first() {
                                Some(v) if v[0] == sha(body.as_bytes()) => Ok(true),
                                Some(_) => Err("idempotency collision".into()),
                                None => Ok(false),
                            }
                        })?;
        if duplicate { return Ok(id) }
        let receipt =
            if let (Some(q), Some(t)) = (&input.query, &input.target) {
                let e = Retriever::default();
                let result = e.search(self, c, l, q, 4096, e.ticket())?;
                if !result.evidence.iter().any(|v|
                                v.id == t.id && v.revision == t.revision) {
                    return Err("feedback target was not retrieved".into())
                }
                Some(result.head)
            } else { None };
        self.room_tx(c, l, Purpose::Learn, true,
            |db, room, _|
                {
                    allowed(db, room, false)?;
                    let existing =
                        db.rows("SELECT digest FROM learning_events WHERE id=?",
                                &[&id])?;
                    if let Some(row) = existing.first() {
                        return if row[0] == sha(body.as_bytes()) {
                                Ok(id)
                            } else { Err("idempotency collision".into()) }
                    }
                    let message = Message::user(room, msg.clone(), body);
                    chat_history::index_one(db, room, &message)?;
                    let id = stage(db, room, &msg, 1, receipt.as_deref())?;
                    db.rows("UPDATE learning_events SET owned=1 WHERE id=?",
                            &[&id])?;
                    Ok(id)
                })
    }
    pub fn learn_indexed(&self, c: &Caller, l: &Lease, msg: &str, rev: u64)
        -> R<String> {
        self.require_capability(crate::capability::Capability::AutomaticExtraction)?;
        self.room_tx(c, l, Purpose::Learn, true,
            |db, room, _|
                { allowed(db, room, true)?; stage(db, room, msg, rev, None) })
    }
    pub fn review_learning(&self, c: &Caller, l: &Lease, id: &str,
        revision: u64, accept: bool) -> R<()> {
        self.room_tx(c, l, Purpose::Learn, true,
            |db, room, b|
                {
                    allowed(db, room, false)?;
                    let row =
                        db.rows("SELECT msg,src_rev,digest,previous,previous_rev FROM learning_events WHERE room=? AND id=? AND revision=? AND state IN('pending','conflict')",
                                            &[room.id(), id,
                                                        &revision.to_string()])?.pop().ok_or("stale review")?;
                    let source_rev =
                        row[1].parse().map_err(|_| "invalid revision")?;
                    let (input, role, digest) =
                        validate_source(db, room, &row[0], source_rev)?;
                    if digest != row[2] {
                        return Err("evidence changed".into())
                    }
                    let mut memory = String::new();
                    let mut decision = "rejected";
                    let mut verification = "unverified";
                    if accept {
                        input.confirmable()?;
                        if role != "user" {
                            return Err("user confirmation source required".into())
                        }
                        let fp = sha(normalized(&input.claim())?.as_bytes());
                        if db.scalar("SELECT EXISTS(SELECT 1 FROM learning_rejections WHERE fingerprint=?)",
                                        &[&fp])? == "1" {
                            return Err("previously rejected content".into())
                        }
                        verification =
                            if input.kind == Kind::Imported {
                                let stamp =
                                    db.scalar("SELECT stamp FROM chat_messages WHERE room=? AND msg=?",
                                                        &[room.id(),
                                                                    &row[0]])?.parse::<u64>().map_err(|_| "invalid timestamp")?;
                                if input.evidence.as_deref() !=
                                                    Some("fixture/calendar/week-v1") ||
                                                input.statement !=
                                                    "The synthetic calendar week has seven days." ||
                                            stamp > now() || now().saturating_sub(stamp) > 30 * 86400000
                                    {
                                    return Err("synthetic evidence does not verify this claim".into())
                                }
                                "fixture-verified"
                            } else { "user-confirmed" };
                        let topic = normalized(&input.topic)?;
                        if current(db, &topic)? != (row[3].clone(), row[4].clone())
                            {
                            return Err("competing record changed".into())
                        }
                        let mut candidate =
                            chat_history::persist_claim(db, room, b, &row[0],
                                            source_rev, WriteKind::Automatic, input.kind.class(),
                                            topic.clone(), input.claim(), &digest,
                                            &role)?.ok_or("protected or forgotten claim")?;
                        if candidate.topic != topic {
                            return Err("duplicate belongs to another topic".into())
                        }
                        if candidate.status != "verified" {
                            candidate =
                                chat_history::confirm(db, room, b, &candidate.id,
                                        candidate.revision)?;
                        }
                        memory = candidate.id;
                        decision = "confirmed";
                    }
                    if !accept {
                        db.rows("INSERT OR IGNORE INTO learning_rejections SELECT fingerprint FROM learning_events WHERE id=?",
                                &[id])?;
                    }
                    db.rows("UPDATE learning_events SET state=?,verification=?,revision=revision+1,memory=NULLIF(?,'') WHERE id=?",
                            &[decision, verification, &memory, id])?;
                    audit(db, id, decision, "explicit-user-review")
                })
    }
    pub fn forget_learning(&self, c: &Caller, l: &Lease, id: &str,
        revision: u64) -> R<()> {
        self.room_tx(c, l, Purpose::Learn, true,
            |db, room, _|
                {
                    let row =
                        db.rows("SELECT memory,fingerprint,kind,msg FROM learning_events WHERE room=? AND id=? AND revision=?",
                                            &[room.id(), id,
                                                        &revision.to_string()])?.pop().ok_or("stale event")?;
                    if !row[0].is_empty() {
                        erase(db, &row[0])?;
                    } else if row[2] != "feedback" {
                        // A pending duplicate may share a body with independently confirmed knowledge.
                        let existing=db.rows("SELECT 1 FROM memories WHERE fingerprint=?",&[&row[1]])?;
                        if existing.is_empty(){
                            db.rows("INSERT OR IGNORE INTO tombstones VALUES('body',?,?)",&[&row[1],&now().to_string()])?;
                        }
                        db.rows("DELETE FROM learning_events WHERE fingerprint=? AND memory IS NULL AND kind<>'feedback'",
                                &[&row[1]])?;
                    }
                    db.rows("INSERT OR IGNORE INTO chat_forgotten_sources VALUES(?,?)",
                            &[room.id(), &row[3]])?;
                    db.rows("DELETE FROM learning_events WHERE id=?", &[id])?;
                    Ok(())
                })
    }
    pub fn learning_panel(&self, c: &Caller, l: &Lease) -> R<Value> {
        self.learning_selection(c, l, None)
    }
    pub fn dashboard_learning(&self, c: &Caller, l: &Lease, id: &str, revision: u64) -> R<Value> {
        if id.is_empty() || id.len() > 128 || revision == 0 { return Err("invalid learning reference".into()); }
        let panel = self.learning_selection(c, l, Some((id,revision)))?;
        panel["events"].get(0).cloned().ok_or_else(|| "record changed or unavailable".into())
    }
    fn learning_selection(&self, c: &Caller, l: &Lease, selected: Option<(&str,u64)>) -> R<Value> {
        self.room_tx(c, l, Purpose::Learn, false,
            |db, room, b|
                {
                    let mut events = vec![];
                    for r in
                        db.rows("SELECT e.id,e.revision,e.state,e.msg,e.src_rev,e.stamp,e.memory,e.previous,coalesce(m.status,''),e.digest,e.previous_rev,e.verification,coalesce(m.revision,0),e.parent_event FROM learning_events e LEFT JOIN memories m ON m.id=e.memory WHERE e.room=? AND (?2='' OR (e.id=?2 AND e.revision=?3)) AND (m.id IS NULL OR m.sensitive=0) AND NOT EXISTS(SELECT 1 FROM memories t WHERE t.id IN(e.target,e.previous) AND t.sensitive=1) ORDER BY e.stamp DESC,e.id LIMIT 100",
                                &[room.id(), selected.map_or("",|s|s.0), &selected.map_or(0,|s|s.1).to_string()])? {
                        let (input, role, digest) =
                            validate_source(db, room, &r[3],
                                    r[4].parse().map_err(|_| "invalid source")?)?;
                        if digest != r[9] { return Err("stale evidence".into()) }
                        let versions =
                            db.rows("SELECT revision,actor,at FROM versions WHERE id=? ORDER BY revision DESC LIMIT 16",
                                    &[&r[6]])?;
                        let audit =
                            db.rows("SELECT revision,decision,actor,stamp FROM learning_audit WHERE event=? ORDER BY revision",
                                    &[&r[0]])?;
                        events.push(json!({"id":r[0],"revision":r[1].parse::<u64>().map_err(|_|"revision")?,"state":r[2],"input":input,"source":{"room":room,"id":r[3],"revision":r[4],"digest":digest,"role":role},"stamp":r[5],"memory":r[6],"previous":r[7],"previous_revision":r[10],"parent_event":r[13],"knowledge_status":r[8],"verification":r[11],"memory_revision":r[12].parse::<u64>().map_err(|_|"revision")?,"versions":versions,"audit":audit}));
                    }
                    Ok(json!({"scope":b.scope,"owner":b.owner,"mode":mode(db,room)?,"events":events}))
                })
    }
}

// Edits get a new source and immutable input. A retry addresses the same child event.
impl Host {
    pub fn amend_learning(&self, c: &Caller, l: &Lease, id: &str, rev: u64,
        input: &Input) -> R<String> {
        input.validate()?;
        self.room_tx(c, l, Purpose::Learn, true,
            |db, room, _|
                {
                    allowed(db, room, false)?;
                    let row =
                        db.rows("SELECT state,kind,topic,memory,revision FROM learning_events WHERE id=? AND room=?",
                                            &[id, room.id()])?.pop().ok_or("unavailable event")?;
                    let msg =
                        format!("amend-{}",sha(format!("{id}/{rev}").as_bytes()));
                    let child = event_id(room, &msg, 1);
                    let body =
                        serde_json::to_string(input).map_err(|_| "invalid event")?;
                    text(&body, 8000)?;
                    let prior =
                        db.rows("SELECT digest FROM learning_events WHERE id=?",
                                &[&child])?;
                    if let Some(p) = prior.first() {
                        return if p[0] == sha(body.as_bytes()) {
                                Ok(child)
                            } else { Err("edit collision".into()) }
                    }
                    if row[4] != rev.to_string() {
                        return Err("stale edit".into())
                    }
                    match row[0].as_str() {
                        "confirmed" if
                            input.kind == Kind::Correction &&
                                input.target.as_ref().is_some_and(|t| t.id == row[3]) => (),
                        "pending" | "conflict" if
                            label(input.kind) == row[1] &&
                                normalized(&input.topic)? == row[2] => (),
                        _ => return Err("event cannot be edited".into()),
                    }
                    let m = Message::user(room, msg.clone(), body);
                    chat_history::index_one(db, room, &m)?;
                    let child = stage(db, room, &msg, 1, None)?;
                    if row[0] != "confirmed" {
                        db.rows("UPDATE learning_events SET state='edited',revision=revision+1 WHERE id=?",
                                &[id])?;
                        audit(db, id, "edited", "explicit-user-edit")?;
                    }
                    db.rows("UPDATE learning_events SET owned=1,parent_event=? WHERE id=?",
                            &[id, &child])?;
                    Ok(child)
                })
    }
    pub fn toggle_preference(&self, c: &Caller, l: &Lease, id: &str, rev: u64,
        memory_rev: u64, enabled: bool) -> R<()> {
        self.room_tx(c, l, Purpose::Learn, true,
            |db, room, _|
                {
                    allowed(db, room, false)?;
                    let r =
                        db.rows("SELECT memory,msg,src_rev,topic FROM learning_events WHERE room=? AND id=? AND revision=? AND kind='preference' AND state=?",
                                            &[room.id(), id, &rev.to_string(),
                                                        if enabled {
                                                            "disabled"
                                                        } else { "confirmed" }])?.pop().ok_or("stale preference")?;
                    let record = check(db, &r[0], memory_rev)?;
                    if record.sensitive ||
                            record.status !=
                                if enabled { "obsolete" } else { "verified" } {
                        return Err("preference changed".into())
                    }
                    validate_source(db, room, &r[1],
                            r[2].parse().map_err(|_| "source revision")?)?;
                    if enabled && !current(db, &r[3])?.0.is_empty() {
                        return Err("competing preference".into())
                    }
                    db.rows("UPDATE memories SET status=?,revision=revision+1,updated=? WHERE id=?",
                            &[if enabled { "verified" } else { "obsolete" },
                                        &now().to_string(), &r[0]])?;
                    crate::repository::version(db, &r[0], "user",
                            "learning/preference-toggle")?;
                    let state = if enabled { "confirmed" } else { "disabled" };
                    db.rows("UPDATE learning_events SET state=?,revision=revision+1 WHERE id=?",
                            &[state, id])?;
                    audit(db, id, state, "explicit-user-review")
                })
    }
}

// DTO for a proposed Phase 5 job. No runner, credentials, grant or scheduling methods.
#[derive(Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningJobDescriptor {
    pub job_id: String,
    pub source_watermark: u64,
    pub input_revision: u64,
    pub idempotency_key: String,
    pub state: JobState,
    pub cancellation_generation: u64,
    pub max_records: u16,
    pub max_tokens: u16,
    pub max_wall_ms: u32,
    pub result_candidates: Vec<String>,
    pub audit_reference: String,
    pub scope: Scope,
}

#[derive(Debug,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum JobState { Proposed, Cancelled, Superseded, Reviewed, }
impl LearningJobDescriptor {
    pub fn validate(&self) -> R<()> {
        self.scope.key()?;
        if uuid::Uuid::parse_str(&self.job_id).is_err() ||
                                        uuid::Uuid::parse_str(&self.idempotency_key).is_err() ||
                                    self.input_revision == 0 ||
                                self.cancellation_generation == 0 ||
                            !(1..=128).contains(&self.max_records) ||
                        !(1..=4096).contains(&self.max_tokens) ||
                    !(1..=60000).contains(&self.max_wall_ms) ||
                self.result_candidates.len() > usize::from(self.max_records) {
            return Err("invalid job descriptor".into())
        }
        text(&self.audit_reference, 120)?;
        for id in &self.result_candidates {
            if !valid_id(id) {
                return Err("invalid candidate reference".into())
            }
            text(id, 120)?;
        }
        Ok(())
    }
}
