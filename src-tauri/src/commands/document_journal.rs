const DOCUMENT_JOURNAL_LIMIT: u64 = 8 * 1024 * 1024;
static DOCUMENT_JOURNAL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct JournalMeta {
    id: String, name: String, r#type: String, size: u64, added_at: u64, chunk_count: usize,
    content_hash: Option<String>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct JournalChunk { id: String, document_id: String, content: String, embedding: Vec<f32>, index: usize }
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalDoc { meta: JournalMeta, chunks: Vec<JournalChunk> }
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentJournal { scope: String, version: u32, docs: Vec<JournalDoc>, deleted: Vec<String> }

// This validation also runs on direct IPC writes and before returning older files.
// Reject recognizable credential material without placing its value in an error.
fn has_credential(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("private key-----") || lower.contains("bearer ") || lower.contains("authorization:") {
        return true;
    }
    let compact: String = lower.chars().filter(|c| !c.is_whitespace() && !matches!(c, '_' | '-' | '"')).collect();
    let fields = ["password", "apikey", "accesstoken", "refreshtoken", "authorization", "cookie", "sessionid", "secret", "token"];
    if fields.iter().any(|f| compact.contains(&format!("{f}:")) || compact.contains(&format!("{f}="))) {
        return true;
    }
    lower.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-' | '.')).any(|word| {
        let prefixes = ["sk-", "pk-", "rk-", "ghp_", "github_pat_", "xoxb-", "hf_", "akia", "aiza"];
        prefixes.iter().any(|prefix| word.starts_with(prefix) && word.len() >= prefix.len() + 12)
            || (word.starts_with("eyj") && word.len() > 24 && word.matches('.').count() == 2)
    })
}

fn checked_document_journal(raw: &str, scope: &str) -> Result<DocumentJournal, String> {
    let j: DocumentJournal = serde_json::from_str(raw).map_err(|_| "Invalid document journal")?;
    let valid_id = |id: &str| !id.is_empty() && id.len() <= 160 && !has_credential(id) && id.as_bytes()[0].is_ascii_alphanumeric()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let mut ids = std::collections::HashSet::new();
    if j.version != 1 || j.scope != scope || j.deleted.iter().any(|id| !valid_id(id) || !ids.insert(id.as_str())) {
        return Err("Invalid journal scope or tombstones".into());
    }
    for doc in &j.docs {
        let meta = &doc.meta;
        if !valid_id(&meta.id) || !ids.insert(&meta.id) || meta.name.len() > 32_000 || has_credential(&meta.name)
            || !matches!(meta.r#type.as_str(), "txt" | "pdf" | "docx") || meta.size > (1u64 << 53)
            || meta.added_at > (1u64 << 53) || meta.chunk_count != doc.chunks.len()
            || doc.chunks.is_empty() || doc.chunks.len() > 8192
            || meta.content_hash.as_ref().is_some_and(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err("Invalid document metadata".into());
        }
        let mut chunk_ids = std::collections::HashSet::new();
        let mut positions = std::collections::HashSet::new();
        for c in &doc.chunks {
            if c.document_id != meta.id || !valid_id(&c.id) || !chunk_ids.insert(&c.id)
                || c.content.len() > 128_000 || has_credential(&c.content) || !positions.insert(c.index) || c.index >= meta.chunk_count || c.embedding.len() > 8192
                || !c.embedding.iter().all(|v| v.is_finite()) {
                return Err("Invalid document passage".into());
            }
        }
    }
    Ok(j)
}

// This archive contains untrusted ordinary Document Chat data. It cannot bind
// a source, establish a principal, authorize a prompt, or open Second Brain.
pub(crate) fn checked_ordinary_archive(raw: &str, expected_scope: Option<&str>) -> Result<String, String> {
    if raw.len() as u64 > DOCUMENT_JOURNAL_LIMIT { return Err("Document archive too large".into()); }
    let mut value: serde_json::Map<String, serde_json::Value> = serde_json::from_str(raw)
        .map_err(|_| "Invalid ordinary document archive")?;
    if value.remove("kind").as_ref().and_then(|v|v.as_str()) != Some("ordinary-documents") {
        return Err("Ordinary document archive required".into());
    }
    let scope = value.get("scope").and_then(|v|v.as_str()).ok_or("Document archive scope required")?.to_string();
    if expected_scope.is_some_and(|expected| expected != scope) { return Err("Document archive scope mismatch".into()); }
    // Validate the opaque partition shape without using it as a path or grant.
    document_journal_path(std::path::Path::new("."), &scope)?;
    checked_document_journal(&serde_json::Value::Object(value).to_string(), &scope)?;
    Ok(scope)
}

fn document_journal_path(root: &std::path::Path, scope: &str) -> Result<std::path::PathBuf, String> {
    use sha2::{Digest, Sha256};
    if scope.is_empty() || scope.len() > 2048 || has_credential(scope) {
        return Err("Invalid document journal scope".into());
    }
    let (owner, _project, _persona, room): (String, Option<String>, Option<String>, String) =
        serde_json::from_str(scope).map_err(|_| "Invalid document partition")?;
    if room.is_empty() || !(owner == "device" || owner.strip_prefix("account/").is_some_and(|id| !id.is_empty())) {
        return Err("Unknown document partition".into());
    }
    let name = format!("{:x}.json", Sha256::digest(scope.as_bytes()));
    Ok(root.join("document-journal-v1").join(name))
}

fn read_document_file(path: &std::path::Path) -> Result<Option<String>, String> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.len() <= DOCUMENT_JOURNAL_LIMIT => {
            std::fs::read_to_string(path).map(Some).map_err(|_| "Unreadable document journal".into())
        }
        _ => Err("Unreadable or oversized document journal".into()),
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BoundJournal { verifier: String, payload: String }

fn verifier(proof: &str) -> Result<String,String> {
    use sha2::{Digest, Sha256};
    if proof.len() != 64 || !proof.bytes().all(|c| c.is_ascii_hexdigit()) { return Err("Invalid journal proof".into()); }
    Ok(format!("{:x}",Sha256::digest(proof.as_bytes())))
}

fn read_bound(path: &std::path::Path, scope: &str, key: &str) -> Result<Option<String>,String> {
    let Some(raw) = read_document_file(path)? else { return Ok(None) };
    let saved: BoundJournal = serde_json::from_str(&raw).map_err(|_| "Unverified journal file")?;
    if saved.verifier != key { return Err("Journal access denied".into()); }
    checked_document_journal(&saved.payload,scope)?;
    Ok(Some(saved.payload))
}

fn read(root: &std::path::Path, scope: String, proof: String) -> Result<Option<String>, String> {
    read_bound(&document_journal_path(root, &scope)?,&scope,&verifier(&proof)?)
}

fn replace(root: &std::path::Path, scope: String, proof: String, expected: Option<String>, data: String) -> Result<(), String> {
    let key = verifier(&proof)?;
    let path = document_journal_path(root, &scope)?;
    if data.len() as u64 > DOCUMENT_JOURNAL_LIMIT {
        return Err("Document journal full".into());
    }
    let next = checked_document_journal(&data, &scope)?;
    if let Some(raw) = &expected {
        if raw.len() as u64 > DOCUMENT_JOURNAL_LIMIT { return Err("Journal too large".into()); }
        let old = checked_document_journal(raw, &scope)?;
        let deleted: std::collections::HashSet<_> = next.deleted.iter().collect();
        let kept: std::collections::HashSet<_> = next.docs.iter().map(|d| &d.meta.id).collect();
        if old.deleted.iter().any(|id| !deleted.contains(id))
            || old.docs.iter().any(|d| !kept.contains(&d.meta.id) && !deleted.contains(&d.meta.id)) {
            return Err("Document removal must preserve its tombstone".into());
        }
    }
    let _guard = DOCUMENT_JOURNAL_LOCK.lock().map_err(|_| "Document journal busy")?;
    if read_bound(&path,&scope,&key)? != expected {
        return Err("Document journal changed".into());
    }
    std::fs::create_dir_all(path.parent().ok_or("Invalid journal directory")?)
        .map_err(|_| "Document journal directory unavailable")?;
    let data = serde_json::to_vec(&BoundJournal{verifier:key,payload:data}).map_err(|_| "Invalid journal")?;
    if data.len() as u64 > DOCUMENT_JOURNAL_LIMIT { return Err("Journal too large".into()); }
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&temp).map_err(|_| "Journal staging failed")?;
        f.write_all(&data).and_then(|_| f.sync_all()).map_err(|_| "Journal staging failed")?;
    }
    std::fs::rename(&temp, &path).map_err(|_| "Journal replacement failed".into())
}


// The renderer has no setter for this state. No independently verified LU
// principal is available to the pilot host, so its production default is empty.
pub(crate) fn reserved_vault_slot(id: &str) -> bool {
    id.starts_with("lu-doc-")
}

#[derive(Default)]
pub(crate) struct JournalAuthority(std::sync::Mutex<Option<NativeSession>>);

struct NativeSession {
    caller: String,
    owner: String,
    partition: String,
    generation: u64,
    proof: String,
    // Outside the portable snapshot. A fresh session will quarantine existing
    // data until an independent authority establishes its current head.
    head: Option<[u8; 32]>,
}

fn fingerprint(raw: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(raw.as_bytes()).into()
}

impl JournalAuthority {
    fn access<T>(
        &self, caller: &str, scope: &str, generation: u64,
        root: impl FnOnce() -> Result<std::path::PathBuf, String>,
        operation: impl FnOnce(&std::path::Path, &mut NativeSession, Option<String>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self.0.lock().map_err(|_| "Journal authorization unavailable")?;
        let session = guard.as_mut().ok_or("Native journal identity unavailable")?;
        if session.caller != caller || session.partition != scope || session.generation != generation {
            return Err("Journal access denied".into());
        }
        let (owner, _, _, _): (String, Option<String>, Option<String>, String) =
            serde_json::from_str(scope).map_err(|_| "Invalid partition")?;
        if owner != session.owner { return Err("Journal access denied".into()); }
        let root = root()?;
        let current = read(&root, scope.to_owned(), session.proof.clone())?;
        if current.as_deref().map(fingerprint) != session.head {
            return Err("Journal freshness unverified; restore requires review".into());
        }
        operation(&root, session, current)
    }

    pub(crate) fn read(
        &self, caller: &str, scope: &str, generation: u64,
        root: impl FnOnce() -> Result<std::path::PathBuf, String>,
    ) -> Result<Option<String>, String> {
        self.access(caller, scope, generation, root, |_, _, current| Ok(current))
    }

    pub(crate) fn replace(
        &self, caller: &str, scope: &str, generation: u64,
        root: impl FnOnce() -> Result<std::path::PathBuf, String>, expected: Option<String>, data: String,
    ) -> Result<(), String> {
        self.access(caller, scope, generation, root, |root, session, current| {
            if current != expected { return Err("Document journal changed".into()); }
            let next = fingerprint(&data);
            replace(root, scope.to_owned(), session.proof.clone(), current, data)?;
            session.head = Some(next);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOM: &str = r#"["device",null,null,"r"]"#;
    fn envelope() -> serde_json::Value {
        serde_json::json!({"version":1,"scope":ROOM,"docs":[{"meta":{"id":"d","type":"txt","name":"fixture","addedAt":1,"size":4,"chunkCount":1},
            "chunks":[{"id":"c","documentId":"d","content":"sample","index":0,"embedding":[0.1]}]}],"deleted":[]})
    }
    #[test]
    fn rejects_synthetic_credential_fields_at_native_ingress() {
        let mut payload = envelope();
        payload["docs"][0]["chunks"][0]["content"] = serde_json::json!("Password: synthetic-fixture");
        assert!(checked_document_journal(&payload.to_string(), ROOM).is_err());
        assert!(has_credential("Authorization: synthetic fixture"));
        assert!(!has_credential("A user asked to change a password."));
    }
    #[test]
    fn rejects_unknown_fields_mixed_memory_and_owner_mismatch() {
        let mut v = envelope();
        assert!(checked_document_journal(&v.to_string(),ROOM).is_ok());
        assert!(checked_document_journal(&v.to_string(),"another").is_err());
        v["__memory_vectors__"]=serde_json::json!({});
        assert!(checked_document_journal(&v.to_string(),ROOM).is_err());
        let mut v=envelope();
        v["docs"][0]["meta"]["session"]=serde_json::json!("synthetic");
        assert!(checked_document_journal(&v.to_string(),ROOM).is_err());
    }
    #[test]
    fn atomic_cas_and_tombstones_survive_reopen() {
        let dir=std::env::temp_dir().join(format!("lu-journal-unit-{}",std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let legacy=dir.join("rag_chunks_backup.json");
        std::fs::write(&legacy,b"unverified fixture").unwrap();
        let payload=envelope().to_string();
        replace(&dir,ROOM.into(),"a".repeat(64),None,payload.clone()).unwrap();
        assert!(replace(&dir,ROOM.into(),"a".repeat(64),None,payload.clone()).is_err());
        assert_eq!(read(&dir,ROOM.into(),"a".repeat(64)).unwrap(),Some(payload.clone()));
        assert!(read(&dir,ROOM.into(),"b".repeat(64)).is_err());
        assert!(replace(&dir,ROOM.into(),"b".repeat(64),Some(payload.clone()),payload.clone()).is_err());
        let mut dropped=envelope();
        dropped["docs"]=serde_json::json!([]);
        assert!(replace(&dir,ROOM.into(),"a".repeat(64),Some(payload.clone()),dropped.to_string()).is_err());
        dropped["deleted"]=serde_json::json!(["d"]);
        replace(&dir,ROOM.into(),"a".repeat(64),Some(payload.clone()),dropped.to_string()).unwrap();
        assert!(replace(&dir,ROOM.into(),"a".repeat(64),Some(dropped.to_string()),payload).is_err());
        assert_eq!(read(&dir,ROOM.into(),"a".repeat(64)).unwrap(),Some(dropped.to_string()));
        assert_eq!(std::fs::read(&legacy).unwrap(),b"unverified fixture");
        std::fs::remove_file(document_journal_path(&dir,ROOM).unwrap()).unwrap();
        std::fs::remove_file(legacy).unwrap();
        std::fs::remove_dir(dir.join("document-journal-v1")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    fn bound() -> JournalAuthority {
        JournalAuthority(std::sync::Mutex::new(Some(NativeSession {
            caller: "main".into(), owner: "device".into(), partition: ROOM.into(),
            generation: 7, proof: "a".repeat(64), head: None,
        })))
    }

    #[test]
    fn missing_revoked_stale_and_cross_account_callers_never_resolve_storage() {
        let a = bound();
        let no_io = || -> Result<std::path::PathBuf,String> { panic!("unauthorized repository I/O") };
        for (caller,scope,generation) in [
            ("other",ROOM,7),("main",ROOM,6),
            ("main",r#"["account/second",null,null,"r"]"#,7),
            ("main",r#"["device","another",null,"r"]"#,7),
        ] {
            assert!(a.read(caller,scope,generation,no_io).is_err());
            assert!(a.replace(caller,scope,generation,no_io,None,envelope().to_string()).is_err());
        }
        a.0.lock().unwrap().as_mut().unwrap().owner = "account/second".into();
        assert!(a.read("main",ROOM,7,no_io).is_err());
        *a.0.lock().unwrap() = None;
        assert!(a.read("main",ROOM,7,no_io).is_err());
        assert!(JournalAuthority::default().replace("main",ROOM,7,no_io,None,envelope().to_string()).is_err());
        assert!(reserved_vault_slot("lu-doc-fixture"));
        assert!(!reserved_vault_slot("lmstudio"));
    }

    #[test]
    fn account_backup_and_restore_use_the_host_partition() {
        let scope = r#"["account/fixture","project-a",null,"room"]"#;
        let a = bound();
        {
            let mut state = a.0.lock().unwrap();
            let session = state.as_mut().unwrap();
            session.owner = "account/fixture".into();
            session.partition = scope.into();
        }
        let dir = std::env::temp_dir().join(format!("lu-account-journal-{}",std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut payload = envelope();
        payload["scope"] = serde_json::json!(scope);
        a.replace("main",scope,7,|| Ok(dir.clone()),None,payload.to_string()).unwrap();
        assert_eq!(a.read("main",scope,7,|| Ok(dir.clone())).unwrap(),Some(payload.to_string()));
        assert!(a.read("main",ROOM,7,|| panic!("unexpected access")).is_err());
        std::fs::remove_file(document_journal_path(&dir,scope).unwrap()).unwrap();
        std::fs::remove_dir(dir.join("document-journal-v1")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn authorized_cas_interruption_and_stale_restore_quarantine() {
        let a = bound();
        let dir = std::env::temp_dir().join(format!("lu-authority-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let root = || Ok(dir.clone());
        let current = || a.read("main",ROOM,7,root);
        let create = || a.replace("main",ROOM,7,root,None,envelope().to_string());
        assert_eq!(current().unwrap(),None);
        std::thread::scope(|s| {
            let first = s.spawn(create);
            let second = s.spawn(create);
            assert_ne!(first.join().unwrap().is_ok(), second.join().unwrap().is_ok());
        });
        let old = current().unwrap();
        let path = document_journal_path(&dir,ROOM).unwrap();
        let backup = std::fs::read(&path).unwrap();
        assert!(a.replace("main",ROOM,7,root,old.clone(),"malformed".into()).is_err());
        let tomb = serde_json::json!({"version":1,"scope":ROOM,"docs":[],"deleted":["d"]}).to_string();
        let temp = path.with_extension(format!("tmp-{}",std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        assert!(a.replace("main",ROOM,7,root,old.clone(),tomb.clone()).is_err());
        assert_eq!(current().unwrap(),old);
        std::fs::remove_dir(temp).unwrap();
        a.replace("main",ROOM,7,root,old.clone(),tomb.clone()).unwrap();
        assert_eq!(current().unwrap(),Some(tomb));
        std::fs::write(&path,&backup).unwrap();
        assert!(current().is_err());
        assert!(a.replace("main",ROOM,7,root,old.clone(),envelope().to_string()).is_err());
        // Even possession of the old proof and partition in a fresh native
        // session cannot supply an independently verified head.
        assert!(bound().read("main",ROOM,7,root).is_err());
        assert_eq!(std::fs::read(&path).unwrap(),backup);
        std::fs::remove_file(path).unwrap();
        assert!(current().is_err());
        std::fs::remove_dir(dir.join("document-journal-v1")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
