//! Bounded, local processing of the explicitly approved room's learning ledger.
use crate::{
    cross_chat::Room, learning::{JobState, LearningJobDescriptor},
    sql::{Db, R},
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    Mutex,
};
use std::time::Instant;
use uuid::Uuid;
mod proposals;
use proposals::{generate, Evidence, Suggestion};
type Suggest<'a> = dyn FnMut(Task,&[Evidence],u64,&dyn Fn()->R<()>) -> R<Vec<Suggestion>> + 'a;

const RECORDS: usize = 128;
const OUTPUTS: usize = 50;
const TOKENS: usize = 4096;
const WALL: u64 = 60_000;
const IDLE_MS: u64 = 30_000;
const MAX_AGE: u64 = 86_400_000;
const ACTIVE: &str =
    "'queued','running','paused','retry-wait','blocked-authorization'";
fn number(s: &str) -> R<u64> {
    s.parse().map_err(|_| "invalid native counter".into())
}
fn uuid() -> String { Uuid::new_v4().to_string() }
fn key(s: &str) -> R<()> {
    Uuid::parse_str(s).map(|_| ()).map_err(|_| "invalid request key".into())
}
fn label<T: Serialize>(v: T) -> String {
    serde_json::to_value(v).unwrap().as_str().unwrap().to_owned()
}
#[derive(Copy,Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="kebab-case")]
pub enum Task {
    Consolidation,
    Summary,
    Conflict,
    Obsolescence,
    Relationship,
    IndexMaintenance,
    ReviewSummary,
    KnowledgeGap,
}
#[derive(Copy,Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="kebab-case")]
pub enum Mode { Off, Manual, Idle, Scheduled, }
#[derive(Copy,Clone,Debug,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum Control { Pause, Resume, Cancel, Retry, }
pub(crate) struct Engine {
    boot: String,
    busy: AtomicBool,
    foreground: AtomicUsize,
    epoch: AtomicU64,
    last_activity: AtomicU64,
    clock: Mutex<Option<u64>>,
}
impl Default for Engine {
    fn default() -> Self {
        Self {
            boot: uuid(),
            busy: false.into(),
            foreground: 0.into(),
            epoch: 0.into(),
            last_activity: now().into(),
            clock: Mutex::new(None),
        }
    }
}
impl Engine {
    fn time(&self) -> u64 { self.clock.lock().unwrap().unwrap_or_else(now) }
    #[cfg(test)]
    pub(super) fn set_time(&self, t: u64) {
        *self.clock.lock().unwrap() = Some(t)
    }
    pub(crate) fn foreground(&self) -> Foreground<'_> {
        self.foreground.fetch_add(1, Ordering::AcqRel);
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.last_activity.store(self.time(), Ordering::Release);
        Foreground(self)
    }
    pub(crate) fn work_epoch(&self)->u64 {self.epoch.load(Ordering::Acquire)}
    pub(crate) fn interrupted(&self,epoch:u64)->bool{self.active() || self.work_epoch()!=epoch}
    fn active(&self) -> bool { self.foreground.load(Ordering::Acquire) > 0 }
}
pub(crate) struct Foreground<'a>(&'a Engine);
impl Drop for Foreground<'_> {
    fn drop(&mut self) {
        self.0.last_activity.store(self.0.time(), Ordering::Release);
        self.0.foreground.fetch_sub(1, Ordering::AcqRel);
    }
}
struct Worker<'a>(&'a AtomicBool);
impl Drop for Worker<'_> {
    fn drop(&mut self) { self.0.store(false, Ordering::Release) }
}
fn setting(db: &Db, room: Room) -> R<Vec<String>> {
    let rows =
        db.rows("SELECT mode,interval_ms,next_due,high_water,task FROM dream_settings WHERE room=?",
                &[room.id()])?;
    Ok(rows.into_iter().next().unwrap_or_else(||
                vec!["off".into(),"900000".into(),"0".into(),"0".into(),"summary".into()]))
}
fn change(db: &Db, id: &str, rev: &str, state: &str, reason: &str, at: u64)
    -> R<()> {
    db.rows("UPDATE dream_jobs SET state=?,reason=?,revision=revision+1,ended=? WHERE id=? AND revision=? RETURNING id",
                        &[state, reason, &at.to_string(), id,
                                    rev])?.first().ok_or("stale job revision")?;
    Ok(())
}
fn session(engine: &Engine, l: &Lease) -> String {
    format!("{}/{}",engine.boot,l.generation)
}
fn recover(db: &Db, room: Room, binding: &str, t: u64) -> R<()> {
    db.rows("UPDATE dream_jobs SET state='blocked-authorization',reason='fresh-approval-required',revision=revision+1
                 WHERE room=? AND session<>? AND state IN ('queued','running','paused','retry-wait')",
            &[room.id(), binding])?;
    db.rows("UPDATE dream_jobs SET state='retry-wait',reason='lease-expired',revision=revision+1 WHERE room=? AND state='running' AND deadline<=?",
            &[room.id(), &t.to_string()])?;
    db.rows("UPDATE dream_jobs SET state='cancelled',reason='job-expired',revision=revision+1,ended=?
                 WHERE room=? AND state IN ('queued','paused','retry-wait','blocked-authorization') AND created<?",
            &[&t.to_string(), room.id(),
                        &t.saturating_sub(MAX_AGE).to_string()])?;
    Ok(())
}
impl Host {
    pub fn dream_settings(&self, c: &Caller, l: &Lease, mode: Mode,
        task: Task, interval: u64) -> R<()> {
        if !(60_000..=86_400_000).contains(&interval) {
            return Err("schedule must be between one minute and one day".into())
        }
        self.room_tx(c, l, Purpose::Dream, true,
            |db, room, _|
                {
                    let t =
                        self.dreaming.time().max(number(&setting(db, room)?[3])?);
                    db.rows("INSERT INTO dream_settings(room,mode,interval_ms,next_due,high_water,task) VALUES(?,?,?,?,?,?) ON CONFLICT(room) DO UPDATE SET mode=excluded.mode,interval_ms=excluded.interval_ms,next_due=excluded.next_due,high_water=excluded.high_water,task=excluded.task",
                            &[room.id(), &label(mode), &interval.to_string(),
                                        &t.saturating_add(interval).to_string(), &t.to_string(),
                                        &label(task)])?;
                    db.rows("UPDATE dream_jobs SET state='cancelled',reason='settings-changed',ended=?,revision=revision+1
                 WHERE room=? AND state IN ('queued','running','paused','retry-wait','blocked-authorization')",
                            &[&t.to_string(), room.id()])?;
                    Ok(())
                })
    }
    pub fn dream_enqueue(&self, c: &Caller, l: &Lease, task: Task,
        request: &str) -> R<String> {
        key(request)?;
        self.room_tx(c, l, Purpose::Dream, true,
            |db, room, b|
                {
                    let s = setting(db, room)?;
                    if s[0] != "manual" {
                        return Err("manual mode required".into())
                    }
                    let t = self.dreaming.time().max(number(&s[3])?);
                    self.plan(db, room, b, l, task, request, "manual", t)
                })
    }
    fn plan(&self, db: &Db, room: Room, b: &authority::Binding, l: &Lease,
        task: Task, request: &str, origin: &str, t: u64) -> R<String> {
        let name = label(task);
        let normalized_key =
            Uuid::parse_str(request).map_err(|_| "invalid request key")?;
        let stored =
            sha(format!("dream/idempotency/{normalized_key}").as_bytes());
        if let Some(row) =
                db.rows("SELECT id,task FROM dream_jobs WHERE room=? AND request_key=?",
                            &[room.id(), &stored])?.first() {
            if row[1] != name { return Err("job key collision".into()) }
            return Ok(row[0].clone())
        }
        if db.scalar("SELECT EXISTS(SELECT 1 FROM dream_keys WHERE room=? AND request_key=?)",
                        &[room.id(), &stored])? == "1" {
            return Err("request already retired".into())
        }
        if number(&db.scalar("SELECT count(*) FROM dream_proposals WHERE room=? AND state='pending'",
                                    &[room.id()])?)? >= 512 {
            return Err("review queue full".into())
        }
        // Rejected fingerprints and request keys survive the bounded history.
        db.rows("DELETE
                 FROM dream_jobs
                 WHERE id IN (SELECT id
                 FROM dream_jobs j
                 WHERE room=? AND state IN ('completed','cancelled','failed') AND NOT EXISTS(SELECT 1
                 FROM dream_proposals p
                 WHERE p.job=j.id AND p.state='pending') AND (created<? OR id IN (SELECT id
                 FROM dream_jobs
                 WHERE room=? AND state IN ('completed','cancelled','failed')
                 ORDER BY created DESC,rowid DESC
                 LIMIT -1 OFFSET 128))
                 LIMIT 16)",
                &[room.id(), &t.saturating_sub(30 * MAX_AGE).to_string(),
                            room.id()])?;
        let count =
            number(&db.scalar(&format!("SELECT count(*) FROM dream_jobs WHERE room=? AND state IN ({ACTIVE})"),
                                &[room.id()])?)?;
        if count >= 8 { return Err("bounded job queue full".into()) }
        let watermark =
            number(&db.scalar("SELECT coalesce(max(rowid),0) FROM learning_events WHERE room=?",
                                &[room.id()])?)?;
        let last =
            number(&db.scalar("SELECT coalesce((SELECT last_row FROM dream_cursor WHERE room=? AND task=?),0)",
                                &[room.id(), &name])?)?;
        let after = if last >= watermark { 0 } else { last };
        let id = uuid();
        let descriptor =
            LearningJobDescriptor {
                job_id: id.clone(),
                source_watermark: watermark,
                input_revision: 1,
                idempotency_key: request.to_owned(),
                state: JobState::Proposed,
                cancellation_generation: l.generation,
                max_records: RECORDS as u16,
                max_tokens: TOKENS as u16,
                max_wall_ms: WALL as u32,
                result_candidates: vec![],
                audit_reference: "dream/planning".into(),
                scope: b.scope.clone(),
            };
        descriptor.validate()?;
        db.rows("INSERT INTO dream_jobs(id,room,task,request_key,origin,session,generation,state,created,due,watermark,cursor) VALUES(?,?,?,?,?,?,?,'queued',?,?,?,?)",
                &[&id, room.id(), &name, &stored, origin,
                            &session(&self.dreaming, l), &l.generation.to_string(),
                            &t.to_string(), &t.to_string(), &watermark.to_string(),
                            &after.to_string()])?;
        db.rows("INSERT INTO dream_keys VALUES(?,?)", &[room.id(), &stored])?;
        // Freeze identity and revisions. No transcript or claim text goes into the queue.
        let rows =
            db.rows("SELECT e.rowid,e.id,e.revision,e.src_rev,e.digest,coalesce(m.id,''),coalesce(m.revision,0), length(CAST(cm.body AS BLOB))
                 FROM learning_events e
                 JOIN chat_messages cm ON cm.room=e.room AND cm.msg=e.msg AND cm.rev=e.src_rev AND cm.deleted=0
                 LEFT JOIN memories m ON m.id=e.memory
                 WHERE e.room=? AND e.rowid>? AND e.rowid<=? AND e.state IN ('confirmed','pending','conflict','disabled') AND (m.id IS NULL OR m.sensitive=0) AND cm.hash=e.digest
                 AND NOT EXISTS(SELECT 1 FROM memories t WHERE t.id IN(e.target,e.previous) AND t.sensitive=1)
                 AND NOT EXISTS(SELECT 1 FROM chat_forgotten_sources f WHERE f.room=e.room AND f.msg=e.msg)
                 ORDER BY e.rowid
                 LIMIT 128",
                    &[room.id(), &after.to_string(), &watermark.to_string()])?;
        let mut budget = 0;
        let mut last_selected = None;
        for r in &rows {
            let size = number(&r[7])?;
            if budget + size > TOKENS as u64 && last_selected.is_some() {
                break
            }
            budget += size;
            last_selected = Some(r[0].clone());
            db.rows("INSERT INTO dream_inputs VALUES(?,?,?,?,?,?,?)",
                    &[&id, &r[1], &r[2], &r[3], &r[4], &r[5], &r[6]])?;
        }
        let end = last_selected.unwrap_or(watermark.to_string());
        db.rows("UPDATE dream_jobs SET cursor=? WHERE id=?", &[&end, &id])?;
        Ok(id)
    }
    pub fn dream_trigger(&self, c: &Caller, l: &Lease) -> R<Option<String>> {
        self.room_tx(c, l, Purpose::Dream, true,
            |db, room, b|
                {
                    let s = setting(db, room)?;
                    let t = self.dreaming.time();
                    if !matches!(s[0].as_str(),"idle"|"scheduled") ||
                                    self.dreaming.active() || t < number(&s[3])? ||
                            t < number(&s[2])? {
                        return Ok(None)
                    }
                    if s[0] == "idle" &&
                            t.saturating_sub(self.dreaming.last_activity.load(Ordering::Acquire))
                                < IDLE_MS {
                        return Ok(None)
                    }
                    let task =
                        serde_json::from_value(json!(s[4])).map_err(|_|
                                    "invalid task")?;
                    let next = t.saturating_add(number(&s[1])?);
                    db.rows("UPDATE dream_settings SET high_water=?,next_due=? WHERE room=?",
                            &[&t.to_string(), &next.to_string(), room.id()])?;
                    if t.saturating_sub(self.dreaming.last_activity.load(Ordering::Acquire))
                            >= IDLE_MS {
                        db.rows("UPDATE dream_jobs SET state='queued',reason='foreground-idle',revision=revision+1
                 WHERE room=? AND session=? AND origin=? AND state='paused' AND reason='foreground-activity' AND attempt<3",
                                &[room.id(), &session(&self.dreaming, l), &s[0]])?;
                    }
                    if db.scalar("SELECT EXISTS(SELECT 1
                 FROM dream_jobs
                 WHERE room=? AND origin<>'manual' AND state IN ('queued','running','paused','blocked-authorization','retry-wait'))",
                                    &[room.id()])? == "1" {
                        return Ok(None)
                    }
                    self.plan(db, room, b, l, task, &uuid(), &s[0], t).map(Some)
                })
    }
    pub fn dream_control(&self, c: &Caller, l: &Lease, id: &str,
        revision: u64, action: Control) -> R<()> {
        self.room_tx(c, l, Purpose::Dream, true,
            |db, room, _|
                {
                    let s = setting(db, room)?;
                    let t = self.dreaming.time().max(number(&s[3])?);
                    let rows =
                        db.rows("SELECT state,revision,session,attempt,created FROM dream_jobs WHERE id=? AND room=?",
                                &[id, room.id()])?;
                    let r = rows.first().ok_or("job unavailable")?;
                    if number(&r[1])? != revision {
                        return Err("stale control".into())
                    }
                    let binding = session(&self.dreaming, l);
                    let next =
                        match (action, r[0].as_str()) {
                            (Control::Cancel,
                                "paused" | "running" | "queued" | "blocked-authorization" |
                                "retry-wait") => "cancelled",
                            (Control::Pause, "running" | "queued") => "paused",
                            (Control::Resume, "paused" | "blocked-authorization") |
                                (Control::Retry, "retry-wait" | "failed") if
                                s[0] != "off" && number(&r[3])? < 3 &&
                                    t.saturating_sub(number(&r[4])?) < MAX_AGE => "queued",
                            _ => return Err("invalid job transition".into()),
                        };
                    change(db, id, &r[1], next, "explicit-control", t)?;
                    if next == "queued" {
                        db.rows("UPDATE dream_jobs SET session=?,generation=? WHERE id=?",
                                &[&binding, &l.generation.to_string(), id])?;
                    }
                    Ok(())
                })
    }
}

struct Claim {
    id: String,
    rev: u64,
    task: Task,
    epoch: u64,
    until: u64,
    idle: bool,
    started: Instant,
}
fn read_evidence(db: &Db, room: Room, job: &str, id: &str) -> R<Evidence> {
    let rows =
        db.rows("SELECT e.revision,e.msg,e.src_rev,e.digest,coalesce(m.id,''),coalesce(m.revision,0),e.state,e.verification,e.topic,e.kind,e.stamp,coalesce(e.previous,''),coalesce(m.status,''),e.fingerprint,(m.id IS NOT NULL AND NOT EXISTS(SELECT 1
                 FROM sources s
                 WHERE s.id=m.id))
                 FROM dream_inputs i
                 JOIN learning_events e ON e.id=i.event
                 LEFT JOIN memories m ON m.id=e.memory
                 WHERE i.job=? AND i.event=? AND e.room=? AND e.state IN ('confirmed','pending','conflict','disabled') AND e.revision=i.revision AND e.src_rev=i.source_revision AND e.digest=i.digest AND coalesce(m.id,'')=i.memory AND coalesce(m.revision,0)=i.memory_revision AND coalesce(m.sensitive,0)=0 AND NOT EXISTS(SELECT 1
                 FROM memories t
                 WHERE t.id IN(e.target,e.previous) AND t.sensitive=1)",
                &[job, id, room.id()])?;
    let r = rows.first().ok_or("source-revision-changed")?;
    let (input, _, digest) =
        crate::learning::validate_source(db, room, &r[1], number(&r[2])?)?;
    if digest != r[3] { return Err("source-revision-changed".into()) }
    Ok(Evidence {
            id: id.into(),
            rev: number(&r[0])?,
            msg: r[1].clone(),
            evidence_ref: input.evidence.clone(),
            source_rev: number(&r[2])?,
            digest,
            memory: r[4].clone(),
            mem_rev: number(&r[5])?,
            state: r[6].clone(),
            verification: r[7].clone(),
            topic: r[8].clone(),
            kind: r[9].clone(),
            stamp: number(&r[10])?,
            previous: r[11].clone(),
            status: r[12].clone(),
            fingerprint: r[13].clone(),
            missing_provenance: r[14] == "1",
            missing_outcome: input.observation.as_ref().is_some_and(|o|
                    o.validation.trim().is_empty() ||
                        o.outcome.trim().is_empty()),
            statement: input.statement,
        })
}
impl Host {
    fn claim_job(&self, c: &Caller, l: &Lease) -> R<Option<Claim>> {
        self.room_tx(c, l, Purpose::Dream, true,
            |db, room, _|
                {
                    let s = setting(db, room)?;
                    if s[0] == "off" { return Ok(None) }
                    let t = self.dreaming.time().max(number(&s[3])?);
                    let binding = session(&self.dreaming, l);
                    recover(db, room, &binding, t)?;
                    if self.dreaming.active() { return Ok(None) }
                    let rows =
                        db.rows("SELECT id,revision,task,origin FROM dream_jobs WHERE room=? AND session=? AND state='queued' AND due<=? ORDER BY due,created,rowid LIMIT 1",
                                &[room.id(), &binding, &t.to_string()])?;
                    let Some(row) = rows.first() else { return Ok(None) };
                    if row[3] == "idle" &&
                            self.dreaming.time().saturating_sub(self.dreaming.last_activity.load(Ordering::Acquire))
                                < IDLE_MS {
                        return Ok(None)
                    }
                    let until = t.saturating_add(WALL);
                    let rev = number(&row[1])? + 1;
                    db.rows("UPDATE dream_jobs SET state='running',started=?,ended=0,attempt=attempt+1,deadline=?,revision=revision+1,reason=''
                 WHERE id=? AND revision=? AND state='queued'
                 RETURNING id",
                                        &[&t.to_string(), &until.to_string(), &row[0],
                                                    &row[1]])?.first().ok_or("claim lost")?;
                    Ok(Some(Claim {
                                id: row[0].clone(),
                                rev,
                                task: serde_json::from_value(json!(row[2])).map_err(|_|
                                            "invalid job type")?,
                                epoch: self.dreaming.epoch.load(Ordering::Acquire),
                                until,
                                idle: row[3] == "idle",
                                started: Instant::now(),
                            }))
                })
    }
    fn checkpoint(&self, claim: &Claim) -> R<()> {
        if self.dreaming.active() ||
                    self.dreaming.epoch.load(Ordering::Acquire) != claim.epoch
                ||
                (claim.idle &&
                        self.dreaming.time().saturating_sub(self.dreaming.last_activity.load(Ordering::Acquire))
                            < IDLE_MS) {
            return Err("foreground-activity".into())
        }
        if self.dreaming.time() >= claim.until ||
                claim.started.elapsed().as_millis() >= WALL as u128 {
            return Err("wall-budget".into())
        }
        Ok(())
    }
    fn live(&self, db: &Db, room: Room, l: &Lease, claim: &Claim) -> R<()> {
        self.checkpoint(claim)?;
        if db.scalar("SELECT EXISTS(SELECT 1
                 FROM dream_jobs j
                 JOIN dream_settings s USING(room)
                 WHERE j.id=? AND j.room=? AND j.revision=? AND j.session=? AND j.state='running' AND s.mode<>'off')",
                        &[&claim.id, room.id(), &claim.rev.to_string(),
                                    &session(&self.dreaming, l)])? != "1" {
            return Err("claim-revoked".into())
        }
        Ok(())
    }
    #[cfg(test)]
    fn process(&self,c:&Caller,l:&Lease,claim:&Claim)->R<()>{
        self.process_with(c,l,claim,&mut |task,items,at,check|generate(task,items,at,check))
    }
    fn process_with(&self, c: &Caller, l: &Lease, claim: &Claim, make: &mut Suggest) -> R<()> {
        let ids =
            self.room_tx(c, l, Purpose::Dream, false,
                    |db, room, _|
                        {
                            self.live(db, room, l, claim)?;
                            db.rows("SELECT i.event,length(CAST(m.body AS BLOB))
                 FROM dream_inputs i
                 LEFT JOIN learning_events e ON e.id=i.event
                 LEFT JOIN chat_messages m ON m.room=e.room AND m.msg=e.msg
                 WHERE i.job=?
                 ORDER BY i.rowid
                 LIMIT 129",
                                &[&claim.id])
                        })?;
        if ids.len() > RECORDS { return Err("record-budget".into()) }
        let mut inputs = Vec::with_capacity(ids.len());
        let mut bytes = 0usize;
        for chunk in ids.chunks(8) {
            self.room_tx(c, l, Purpose::Dream, false,
                    |db, room, _|
                        {
                            self.live(db, room, l, claim)?;
                            for id in chunk {
                                bytes +=
                                    number(&id[1]).map_err(|_| "source-revision-changed")? as
                                        usize;
                                if bytes > TOKENS { return Err("input-budget".into()) }
                                inputs.push(read_evidence(db, room, &claim.id, &id[0])?)
                            }
                            Ok(())
                        })?;
        }
        let output = make(claim.task, &inputs, self.dreaming.time(), &|| {
            self.checkpoint(claim)?;
            self.auth.guard(c,l,Purpose::Dream,|_|Ok(()))
        })?;
        self.complete(c, l, claim, &inputs, &output)
    }
    fn complete(&self, c: &Caller, l: &Lease, claim: &Claim,
        inputs: &[Evidence], output: &[Suggestion]) -> R<()> {
        self.room_tx(c, l, Purpose::Dream, true,
            // Revalidate every dependency under the write transaction. Derived text is never persisted.
            // Retain 128 terminal histories per room. Open reviews are protected and have their own bound.
            |db, room, _|
                {
                    self.live(db, room, l, claim)?;
                    let expected =
                        number(&db.scalar("SELECT count(*) FROM dream_inputs WHERE job=?",
                                            &[&claim.id])?)?;
                    if expected != inputs.len() as u64 {
                        return Err("incomplete snapshot".into())
                    }
                    for e in inputs {
                        self.checkpoint(claim)?;
                        read_evidence(db, room, &claim.id, &e.id)?;
                    }
                    let at = self.dreaming.time();
                    if number(&db.scalar("SELECT count(*) FROM dream_proposals WHERE room=? AND state='pending'",
                                                    &[room.id()])?)? + output.len() as u64 > 512 {
                        return Err("candidate-budget".into())
                    }
                    let mut generated = 0;
                    let mut conflicts = 0;
                    let mut duplicates = 0;
                    if output.len() > OUTPUTS {
                        return Err("candidate-budget".into())
                    }
                    for v in output {
                        self.checkpoint(claim)?;
                        let mut ids = v.refs.clone();
                        ids.sort();
                        ids.dedup();
                        let stamps =
                            ids.iter().map(|id|
                                            inputs.iter().find(|e|
                                                            &e.id ==
                                                                id).map(|e|
                                                        (&e.id, e.rev, &e.digest,
                                                            e.mem_rev)).ok_or("missing dependency")).collect::<Result<Vec<_>,
                                    _>>()?;
                        let id =
                            sha(json!([room.id(),v.kind,v.reason,stamps]).to_string().as_bytes());
                        if db.scalar("SELECT EXISTS(SELECT 1 FROM dream_rejections WHERE room=? AND fingerprint=?)",
                                        &[room.id(), &id])? == "1" {
                            duplicates += 1;
                            continue
                        }
                        if db.rows("INSERT OR IGNORE INTO dream_proposals(id,room,job,kind,reason,created) VALUES(?,?,?,?,?,?) RETURNING id",
                                        &[&id, room.id(), &claim.id, v.kind, v.reason,
                                                    &at.to_string()])?.is_empty() {
                            duplicates += 1;
                            continue
                        }
                        for event in &ids {
                            db.rows("INSERT INTO dream_refs VALUES(?,?)",
                                    &[&id, event])?;
                        }
                        generated += 1;
                        if v.kind == "conflict" { conflicts += 1 }
                    }
                    if claim.task == Task::IndexMaintenance {
                        for e in inputs.iter().filter(|e| !e.memory.is_empty()) {
                            let rows =
                                db.rows("SELECT m.rowid,m.title,m.content,m.tags,m.keywords,m.status, l.rowid IS NOT NULL, coalesce(l.title=m.title AND l.content=m.content AND l.tags=m.tags AND l.keywords=m.keywords,0)
                 FROM memories m
                 LEFT JOIN lexical l ON l.rowid=m.rowid
                 WHERE m.id=? AND m.sensitive=0 AND m.revision=?",
                                        &[&e.memory, &e.mem_rev.to_string()])?;
                            let r = rows.first().ok_or("source-revision-changed")?;
                            let visible = matches!(r[5].as_str(),"active"|"verified");
                            if (visible && r[7] != "1") || (!visible && r[6] == "1") {
                                db.rows("DELETE FROM lexical WHERE rowid=?", &[&r[0]])?;
                                if visible {
                                    db.rows("INSERT INTO lexical(rowid,title,content,tags,keywords) VALUES(?,?,?,?,?)",
                                            &[&r[0], &r[1], &r[2], &r[3], &r[4]])?;
                                }
                            }
                        }
                    }
                    self.live(db, room, l, claim)?;
                    change(db, &claim.id, &claim.rev.to_string(),
                            if generated > 0 { "needs-review" } else { "completed" },
                            "batch-complete", at)?;
                    db.rows("UPDATE dream_jobs SET processed=?,generated=?,duplicates=?,conflicts=? WHERE id=?",
                            &[&inputs.len().to_string(), &generated.to_string(),
                                        &duplicates.to_string(), &conflicts.to_string(),
                                        &claim.id])?;
                    db.rows("INSERT INTO dream_cursor SELECT room,task,cursor FROM dream_jobs WHERE id=? ON CONFLICT(room,task) DO UPDATE SET last_row=excluded.last_row",
                            &[&claim.id])?;
                    db.rows("DELETE
                 FROM dream_jobs
                 WHERE id IN (SELECT id
                 FROM dream_jobs
                 WHERE room=? AND state IN ('cancelled','failed','completed') AND NOT EXISTS(SELECT 1
                 FROM dream_proposals p
                 WHERE p.job=dream_jobs.id)
                 ORDER BY created DESC,rowid DESC
                 LIMIT -1 OFFSET 128)",
                            &[room.id()])?;
                    Ok(())
                })
    }
    #[cfg(all(test,feature="benchmark-fixture"))]
    pub(crate) fn measured_worker(&self,c:&Caller,l:&Lease,claimed:impl FnOnce())->R<()> {
        let claim=self.claim_job(c,l)?.ok_or("missing benchmark job")?;
        claimed();
        self.execute_claim(c,l,&claim)
    }
    pub fn dream_work(&self, c: &Caller, l: &Lease) -> R<Option<String>> {
        self.work_with(c,l,&mut |task,items,at,check| generate(task,items,at,check))
    }

    #[cfg(any(test,feature="model-evaluation"))]
    pub fn dream_model(&self,c:&Caller,l:&Lease,invoke:impl FnMut(&[crate::model_validation::Source],&dyn Fn()->R<()>)->R<String>)->R<Option<String>>{
        self.dream_data(c,l,"Qwen2.5-1.5B/989aa798/grounded-extract",invoke)
    }
    #[cfg(any(test,feature="model-evaluation"))]
    pub(crate) fn dream_data(&self,c:&Caller,l:&Lease,reason:&'static str,mut invoke:impl FnMut(&[crate::model_validation::Source],&dyn Fn()->R<()>)->R<String>)->R<Option<String>>{
        use crate::model_validation::{Source,grounded};
        self.work_with(c,l,&mut |task,items,_at,check|{
            if !matches!(task,Task::Summary|Task::Consolidation|Task::Relationship|Task::Conflict) || items.len()>8{return Err("unsupported model task budget".into())}
            if items.is_empty(){return Ok(vec![])}
            let sources:Vec<_>=items.iter().enumerate().map(|(i,e)|Source{id:format!("s{}",i+1),revision:e.rev,role:"evidence".into(),text:e.statement.clone()}).collect();
            check()?;let raw=invoke(&sources,check)?;check()?;
            let mut refs=vec![];let mut conflict=false;
            for item in grounded(&raw,&sources)?{
                let usable=match task {
                    Task::Summary=>matches!(item.kind.as_str(),"fact"|"summary"|"conflict"),
                    Task::Consolidation=>matches!(item.kind.as_str(),"fact"|"summary"),
                    Task::Relationship=>item.kind=="relationship",
                    Task::Conflict=>item.kind=="conflict",
                    _=>false,
                };
                if !usable{return Err("unsupported proposal classification".into())}
                let i=sources.iter().position(|s|s.id==item.source).ok_or("citation")?;
                if !refs.contains(&items[i].id){refs.push(items[i].id.clone());}
                conflict|=item.kind=="conflict";
            }
            if refs.is_empty(){return Ok(vec![])}
            let kind=match task{Task::Summary if !conflict=>"summary",Task::Consolidation if refs.len()>1=>"consolidation",Task::Relationship if refs.len()>1=>"relationship",_ if conflict && refs.len()>1=>"conflict",_=>return Err("insufficient evidence".into())};
            Ok(vec![Suggestion{kind,reason,refs}])
        })
    }
    fn work_with(&self,c:&Caller,l:&Lease,make:&mut Suggest)->R<Option<String>>{
        self.auth.guard(c, l, Purpose::Dream, |_| Ok(()))?;
        self.dreaming.busy.compare_exchange(false, true, Ordering::AcqRel,
                    Ordering::Acquire).map_err(|_| "worker busy")?;
        let _permit = Worker(&self.dreaming.busy);
        let Some(claim) = self.claim_job(c, l)? else { return Ok(None) };
        self.execute_with(c,l,&claim,make)?;
        Ok(Some(claim.id))
    }
    fn execute_claim(&self, c: &Caller, l: &Lease, claim: &Claim) -> R<()> {
            self.execute_with(c,l,claim,&mut |task,items,at,check|generate(task,items,at,check))
    }
    fn execute_with(&self,c:&Caller,l:&Lease,claim:&Claim,make:&mut Suggest)->R<()> {
        if let Err(e) = self.process_with(c,l,claim,make) {
            let (next, reason) =
                match e.as_str() {
                    "foreground-activity" => ("paused", "foreground-activity"),
                    "wall-budget" => ("retry-wait", "wall-budget"),
                    "record-budget" | "input-budget" | "candidate-budget" =>
                        ("failed", "resource-budget"),
                    "invalid structured output" | "unsupported claim" | "unknown citation" |
                    "invalid classification" | "unsupported proposal classification" | "insufficient evidence" =>
                        ("failed", "insufficient-model-evidence"),
                    _ => ("cancelled", "source-or-lease-changed"),
                };
            let _ =
                self.room_tx(c, l, Purpose::Dream, true,
                    |db, _, _|
                        {
                            change(db, &claim.id, &claim.rev.to_string(), next, reason,
                                    self.dreaming.time())?;
                            if e == "input-budget" {
                                db.rows("INSERT INTO dream_cursor SELECT room,task,cursor FROM dream_jobs WHERE id=? ON CONFLICT(room,task) DO UPDATE SET last_row=excluded.last_row",
                                        &[&claim.id])?;
                            }
                            Ok(())
                        });
            return Err(reason.into())
        }
        Ok(())
    }
    pub fn dream_review(&self, c: &Caller, l: &Lease, id: &str, rev: u64,
        accept: bool) -> R<()> {
        self.room_tx(c, l, Purpose::Dream, true,
            |db, room, _|
                {
                    if setting(db, room)?[0] == "off" {
                        return Err("dreaming disabled".into())
                    }
                    let p =
                        db.rows("SELECT job FROM dream_proposals WHERE room=? AND id=? AND state='pending' AND revision=?",
                                &[room.id(), id, &rev.to_string()])?;
                    let job = &p.first().ok_or("stale review")?[0];
                    let refs =
                        db.rows("SELECT event FROM dream_refs WHERE proposal=?",
                                &[id])?;
                    if refs.is_empty() {
                        return Err("source unavailable".into())
                    }
                    for r in refs { read_evidence(db, room, job, &r[0])?; }
                    db.rows("UPDATE dream_proposals SET state=?,revision=revision+1 WHERE id=?",
                            &[if accept { "accepted" } else { "rejected" }, id])?;
                    db.rows("UPDATE dream_jobs SET approved=approved+?,rejected=rejected+? WHERE id=?",
                            &[if accept { "1" } else { "0" },
                                        if accept { "0" } else { "1" }, job])?;
                    if !accept {
                        db.rows("INSERT OR IGNORE INTO dream_rejections VALUES(?,?)",
                                &[room.id(), id])?;
                    }
                    db.rows("UPDATE dream_jobs SET state='completed',revision=revision+1
                 WHERE id=? AND state='needs-review' AND NOT EXISTS(SELECT 1
                 FROM dream_proposals
                 WHERE job=? AND state='pending')",
                            &[job, job])?;
                    Ok(())
                })
    }
    pub fn dream_panel(&self, c: &Caller, l: &Lease) -> R<Value> {
        self.room_tx(c, l, Purpose::Dream, true,
            |db, room, b|
                {
                    let s = setting(db, room)?;
                    let t = self.dreaming.time().max(number(&s[3])?);
                    recover(db, room, &session(&self.dreaming, l), t)?;
                    let jobs =
                        db.rows("SELECT id,revision,task,state,reason,created,started,ended,processed,generated,duplicates,conflicts,attempt,origin,watermark,deadline,approved,rejected
                 FROM dream_jobs j
                 WHERE room=?
                 ORDER BY created DESC,rowid DESC
                 LIMIT 128",
                                            &[room.id()])?.into_iter().map(|r|
                                    json!({"id":r[0],"revision":r[1],"task":r[2],"state":r[3],"reason":r[4],"created":r[5],"started":r[6],"ended":r[7],"processed":r[8],"generated":r[9],"duplicates":r[10],"conflicts":r[11],"attempt":r[12],"origin":r[13],"deadline":r[15],"accepted":r[16],"rejected":r[17]})).collect::<Vec<_>>();
                    let proposals =
                        db.rows("SELECT id,revision,kind,reason,state,created FROM dream_proposals WHERE room=? ORDER BY state='pending' DESC,created DESC,rowid DESC LIMIT 100",
                                            &[room.id()])?.into_iter().map(|r|
                                    json!({"id":r[0],"revision":r[1],"kind":r[2],"reason":r[3],"state":r[4],"created":r[5]})).collect::<Vec<_>>();
                    Ok(json!({"room":room.id(),"owner":b.owner,"scope":b.scope,"mode":s[0],"interval":s[1],"next":s[2],"task":s[4],"jobs":jobs,"proposals":proposals,"budget":{"workers":1,"records":RECORDS,"candidates":OUTPUTS,"estimated_tokens":TOKENS,"milliseconds":WALL}}))
                })
    }
    pub fn dream_inspect(&self, c: &Caller, l: &Lease, id: &str) -> R<Value> {
        self.room_tx(c, l, Purpose::Dream, false,
            |db, room, _|
                {
                    let rows =
                        db.rows("SELECT job,kind,reason,state,created FROM dream_proposals WHERE room=? AND id=?",
                                &[room.id(), id])?;
                    let r = rows.first().ok_or("proposal unavailable")?;
                    let mut refs = vec![];
                    for link in
                        db.rows("SELECT event FROM dream_refs WHERE proposal=? ORDER BY event LIMIT 8",
                                &[id])? {
                        refs.push(read_evidence(db, room, &r[0],
                                        &link[0])?.excerpt());
                    }
                    let extract =
                        refs.iter().map(|item|
                                        format!("[{}] {}",item["verification"].as_str().unwrap_or("unverified"),item["statement"].as_str().unwrap_or(""))).collect::<Vec<_>>().join(" · ");
                    Ok(json!({"preview":extract,"kind":r[1],"reason":r[2],"state":r[3],"created":r[4],"scope":room.scope(),"classification":"derived-untrusted","verification":"proposal-only","canonical_reference":if
                                r[1]=="consolidation"{refs.iter().find(|e|e["review"]=="confirmed").or_else(||refs.first())}else{None},"loss":"Excerpts omit detail; original sources and versions are retained.","evidence":refs}))
                })
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, feature="benchmark-fixture"))]
mod bench;

pub(crate) fn reviewed_pair(db:&Db,room:Room,proposal:&str)->R<(String,Vec<Value>)>{
    if setting(db,room)?[0]=="off"{return Err("dreaming disabled".into())}
    let rows=db.rows("SELECT job,reason FROM dream_proposals WHERE id=? AND room=? AND state='accepted' AND kind='relationship'",&[proposal,room.id()])?;
    let p=rows.first().ok_or("reviewed suggestion unavailable")?;
    let links=db.rows("SELECT event FROM dream_refs WHERE proposal=? ORDER BY event LIMIT 3",&[proposal])?;
    if links.len()!=2{return Err("two supported endpoints required".into())}
    let mut pair=vec![];
    for link in links{
        let e=read_evidence(db,room,&p[0],&link[0])?;
        if e.state!="confirmed"||e.status!="verified"||e.memory.is_empty(){return Err("confirmed endpoints required".into())}
        let mut v=e.excerpt();v["class"]=json!(e.kind);pair.push(v);
    }
    Ok((p[1].clone(),pair))
}
