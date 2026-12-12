use super::*;use std::collections::BTreeMap;#[derive(Clone)]
pub(super) struct Evidence {
    pub id: String,
    pub rev: u64,
    pub msg: String,
    pub evidence_ref: Option<String>,
    pub source_rev: u64,
    pub digest: String,
    pub memory: String,
    pub mem_rev: u64,
    pub state: String,
    pub verification: String,
    pub topic: String,
    pub kind: String,
    pub statement: String,
    pub stamp: u64,
    pub previous: String,
    pub missing_provenance: bool,
    pub missing_outcome: bool,
    pub status: String,
    pub fingerprint: String,
}
impl Evidence {
    pub fn excerpt(&self) -> Value {
        json!({"event":self.id,"revision":self.rev,"source":self.msg,
                "source_revision":self.source_rev,"digest":self.digest,"memory":self.memory,"memory_revision":self.mem_rev,
                "review":self.state,"verification":self.verification,"statement":self.statement.chars().take(160).collect::<String>()})
    }
}
#[derive(Debug)]
pub(super) struct Suggestion {
    pub kind: &'static str,
    pub reason: &'static str,
    pub refs: Vec<String>,
}
fn add(out: &mut Vec<Suggestion>, kind: &'static str, reason: &'static str,
    rows: &[&Evidence]) {
    if out.len() >= OUTPUTS || rows.is_empty() { return }
    out.push(Suggestion {
            kind,
            reason,
            refs: rows.iter().take(8).map(|r| r.id.clone()).collect(),
        })
}
pub(super) fn generate(task: Task, rows: &[Evidence], at: u64,
    mut check: impl FnMut() -> R<()>) -> R<Vec<Suggestion>> {
    let mut out = vec![];
    let mut topics = BTreeMap::<&str, Vec<&Evidence>>::new();
    for row in rows { topics.entry(&row.topic).or_default().push(row); }
    if task == Task::Consolidation {
        let mut claims = BTreeMap::<&str, Vec<&Evidence>>::new();
        for r in rows { claims.entry(&r.fingerprint).or_default().push(r); }
        for group in claims.values().filter(|v| v.len() > 1) {
            check()?;
            let first = group[0];
            let reason =
                if group.iter().all(|r| r.msg == first.msg) {
                    "same-source-repetition"
                } else if group.iter().all(|r| r.statement == first.statement)
                    {
                    "exact-duplicate"
                } else { "normalized-duplicate" };
            add(&mut out, "consolidation", reason, group);
        }
    }
    // Only already confirmed records in the authorized watermark are considered.
    // Shared topic words support relatedness only. Publication has two separate reviews.
    if task == Task::Relationship {
        for (i,a) in rows.iter().enumerate().filter(|(_,a)|a.state=="confirmed" && a.status=="verified") {
            check()?;
            for b in rows.iter().skip(i+1).filter(|b|b.state=="confirmed" && b.status=="verified" && b.topic!=a.topic && b.memory!=a.memory) {
                if out.len()>=OUTPUTS {break}
                if a.topic.split_whitespace().any(|w|w.len()>=4 && b.topic.split_whitespace().any(|v|v==w)) {
                    add(&mut out,"relationship","related-topic-term",&[a,b]);
                }
            }
        }
    }
    for group in topics.values() {
        check()?;
        if out.len() >= OUTPUTS { break }
        match task {
            Task::Summary | Task::ReviewSummary => {
                let confirmed: Vec<_> =
                    group.iter().copied().filter(|e|
                                e.state == "confirmed" && e.status == "verified").collect();
                if task == Task::ReviewSummary {
                    add(&mut out, "learning-review", "review-states", group);
                } else {
                    add(&mut out, "summary", "session-extract", &confirmed);
                    add(&mut out, "summary", "project-topic-extract",
                        &confirmed);
                    for (reason, kind) in
                        [("recent-corrections", "correction"),
                                ("experience-summary", "experience"),
                                ("error-summary", "error")] {
                        let set: Vec<_> =
                            confirmed.iter().copied().filter(|e|
                                        e.kind == kind).collect();
                        add(&mut out, "summary", reason, &set)
                    }
                    let day: Vec<_> =
                        confirmed.iter().copied().filter(|e|
                                    e.stamp / 86_400_000 == at / 86_400_000).collect();
                    add(&mut out, "summary", "daily-learning", &day);
                }
            }
            Task::KnowledgeGap | Task::Obsolescence => {
                for e in group {
                    let reason =
                        if task == Task::KnowledgeGap {
                            if e.missing_provenance {
                                Some("missing-canonical-source")
                            } else if e.kind == "hypothesis" {
                                Some("unverified-hypothesis")
                            } else if e.missing_outcome {
                                Some("incomplete-observation")
                            } else if e.state == "conflict" {
                                Some("competing-evidence")
                            } else if e.statement.trim_end().ends_with('?') {
                                let repeated =
                                    group.iter().filter(|other|
                                                    other.fingerprint == e.fingerprint &&
                                                        other.statement.trim_end().ends_with('?')).count() > 1;
                                Some(if repeated &&
                                            !group.iter().any(|other| other.state == "confirmed") {
                                        "repeated-unanswered-question"
                                    } else { "missing-explanation" })
                            } else if e.state == "pending" {
                                Some("missing-verification")
                            } else { None }
                        } else if e.missing_provenance {
                            Some("orphan-provenance-reference")
                        } else if e.status == "superseded" || e.state == "disabled"
                            {
                            Some("obsolete-or-disabled")
                        } else if at.saturating_sub(e.stamp) > 30 * MAX_AGE {
                            Some("aged-evidence")
                        } else { None };
                    if let Some(reason) = reason {
                        add(&mut out,
                            if task == Task::KnowledgeGap {
                                "knowledge-gap"
                            } else { "obsolescence" }, reason, &[e]);
                    }
                }
            }
            Task::IndexMaintenance => (),
            _ => {
                for (n, a) in group.iter().enumerate() {
                    if task == Task::Conflict &&
                            (a.state == "conflict" || a.kind == "conflict") {
                        add(&mut out, "conflict", "review-competing-claim", &[a]);
                    }
                    for b in group.iter().skip(n + 1) {
                        if out.len() >= OUTPUTS { break }
                        let equal = a.fingerprint == b.fingerprint;
                        let lineage =
                            !a.memory.is_empty() && a.memory == b.previous ||
                                !b.memory.is_empty() && b.memory == a.previous;
                        let same_source =
                            a.msg == b.msg ||
                                a.evidence_ref.is_some() &&
                                    a.evidence_ref == b.evidence_ref;
                        match task {
                            Task::Consolidation if
                                !equal && a.state == "confirmed" && b.state == "confirmed"
                                        && a.status == "verified" && b.status == "verified" => {
                                add(&mut out, "related-facts",
                                    "review-related-confirmed-facts", &[a, b])
                            }
                            Task::Conflict if
                                !equal &&
                                    (a.state == "conflict" || b.state == "conflict" ||
                                                a.kind == b.kind || lineage) => {
                                let why =
                                    if a.kind == "preference" && b.kind == "preference" {
                                        "outdated-preference"
                                    } else if a.kind == "correction" || b.kind == "correction" {
                                        "competing-correction"
                                    } else { "competing-observations" };
                                add(&mut out, "conflict", why, &[a, b])
                            }
                            Task::Relationship => {
                                let why =
                                    if lineage {
                                        "supersession"
                                    } else if a.kind == "correction" || b.kind == "correction" {
                                        "correction"
                                    } else if same_source {
                                        "shared-source"
                                    } else if (a.kind == "error" && b.kind == "solution") ||
                                            (b.kind == "error" && a.kind == "solution") {
                                        "problem-solution"
                                    } else if a.kind == "procedure" || b.kind == "procedure" {
                                        "possible-prerequisite"
                                    } else if equal { "related-concept" } else { "same-topic" };
                                add(&mut out, "relationship", why, &[a, b])
                            }
                            _ => (),
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}
