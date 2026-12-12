//! Synthetic storage fixture. The native production opener has no constructor
//! for this module. Real SQLCipher and CurrentUser DPAPI operate on fixture files.
use super::{
    path_authority::{AuthoritativeFile, DirectoryAuthority},
    sqlite_authority::{MainAdmission, SqliteAuthority},
};
use crate::{keys::KeyMaterial, sql::{Db, R}};
use uuid::Uuid;

const LOCK: &str = "host.lock";
const INTENT: &str = "profile-intent";
const ENVELOPE: &str = "profile-key.dpapi";
const WITNESS: &str = "witness.sqlite";
const READY: &str = "ready";

/// nonce, owner, lock/intent/envelope/witness/ready object identities and
/// envelope bytes all bind into the same witness transaction.
fn binding(owner: &str, nonce: &str, envelope: &[u8], lock: &AuthoritativeFile,
    intent: &AuthoritativeFile, wrapped: &AuthoritativeFile,
    witness: &SqliteAuthority, ready: &AuthoritativeFile) -> R<String> {
    let fields = [String::from("lu-bound-profile-v1"), owner.into(), nonce.into(), crate::sha(envelope),
        lock.binding()?, intent.binding()?, wrapped.binding()?, witness.main_binding()?, ready.binding()?];
    Ok(crate::sha(&serde_json::to_vec(&fields).map_err(|_| "binding encoding failed")?))
}

fn key_context(owner: &str, nonce: &str) -> String {
    format!("lu-bound-profile-v1/{}/{nonce}", crate::sha(owner.as_bytes()))
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Stage { IntentSynced, EnvelopeSynced, WitnessCreated, BeforeCommit, WitnessCommitted }

fn initialize(parent: &DirectoryAuthority, leaf: &str, owner: &str,
    checkpoint: impl Fn(Stage) -> R<()>) -> R<()> {
    if !crate::valid_id(owner) { return Err("invalid fixture owner".into()) }
    // CreateNew for the entire namespace also rejects a partially initialized
    // profile. The existing-open path never creates any metadata or a new key.
    let dir = parent.create_directory(leaf)?;
    let lock = dir.create_file(LOCK)?;
    let mut intent = dir.create_file(INTENT)?;
    let nonce = Uuid::new_v4().hyphenated().to_string();
    intent.write_new(nonce.as_bytes())?;
    checkpoint(Stage::IntentSynced)?;
    let key = KeyMaterial::generate()?;
    let envelope = key.wrap(&key_context(owner, &nonce))?;
    let mut wrapped = dir.create_file(ENVELOPE)?;
    wrapped.write_new(&envelope)?;
    checkpoint(Stage::EnvelopeSynced)?;
    let witness = SqliteAuthority::admit(dir.retained()?, WITNESS, MainAdmission::CreateNew)?;
    let mut ready = dir.create_file(READY)?;
    let expected = binding(owner, &nonce, &envelope, &lock, &intent, &wrapped, &witness, &ready)?;
    let db = Db::open_authoritative(&witness, false, &key)?;
    db.script("PRAGMA synchronous=FULL")?;
    checkpoint(Stage::WitnessCreated)?;
    db.script("BEGIN IMMEDIATE;
        CREATE TABLE profile(singleton INTEGER PRIMARY KEY CHECK(singleton=1), binding TEXT NOT NULL);
        CREATE TABLE heads(key TEXT PRIMARY KEY,head TEXT NOT NULL,schemahash TEXT NOT NULL,active_leaf TEXT NOT NULL);
        CREATE TABLE receipts(id TEXT PRIMARY KEY,key TEXT NOT NULL,head TEXT NOT NULL,digest TEXT NOT NULL);
        CREATE TABLE native_projects(id TEXT PRIMARY KEY,deleted INTEGER NOT NULL CHECK(deleted IN (0,1)));
        CREATE TABLE native_project_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),current TEXT NOT NULL REFERENCES native_projects(id));")?;
    db.rows("INSERT INTO profile VALUES(1,?)", &[&expected])?;
    db.rows("INSERT INTO native_projects VALUES(?,0)", &["fixture-primary"])?;
    db.rows("INSERT INTO native_project_state VALUES(1,?)", &["fixture-primary"])?;
    checkpoint(Stage::BeforeCommit)?;
    db.script("COMMIT")?;
    crate::repository::integrity(&db)?;
    drop(db);
    checkpoint(Stage::WitnessCommitted)?;
    ready.write_new(expected.as_bytes())?;
    Ok(())
}

struct ProfileSession {
    _lock: AuthoritativeFile,
    _intent: AuthoritativeFile,
    _wrapped: AuthoritativeFile,
    _ready: AuthoritativeFile,
    db: Db,
    key: KeyMaterial,
}

impl ProfileSession {
    fn open(dir: &DirectoryAuthority, owner: &str) -> R<Self> {
        if !crate::valid_id(owner) { return Err("invalid fixture owner".into()) }
        let lock = dir.open_file(LOCK)?;
        let mut intent = dir.open_file(INTENT)?;
        let nonce = String::from_utf8(intent.read_bytes(36)?).map_err(|_| "invalid initialization intent")?;
        if Uuid::parse_str(&nonce).map_err(|_| "invalid initialization intent")?.hyphenated().to_string() != nonce {
            return Err("invalid initialization intent".into());
        }
        let mut wrapped = dir.open_file(ENVELOPE)?;
        let mut envelope = wrapped.read_bytes(8192)?;
        let mut ready = dir.open_file(READY)?;
        let published = ready.read_bytes(64)?;
        if published.len() != 64 { return Err("incomplete initialization".into()) }
        let witness = SqliteAuthority::admit(dir.retained()?, WITNESS, MainAdmission::Existing)?;
        let expected = binding(owner, &nonce, &envelope, &lock, &intent, &wrapped, &witness, &ready)?;
        if published != expected.as_bytes() { return Err("published profile binding mismatch".into()) }
        let key = KeyMaterial::unwrap(&mut envelope, &key_context(owner, &nonce))?;
        let db = Db::open_authoritative(&witness, false, &key)?;
        if db.rows("SELECT singleton,binding FROM profile", &[])? != vec![vec!["1".to_owned(), expected]] {
            return Err("witness binding mismatch".into());
        }
        crate::repository::integrity(&db)?;
        Ok(Self { _lock:lock, _intent:intent, _wrapped:wrapped, _ready:ready, db, key })
    }
}

fn fixture() -> std::path::PathBuf {
    let base = std::path::PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").expect("isolated synthetic test root"));
    let root = base.join("profile-init-fixtures").join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn initialization_rejects_every_interrupted_publication_without_adopting_residue() {
    for stop in [Stage::IntentSynced, Stage::EnvelopeSynced, Stage::WitnessCreated,
        Stage::BeforeCommit, Stage::WitnessCommitted] {
        let root = fixture();
        let parent = DirectoryAuthority::open_existing(&root).unwrap();
        assert!(initialize(&parent, "sample", "owner", |at| if at == stop {
            Err("simulated process interruption".into())
        } else { Ok(()) }).is_err());
        let child = parent.open_directory("sample").unwrap();
        assert!(ProfileSession::open(&child, "owner").is_err());
        assert!(initialize(&parent, "sample", "owner", |_| Ok(())).is_err());
        drop(child); drop(parent); std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn initialization_opens_exact_envelope_and_witness_and_preserves_lost_key_state() {
    let root = fixture();
    let parent = DirectoryAuthority::open_existing(&root).unwrap();
    initialize(&parent, "sample", "owner", |_| Ok(())).unwrap();
    let child = parent.open_directory("sample").unwrap();
    let open = || ProfileSession::open(&child, "owner");
    assert!(ProfileSession::open(&child, "different").is_err());
    let session = open().unwrap();
    assert!(open().is_err());
    assert_eq!(session.db.scalar("SELECT current FROM native_project_state", &[]).unwrap(), "fixture-primary");
    drop(session);
    assert!(open().is_ok());
    // The retained directory authority intentionally blocks namespace writes.
    // Simulate process shutdown before testing a missing/replaced envelope;
    // tampering while the native objects are live is a separate denial control.
    let envelope = root.join("sample").join(ENVELOPE);
    assert!(std::fs::rename(&envelope, root.join("retained-original")).is_err());
    drop(child); drop(parent);
    let reopen = || {
        let parent = DirectoryAuthority::open_existing(&root)?;
        let child = parent.open_directory("sample")?;
        ProfileSession::open(&child, "owner").map(|_| ())
    };
    let envelope = root.join("sample").join(ENVELOPE);
    let bytes = std::fs::read(&envelope).unwrap();
    std::fs::rename(&envelope, root.join("retained-original")).unwrap();
    assert!(reopen().is_err());
    assert!(!envelope.exists());
    std::fs::write(&envelope, &bytes).unwrap();
    assert!(reopen().is_err(), "identical bytes on a different object cannot unlock");
    std::fs::remove_dir_all(root).unwrap();
}
