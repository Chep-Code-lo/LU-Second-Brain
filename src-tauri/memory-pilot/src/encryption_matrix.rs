//! Native encrypted full-partition fixture matrix. No model/GUI/real data.
//! The source-room rows below are data fixtures, never a production identity map.
use crate::{authority::Binding, keys, sql::{Db, R, Rows}, *};
use serde_json::json;
use std::{collections::BTreeMap, fs, io::Write, os::windows::fs::MetadataExt, path::{Path, PathBuf}, time::Duration};

const CANARY: &str = "SYNTHETIC_PHASE8B_MATRIX_PRIVATE_fcd6935872964c43";
const MEMORY: &str = "matrix-memory";
const PARTNER: &str = "matrix-partner";
const ROOM: &str = "synthetic-source/matrix";
const EVENT: &str = "matrix-confirmed-event";
const DOC: &str = "matrix-document";
const CHUNK: &str = "matrix-chunk";

fn caller() -> Caller { Caller { app: APP.into(), webview: WINDOW.into() } }
fn owner() -> String { format!("local-profile/{}", uuid::Uuid::new_v4()) }
fn root() -> PathBuf {
    let root = PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").unwrap())
        .join(format!("encrypted-matrix-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap(); root
}
fn grant(host: &Host, owner: &str) -> Lease {
    host.auth.approve(host.auth.ticket().unwrap(), caller(), Binding { owner: owner.into(),
        scope: Scope { kind: "project".into(), project: Some("encrypted-matrix-synthetic".into()), persona: None, room: None },
        private: false, purposes: vec![Purpose::Read, Purpose::Write, Purpose::Review, Purpose::Delete,
            Purpose::Index, Purpose::Library, Purpose::Backup, Purpose::Restore] }, Duration::from_secs(300)).unwrap()
}
fn entry(id: &str) -> Entry {
    Entry { id: id.into(), title: format!("Synthetic matrix {id}"), content: format!("{CANARY} {id}"),
        evidence: "synthetic:explicit-native-review".into(), kind: "semantic".into(), tags: vec![], keywords: vec![],
        confidence: 1.0, pinned: false, sensitive: false }
}
fn qid(name: &str) -> String { format!("\"{}\"", name.replace('"', "\"\"")) }

#[derive(PartialEq, Eq)]
struct LogicalSnapshot {
    schema: Rows,
    tables: BTreeMap<String, Rows>,
    application_id: String,
    version: String,
}
impl LogicalSnapshot {
    fn digest(&self) -> String { sha(json!([self.schema, self.tables, self.application_id, self.version]).to_string().as_bytes()) }
    fn counts(&self) -> BTreeMap<String, usize> { self.tables.iter().map(|(name, rows)| (name.clone(), rows.len())).collect() }
}
fn logical(db: &Db) -> R<LogicalSnapshot> {
    let mut tables = BTreeMap::new();
    for name in db.rows("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name", &[])? {
        let name = &name[0];
        // quote() preserves NULL, text and vector BLOB values without treating
        // binary float bytes as UTF-8. Generated SQL uses schema identifiers only.
        let columns = db.rows(&format!("PRAGMA table_info({})", qid(name)), &[])?;
        let values = columns.iter().map(|c| format!("quote({})", qid(&c[1]))).collect::<Vec<_>>().join(",");
        let mut rows = db.rows(&format!("SELECT {values} FROM {}", qid(name)), &[])?;
        rows.sort(); tables.insert(name.clone(), rows);
    }
    Ok(LogicalSnapshot { schema: db.rows("SELECT type,name,sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY type,name", &[])?,
        tables, application_id: db.scalar("PRAGMA application_id", &[])?, version: db.scalar("PRAGMA user_version", &[])? })
}
fn capture(host: &Host, lease: &Lease) -> LogicalSnapshot {
    host.transaction(&caller(), lease, Purpose::Read, false, |db, _| logical(db)).unwrap()
}

fn seed(host: &Host, lease: &Lease) {
    for id in [MEMORY, PARTNER] {
        host.create(&caller(), lease, &entry(id)).unwrap();
        host.review(&caller(), lease, id, 1, "synthetic:user-confirmed", "verified", None).unwrap();
    }
    let mut sensitive = entry("matrix-sensitive"); sensitive.sensitive = true;
    host.create(&caller(), lease, &sensitive).unwrap();
    let deleted = entry("matrix-predeleted"); host.create(&caller(), lease, &deleted).unwrap();
    host.delete(&caller(), lease, &deleted.id, 1).unwrap();
    // The supported owner/scope is issued by the native authority above. Calling
    // this native transaction only installs the experimental vector schema; it
    // does not approve any Room, parser, inference or background processing.
    host.transaction(&caller(), lease, Purpose::Library, false, |db, _| {
        assert_eq!(db.scalar("PRAGMA user_version", &[])?, "5");
        assert_eq!(db.scalar("SELECT count(*) FROM sqlite_schema WHERE name='eval_vectors'", &[])?, "1"); Ok(())
    }).unwrap();
    host.transaction(&caller(), lease, Purpose::Write, true, |db, _| {
        let source = format!("{CANARY} explicit reviewed source");
        let source_hash = sha(source.as_bytes());
        let doc_body = format!("{CANARY} selected document chunk"); let doc_hash = sha(doc_body.as_bytes());
        db.rows("INSERT INTO relationships VALUES(?,?,'related-to')", &[MEMORY, PARTNER])?;
        db.rows("INSERT INTO events(id,revision,channel,kind,evidence,at) VALUES(?,2,'manual','matrix-review','synthetic:explicit-review',1)", &[MEMORY])?;
        db.script("INSERT INTO retrieval_audit(count,at) VALUES(1,1); INSERT INTO migration_checkpoints VALUES('matrix-checkpoint','{\"synthetic\":true}');")?;
        db.rows("INSERT INTO migration_conflicts VALUES(?,'matrix-candidate','synthetic:reviewed-conflict',1)", &[MEMORY])?;
        db.rows("INSERT INTO chat_rooms(id,enabled,protected,deleted,learning_mode) VALUES(?,1,1,0,'off')", &[ROOM])?;
        db.rows("INSERT INTO chat_messages VALUES(?,'message',1,1,1,'user',?,?,0)", &[ROOM, &source_hash, &source])?;
        db.rows("INSERT INTO chat_messages VALUES(?,'rejected-message',1,1,2,'user',?,?,0)", &[ROOM, &source_hash, &source])?;
        db.rows("INSERT INTO chat_links VALUES(?,?,'message',1,'matrix-manual-claim')", &[MEMORY, ROOM])?;
        db.rows("INSERT INTO chat_claims VALUES(?,'decision','matrix-topic',NULL,NULL,'manual-confirmed')", &[MEMORY])?;
        db.rows("INSERT INTO chat_forgotten_sources VALUES(?,'previously-forgotten')", &[ROOM])?;
        db.rows("INSERT INTO learning_events(id,room,msg,src_rev,owned,digest,fingerprint,topic,kind,state,verification,revision,stamp,memory,target,target_rev) VALUES(?,?,'message',1,0,?,'matrix-fingerprint','matrix-topic','decision','confirmed','user-confirmed',1,1,?,?,2)",
            &[EVENT, ROOM, &source_hash, MEMORY, PARTNER])?;
        db.rows("INSERT INTO learning_events(id,room,msg,src_rev,owned,digest,fingerprint,topic,kind,state,revision,stamp) VALUES('matrix-rejected-event',?,'rejected-message',1,0,?,'matrix-rejected-fingerprint','matrix-topic','decision','rejected',1,2)", &[ROOM, &source_hash])?;
        db.rows("INSERT INTO learning_audit VALUES(?,1,'accept','user',1)", &[EVENT])?;
        db.script("INSERT INTO learning_rejections VALUES('matrix-rejected-fingerprint'); INSERT INTO learning_forgotten VALUES('matrix-forgotten-event');")?;
        db.rows("INSERT INTO dream_settings(room,mode) VALUES(?,'off')", &[ROOM])?;
        db.rows("INSERT INTO dream_keys VALUES(?,'matrix-request')", &[ROOM])?;
        db.rows("INSERT INTO dream_cursor VALUES(?,'summary',1)", &[ROOM])?;
        db.rows("INSERT INTO dream_jobs(id,room,task,request_key,origin,session,generation,state,created,due) VALUES('matrix-job',?,'relationship','matrix-request','manual-fixture','native-fixture',1,'completed',1,1)", &[ROOM])?;
        db.rows("INSERT INTO dream_inputs VALUES('matrix-job',?,1,1,?,?,2)", &[EVENT, &source_hash, MEMORY])?;
        for (id, kind, state) in [("matrix-accepted", "relationship", "accepted"), ("matrix-summary", "summary", "pending"), ("matrix-rejected", "summary", "rejected")] {
            db.rows("INSERT INTO dream_proposals(id,room,job,kind,reason,state,created) VALUES(?,?,'matrix-job',?,'synthetic reviewed fixture',?,1)", &[id, ROOM, kind, state])?;
            db.rows("INSERT INTO dream_refs VALUES(?,?)", &[id, EVENT])?;
        }
        db.rows("INSERT INTO dream_rejections VALUES(?,'matrix-rejected-proposal-fingerprint')", &[ROOM])?;
        db.rows("INSERT INTO lib_docs(id,room,slot,name,mime,hash,size,revision,parser,created,updated,chunk_size,overlap) VALUES(?,?,'matrix-selected-slot','synthetic-selected.txt','text/plain',?,?,1,'selected-utf8/1',1,1,512,0)",
            &[DOC, ROOM, &doc_hash, &doc_body.len().to_string()])?;
        db.rows("INSERT INTO lib_chunks VALUES(?,?,1,0,?,?,0,?,'selected-source',NULL)", &[CHUNK, DOC, &doc_body, &doc_hash, &doc_body.len().to_string()])?;
        db.rows("INSERT INTO lib_history VALUES(?,?,1,?,'import',1)", &[ROOM, DOC, &doc_hash])?;
        db.rows("INSERT INTO lib_forgotten VALUES(?,'hash','matrix-predeleted-document-hash')", &[ROOM])?;
        for (id, label) in [("matrix-node-doc", "Selected document fact"), ("matrix-node-event", "Confirmed experience")] {
            db.rows("INSERT INTO kg_nodes VALUES(?,?,?,?,'fact','explicit-synthetic',1,1,1)", &[id, ROOM, label, &label.to_lowercase()])?;
        }
        db.rows("INSERT INTO kg_refs VALUES('matrix-ref-doc','matrix-node-doc',?,NULL,NULL,NULL,1,?,0,?,'selected fact','selected fact','reviewed')", &[CHUNK, &doc_hash, &doc_body.len().to_string()])?;
        db.rows("INSERT INTO kg_refs VALUES('matrix-ref-event','matrix-node-event',NULL,?,?,2,1,?,0,?,'confirmed experience','confirmed experience','reviewed')",
            &[EVENT, MEMORY, &source_hash, &source.len().to_string()])?;
        db.rows("INSERT INTO kg_edges VALUES('matrix-edge-doc',?,'matrix-node-doc','matrix-node-event','relates-to',1,'reviewed',?,NULL,1,1)", &[ROOM, CHUNK])?;
        db.rows("INSERT INTO kg_edges VALUES('matrix-edge-proposal',?,'matrix-node-doc','matrix-node-event','supports',1,'reviewed',NULL,'matrix-accepted',1,1)", &[ROOM])?;
        db.rows("INSERT INTO kg_denied VALUES(?,'edge','matrix-previously-denied-edge')", &[ROOM])?;
        let vector = std::iter::once(1.0f32).chain(std::iter::repeat_n(0.0f32, 383)).collect::<Vec<_>>();
        crate::model_validation::vector(&vector)?;
        let packed = vector.iter().flat_map(|v| v.to_le_bytes()).map(|b| format!("{b:02x}")).collect::<String>();
        db.rows("INSERT INTO embeddings VALUES(?,'intfloat/multilingual-e5-small',?,384,1,?,1,unhex(?))", &[MEMORY, crate::model_validation::E5, &sha(entry(MEMORY).content.as_bytes()), &packed])?;
        for (kind, source, revision, digest) in [("memory", MEMORY, "2", sha(entry(MEMORY).content.as_bytes())), ("chunk", CHUNK, "1", doc_hash)] {
            db.rows("INSERT INTO eval_vectors VALUES(?,?,?,?,?,'matrix-pinned-e5-identity',?)", &[ROOM, kind, source, revision, &digest, &packed])?;
        }
        assert_eq!(db.scalar("SELECT count(*) FROM kg_active", &[])?, "2");
        assert_eq!(db.scalar("SELECT count(*) FROM kg_visible_edges", &[])?, "2");
        assert!(db.rows("PRAGMA foreign_key_check", &[])?.is_empty()); Ok(())
    }).unwrap();
}

fn inventory(root: &Path) -> Vec<serde_json::Value> {
    let mut files = Vec::new();
    for item in fs::read_dir(root).unwrap() {
        let path = item.unwrap().path(); let metadata = fs::symlink_metadata(&path).unwrap();
        assert_eq!(metadata.file_attributes() & 0x400, 0, "indirect matrix artifact denied");
        if metadata.is_dir() { files.extend(inventory(&path)); continue; }
        if path.file_name().unwrap() == "host.lock" {
            assert_eq!(metadata.len(), 0); files.push(json!({"name":"host.lock","bytes":0,"kind":"exclusive-zero-byte-coordination"})); continue;
        }
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(CANARY.len()).any(|value| value == CANARY.as_bytes()), "synthetic canary leaked into a matrix artifact");
        files.push(json!({"name":path.file_name().unwrap().to_string_lossy(),"bytes":bytes.len(),"sha256":sha(&bytes)}));
    }
    files
}
fn evidence(name: &str, value: serde_json::Value) {
    let path = crate::tests::artifacts().join(format!("encrypted-matrix-{name}-{}.json", uuid::Uuid::new_v4()));
    fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap()
        .write_all(&serde_json::to_vec_pretty(&value).unwrap()).unwrap();
}

#[test]
fn full_partition_snapshot_preserves_every_populated_table_and_provenance() {
    let root = root(); let owner = owner(); let host = Host::open_encrypted_candidate(&root, &owner).unwrap();
    let lease = grant(&host, &owner); seed(&host, &lease);
    let before = capture(&host, &lease);
    for name in ["memories","versions","sources","identities","tombstones","relationships","events","retrieval_audit",
        "migration_conflicts","migration_checkpoints","embeddings","lexical","chat_rooms","chat_messages","chat_links","chat_claims",
        "chat_forgotten_sources","chat_text","learning_events","learning_audit","learning_rejections","learning_forgotten",
        "dream_settings","dream_keys","dream_cursor","dream_jobs","dream_inputs","dream_proposals","dream_refs","dream_rejections",
        "lib_docs","lib_chunks","lib_fts","lib_history","lib_forgotten","kg_nodes","kg_refs","kg_edges","kg_history","kg_denied","kg_source_log","eval_vectors"] {
        assert!(!before.tables.get(name).unwrap().is_empty(), "matrix fixture must populate {name}");
    }
    let snapshot = host.backup(&caller(), &lease).unwrap();
    let path = root.join("snapshots").join(format!("{snapshot}.sqlite"));
    let key = keys::open_or_create(&root, &owner).unwrap();
    let saved = Db::open_keyed(&path, true, &key).unwrap();
    assert!(before == logical(&saved).unwrap(), "encrypted backup changed logical table/schema/identity data");
    assert_eq!(saved.scalar("PRAGMA integrity_check", &[]).unwrap(), "ok");
    assert!(saved.rows("PRAGMA foreign_key_check", &[]).unwrap().is_empty());
    drop(saved); drop(key);
    host.restore(&caller(), &lease, &snapshot).unwrap();
    let after = capture(&host, &lease);
    assert!(before == after, "fresh encrypted restore changed logical contents");
    let files = inventory(&root);
    evidence("equivalence", json!({"scope":"synthetic guarded native owner/scope transaction, not GUI or Room identity proof",
        "schema_version":after.version,"application_id":after.application_id,"logical_digest_before":before.digest(),
        "logical_digest_after":after.digest(),"all_logical_tables_equal":true,"rows_by_table":after.counts(),
        "canary_hits":0,"artifacts":files,"raw_key_exported":false}));
}

#[test]
fn stale_snapshot_cannot_resurrect_deleted_memory_document_graph_vectors_or_proposals() {
    let root = root(); let owner = owner(); let host = Host::open_encrypted_candidate(&root, &owner).unwrap();
    let lease = grant(&host, &owner); seed(&host, &lease);
    let snapshot = host.backup(&caller(), &lease).unwrap();
    host.transaction(&caller(), &lease, Purpose::Delete, true, |db, _| {
        db.rows("INSERT OR IGNORE INTO lib_forgotten VALUES(?,'slot',?)", &[ROOM, DOC])?;
        db.rows("INSERT OR IGNORE INTO lib_forgotten SELECT room,'hash',hash FROM lib_docs WHERE id=?", &[DOC])?;
        db.rows("DELETE FROM lib_docs WHERE id=?", &[DOC])?; Ok(())
    }).unwrap();
    host.delete(&caller(), &lease, MEMORY, 2).unwrap();
    host.rebuild(&caller(), &lease).unwrap();
    let checks = |host: &Host, lease: &Lease| {
        host.transaction(&caller(), lease, Purpose::Read, false, |db, _| {
            for (table, filter) in [("memories","id='matrix-memory'"),("lib_docs","id='matrix-document'"),
                ("lib_chunks","id='matrix-chunk'"),("embeddings","id='matrix-memory'"),
                ("eval_vectors","source IN ('matrix-memory','matrix-chunk')"),("learning_events","id='matrix-confirmed-event'"),
                ("kg_nodes","id IN ('matrix-node-doc','matrix-node-event')"),("kg_edges","1"),
                ("dream_proposals","id IN ('matrix-accepted','matrix-summary','matrix-rejected')")] {
                assert_eq!(db.scalar(&format!("SELECT count(*) FROM {} WHERE {filter}", qid(table)), &[])?, "0", "deleted {table} returned");
            }
            assert_eq!(db.scalar("SELECT count(*) FROM lexical WHERE lexical MATCH ?", &["\"matrix-memory\""])?, "0");
            assert_eq!(db.scalar("SELECT count(*) FROM lib_fts", &[])?, "0");
            assert_eq!(db.scalar("SELECT count(*) FROM learning_forgotten WHERE event=?", &[EVENT])?, "1");
            assert!(!db.rows("SELECT 1 FROM tombstones", &[])?.is_empty());
            assert_eq!(db.scalar("SELECT count(*) FROM dream_rejections WHERE fingerprint='matrix-rejected-proposal-fingerprint'", &[])?, "1");
            assert_eq!(db.scalar("SELECT count(*) FROM lib_forgotten WHERE room=? AND kind='slot' AND digest=?", &[ROOM,DOC])?, "1"); Ok(())
        }).unwrap();
    };
    assert!(host.restore(&caller(), &lease, &snapshot).is_err()); checks(&host, &lease);
    assert!(host.create(&caller(), &lease, &entry(MEMORY)).is_err());
    drop(host);
    let reopened = Host::open_encrypted_candidate(&root, &owner).unwrap(); let lease = grant(&reopened, &owner);
    assert!(reopened.restore(&caller(), &lease, &snapshot).is_err()); checks(&reopened, &lease);
    assert!(reopened.get(&caller(), &lease, MEMORY).is_err());
    evidence("anti-resurrection", json!({"old_snapshot_rejected_before_and_after_reopen":true,
        "memory_document_chunk_graph_embedding_vector_learning_summary_proposal_absent":true,
        "tombstones_and_rejection_fingerprints_retained":true,"canary_hits":0,"artifacts":inventory(&root),
        "limitation":"application-level stale snapshot denial, not full-machine rollback protection"}));
}

#[test]
fn missing_external_freshness_witness_quarantines_existing_encrypted_partition() {
    let root = root(); let owner = owner(); let host = Host::open_encrypted_candidate(&root, &owner).unwrap();
    let lease = grant(&host, &owner); seed(&host, &lease);
    let snapshot = host.backup(&caller(), &lease).unwrap(); drop(host);
    let partitions = fs::read_dir(root.join("partitions")).unwrap().map(|p| p.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x=="sqlite")).collect::<Vec<_>>();
    assert_eq!(partitions.len(), 1); let before = sha(&fs::read(&partitions[0]).unwrap());
    fs::rename(root.join("witness.sqlite"), root.join("synthetic-unavailable-witness.sqlite")).unwrap();
    let mode = match Host::open_encrypted_candidate(&root, &owner) {
        Err(_) => "open-denied",
        Ok(host) => {
            let lease = grant(&host, &owner);
            assert!(host.restore(&caller(), &lease, &snapshot).is_err());
            assert!(host.get(&caller(), &lease, MEMORY).is_err());
            assert!(host.create(&caller(), &lease, &entry("fresh-after-missing-witness")).is_err());
            "operations-quarantined"
        }
    };
    assert_eq!(before, sha(&fs::read(&partitions[0]).unwrap()), "missing witness must not rewrite protected partition");
    evidence("missing-witness", json!({"failure_mode":mode,"partition_digest_unchanged":true,
        "snapshot_not_activated":true,"canary_hits":0,"artifacts":inventory(&root),"raw_key_exported":false}));
}

#[test]
fn hardlinked_witness_partition_snapshot_and_auxiliary_files_are_denied() {
    let root = root(); let owner = owner(); let host = Host::open_encrypted_candidate(&root, &owner).unwrap();
    let lease = grant(&host, &owner); let memory = entry("hardlink-control");
    host.create(&caller(), &lease, &memory).unwrap();
    let snapshot = host.backup(&caller(), &lease).unwrap();
    let partition = fs::read_dir(root.join("partitions")).unwrap().map(|p| p.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x=="sqlite")).unwrap();
    assert!(fs::rename(&partition, root.join("must-not-replace-live.sqlite")).is_err(), "live protected path pin must deny rename");
    drop(host);
    let witness = root.join("witness.sqlite"); let witness_hash = sha(&fs::read(&witness).unwrap());
    let alias = root.join("synthetic-witness-alias.sqlite"); fs::hard_link(&witness, &alias).unwrap();
    let error = Host::open_encrypted_candidate(&root, &owner).err().expect("hardlinked witness accepted");
    assert!(error.contains("indirect") || error.contains("hardlink"));
    assert_eq!(witness_hash, sha(&fs::read(&witness).unwrap())); fs::remove_file(&alias).unwrap();

    let partition_hash = sha(&fs::read(&partition).unwrap());
    let alias = root.join("synthetic-partition-alias.sqlite"); fs::hard_link(&partition, &alias).unwrap();
    let host = Host::open_encrypted_candidate(&root, &owner).unwrap(); let lease = grant(&host, &owner);
    let error = host.get(&caller(), &lease, &memory.id).err().expect("hardlinked partition accepted");
    assert!(error.contains("indirect") || error.contains("hardlink")); drop(host);
    assert_eq!(partition_hash, sha(&fs::read(&partition).unwrap())); fs::remove_file(&alias).unwrap();

    let path = root.join("snapshots").join(format!("{snapshot}.sqlite")); let snapshot_hash = sha(&fs::read(&path).unwrap());
    let alias = root.join("synthetic-snapshot-alias.sqlite"); fs::hard_link(&path, &alias).unwrap();
    let host = Host::open_encrypted_candidate(&root, &owner).unwrap(); let lease = grant(&host, &owner);
    let error = host.restore(&caller(), &lease, &snapshot).err().expect("hardlinked snapshot accepted");
    assert!(error.contains("indirect") || error.contains("hardlink"));
    assert_eq!(host.get(&caller(), &lease, &memory.id).unwrap().content, memory.content);
    drop(host); assert_eq!(snapshot_hash, sha(&fs::read(&path).unwrap())); fs::remove_file(&alias).unwrap();

    // Invalid sidecars contain only a non-protected fixture marker. The native
    // path guard must reject the hardlink before SQLite attempts recovery.
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = partition.as_os_str().to_owned(); name.push(suffix); let auxiliary = PathBuf::from(name);
        assert!(!auxiliary.exists());
        fs::write(&auxiliary, b"synthetic noncontent auxiliary marker").unwrap();
        let alias = root.join(format!("synthetic-auxiliary{suffix}")); fs::hard_link(&auxiliary, &alias).unwrap();
        let host = Host::open_encrypted_candidate(&root, &owner).unwrap(); let lease = grant(&host, &owner);
        let error = host.get(&caller(), &lease, &memory.id).err().expect("hardlinked auxiliary accepted");
        assert!(error.contains("indirect auxiliary"), "must fail at the native auxiliary guard");
        drop(host); fs::remove_file(&alias).unwrap(); fs::remove_file(&auxiliary).unwrap();
    }
    let host = Host::open_encrypted_candidate(&root, &owner).unwrap(); let lease = grant(&host, &owner);
    assert_eq!(host.get(&caller(), &lease, &memory.id).unwrap().content, memory.content);
    evidence("path-hardlinks", json!({"witness_partition_snapshot_auxiliary_hardlinks_denied":true,
        "wal_shm_rollback_journal_controls":3,"live_main_rename_denied":true,"ciphertext_unchanged":true,
        "canary_hits":0,"artifacts":inventory(&root),"limitation":"bounded native path controls, not defense against privileged mutation"}));
}
