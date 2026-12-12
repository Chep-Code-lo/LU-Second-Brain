use serde::{Deserialize, Serialize};
use std::{sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}}, time::{Duration, Instant}};
use uuid::Uuid;
use crate::sql::R;

pub const APP: &str = "dev.lu.synthetic.memorypilot";
pub const WINDOW: &str = "memory-pilot";
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Caller {
    pub app: String,
    pub webview: String,
}

#[cfg(test)]
mod commit_tests {
    use super::*;
    use crate::tests::{binding, caller, project};

    #[test]
    fn commit_check_uses_the_issued_deadline_and_cannot_extend_it() {
        let authority = Authority::default();
        let caller = caller();
        let lease = authority.approve(0, caller.clone(), binding("device", project("pilot")), Duration::from_secs(60)).unwrap();
        authority.guard_commit(&caller, &lease, Purpose::Write, |_, check| {
            check.require()?;
            let deadline = check.until.unwrap();
            assert!(check.require_at(deadline).is_err(), "the exact native lease boundary is expired");
            assert!(check.require_at(deadline + Duration::from_nanos(1)).is_err());
            Ok(())
        }).unwrap();
    }

    #[test]
    fn concurrent_revocation_is_visible_before_the_guard_mutex_is_released() {
        let authority = Arc::new(Authority::default());
        let caller = caller();
        let lease = authority.approve(0, caller.clone(), binding("device", project("pilot")), Duration::from_secs(60)).unwrap();
        let path = crate::tests::dir();
        std::fs::create_dir_all(&path).unwrap();
        let db = crate::sql::Db::open(&path.join("commit-gate.sqlite"), false).unwrap();
        db.script("CREATE TABLE gate(value TEXT); BEGIN IMMEDIATE; INSERT INTO gate VALUES('unapproved');").unwrap();
        let mut worker = None;
        let result = authority.guard_commit(&caller, &lease, Purpose::Write, |_, check| {
            let revoker = Arc::clone(&authority);
            let cancelled = lease.clone();
            worker = Some(std::thread::spawn(move || revoker.revoke_lease(&cancelled)));
            let deadline = Instant::now() + Duration::from_secs(2);
            while authority.epoch.load(Ordering::Acquire) == check.epoch {
                assert!(Instant::now() < deadline, "revocation waited for the COMMIT guard");
                std::thread::yield_now();
            }
            check.require()?;
            db.script("COMMIT")
        });
        assert!(result.is_err());
        worker.unwrap().join().unwrap();
        db.script("ROLLBACK").unwrap();
        assert_eq!(db.scalar("SELECT count(*) FROM gate", &[]).unwrap(), "0");
        let fresh = authority.approve(authority.ticket().unwrap(), caller.clone(), binding("device", project("pilot")), Duration::from_secs(60)).unwrap();
        authority.revoke_lease(&lease);
        authority.guard(&caller, &fresh, Purpose::Read, |_| Ok(())).unwrap();
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[cfg(feature="encrypted-storage")]
    pub(super) fn encrypted_library_fixture(caller: Caller) -> (crate::Host, Lease, crate::library::selection::SelectedFiles, std::path::PathBuf) {
        let root = crate::tests::dir();
        let owner = format!("local-profile/{}", Uuid::new_v4());
        let host = crate::Host::open_encrypted_candidate(&root.join("encrypted-storage"), &owner).unwrap();
        // Test-only enrollment of the exact caller under test. This does not
        // construct production browser/artifact approval; real Authority
        // issuance, purpose, caller, lease and commit checks still execute.
        host.auth.state.lock().unwrap().native_caller = Some(caller.clone());
        let binding = Binding { owner, scope: Scope { kind: "project".into(), project: Some(Uuid::new_v4().to_string()), persona: None, room: None },
            private: false, purposes: vec![Purpose::Read, Purpose::Write, Purpose::Library, Purpose::Index] };
        let lease = host.auth.approve(host.auth.ticket().unwrap(), caller.clone(), binding, Duration::from_secs(60)).unwrap();
        let entry = crate::Entry { id: "library-regression".into(), title: "Synthetic native memory".into(), content: "Seed an existing encrypted partition".into(),
            kind: "user-fact".into(), evidence: "explicit-user".into(), tags: vec![], keywords: vec![], confidence: 0.0, pinned: false, sensitive: false };
        host.create(&caller, &lease, &entry).unwrap();
        let selected_root = root.join("selected-files");
        std::fs::create_dir_all(&selected_root).unwrap();
        let selected = crate::library::selection::SelectedFiles::isolated_synthetic(&selected_root).unwrap();
        let file = selected_root.join("native-library.md");
        std::fs::write(&file, "# Native selected source\nPairedCallerRegression evidence.\n").unwrap();
        (host, lease, selected, file)
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn encrypted_library_accepts_exact_staging_and_production_pairs_with_real_receipts() {
        use crate::local_identity::{CANDIDATE_APP, CANDIDATE_WINDOW, PRODUCTION_APP, PRODUCTION_WINDOW};
        for (app, webview) in [(CANDIDATE_APP, CANDIDATE_WINDOW), (PRODUCTION_APP, PRODUCTION_WINDOW)] {
            let caller = Caller { app: app.into(), webview: webview.into() };
            let (host, lease, selected, file) = encrypted_library_fixture(caller.clone());
            let before = host.library_list(&caller, &lease);
            let receipt = selected.select_from_native(&host, &caller, &lease, || Ok(Some(file.clone())), || Ok(caller.clone())).unwrap();
            let imported = host.library_import_selected(&selected, &caller, &lease, &receipt.selection_id, 0, 512, 0);
            assert!(before.is_ok() && imported.is_ok(), "{app}/{webview}: documents={:?}; import={:?}", before.as_ref().map(|_| ()), imported.as_ref().map(|_| ()));
            assert!(before.unwrap()["documents"].as_array().unwrap().is_empty());
            let id = imported.unwrap();
            assert_eq!(id.len(), 64);
            let rows = host.library_list(&caller, &lease).unwrap();
            assert_eq!(rows["documents"].as_array().unwrap().len(), 1);
            assert_eq!(rows["documents"][0]["id"], id);
            assert_eq!(rows["documents"][0]["revision"], "1");
            assert_eq!(rows["documents"][0]["parser"], "selected-utf8/1");
            assert!(!host.library_search(&caller, &lease, "PairedCallerRegression", None).unwrap().is_empty());
            assert_eq!(host.library_detail(&caller, &lease, &id, 1).unwrap()["chunks"][0]["name"], "native-library.md");
            assert!(host.library_import_selected(&selected, &caller, &lease, &receipt.selection_id, 0, 512, 0).is_err(), "selection must remain one-use");
            host.auth.revoke();
            assert!(host.library_list(&caller, &lease).is_err(), "revoked lease cannot read");
        }
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn encrypted_production_graph_walks_reviewed_multichunk_document() {
        use crate::local_identity::{PRODUCTION_APP, PRODUCTION_WINDOW};
        use crate::library::{GraphAction, Bounds};
        let caller = Caller { app: PRODUCTION_APP.into(), webview: PRODUCTION_WINDOW.into() };
        let (host, lease, selected, file) = encrypted_library_fixture(caller.clone());
        let mut text = String::from("PHASE8C synthetic multi-chunk Alpha document.\r\nentity | technology | PHASE8C R3 Alpha Parser | synthetic bounded text | R3AlphaParser\r\nentity | concept | PHASE8C R3 Scope | native project Alpha only | R3Scope\r\nedge | PHASE8C R3 Alpha Parser | DEPENDS_ON | PHASE8C R3 Scope\r\n");
        for i in 0..120 { text.push_str(&format!("Paragraph {i:03}. PHASE8C_R3_CHUNK_ALPHA_{i:03} belongs only to local project Alpha. This is explicit synthetic retrieval text with no personal data.\r\n")); }
        assert_eq!(text.len(), 17674);
        assert_eq!(crate::sha(text.as_bytes()), "0af08222c4dbba410b92bcdce8fd03cf62b2f2cbc04eb04dc489fb1348846135");
        std::fs::write(&file, text).unwrap();
        let receipt = selected.select_from_native(&host, &caller, &lease, || Ok(Some(file.clone())), || Ok(caller.clone())).unwrap();
        let id = host.library_import_selected(&selected, &caller, &lease, &receipt.selection_id, 0, 1024, 64).unwrap();
        let detail = host.library_detail(&caller, &lease, &id, 1).unwrap();
        assert_eq!(detail["chunks"].as_array().unwrap().len(), 21);
        assert_eq!(detail["candidates"].as_array().unwrap().len(), 2);
        for row in detail["candidates"].as_array().unwrap() {
            host.graph_change(&caller, &lease, GraphAction::ReviewSource {
                id: row[0].as_str().unwrap().into(), revision: row[5].as_str().unwrap().parse().unwrap(), accept: true,
            }).unwrap();
        }
        host.graph_change(&caller, &lease, GraphAction::FromDocument { id: id.clone(), revision: 1 }).unwrap();
        let nodes = host.graph_search(&caller, &lease, "PHASE8C R3 Alpha Parser", None).unwrap();
        let node_id = nodes[0][0].as_str().unwrap();
        let node = host.graph_node(&caller, &lease, node_id).unwrap();
        let edge = &node["edges"][0];
        host.graph_change(&caller, &lease, GraphAction::ReviewEdge {
            id: edge[0].as_str().unwrap().into(), revision: edge[5].as_str().unwrap().parse().unwrap(), accept: true,
        }).unwrap();
        let start = Instant::now();
        let walk = host.graph_walk(&caller, &lease, node_id, Bounds::default(), None);
        eprintln!("R4_GRAPH_WALK elapsed_ms={} result={:?}", start.elapsed().as_millis(), walk.as_ref().map(|v| (v["nodes"].as_array().unwrap().len(), v["edges"].as_array().unwrap().len())));
        let walk = walk.expect("authorized production traversal of two reviewed nodes and one reviewed relation must complete");
        assert_eq!(walk["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(walk["edges"].as_array().unwrap().len(), 1);
        assert_eq!(walk["edges"][0]["verification"], "reviewed-relation");
        host.auth.revoke();
        assert!(host.graph_walk(&caller, &lease, node_id, Bounds::default(), None).is_err());
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn encrypted_library_rejects_crossed_or_ordinary_pairs_and_foreign_leases() {
        use crate::local_identity::{CANDIDATE_APP, CANDIDATE_WINDOW, PRODUCTION_APP, PRODUCTION_WINDOW};
        // Even a real issued fixture lease cannot widen the library identity
        // contract to mixed pairs, the ordinary production window or the pilot.
        for (app, webview) in [(CANDIDATE_APP, PRODUCTION_WINDOW), (PRODUCTION_APP, CANDIDATE_WINDOW), (APP, WINDOW)] {
            let caller = Caller { app: app.into(), webview: webview.into() };
            let (host, lease, selected, file) = encrypted_library_fixture(caller.clone());
            assert_eq!(host.library_list(&caller, &lease).unwrap_err(), "trusted native library scope required");
            let receipt = selected.select_from_native(&host, &caller, &lease, || Ok(Some(file.clone())), || Ok(caller.clone())).unwrap();
            assert_eq!(host.library_import_selected(&selected, &caller, &lease, &receipt.selection_id, 0, 512, 0).unwrap_err(), "trusted native library scope required");
        }
        let caller = Caller { app: PRODUCTION_APP.into(), webview: PRODUCTION_WINDOW.into() };
        let (host, lease, _, _) = encrypted_library_fixture(caller.clone());
        let foreign = Caller { app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into() };
        assert!(host.library_list(&foreign, &lease).is_err(), "a different admitted pair cannot borrow this caller's lease");
        let forged = Lease { token: Uuid::new_v4().to_string(), generation: lease.generation };
        assert!(host.library_list(&caller, &forged).is_err(), "caller labels cannot authorize a forged lease");
        let mut binding = host.auth.guard(&caller, &lease, Purpose::Read, |binding| Ok(binding.clone())).unwrap();
        host.auth.revoke();
        binding.purposes = vec![Purpose::Read];
        let read_only = host.auth.approve(host.auth.ticket().unwrap(), caller.clone(), binding, Duration::from_secs(60)).unwrap();
        assert!(host.library_list(&caller, &read_only).is_err(), "read purpose alone cannot authorize library access");
    }
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub kind: String,
    pub project: Option<String>,
    pub persona: Option<String>,
    pub room: Option<String>,
}
impl Scope {
    pub fn key(&self) -> R<String> {
        let fields = [&self.project, &self.persona, &self.room];
        if fields.iter().filter_map(|x|
                        x.as_ref()).any(|s| !crate::valid_id(s)) {
            return Err("invalid scope".into())
        }
        let valid =
            match self.kind.as_str() {
                "global" => fields.iter().all(|p| p.is_none()),
                "project" =>
                    self.project.is_some() && self.persona.is_none() &&
                        self.room.is_none(),
                "persona" => self.persona.is_some() && self.room.is_none(),
                "conversation" => self.room.is_some(),
                _ => false,
            };
        if !valid { return Err("private or invalid scope".into()) }
        serde_json::to_string(&(&self.kind, &self.project, &self.persona,
                        &self.room)).map_err(|_| "scope".into())
    }
}
#[derive(Debug,Copy,Clone,PartialEq,Eq)]
pub enum Purpose {
    Read,
    Write,
    Delete,
    Review,
    Index,
    Backup,
    Restore,
    Migrate,
    Context,
    Suggest,
    VerifyOutcome,
    ChatRecall,
    ChatIndex,
    ChatManage,
    Learn,
    Dream,
    Library,
}
#[derive(Clone,Serialize,Deserialize,Debug)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub token: String,
    pub generation: u64,
}
#[derive(Clone)]
pub struct Binding {
    pub owner: String,
    pub scope: Scope,
    pub private: bool,
    pub purposes: Vec<Purpose>,
}
struct Session {
    epoch: u64,
    room: Option<crate::cross_chat::Room>,
    caller: Caller,
    binding: Binding,
    lease: Lease,
    until: Instant,
}
#[derive(Default)]
struct State {
    epoch: u64,
    generation: u64,
    session: Option<Session>,
    native_caller: Option<Caller>,
}
#[derive(Default)]
pub struct Authority {
    state: Mutex<State>,
    // Revocation becomes visible before waiting for a guarded COMMIT to finish.
    // The mirror permits lease-specific cancellation without cancelling a newer
    // session. Neither field grants authority or contains repository data.
    epoch: AtomicU64,
    publication: Mutex<()>,
    active_lease: Mutex<Option<Lease>>,
    production_boundary: Mutex<Option<Arc<crate::production_runtime::ApprovedProductionRuntime>>>,
    // Additional deny-only native observations in source regression tests. It
    // follows the real boundary and cannot issue or substitute approval.
    #[cfg(test)]
    pub(crate) boundary_probe: Mutex<Option<Arc<dyn Fn() -> R<()> + Send + Sync>>>,
}
pub(crate) struct CommitCheck<'a> {
    authority: &'a Authority,
    epoch: u64,
    until: Option<Instant>,
}
impl CommitCheck<'_> {
    pub(crate) fn require(&self) -> R<()> { self.require_at(Instant::now()) }
    /// Never call the browser or acquire identity locks inside the publication
    /// section. Its only contenders are epoch invalidation and the SQL commit.
    pub(crate) fn publish<T>(&self, commit: impl FnOnce() -> R<T>) -> R<T> {
        self.require()?;
        let _publication = self.authority.publication.lock().map_err(|_| "commit publication unavailable")?;
        if self.authority.epoch.load(Ordering::Acquire) != self.epoch
            || self.until.is_some_and(|until| until <= Instant::now()) {
            return Err("native session unavailable".into())
        }
        commit()
    }
    fn require_at(&self, now: Instant) -> R<()> {
        if self.epoch == u64::MAX || self.authority.epoch.load(Ordering::Acquire) != self.epoch
            || self.until.is_some_and(|until| until <= now) {
            return Err("native session unavailable".into());
        }
        self.authority.require_native_boundary()?;
        // The native observation may take time; cancellation/expiry during it
        // must be terminal too. No state or storage mutex is reacquired here.
        if self.authority.epoch.load(Ordering::Acquire) != self.epoch
            || self.until.is_some_and(|until| until <= Instant::now()) {
            return Err("native session unavailable".into());
        }
        Ok(())
    }
}
impl Authority {
    fn invalidate(&self) -> u64 {
        let _publication = self.publication.lock().unwrap_or_else(|e| e.into_inner());
        self.epoch.fetch_update(Ordering::AcqRel, Ordering::Acquire,
            |value| Some(value.saturating_add(1))).unwrap_or(u64::MAX).saturating_add(1)
    }
    /// Native project metadata has a separate approval flow and no memory lease.
    /// This check only fences its caller/runtime lifetime; it issues no grant.
    pub(crate) fn native_commit_check(&self) -> R<CommitCheck<'_>> {
        let state = self.state.lock().map_err(|_| "authority unavailable")?;
        let check = CommitCheck { authority: self, epoch: state.epoch, until: None };
        drop(state);
        check.require()?;
        Ok(check)
    }
    /// The shipping caller is bound only with a native artifact/browser
    /// capability. A matching label or a renderer-supplied Caller is not proof.
    pub(crate) fn bind_production_caller(&self, runtime: &Arc<crate::production_runtime::ApprovedProductionRuntime>) -> R<()> {
        runtime.revalidate()?;
        let mut state = self.state.lock().map_err(|_| "authority unavailable")?;
        if state.session.is_some() || state.generation != 0 || state.native_caller.is_some() {
            return Err("native caller must be bound before session issue".into());
        }
        state.native_caller = Some(Caller { app: crate::local_identity::PRODUCTION_APP.into(),
            webview: crate::local_identity::PRODUCTION_WINDOW.into() });
        *self.production_boundary.lock().map_err(|_| "native boundary unavailable")? = Some(Arc::clone(runtime));
        Ok(())
    }
    /// May run inside the final commit guard. The native checker performs no
    /// synchronous revocation, storage acquisition or Tauri UI dispatch.
    pub(crate) fn require_native_boundary(&self) -> R<()> {
        let runtime = self.production_boundary.lock().map_err(|_| "native boundary unavailable")?.clone();
        if let Some(runtime) = runtime { runtime.revalidate()?; }
        #[cfg(test)]
        if let Some(probe) = self.boundary_probe.lock().map_err(|_| "test boundary unavailable")?.clone() { probe()?; }
        Ok(())
    }
    // A native candidate adapter may bind its one actual app/window before any
    // grant exists. This is never an IPC setter and does not widen pilot trust.
    pub(crate) fn bind_native_caller(&self, caller: Caller) -> R<()> {
        if caller.app != crate::local_identity::CANDIDATE_APP || caller.webview != crate::local_identity::CANDIDATE_WINDOW {
            return Err("unsupported native candidate caller".into());
        }
        let mut state = self.state.lock().map_err(|_| "authority unavailable")?;
        if state.session.is_some() || state.generation != 0 || state.native_caller.is_some() {
            return Err("native caller must be bound before session issue".into());
        }
        state.native_caller = Some(caller);
        Ok(())
    }
    pub(crate) fn room(&self, caller: &Caller, lease: &Lease) -> R<crate::cross_chat::Room> {
        let s = self.state.lock().map_err(|_| "authority unavailable")?;
        let active = s.session.as_ref().ok_or("no approved chat")?;
        if &active.caller != caller || active.lease.token != lease.token || active.lease.generation != lease.generation
            || active.epoch != self.epoch.load(Ordering::Acquire) || active.epoch == u64::MAX
            || active.until <= Instant::now() || active.binding.private { return Err("chat session expired".into()); }
        active.room.ok_or_else(|| "room-specific approval required".into())
    }
    pub(crate) fn remaining(&self, c: &Caller, l: &Lease) -> R<u64> {
        let state = self.state.lock().map_err(|_| "authority unavailable")?;
        let session = state.session.as_ref().ok_or("no native approval")?;
        let now = Instant::now();
        if &session.caller != c || session.lease.token != l.token || state.generation != l.generation ||
           session.epoch != self.epoch.load(Ordering::Acquire) || session.epoch == u64::MAX ||
           session.room.is_none() || session.binding.private || session.until <= now {
            return Err("native session unavailable".into());
        }
        Ok((session.until-now).as_millis() as u64)
    }
    pub(crate) fn ticket(&self) -> R<u64> {
        let state = self.state.lock().map_err(|_| "authority unavailable")?;
        if state.epoch != self.epoch.load(Ordering::Acquire) || state.epoch == u64::MAX {
            return Err("native revocation pending".into());
        }
        Ok(state.generation)
    }
    // Called inside the native host only, after native approval. The renderer cannot supply a Binding.
    pub(crate) fn approve(&self, ticket: u64, caller: Caller,
        binding: Binding, ttl: Duration) -> R<Lease> {
        self.issue(ticket, caller, binding, ttl, None)
    }
    pub(crate) fn issue(&self, ticket: u64, caller: Caller, binding: Binding, ttl: Duration,
        room: Option<crate::cross_chat::Room>) -> R<Lease> {
        self.require_native_boundary()?;
        if binding.private ||
                    !crate::valid_id(&binding.owner) ||
                binding.purposes.is_empty() {
            return Err("approval denied".into())
        }
        binding.scope.key()?;
        let mut s = self.state.lock().map_err(|_| "authority unavailable")?;
        let trusted = match &s.native_caller {
            Some(expected) => expected == &caller,
            None => caller.app == APP && caller.webview == WINDOW,
        };
        if !trusted { return Err("approval denied".into()); }
        if s.generation != ticket || s.epoch != self.epoch.load(Ordering::Acquire) || s.epoch == u64::MAX {
            return Err("stale approval".into())
        }
        let commit = CommitCheck { authority: self, epoch: s.epoch, until: None };
        commit.require()?;
        s.generation =
            s.generation.checked_add(1).ok_or("generation exhausted")?;
        let lease =
            Lease {
                token: Uuid::new_v4().to_string(),
                generation: s.generation,
            };
        *self.active_lease.lock().map_err(|_| "authority unavailable")? = Some(lease.clone());
        s.session =
            Some(Session {
                    epoch: s.epoch,
                    room,
                    caller,
                    binding,
                    lease: lease.clone(),
                    until: Instant::now() + ttl.min(Duration::from_secs(900)),
                });
        Ok(lease)
    }
    pub(crate) fn approve_pilot_window(&self, caller: Caller,
        prompt: impl FnOnce() -> R<bool>, current: impl FnOnce() -> R<Caller>)
        -> R<Lease> {
        if caller.app != APP || caller.webview != WINDOW {
            return Err("untrusted pilot window".into())
        }
        let ticket = self.ticket()?;
        if !prompt()? { return Err("native approval declined".into()) }
        if current()? != caller { return Err("caller changed".into()) }
        self.approve(ticket, caller,
            Binding {
                owner: "device".into(),
                scope: Scope {
                    kind: "project".into(),
                    project: Some("pilot".into()),
                    persona: None,
                    room: None,
                },
                private: false,
                purposes: vec![Purpose::Read,Purpose::Write,Purpose::Review,Purpose::Delete,Purpose::Context],
            }, Duration::from_secs(900))
    }
    pub(crate) fn begin_room_transition(&self) -> R<u64> {
        let epoch = self.invalidate();
        let mut state = self.state.lock().map_err(|_| "authority unavailable")?;
        state.session = None;
        state.epoch = state.epoch.max(epoch);
        *self.active_lease.lock().map_err(|_| "authority unavailable")? = None;
        state.generation = state.generation.checked_add(1).ok_or("generation exhausted")?;
        Ok(state.generation)
    }
    pub(crate) fn revoke_lease(&self,lease:&Lease) {
        let epoch = match self.active_lease.lock() {
            Ok(active) => {
                let matched = active.as_ref().is_some_and(|l| l.generation == lease.generation && l.token == lease.token);
                if matched { Some(self.invalidate()) } else { None }
            }
            Err(_) => { self.invalidate(); return; }
        };
        let Some(epoch) = epoch else { return; };
        if let Ok(mut state)=self.state.lock(){
            if state.session.as_ref().is_some_and(|s| s.lease.generation==lease.generation && s.lease.token==lease.token){
                state.session=None;
                state.generation=state.generation.saturating_add(1);
            }
            state.epoch = state.epoch.max(epoch);
            if let Ok(mut active) = self.active_lease.lock() { *active = None; }
        }
    }
    pub(crate) fn revoke(&self) {
        let epoch = self.invalidate();
        if let Ok(mut s) = self.state.lock() {
            s.session = None;
            s.generation = s.generation.saturating_add(1);
            s.epoch = s.epoch.max(epoch);
            if let Ok(mut active) = self.active_lease.lock() { *active = None; }
        }
    }
    pub(crate) fn guard<T>(&self, c: &Caller, l: &Lease, p: Purpose,
        f: impl FnOnce(&Binding) -> R<T>) -> R<T> {
        self.guard_commit(c, l, p, |binding, _| f(binding))
    }
    pub(crate) fn guard_commit<T>(&self, c: &Caller, l: &Lease, p: Purpose,
        f: impl FnOnce(&Binding, &CommitCheck<'_>) -> R<T>) -> R<T> {
        self.require_native_boundary()?;
        let s = self.state.lock().map_err(|_| "authority unavailable")?;
        let x = s.session.as_ref().ok_or("no native approval")?;
        if &x.caller != c || l.token != x.lease.token ||
                            l.generation != s.generation || x.until <= Instant::now() ||
                    x.binding.private || !x.binding.purposes.contains(&p) {
            return Err("native session unavailable".into())
        }
        let check = CommitCheck { authority: self, epoch: x.epoch, until: Some(x.until) };
        check.require()?;
        let value = f(&x.binding, &check)?;
        check.require()?;
        Ok(value)
    }
}

#[cfg(all(test, feature="encrypted-storage"))]
#[path="graph_runtime_tests.rs"]
pub(crate) mod graph_runtime_tests;
