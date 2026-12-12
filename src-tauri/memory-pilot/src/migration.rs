use crate::{
    authority::Binding, repository::{erase, insert, markers, version},
    sql::{Db, R},
    *,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug,Default,Serialize,Deserialize,PartialEq,Eq)]
pub struct Report {
    pub imported: u64,
    pub rejected: u64,
    pub other_scope: u64,
    pub duplicate: u64,
    pub restricted_duplicates: u64,
    pub id_conflicts: u64,
    pub blocked: u64,
    pub marks: u64,
    pub discarded_vectors: u64,
}
fn field<'a>(v: &'a Value, key: &str) -> R<&'a str> {
    v.get(key).and_then(Value::as_str).ok_or_else(||
            "invalid legacy field".into())
}
fn scope(v: Option<&Value>) -> R<Scope> {
    let mut s =
        Scope {
            kind: "global".into(),
            project: None,
            persona: None,
            room: None,
        };
    if let Some(v) = v {
        let raw = v.as_str().ok_or("invalid scope")?;
        if let Some(tuple) = raw.strip_prefix("lu-private-scope-v1:") {
            let a =
                serde_json::from_str::<Vec<Option<String>>>(tuple).map_err(|_|
                            "invalid legacy binding")?;
            match a.as_slice() {
                [Some(k), p, id] if k == "p" => {
                    s.kind = "persona".into();
                    s.project = p.clone();
                    s.persona = id.clone()
                }
                [Some(k), p, id, r] if k == "c" => {
                    s.kind = "conversation".into();
                    s.project = p.clone();
                    s.persona = id.clone();
                    s.room = r.clone()
                }
                _ => return Err("invalid binding".into()),
            }
        } else { s.kind = "project".into(); s.project = Some(raw.into()) }
    }
    s.key()?;
    Ok(s)
}
fn process_mark(db: &Db, v: &Value, owner: Option<&str>, expected: &Scope)
    -> R<bool> {
    let bind: Vec<Value> =
        serde_json::from_str(field(v,
                            "partition")?).map_err(|_| "unbound deletion")?;
    if bind.len() != 2 { return Err("invalid deletion binding".into()) }
    if bind[0] != json!(owner) { return Ok(false) }
    if scope(if bind[1].is_null() { None } else { Some(&bind[1]) })? !=
            *expected {
        return Ok(false)
    }
    let at =
        v["at"].as_u64().filter(|x|
                            *x > 0).ok_or("invalid deletion time")?.to_string();
    let mut keys = Vec::new();
    if let Some(id) = v.get("id") {
        let id =
            id.as_str().filter(|s| valid_id(s)).ok_or("invalid deletion ID")?;
        keys.push(("id", id))
    }
    for (k, kind) in [("content", "v3-body"), ("title", "v3-title")] {
        let hash = field(v, k)?;
        if hash.is_empty() { continue }
        if hash.len() != 16 ||
                !hash.bytes().all(|c|
                            c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
            return Err("invalid mark".into())
        }
        keys.push((kind, hash))
    }
    if keys.is_empty() { return Err("empty mark".into()) }
    for (k, val) in keys {
        for row in
            db.rows("SELECT id FROM identities WHERE kind=? AND digest=?",
                    &[k, val])? {
            erase(db, &row[0])?
        }
        db.rows("INSERT OR IGNORE INTO tombstones VALUES(?,?,?)",
                &[k, val, &at])?;
    }
    Ok(true)
}
fn entry(v: &Value, owner: &str) -> R<(Entry, u64, u64)> {
    if v.get("owner").is_some_and(|x| x.as_str() != Some(owner)) ||
            v.get("private").is_some_and(|x| x.as_bool() != Some(false)) {
        return Err("invalid owner or privacy".into())
    }
    if let Some(desc) = v.get("description") {
        text(desc.as_str().ok_or("description")?, 32000)?
    }
    let source = field(v, "source")?;
    text(source, 256)?;
    if !v["sourceKind"].is_null() &&
            !matches!(v["sourceKind"].as_str(),Some("chat"|"voice"|"screen"))
        {
        return Err("invalid provenance".into())
    }
    let kind =
        match field(v, "type")? {
            "user" => "preference",
            "feedback" => "episodic",
            "reference" => "semantic",
            "project" => "project",
            _ => return Err("invalid type".into()),
        };
    let e =
        Entry {
            id: field(v, "id")?.into(),
            title: field(v, "title")?.into(),
            content: field(v, "content")?.into(),
            kind: if v["conflict"] == true {
                    "conflicting"
                } else { kind }.into(),
            evidence: json!([v["sourceKind"],source]).to_string(),
            tags: if let Some(t) = v.get("tags") {
                serde_json::from_value(t.clone()).map_err(|_| "invalid tags")?
            } else { vec![] },
            keywords: vec![],
            pinned: false,
            confidence: 0.0,
            sensitive: match v.get("sensitive") {
                None => false,
                Some(s) => s.as_bool().ok_or("sensitive flag")?,
            },
        };
    e.validate()?;
    let t = v["createdAt"].as_u64().filter(|t| *t > 0).ok_or("created")?;
    let u =
        v["updatedAt"].as_u64().filter(|u|
                        *u >= t && *u < 1 << 53).ok_or("updated")?;
    for k in ["supersedesId", "supersededBy"] {
        if let Some(id) = v.get(k) {
            if !id.as_str().is_some_and(valid_id) {
                return Err("invalid relation".into())
            }
        }
    }
    for k in ["validFrom", "confirmedAt"] {
        if let Some(ts) = v.get(k) {
            if !ts.as_u64().is_some_and(|t| t > 0 && t < 1 << 53) {
                return Err("invalid source timestamp".into())
            }
        }
    }
    Ok((e, t, u))
}
fn import(db: &Db, b: &Binding, envelope: &Value) -> R<Report> {
    if envelope["version"] != 3 { return Err("v3 required".into()) }
    let state = &envelope["state"];
    let (owner, rows) =
        if b.owner == "device" {
            (None, &state["entries"])
        } else {
            let account =
                b.owner.strip_prefix("account/").filter(|s|
                                !s.is_empty()).ok_or("unknown owner")?;
            (Some(account), &state["accountCollections"][account])
        };
    let rows =
        rows.as_array().filter(|r|
                        r.len() <=
                            100000).ok_or("unbound or oversized collection")?;
    let empty = vec![];
    let forgotten =
        match state.get("forgotten") {
            None => &empty,
            Some(v) =>
                v.as_array().filter(|m|
                                m.len() <= 100000).ok_or("invalid ledger")?,
        };
    let digest = sha(json!([rows,forgotten]).to_string().as_bytes());
    if let Some(r) =
            db.rows("SELECT report FROM migration_checkpoints WHERE digest=?",
                        &[&digest])?.first() {
        return serde_json::from_str(&r[0]).map_err(|_| "checkpoint".into())
    }
    let mut stats = Report::default();
    for v in forgotten {
        if process_mark(db, v, owner, &b.scope)? { stats.marks += 1 }
    }
    let mut links = Vec::new();
    for v in rows {
        match scope(v.get("scope")) {
            Err(_) => { stats.rejected += 1; continue }
            Ok(s) if s != b.scope => { stats.other_scope += 1; continue }
            _ => (),
        }
        if v.get("embedding").is_some() { stats.discarded_vectors += 1 }
        let (e, t, u) =
            match entry(v, &b.owner) {
                Ok(e) => e,
                Err(_) => { stats.rejected += 1; continue }
            };
        let mut blocked = false;
        for (k, val) in markers(&e)? {
            if !val.is_empty() &&
                    !db.rows("SELECT 1 FROM tombstones WHERE kind=? AND digest=?",
                                    &[k, &val])?.is_empty() {
                blocked = true;
                break
            }
        }
        if blocked { stats.blocked += 1; continue }
        let fp = sha(normalized(&e.content)?.as_bytes());
        if e.sensitive {
            if let Some(r) =
                    db.rows("SELECT id FROM memories WHERE sensitive=0 AND fingerprint=?",
                                &[&fp])?.first() {
                db.rows("UPDATE memories SET revision=revision+1,sensitive=1,updated=? WHERE id=?",
                        &[&now().to_string(), &r[0]])?;
                version(db, &r[0], "legacy", &e.evidence)?;
                stats.restricted_duplicates += 1;
                continue
            }
        }
        if let Some(old) =
                db.rows("SELECT fingerprint FROM memories WHERE id=?",
                            &[&e.id])?.first() {
            if old[0] != fp {
                db.rows("INSERT OR IGNORE INTO migration_conflicts VALUES(?,?,?,?)",
                        &[&e.id, &fp, &e.evidence, &u.to_string()])?;
                stats.id_conflicts += 1
            } else { stats.duplicate += 1 }
            continue
        }
        if !db.rows("SELECT 1 FROM memories WHERE fingerprint=?",
                            &[&fp])?.is_empty() {
            stats.duplicate += 1;
            continue
        }
        let status =
            if v["supersededBy"].is_string() {
                "superseded"
            } else if v["stale"] == true {
                "obsolete"
            } else if e.kind == "conflicting" {
                "conflict"
            } else { "pending" };
        insert(db, &e, status, "legacy", t, u)?;
        let trace: serde_json::Map<_, _> =
            ["type", "validFrom", "confirmedAt", "supersedesId",
                                "supersededBy"].into_iter().filter_map(|k|
                        v.get(k).map(|v| (k.into(), v.clone()))).collect();
        db.rows("INSERT OR IGNORE INTO sources VALUES(?,1,?,'legacy',?)",
                &[&e.id, &json!(trace).to_string(), &u.to_string()])?;
        if let Some(id) = v["supersededBy"].as_str() {
            links.push((e.id.clone(), id.to_owned()))
        }
        if let Some(id) = v["supersedesId"].as_str() {
            links.push((id.to_owned(), e.id.clone()))
        }
        stats.imported += 1
    }
    for (a, b) in links {
        if a != b {
            db.rows("INSERT OR IGNORE INTO relationships SELECT ?,?,'superseded-by' WHERE (SELECT count(*) FROM memories WHERE id IN (?,?))=2",
                    &[&a, &b, &a, &b])?;
        }
    }
    db.rows("INSERT INTO migration_checkpoints VALUES(?,?)",
            &[&digest, &json!(stats).to_string()])?;
    Ok(stats)
}
impl Host {
    pub fn migrate(&self, c: &Caller, l: &Lease, envelope: &Value)
        -> R<Report> {
        self.transaction(c, l, Purpose::Migrate, true,
            |db, b| import(db, b, envelope))
    }
}
