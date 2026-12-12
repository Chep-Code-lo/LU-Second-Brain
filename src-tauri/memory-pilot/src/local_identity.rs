//! Native local-profile issuer core. No renderer command exposes this module.
//!
//! A local profile is neither a Windows account nor an LU Cloud account. The
//! registry contains random identifiers only, and is not an encryption or
//! rollback-resistance mechanism. Production opening fails before I/O until an
//! encrypted backend and a production window adapter have been accepted.
use crate::{authority::Binding, sql::R, Caller, Entry, Host, Lease, Purpose, Record, Scope, APP, WINDOW};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub const CANDIDATE_APP: &str = "dev.lu.phase8b.candidate";
pub const CANDIDATE_WINDOW: &str = "main";
#[cfg(feature = "phase8c-synthetic-profile")]
pub const PRODUCTION_APP: &str = "dev.lu.phase8c.candidate";
#[cfg(not(feature = "phase8c-synthetic-profile"))]
pub const PRODUCTION_APP: &str = "com.purpledoubled.locally-uncensored";
pub const PRODUCTION_WINDOW: &str = "second-brain-workspace";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdentityMode { LocalDeviceOnly, RemoteAccount }

/// Created by the native window adapter, never deserialized from a renderer.
#[derive(Clone, Debug)]
pub(crate) struct NativeWindow { pub(crate) trace_window: u64, caller: Caller, nonce: Uuid, lifetime:Arc<AtomicU64>, commit_gate:Arc<std::sync::RwLock<()>> }
impl NativeWindow {
    // An invalidator can already hold the write lock while waiting for the
    // authority mutex. Never wait for this lock from a partition transaction.
    pub(crate) fn transcript_publication(&self) -> R<std::sync::RwLockReadGuard<'_,()>> {
        self.commit_gate.try_read().map_err(|_|"window revocation pending".into())
    }
}
impl PartialEq for NativeWindow {
    fn eq(&self,other:&Self)->bool { self.caller==other.caller && self.nonce==other.nonce }
}
impl Eq for NativeWindow {}

/// An approval may complete once, for precisely this native window lifetime.
#[derive(Clone)]
pub(crate) struct ApprovalTicket {
    id: Uuid,
    window: NativeWindow,
    epoch: u64,
    cancellation: Arc<AtomicU64>,
    window_cancellation:u64,
    authority_generation: u64,
    native_cancellation: u64,
}

pub(crate) struct ApprovalDescription {
    pub mode: &'static str,
    pub profile: String,
    pub scope: Scope,
    pub purposes: &'static str,
    pub prompt_lifetime: NativePromptLifetime,
}

/// Deny-only cancellation inputs for a native modal prompt. The checks are
/// atomics and a monotonic deadline; timer callbacks never take identity,
/// repository, UI, or COM locks.
#[derive(Clone)]
pub(crate) struct NativePromptLifetime {
    generations: Vec<(Arc<AtomicU64>, u64)>,
    until: Option<Instant>,
    checks: Vec<Arc<dyn Fn() -> R<()> + Send + Sync>>,
}
impl NativePromptLifetime {
    pub(super) fn generation(value: Arc<AtomicU64>, expected: u64) -> Self {
        Self { generations: vec![(value, expected)], until: None, checks: Vec::new() }
    }
    pub(super) fn also_generation(mut self, value: Arc<AtomicU64>, expected: u64) -> Self {
        self.generations.push((value, expected));
        self
    }
    pub(super) fn operation(mut self, ticket: &OperationTicket, until: Instant) -> Self {
        self.generations.push((Arc::clone(&ticket.cancellation), ticket.epoch));
        self.until = Some(until.min(ticket.until));
        self
    }
    pub(super) fn deadline(mut self, until: Instant) -> Self {
        self.until = Some(self.until.map_or(until, |current| current.min(until)));
        self
    }
    pub(super) fn check_with(mut self, check: Arc<dyn Fn() -> R<()> + Send + Sync>) -> Self {
        self.checks.push(check);
        self
    }
    pub(crate) fn check(&self) -> R<()> {
        if self.generations.iter().any(|(generation, expected)| generation.load(Ordering::Acquire) != *expected)
            || self.until.is_some_and(|until| Instant::now() >= until) {
            return Err("native approval context expired or revoked".into());
        }
        for check in &self.checks { check()?; }
        Ok(())
    }
}

/// A native step-up action, never an additional renderer-issued capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SnapshotAction { Create, Restore(String) }

pub(crate) struct SnapshotApprovalDescription {
    pub profile: String,
    pub scope: Scope,
    pub action: SnapshotAction,
    pub recovery_limit: &'static str,
    pub prompt_lifetime: NativePromptLifetime,
}

/// Successful work still needs a post-await delivery check. The action grant is
/// already gone; this stamp cannot authorize another snapshot or memory read.
pub(crate) struct SnapshotResult {
    id: String, window: NativeWindow, nonce: Uuid, epoch: u64,
    cancellation: Arc<AtomicU64>, until: Instant, authority_generation: u64, native_cancellation: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    version: u32,
    mode: String,
    device: String,
    profile: String,
    project: String,
}
impl Profile {
    fn new() -> Self {
        Self {
            version: 1,
            mode: "local-device-only".into(),
            device: Uuid::new_v4().to_string(),
            profile: Uuid::new_v4().to_string(),
            project: Uuid::new_v4().to_string(),
        }
    }
    fn validate(&self) -> R<()> {
        let canonical_v4 = |value: &str| Uuid::parse_str(value)
            .is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == value);
        if self.version != 1 || self.mode != "local-device-only"
            || ![&self.device, &self.profile, &self.project].iter().all(|id| canonical_v4(id))
            || self.device == self.profile || self.device == self.project || self.profile == self.project {
            return Err("local profile registry invalid".into());
        }
        Ok(())
    }
    fn binding(&self) -> Binding {
        Binding {
            owner: format!("local-profile/{}", self.profile),
            scope: Scope { kind: "project".into(), project: Some(self.project.clone()), persona: None, room: None },
            private: false,
            purposes: vec![Purpose::Read, Purpose::Write, Purpose::Delete, Purpose::Review, Purpose::Library, Purpose::Index],
        }
    }
}

pub(crate) mod projects;
use projects::Projects;
struct Registry {
    profile: Profile, projects: Mutex<Option<Projects>>, created: bool, _exclusive_file: Option<File>,
    #[cfg(feature="encrypted-storage")]
    _production_authority: Option<Arc<crate::production_runtime::repository_authority::RepositoryAuthority>>,
}

// Validate the opened object, not just a path checked before opening. Holding
// this handle without sharing prevents its replacement while the issuer lives.
fn verify_registry_file(file: &File, path: &Path) -> R<()> {
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)]
    struct Info { attrs: u32, times: [u32; 6], volume: u32, size: [u32; 2], links: u32, index: [u32; 2] }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFinalPathNameByHandleW(handle: *mut std::ffi::c_void, out: *mut u16, size: u32, flags: u32) -> u32;
        fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, info: *mut Info) -> i32;
    }
    let mut info = Info { attrs: 0, times: [0; 6], volume: 0, size: [0; 2], links: 0, index: [0; 2] };
    let mut path_buffer = vec![0u16; 32768];
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.attrs & (0x400 | 0x10) != 0 || info.links != 1 {
        return Err("indirect local profile registry denied".into());
    }
    let length = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), path_buffer.as_mut_ptr(), path_buffer.len() as u32, 0) } as usize;
    if length == 0 || length >= path_buffer.len() {
        return Err("local profile registry identity unavailable".into());
    }
    let actual = PathBuf::from(std::ffi::OsString::from_wide(&path_buffer[..length]));
    let expected = PathBuf::from(format!(r"\\?\{}", path.display()));
    if actual != expected { return Err("local profile registry containment failed".into()); }
    Ok(())
}

impl Registry {
    fn open(root: &Path) -> R<Self> {
        if !root.is_absolute() || root.components().any(|v| matches!(v, Component::ParentDir | Component::CurDir)) {
            return Err("absolute native profile root required".into());
        }
        crate::repository::safe(root)?;
        fs::create_dir_all(root).map_err(|_| "local profile registry unavailable")?;
        crate::repository::safe(root)?;
        let path = root.join("local-profile.json");
        crate::repository::safe(&path)?;
        let created = OpenOptions::new().read(true).write(true).create_new(true)
            .share_mode(0).custom_flags(0x00200000).open(&path);
        let (mut file, is_new) = match created {
            Ok(file) => (file, true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (
                OpenOptions::new().read(true).share_mode(0).custom_flags(0x00200000)
                    .open(&path).map_err(|_| "local profile registry unavailable")?, false),
            Err(_) => return Err("local profile registry unavailable".into()),
        };
        verify_registry_file(&file, &path)?;
        let profile = if is_new {
            let profile = Profile::new();
            let bytes = serde_json::to_vec(&profile).map_err(|_| "local profile registry invalid")?;
            file.write_all(&bytes).and_then(|_| file.sync_all()).map_err(|_| "local profile registry creation failed")?;
            profile
        } else {
            if file.metadata().map_err(|_| "local profile registry unavailable")?.len() > 4096 {
                return Err("local profile registry size limit".into());
            }
            let mut bytes = Vec::new();
            Read::by_ref(&mut file).take(4097).read_to_end(&mut bytes).map_err(|_| "local profile registry unreadable")?;
            if bytes.len() > 4096 { return Err("local profile registry size limit".into()); }
            serde_json::from_slice::<Profile>(&bytes).map_err(|_| "local profile registry invalid")?
        };
        profile.validate()?;
        let projects = Mutex::new(None);
        Ok(Self { profile, projects, created: is_new, _exclusive_file: Some(file),
            #[cfg(feature="encrypted-storage")] _production_authority: None })
    }
}

#[derive(Default)]
struct State {
    epoch: u64, window: Option<NativeWindow>, pending: Option<Uuid>,
    lease: Option<Lease>, until: Option<Instant>, cancellation: Arc<AtomicU64>,
    snapshot_delivery: Option<Uuid>,
    project: Option<String>,
}

/// Native work captures this before queueing. Transitions/expiry cancel it and
/// delivery must also pass `complete_operation` after any asynchronous wait.
#[derive(Clone)]
pub(crate) struct OperationTicket {
    window: NativeWindow, lease: Lease, purpose: Purpose,
    epoch: u64, cancellation: Arc<AtomicU64>, until: Instant,
    window_cancellation:u64,
}
impl OperationTicket {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancellation.load(Ordering::Acquire) != self.epoch
            || self.window.lifetime.load(Ordering::Acquire)!=self.window_cancellation
            || Instant::now() >= self.until
    }
}

/// Prototype native issuer; production access remains unavailable.
pub struct LocalIdentity {
    registry: Registry, host: Host, selected: crate::library::selection::SelectedFiles, state: Mutex<State>, candidate: bool,
    production: Option<Arc<crate::production_runtime::ApprovedProductionRuntime>>,
    // Separate mirror admits deny-only cancellation before waiting for a long
    // repository operation holding `state`; stale windows cannot cancel it.
    native_window: Mutex<Option<NativeWindow>>,
    native_cancellation: Arc<AtomicU64>,
    /// Serializes native invalidation with grant issuance. Never held while a
    /// native prompt is open; this defines which side wins a Yes/revocation race.
    approval_gate: Mutex<()>,
}
impl LocalIdentity {
    /// Do not create metadata, keys or a plaintext database on a failed open.
    pub fn open_production(_root: &Path) -> R<Self> {
        Err("local profile unavailable: encrypted storage and production window binding not ready".into())
    }

    /// Constructed only from the admitted native artifact/window capability;
    /// neither a filesystem path nor a renderer receipt can call this route.
    #[cfg(feature="encrypted-storage")]
    pub(crate) fn from_production(runtime: crate::production_runtime::ApprovedProductionRuntime) -> R<Self> {
        let runtime = Arc::new(runtime);
        runtime.revalidate()?;
        let authority = runtime.open_repository()?;
        let profile: Profile = serde_json::from_slice(&authority.profile_bytes())
            .map_err(|_| "native production identity invalid")?;
        profile.validate()?;
        if profile.binding().owner != authority.owner() || profile.project != authority.initial_project() {
            return Err("native production identity binding mismatch".into());
        }
        let host = Host::open_bound(Arc::clone(&authority))?;
        let projects = Projects::open(&host, &profile.project)?;
        host.auth.bind_production_caller(&runtime)?;
        host.lock_profile()?;
        let selected = crate::library::selection::SelectedFiles::from_production(&runtime)?;
        runtime.revalidate()?;
        Ok(Self {
            registry: Registry { profile, projects: Mutex::new(Some(projects)), created: false,
                _exclusive_file: None, _production_authority: Some(authority) },
            host, selected, state: Mutex::new(State::default()), candidate: false, production: Some(runtime), native_window: Mutex::new(None), native_cancellation: Arc::new(AtomicU64::new(0)), approval_gate: Mutex::new(()),
        })
    }

    fn require_runtime(&self) -> R<()> {
        if let Some(runtime) = &self.production {
            if let Err(error) = runtime.revalidate() {
                // Artifact expiry/tamper is terminal for issued rights too;
                // retaining an unlocked key until a UI refresh is insufficient.
                let _ = self.lock_host();
                if let Ok(mut state) = self.state.lock() { let _ = Self::advance(&mut state); }
                return Err(error);
            }
        }
        Ok(())
    }

    /// The native bootstrap supplies this isolated path, never the renderer.
    /// Metadata contains random identifiers only; storage cannot fall back to
    /// plaintext if SQLCipher/key initialization fails.
    pub fn open_isolated_candidate(root: &Path) -> R<Self> {
        if !cfg!(feature="encrypted-storage") {
            return Err("encrypted candidate backend unavailable".into());
        }
        Self::isolated_root(root)?;
        let registry = Registry::open(&root.join("identity"))?;
        let witness=root.join("encrypted-storage").join("witness.sqlite");
        crate::repository::safe(&witness)?;
        if !registry.created && !witness.try_exists().map_err(|_|"native freshness witness unverifiable")? {
            return Err("quarantine: missing native profile freshness witness".into());
        }
        let host = Host::open_encrypted_candidate(&root.join("encrypted-storage"), &registry.profile.binding().owner)?;
        *registry.projects.lock().map_err(|_| "native project registry unavailable")? = Some(Projects::open(&host, &registry.profile.project)?);
        if !host.is_encrypted_storage() { return Err("encrypted candidate backend required".into()); }
        host.auth.bind_native_caller(Caller { app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into() })?;
        host.lock_profile()?;
        let selected_root=root.join("selected-files");crate::repository::safe(&selected_root)?;fs::create_dir_all(&selected_root).map_err(|_|"synthetic selection root unavailable")?;
        let selected=crate::library::selection::SelectedFiles::isolated_synthetic(&selected_root)?;
        Ok(Self { registry, host, selected, state: Mutex::new(State::default()), candidate: true, production: None, native_window: Mutex::new(None), native_cancellation: Arc::new(AtomicU64::new(0)), approval_gate: Mutex::new(()) })
    }

    fn isolated_root(root: &Path) -> R<()> {
        // This name only selects the stricter native route; it is not proof.
        // Guest storage never falls back to the environment-based test route
        // when its live native boundary check fails.
        if root.components().any(|part| matches!(part, Component::Normal(name)
            if name.to_str().is_some_and(|s| s.eq_ignore_ascii_case("LU-Phase8B-Candidate")))) {
            crate::runtime_isolation::native_verified_profile_path(root)?;
            if root != crate::runtime_isolation::candidate_profile_root()? {
                return Err("exact native synthetic guest profile required".into());
            }
            return crate::repository::safe(root);
        }
        let base = PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").ok_or("isolated synthetic root required")?);
        if !base.is_absolute() || !base.ends_with("phase-8b-profile/data") || !root.is_absolute()
            || root == base || !root.starts_with(&base)
            || root.components().any(|v| matches!(v, Component::ParentDir | Component::CurDir)) {
            return Err("Phase 8B isolated synthetic profile required".into());
        }
        crate::repository::safe(&base)?;
        crate::repository::safe(root)
    }

    /// Only the isolated synthetic test build can construct the plaintext core.
    #[cfg(test)]
    pub(crate) fn open_synthetic(root: &Path) -> R<Self> {
        Self::isolated_root(root)?;
        let registry = Registry::open(&root.join("identity"))?;
        let host = Host::open(&root.join("synthetic-storage"))?;
        *registry.projects.lock().map_err(|_| "native project registry unavailable")? = Some(Projects::open(&host, &registry.profile.project)?);
        let selected_root=root.join("selected-files");crate::repository::safe(&selected_root)?;fs::create_dir_all(&selected_root).map_err(|_|"synthetic selection root unavailable")?;
        let selected=crate::library::selection::SelectedFiles::isolated_synthetic(&selected_root)?;
        Ok(Self { registry, host, selected, state: Mutex::new(State::default()), candidate: false, production: None, native_window: Mutex::new(None), native_cancellation: Arc::new(AtomicU64::new(0)), approval_gate: Mutex::new(()) })
    }

    #[cfg(test)]
    pub(crate) fn open_adapter_fixture(root: &Path) -> R<Self> {
        let mut identity = Self::open_synthetic(root)?;
        identity.host.auth.bind_native_caller(Caller { app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into() })?;
        identity.candidate = true;
        Ok(identity)
    }

    fn window(state: &State, window: &NativeWindow) -> R<()> {
        if state.window.as_ref() != Some(window) { return Err("native window session unavailable".into()); }
        Ok(())
    }
    fn advance(state: &mut State) -> R<()> {
        state.pending = None;
        state.snapshot_delivery = None;
        state.lease = None;
        state.until = None;
        state.epoch = state.epoch.checked_add(1).ok_or("local identity generation exhausted")?;
        state.cancellation.store(state.epoch, Ordering::Release);
        Ok(())
    }

    pub(crate) fn lock_host(&self) -> R<()> {
        self.selected.cancel_all();
        if self.host.is_encrypted_storage() { self.host.lock_profile() }
        else { self.host.auth.revoke(); Ok(()) }
    }

    /// Called by native window creation, not by a renderer-selected label.
    pub(crate) fn attach_native_window(&self, caller: Caller) -> R<NativeWindow> {
        self.require_runtime()?;
        let (app, window) = if self.production.is_some() { (PRODUCTION_APP, PRODUCTION_WINDOW) }
            else if self.candidate { (CANDIDATE_APP, CANDIDATE_WINDOW) } else { (APP, WINDOW) };
        if caller.app != app || caller.webview != window { return Err("untrusted native window".into()); }
        let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
        self.lock_host()?;
        Self::advance(&mut state)?;
        let window = NativeWindow { trace_window: crate::diagnostics::current_window(), caller, nonce: Uuid::new_v4(), lifetime:Arc::new(AtomicU64::new(0)),
            commit_gate:Arc::new(std::sync::RwLock::new(())) };
        self.native_cancellation.fetch_add(1, Ordering::AcqRel);
        *self.native_window.lock().map_err(|_| "native window cancellation unavailable")? = Some(window.clone());
        state.window = Some(window.clone());
        Ok(window)
    }

    /// All account/profile/scope/privacy transitions revoke; none issue rights.
    fn require_native_cancellation(&self, expected: u64) -> R<()> {
        if self.native_cancellation.load(Ordering::Acquire) != expected {
            return Err("native approval revoked".into());
        }
        Ok(())
    }
    fn bind_production_prompt(&self, lifetime: NativePromptLifetime) -> NativePromptLifetime {
        match &self.production {
            Some(runtime) => {
                let runtime=Arc::clone(runtime);
                lifetime.check_with(Arc::new(move || runtime.pending_prompt_alive()))
            }
            None => lifetime,
        }
    }
    fn cancel_native_window(&self, window: &NativeWindow, destroy: bool) -> R<()> {
        // Pending dialogs hold no commit gate. Final Yes and cancellation
        // compete for this short gate; the winner defines their ordering.
        if self.native_window.lock().map_err(|_|"native window cancellation unavailable")?.as_ref()!=Some(window) {
            return Err("native window session unavailable".into());
        }
        let _window_commit=window.commit_gate.write().map_err(|_|"native window commit gate unavailable")?;
        let _approval = self.approval_gate.lock().map_err(|_| "native approval lifecycle unavailable")?;
        let mut current = self.native_window.lock().map_err(|_| "native window cancellation unavailable")?;
        if current.as_ref() != Some(window) { return Err("native window session unavailable".into()); }
        window.lifetime.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|n.checked_add(1))
            .map_err(|_|"native window lifetime exhausted")?;
        // Authority revocation flips its independent cancellation epoch before
        // waiting for any in-flight commit's authority/state mutex.
        self.native_cancellation.fetch_add(1, Ordering::AcqRel);
        crate::diagnostics::Operation::new(0).for_window(window.trace_window).event(crate::diagnostics::Event::WindowRevoked);
        if destroy { *current = None; }
        drop(current);
        // revoke publishes its authority epoch before waiting for a storage
        // COMMIT guard. Snapshot/project I/O never retains the window gate.
        self.host.auth.revoke();
        Ok(())
    }
    pub(crate) fn revoke(&self, window: &NativeWindow) -> R<()> {
        self.cancel_native_window(window, false)?;
        let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
        Self::window(&state, window)?;
        self.lock_host()?;
        Self::advance(&mut state)
    }
    pub(crate) fn destroy_native_window(&self, window: &NativeWindow) -> R<()> {
        self.cancel_native_window(window, true)?;
        let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
        Self::window(&state, window)?;
        self.lock_host()?;
        state.window = None;
        Self::advance(&mut state)
    }

    pub(crate) fn begin_approval(&self, window: &NativeWindow, mode: IdentityMode, private: bool) -> R<ApprovalTicket> {
        self.require_runtime()?;
        let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
        Self::window(&state, window)?;
        self.lock_host()?;
        Self::advance(&mut state)?;
        if mode != IdentityMode::LocalDeviceOnly || private { return Err("identity mode or private persistence unsupported".into()); }
        let id = Uuid::new_v4();
        state.pending = Some(id);
        Ok(ApprovalTicket { id, window: window.clone(), epoch: state.epoch, cancellation: Arc::clone(&state.cancellation),
            window_cancellation:window.lifetime.load(Ordering::Acquire),
            authority_generation: self.host.auth.ticket()?, native_cancellation: self.native_cancellation.load(Ordering::Acquire) })
    }

    fn check_approval(state: &State, window: &NativeWindow, ticket: &ApprovalTicket) -> R<()> {
        Self::window(state, window)?;
        if &ticket.window != window || ticket.epoch != state.epoch || ticket.cancellation.load(Ordering::Acquire) != ticket.epoch
            || ticket.window.lifetime.load(Ordering::Acquire)!=ticket.window_cancellation
            || state.pending != Some(ticket.id) {
            return Err("native approval expired".into());
        }
        Ok(())
    }
    fn cancel_approval(&self, ticket: &ApprovalTicket) {
        if let Ok(mut state) = self.state.lock() {
            if state.pending == Some(ticket.id) && state.epoch == ticket.epoch {
                let _ = self.lock_host();
                let _ = Self::advance(&mut state);
            }
        }
    }

    /// Prompt and current-window callbacks are native adapters, never IPC input.
    pub(crate) fn finish_approval(&self, window: &NativeWindow, ticket: ApprovalTicket, ttl: Duration,
        prompt: impl FnOnce(&ApprovalDescription) -> R<bool>, current: impl Fn() -> R<NativeWindow>) -> R<Lease> {
        {
            let state = self.state.lock().map_err(|_| "local identity unavailable")?;
            Self::check_approval(&state, window, &ticket)?;
        }
        let (binding, state_cancellation) = { let state = self.state.lock().map_err(|_| "local identity unavailable")?;
            Self::check_approval(&state, window, &ticket)?; (self.binding(&state)?, Arc::clone(&state.cancellation)) };
        let description = ApprovalDescription {
            mode: "local-device-only", profile: self.registry.profile.profile.clone(), scope: binding.scope.clone(),
            purposes: "Manual memory and documents, graph review, index maintenance and requested local AI using the pinned Qwen2.5 Coder model. Completed questions, answers and citations are saved in this encrypted project. AI memory proposals require separate review.",
            prompt_lifetime: self.bind_production_prompt(NativePromptLifetime::generation(Arc::clone(&self.native_cancellation), ticket.native_cancellation)
                .also_generation(state_cancellation, ticket.epoch)
                .also_generation(Arc::clone(&window.lifetime),ticket.window_cancellation)),
        };
        match prompt(&description) {
            Ok(true) => (),
            _ => { self.cancel_approval(&ticket); return Err("native approval declined".into()); }
        }
        if current().as_ref() != Ok(window) {
            self.cancel_approval(&ticket);
            return Err("native window changed during approval".into());
        }
        if let Err(error)=description.prompt_lifetime.check() {
            self.cancel_approval(&ticket); return Err(error);
        }
        self.require_runtime()?;
        // Wait for prior I/O without retaining the short publication gate.
        // Otherwise a queued approval could prevent early cancellation of it.
        let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
        Self::check_approval(&state, window, &ticket)?;
        // A physical Yes is tentative. This gate serializes final authority
        // validation and grant issuance against native window invalidation.
        let _window_commit=window.commit_gate.write().map_err(|_|"native window commit gate unavailable")?;
        // Never call a UI/caller resolver under this gate: a resolver can
        // synchronously invalidate the window and acquire this same gate.
        if window.lifetime.load(Ordering::Acquire)!=ticket.window_cancellation {
            return Err("native window invalidated before grant issuance".into());
        }
        let _approval = self.approval_gate.lock().map_err(|_| "native approval lifecycle unavailable")?;
        self.require_native_cancellation(ticket.native_cancellation)?;
        if ticket.cancellation.load(Ordering::Acquire) != ticket.epoch {
            return Err("native approval context changed before grant issuance".into());
        }
        Self::check_approval(&state, window, &ticket)?;
        self.require_native_cancellation(ticket.native_cancellation)?;
        if let Err(error)=description.prompt_lifetime.check() {
            self.lock_host()?; let _=Self::advance(&mut state); return Err(error);
        }
        if self.host.auth.ticket()? != ticket.authority_generation { return Err("native approval expired".into()); }
        if self.host.is_encrypted_storage() { self.host.unlock_profile()?; }
        self.require_native_cancellation(ticket.native_cancellation)?;
        if ticket.cancellation.load(Ordering::Acquire) != ticket.epoch {
            self.lock_host()?; return Err("native approval context changed before grant issuance".into());
        }
        if let Err(error)=description.prompt_lifetime.check() {
            self.lock_host()?; let _=Self::advance(&mut state); return Err(error);
        }
        let authority_generation = self.host.auth.ticket()?;
        let until = Instant::now() + ttl.min(Duration::from_secs(900));
        let lease = match self.host.auth.approve(authority_generation, window.caller.clone(), binding, ttl) {
            Ok(lease) => lease,
            Err(error) => { self.lock_host()?; return Err(error); }
        };
        if let Err(error) = self.require_native_cancellation(ticket.native_cancellation) {
            let _ = self.lock_host();
            let _ = Self::advance(&mut state);
            return Err(error);
        }
        if let Err(error)=description.prompt_lifetime.check() {
            self.host.auth.revoke(); self.lock_host()?; let _=Self::advance(&mut state); return Err(error);
        }
        if window.lifetime.load(Ordering::Acquire)!=ticket.window_cancellation {
            self.host.auth.revoke(); self.lock_host()?; let _=Self::advance(&mut state);
            return Err("native window invalidated before grant publication".into());
        }
        state.pending = None;
        state.lease = Some(lease.clone());
        state.until = Some(until);
        Ok(lease)
    }

    pub(crate) fn begin_operation(&self, window: &NativeWindow, lease: &Lease, purpose: Purpose) -> R<OperationTicket> {
        self.require_runtime()?;
        let state = self.state.lock().map_err(|_| "local identity unavailable")?;
        Self::window(&state, window)?;
        let expected = self.binding(&state)?;
        self.host.auth.guard(&window.caller, lease, purpose, |binding| {
            if binding.owner != expected.owner || binding.scope != expected.scope || binding.private
                || binding.purposes != expected.purposes { return Err("local profile binding unavailable".into()); }
            Ok(())
        })?;
        let until = state.until.ok_or("native approval unavailable")?;
        let active = state.lease.as_ref().ok_or("native approval unavailable")?;
        if active.token != lease.token || active.generation != lease.generation || until <= Instant::now() {
            return Err("native approval unavailable".into());
        }
        Ok(OperationTicket { window: window.clone(), lease: lease.clone(), purpose,
            epoch: state.epoch, cancellation: state.cancellation.clone(), until,
            window_cancellation:window.lifetime.load(Ordering::Acquire) })
    }

    pub(crate) fn complete_operation<T>(&self, ticket: &OperationTicket, value: T) -> R<T> {
        self.require_runtime()?;
        if ticket.cancelled() { return Err("native operation cancelled".into()); }
        let state = self.state.lock().map_err(|_| "local identity unavailable")?;
        Self::window(&state, &ticket.window)?;
        if state.epoch != ticket.epoch { return Err("native operation cancelled".into()); }
        self.host.auth.guard(&ticket.window.caller, &ticket.lease, ticket.purpose, |_| Ok(value))
    }

    pub(crate) fn current_window(&self) -> R<NativeWindow> {
        // Deny-only revocation must not wait behind a project/snapshot that
        // holds identity state while doing I/O. This mirror contains only the
        // exact native window capability, never lease or repository data.
        self.native_window.lock().map_err(|_| "native window cancellation unavailable".to_owned())?.clone()
            .ok_or_else(|| "native window session unavailable".into())
    }

    pub(crate) fn current_lease(&self, window: &NativeWindow) -> R<Option<Lease>> {
        self.require_runtime()?;
        let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
        Self::window(&state, window)?;
        if state.until.is_some_and(|until| until <= Instant::now()) {
            self.lock_host()?;
            Self::advance(&mut state)?;
            return Ok(None);
        }
        Ok(state.lease.clone().filter(|lease| state.until.is_some_and(|until| until > Instant::now())
            && self.host.auth.guard(&window.caller, lease, Purpose::Read, |_| Ok(())).is_ok()))
    }

    pub(crate) fn scope(&self) -> Scope {
        self.state.lock().ok().and_then(|state| self.binding(&state).ok()).map(|b|b.scope)
            .unwrap_or_else(|| Scope { kind: "unavailable".into(), project: None, persona: None, room: None })
    }
    fn binding(&self, state: &State) -> R<Binding> {
        let project = self.registry.projects.lock().map_err(|_| "native project registry unavailable")?.as_ref().ok_or("native project registry unavailable")?.resolve(state.project.as_deref())?;
        let mut binding = self.registry.profile.binding(); binding.scope.project = Some(project); Ok(binding)
    }
    pub(crate) fn encrypted_backend(&self)->bool {self.host.is_encrypted_storage()}
    pub(crate) fn storage_locked(&self) -> bool { self.host.is_profile_locked() }

    pub(crate) fn snapshot_catalog(&self, window: &NativeWindow, lease: &Lease)
        -> R<Vec<crate::repository::SnapshotReceipt>> {
        self.access(window, lease, Purpose::Read, |host, caller| host.snapshot_catalog(caller, lease))
    }

    /// Snapshot authority is approved for one exact native action. Generic
    /// unlock remains CRUD/review only; the temporary grant never leaves here.
    /// The native adapter supplies both callbacks and cannot substitute JSON
    /// approval, an owner, a filesystem path, or a different restore target.
    pub(crate) fn execute_snapshot(&self, window: &NativeWindow, lease: &Lease, action: SnapshotAction,
        prompt: impl FnOnce(&SnapshotApprovalDescription) -> R<bool>,
        current: impl FnOnce() -> R<NativeWindow>) -> R<SnapshotResult> {
        if !(self.candidate || self.production.is_some()) || !self.host.is_encrypted_storage() {
            return Err("encrypted native snapshot adapter required".into());
        }
        let native_cancellation = self.native_cancellation.load(Ordering::Acquire);
        let ticket = self.begin_operation(window, lease, Purpose::Read)?;
        let nonce = Uuid::new_v4();
        let until = ticket.until.min(Instant::now() + Duration::from_secs(120));
        {
            let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
            Self::window(&state, window)?;
            if state.epoch != ticket.epoch || ticket.cancelled() || state.pending.is_some() {
                return Err("snapshot approval unavailable".into());
            }
            state.pending = Some(nonce);
        }
        let cancel = || {
            // Never cancel a newer session that superseded this dialog.
            if let Ok(mut state) = self.state.lock() {
                if state.epoch == ticket.epoch && state.pending == Some(nonce) {
                    let _ = self.lock_host();
                    let _ = Self::advance(&mut state);
                }
            }
        };
        if let SnapshotAction::Restore(id) = &action {
            if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                cancel(); return Err("invalid snapshot identifier".into());
            }
        }
        let expected = { let state = self.state.lock().map_err(|_| "local identity unavailable")?; self.binding(&state)? };
        let description = SnapshotApprovalDescription {
            profile: self.registry.profile.profile.clone(), scope: expected.scope.clone(), action: action.clone(),
            recovery_limit: "This encrypted snapshot stays in this isolated local profile. Recovery requires the matching DPAPI CurrentUser key and external freshness witness. It is not a portable or full-machine rollback backup. The profile locks after this action.",
            prompt_lifetime: self.bind_production_prompt(NativePromptLifetime::generation(Arc::clone(&self.native_cancellation), native_cancellation)
                .operation(&ticket, until)
                .also_generation(Arc::clone(&window.lifetime),ticket.window_cancellation)),
        };
        match prompt(&description) {
            Ok(true) => (),
            _ => { cancel(); return Err("native snapshot approval declined".into()); }
        }
        if current().as_ref() != Ok(window) {
            cancel(); return Err("native window changed during snapshot approval".into());
        }
        self.require_runtime()?;
        let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
        let window_commit=window.commit_gate.write().map_err(|_|"native window commit gate unavailable")?;
        if window.lifetime.load(Ordering::Acquire)!=ticket.window_cancellation {
            return Err("native snapshot window invalidated before commit".into());
        }
        let approval=self.approval_gate.lock().map_err(|_|"native approval lifecycle unavailable")?;
        Self::window(&state, window)?;
        if state.epoch != ticket.epoch || state.pending != Some(nonce) {
            return Err("native snapshot approval expired".into());
        }
        // Serialize the one action with native transitions. Pending ordinary
        // operations lose their old authority before this work starts and any
        // queued delivery is cancelled by the terminal generation advance.
        let outcome = (|| {
            if ticket.cancelled() || Instant::now() >= until
                || state.until.is_none_or(|expires| expires <= Instant::now())
                || state.lease.as_ref().is_none_or(|active| active.token != lease.token || active.generation != lease.generation) {
                return Err("native snapshot approval expired".into());
            }
            self.host.auth.guard(&window.caller, lease, Purpose::Read, |binding| {
                if binding.owner != expected.owner || binding.scope != expected.scope || binding.private
                    || binding.purposes != expected.purposes { return Err("local profile binding unavailable".into()); }
                Ok(())
            })?;
            let purpose = match &action { SnapshotAction::Create => Purpose::Backup, SnapshotAction::Restore(_) => Purpose::Restore };
            let mut binding = expected;
            binding.purposes = vec![purpose];
            self.host.auth.revoke();
            let ttl = until.checked_duration_since(Instant::now()).ok_or("native snapshot approval expired")?;
            let grant = self.host.auth.approve(self.host.auth.ticket()?, window.caller.clone(), binding, ttl)?;
            // An early native cancellation may precede this action's own
            // revoke/approve reset while waiting for identity state. That
            // independent nonce cannot be reseeded by a fresh purpose grant.
            if let Err(error) = self.require_native_cancellation(native_cancellation) {
                self.host.auth.revoke();
                return Err(error);
            }
            description.prompt_lifetime.check()?;
            // Only purpose-grant publication is serialized with pending Yes.
            // Active I/O must remain interruptible by Authority's early epoch
            // invalidation and its checks immediately before witness COMMIT.
            drop(approval);
            drop(window_commit);
            match action {
                SnapshotAction::Create => self.host.backup(&window.caller, &grant),
                SnapshotAction::Restore(id) => { self.host.restore(&window.caller, &grant, &id)?; Ok(id) }
            }
        })();
        // Evaluate both even when work or locking fails. No CRUD or snapshot
        // grant is restored after an error, a decline, or a completed action.
        let locked = self.lock_host();
        let advanced = Self::advance(&mut state);
        let id = outcome?;
        locked?; advanced?;
        let authority_generation = self.host.auth.ticket()?;
        state.snapshot_delivery = Some(nonce);
        Ok(SnapshotResult { id, window: window.clone(), nonce, epoch: state.epoch,
            cancellation: state.cancellation.clone(), until, authority_generation, native_cancellation })
    }

    /// Consume the immutable action result after a worker await. A later lock,
    /// unlock, window lifetime, approval, or result delivery invalidates it.
    pub(crate) fn complete_snapshot(&self, result: &SnapshotResult) -> R<String> {
        self.require_runtime()?;
        let mut state = self.state.lock().map_err(|_| "local identity unavailable")?;
        Self::window(&state, &result.window)?;
        self.require_native_cancellation(result.native_cancellation)?;
        if result.cancellation.load(Ordering::Acquire) != result.epoch || state.epoch != result.epoch
            || state.snapshot_delivery != Some(result.nonce) || Instant::now() >= result.until
            || state.lease.is_some() || state.until.is_some() || state.pending.is_some()
            || self.host.auth.ticket()? != result.authority_generation || !self.host.is_profile_locked() {
            return Err("native snapshot result expired".into());
        }
        state.snapshot_delivery = None;
        Ok(result.id.clone())
    }

    pub(crate) fn access<T>(&self, window: &NativeWindow, lease: &Lease, purpose: Purpose, operation: impl FnOnce(&Host, &Caller) -> R<T>) -> R<T> {
        let ticket = self.begin_operation(window, lease, purpose)?;
        let value = operation(&self.host, &window.caller)?;
        self.complete_operation(&ticket, value)
    }

    pub(crate) fn select_document(&self, window:&NativeWindow, lease:&Lease,
        picker:impl FnOnce()->R<Option<PathBuf>>, current:impl Fn()->R<NativeWindow>)->R<crate::library::selection::SelectionReceipt> {
        self.access(window,lease,Purpose::Library,|host,caller|self.selected.select_from_native(host,caller,lease,picker,||{
            let actual=current()?;if &actual!=window{return Err("native selection window changed".into());}Ok(actual.caller)
        }))
    }
    #[cfg(feature="pilot-ipc")]
    pub(crate) fn pick_document<Rt:tauri::Runtime>(&self, window:&tauri::WebviewWindow<Rt>)->R<Option<PathBuf>> {self.selected.pick_from_window(window)}
    pub(crate) fn import_document(&self,w:&NativeWindow,l:&Lease,id:&str,revision:u64)->R<String> {
        self.access(w,l,Purpose::Library,|h,c|h.library_import_selected(&self.selected,c,l,id,revision,1024,64))
    }
    pub(crate) fn documents(&self,w:&NativeWindow,l:&Lease)->R<serde_json::Value> {
        self.access(w,l,Purpose::Library,|h,c|match h.library_list(c,l) {
            Err(e) if e==crate::repository::EMPTY_PARTITION=>h.auth.guard(c,l,Purpose::Library,|binding|Ok(serde_json::json!({"scope":binding.scope,"documents":[],"bytes":"0"}))),value=>value
        })
    }
    pub(crate) fn document(&self,w:&NativeWindow,l:&Lease,id:&str,revision:u64)->R<serde_json::Value> {
        self.access(w,l,Purpose::Library,|h,c|h.library_detail(c,l,id,revision))
    }
    pub(crate) fn change_document(&self,w:&NativeWindow,l:&Lease,id:&str,revision:u64,action:crate::library::DocAction)->R<()> {
        self.access(w,l,Purpose::Library,|h,c|h.library_change(c,l,id,revision,action))
    }
    #[cfg(feature="pilot-ipc")]
    pub(crate) fn commit_chat<T>(&self,w:&NativeWindow,l:&Lease,work:impl FnOnce(&Host,&Caller)->R<T>)->R<T>{
        self.access(w,l,Purpose::Write,work)
    }
    pub(crate) fn protected_preview(&self,w:&NativeWindow,l:&Lease,q:&str)->R<Vec<serde_json::Value>> {
        self.access(w,l,Purpose::Read,|h,c|match h.protected_preview(c,l,q) {
            Ok(items) => {crate::protected_chat::check_sources(&items)?; Ok(items)},
            Err(e) if e==crate::repository::EMPTY_PARTITION=>Ok(Vec::new()), result=>result
        })
    }
    pub(crate) fn search_documents(&self,w:&NativeWindow,l:&Lease,query:&str)->R<Vec<serde_json::Value>> {
        self.access(w,l,Purpose::Library,|h,c|match h.library_search(c,l,query,None) {Err(e) if e==crate::repository::EMPTY_PARTITION=>Ok(Vec::new()),result=>result})
    }
    pub(crate) fn graph_nodes(&self,w:&NativeWindow,l:&Lease,query:&str)->R<serde_json::Value> {
        self.access(w,l,Purpose::Library,|h,c|match h.graph_search(c,l,query,None) {Err(e) if e==crate::repository::EMPTY_PARTITION=>Ok(serde_json::json!([])),result=>result})
    }
    pub(crate) fn graph_node(&self,w:&NativeWindow,l:&Lease,id:&str)->R<serde_json::Value> {
        self.access(w,l,Purpose::Library,|h,c|h.graph_node(c,l,id))
    }
    pub(crate) fn graph_walk(&self,w:&NativeWindow,l:&Lease,id:&str)->R<serde_json::Value> {
        self.access(w,l,Purpose::Library,|h,c|h.graph_walk(c,l,id,crate::library::Bounds::default(),None))
    }
    pub(crate) fn graph_change(&self,w:&NativeWindow,l:&Lease,action:crate::library::GraphAction)->R<String> {
        self.access(w,l,Purpose::Library,|h,c|h.graph_change(c,l,action))
    }
    #[cfg(test)]
    pub(crate) fn without_index_test_grant(&self,w:&NativeWindow,l:&Lease)->R<Lease> {
        self.begin_operation(w,l,Purpose::Read)?;let mut state=self.state.lock().map_err(|_|"test state unavailable")?;
        let mut binding=self.binding(&state)?;binding.purposes.retain(|p|*p!=Purpose::Index);self.host.auth.revoke();
        let lease=self.host.auth.approve(self.host.auth.ticket()?,w.caller.clone(),binding,Duration::from_secs(60))?;state.lease=Some(lease.clone());Ok(lease)
    }
    #[cfg(test)]
    pub(crate) fn library_grant_test(&self,w:&NativeWindow,l:&Lease)->bool {self.host.auth.guard(&w.caller,l,Purpose::Library,|_|Ok(())).is_ok()}
    pub(crate) fn maintenance(&self,w:&NativeWindow,l:&Lease)->R<serde_json::Value> {
        self.access(w,l,Purpose::Index,|h,c|h.library_tx(c,l,Purpose::Index,true,|db,context,_|{
            let started=Instant::now();let stop=||started.elapsed()>Duration::from_secs(2)||h.auth.guard(c,l,Purpose::Index,|_|Ok(())).is_err();
            db.interruptible(stop,||{
                db.script("DELETE FROM lexical; INSERT INTO lexical(rowid,title,content,tags,keywords) SELECT rowid,title,content,tags,keywords FROM memories WHERE status IN ('active','verified') AND sensitive=0;")?;
                db.rows("DELETE FROM lib_fts WHERE rowid IN(SELECT c.rowid FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc WHERE d.room=?)", &[context.id()])?;
                db.rows("INSERT INTO lib_fts(rowid,body,name,section,metadata) SELECT c.rowid,c.body,d.name,c.section,d.mime||' '||d.parser FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc WHERE d.room=? AND d.archived=0 AND d.revision=c.rev", &[context.id()])?;
                let count=|sql:&str,args:&[&str]|->R<u64>{db.scalar(sql,args)?.parse().map_err(|_|"native maintenance count unavailable".into())};
                Ok(serde_json::json!({"memories":count("SELECT count(*) FROM memories WHERE status IN('active','verified') AND sensitive=0",&[])?,
                    "documents":count("SELECT count(*) FROM lib_docs WHERE room=? AND archived=0",&[context.id()])?,
                    "chunks":count("SELECT count(*) FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc WHERE d.room=? AND d.archived=0 AND d.revision=c.rev",&[context.id()])?}))
            })
        }))
    }
    pub(crate) fn manage_list(&self, window: &NativeWindow, lease: &Lease) -> R<Vec<Record>> {
        self.access(window, lease, Purpose::Read, |host, caller| match host.transaction(caller, lease, Purpose::Read, false, |db, _| {
            let fields = crate::repository::FIELDS;
            db.rows(&format!("SELECT {fields} FROM memories WHERE sensitive=0 AND status IN('pending','conflict','active','verified') ORDER BY updated DESC,id LIMIT 50"), &[])?
                .iter().map(|row| crate::repository::parse(row)).collect()
        }) {
            Err(reason) if reason == crate::repository::EMPTY_PARTITION => Ok(Vec::new()),
            result => result,
        })
    }

    pub(crate) fn manage_get(&self, window: &NativeWindow, lease: &Lease, id: &str) -> R<Record> {
        self.access(window, lease, Purpose::Read, |host, caller| host.transaction(caller, lease, Purpose::Read, false, |db, _| {
            let record = crate::repository::row(db, id, false)?;
            if record.sensitive || !matches!(record.status.as_str(), "pending" | "conflict" | "active" | "verified") {
                return Err("record unavailable".into());
            }
            Ok(record)
        }))
    }

    pub(crate) fn manage_sources(&self, window: &NativeWindow, lease: &Lease, id: &str) -> R<(Record, Vec<Vec<String>>)> {
        self.access(window, lease, Purpose::Read, |host, caller| host.transaction(caller, lease, Purpose::Read, false, |db, _| {
            let record = crate::repository::row(db, id, false)?;
            if record.sensitive { return Err("record unavailable".into()); }
            let rows = db.rows("SELECT actor,evidence,revision,at FROM sources WHERE id=? ORDER BY revision,evidence LIMIT 32", &[id])?;
            Ok((record, rows))
        }))
    }

    pub(crate) fn manage_update(&self, window: &NativeWindow, lease: &Lease, entry: &Entry, revision: u64) -> R<u64> {
        self.access(window, lease, Purpose::Write, |host, caller| host.transaction(caller, lease, Purpose::Write, true, |db, _| {
            entry.validate()?;
            let current = crate::repository::check(db, &entry.id, revision)?;
            if current.sensitive || !matches!(current.status.as_str(), "pending" | "conflict" | "active" | "verified")
                || entry.kind != "user-fact" || entry.sensitive { return Err("manual edit unavailable".into()); }
            crate::repository::attach_markers(db, entry)?;
            db.rows("UPDATE memories SET title=?,content=?,kind='user-fact',status='pending',updated=?,revision=revision+1,fingerprint=? WHERE id=?",
                &[&entry.title, &entry.content, &crate::now().to_string(), &crate::sha(crate::normalized(&entry.content)?.as_bytes()), &entry.id])?;
            crate::repository::version(db, &entry.id, "explicit-user", &entry.evidence)?;
            Ok(revision + 1)
        }))
    }

    pub(crate) fn create(&self, window: &NativeWindow, lease: &Lease, entry: &Entry) -> R<String> {
        self.access(window, lease, Purpose::Write, |host, caller| host.create(caller, lease, entry))
    }
    pub(crate) fn get(&self, window: &NativeWindow, lease: &Lease, id: &str) -> R<Record> {
        self.access(window, lease, Purpose::Read, |host, caller| host.get(caller, lease, id))
    }
    pub(crate) fn search(&self, window: &NativeWindow, lease: &Lease, query: &str) -> R<Vec<Record>> {
        self.access(window, lease, Purpose::Read, |host, caller| host.search(caller, lease, query, 20))
    }
    pub(crate) fn update(&self, window: &NativeWindow, lease: &Lease, entry: &Entry, revision: u64) -> R<u64> {
        self.access(window, lease, Purpose::Write, |host, caller| host.update(caller, lease, entry, revision))
    }
    pub(crate) fn review(&self, window: &NativeWindow, lease: &Lease, id: &str, revision: u64, evidence: &str) -> R<u64> {
        self.access(window, lease, Purpose::Review, |host, caller| host.review(caller, lease, id, revision, evidence, "verified", None))
    }
    pub(crate) fn delete(&self, window: &NativeWindow, lease: &Lease, id: &str, revision: u64) -> R<()> {
        self.access(window, lease, Purpose::Delete, |host, caller| host.delete(caller, lease, id, revision))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> PathBuf {
        PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").expect("isolated Phase 8B root"))
            .join(format!("local-identity-{}", Uuid::new_v4()))
    }
    fn caller() -> Caller { Caller { app: APP.into(), webview: WINDOW.into() } }
    fn entry(id: &str) -> Entry {
        Entry { id: id.into(), title: "Synthetic local profile note".into(), content: "Synthetic manual local preference".into(),
            evidence: "explicit-user/source-1".into(), kind: "user-fact".into(), tags: vec![], keywords: vec![], confidence: 0.0,
            pinned: false, sensitive: false }
    }
    fn approved(identity: &LocalIdentity) -> (NativeWindow, Lease) {
        let window = identity.attach_native_window(caller()).unwrap();
        let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
        let lease = identity.finish_approval(&window, ticket, Duration::from_secs(900), |description| {
            assert_eq!(description.mode, "local-device-only");
            assert_eq!(description.profile, identity.registry.profile.profile);
            assert_eq!(description.scope, identity.registry.profile.binding().scope);
            assert!(description.purposes.contains("no automatic learning"));
            Ok(true)
        }, || Ok(window.clone())).unwrap();
        (window, lease)
    }

    #[test]
    fn local_identity_manual_review_reopen_and_tombstone_use_real_host() {
        let path = root();
        let identity = LocalIdentity::open_synthetic(&path).unwrap();
        let profile = identity.registry.profile.profile.clone();
        let (window, lease) = approved(&identity);
        identity.create(&window, &lease, &entry("manual")).unwrap();
        assert!(identity.get(&window, &lease, "manual").is_err());
        assert_eq!(identity.review(&window, &lease, "manual", 1, "explicit-user/review").unwrap(), 2);
        assert_eq!(identity.get(&window, &lease, "manual").unwrap().status, "verified");
        assert_eq!(identity.search(&window, &lease, "preference").unwrap().len(), 1);
        drop(identity);
        let reopened = LocalIdentity::open_synthetic(&path).unwrap();
        assert_eq!(reopened.registry.profile.profile, profile);
        assert!(reopened.get(&window, &lease, "manual").is_err());
        let (fresh_window, fresh_lease) = approved(&reopened);
        assert!(reopened.get(&fresh_window, &lease, "manual").is_err());
        assert_eq!(reopened.get(&fresh_window, &fresh_lease, "manual").unwrap().revision, 2);
        let mut next = entry("manual");
        next.content = "Changed synthetic manual local preference".into();
        assert_eq!(reopened.update(&fresh_window, &fresh_lease, &next, 2).unwrap(), 3);
        assert!(reopened.get(&fresh_window, &fresh_lease, "manual").is_err());
        assert_eq!(reopened.review(&fresh_window, &fresh_lease, "manual", 3, "explicit-user/review-again").unwrap(), 4);
        reopened.delete(&fresh_window, &fresh_lease, "manual", 4).unwrap();
        assert!(reopened.get(&fresh_window, &fresh_lease, "manual").is_err());
        assert!(reopened.create(&fresh_window, &fresh_lease, &next).is_err());
    }

    #[test]
    fn local_identity_production_and_outside_root_fail_before_io() {
        let path = root();
        assert!(LocalIdentity::open_production(&path).is_err());
        assert!(!path.exists());
        assert!(LocalIdentity::open_synthetic(Path::new("relative-profile")).is_err());
        assert!(LocalIdentity::open_synthetic(&path.join("..").join("escape")).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn local_identity_remote_private_unknown_caller_and_forged_grants_denied() {
        let identity = LocalIdentity::open_synthetic(&root()).unwrap();
        assert!(identity.attach_native_window(Caller { app: "foreign".into(), webview: WINDOW.into() }).is_err());
        assert!(identity.attach_native_window(Caller { app: APP.into(), webview: "other".into() }).is_err());
        let (window, lease) = approved(&identity);
        identity.create(&window, &lease, &entry("original")).unwrap();
        let forged = Lease { token: Uuid::new_v4().to_string(), generation: lease.generation };
        assert!(identity.get(&window, &forged, "original").is_err());
        let wrong_generation = Lease { token: lease.token.clone(), generation: lease.generation + 1 };
        assert!(identity.get(&window, &wrong_generation, "original").is_err());
        assert!(identity.host.auth.guard(&window.caller, &lease, Purpose::Context, |_| Ok(())).is_err());
        assert!(identity.begin_approval(&window, IdentityMode::RemoteAccount, false).is_err());
        assert!(identity.get(&window, &lease, "original").is_err());
        assert!(identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, true).is_err());
    }

    #[test]
    fn local_identity_decline_stale_ticket_and_window_change_never_issue() {
        let identity = LocalIdentity::open_synthetic(&root()).unwrap();
        let window = identity.attach_native_window(caller()).unwrap();
        let old = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
        let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
        assert!(identity.finish_approval(&window, old, Duration::from_secs(30), |_| panic!("stale prompt"), || Ok(window.clone())).is_err());
        assert!(identity.finish_approval(&window, ticket.clone(), Duration::from_secs(30), |_| Ok(false), || Ok(window.clone())).is_err());
        assert!(identity.finish_approval(&window, ticket, Duration::from_secs(30), |_| panic!("declined approval reused"), || Ok(window.clone())).is_err());
        let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
        assert!(identity.finish_approval(&window, ticket, Duration::from_secs(30), |_| Ok(true), || {
            Ok(NativeWindow { trace_window: 0, caller: caller(), nonce: Uuid::new_v4(), lifetime:Arc::new(AtomicU64::new(0)), commit_gate:Arc::new(std::sync::RwLock::new(())) })
        }).is_err());
        let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
        assert!(identity.finish_approval(&window, ticket, Duration::from_secs(30), |_| {
            identity.revoke(&window)?; Ok(true)
        }, || Ok(window.clone())).is_err());
    }

    #[test]
    fn local_identity_same_label_new_lifetime_rotation_expiry_and_revoke() {
        let identity = LocalIdentity::open_synthetic(&root()).unwrap();
        let (window, lease) = approved(&identity);
        identity.create(&window, &lease, &entry("lifetime")).unwrap();
        identity.review(&window, &lease, "lifetime", 1, "explicit-user/review").unwrap();
        identity.destroy_native_window(&window).unwrap();
        let replacement = identity.attach_native_window(caller()).unwrap();
        assert_ne!(window.nonce, replacement.nonce);
        assert!(identity.get(&window, &lease, "lifetime").is_err());
        assert!(identity.get(&replacement, &lease, "lifetime").is_err());
        let ticket = identity.begin_approval(&replacement, IdentityMode::LocalDeviceOnly, false).unwrap();
        let expired = identity.finish_approval(&replacement, ticket, Duration::ZERO, |_| Ok(true), || Ok(replacement.clone())).unwrap();
        assert!(identity.get(&replacement, &expired, "lifetime").is_err());
        assert!(identity.get(&replacement, &expired, "lifetime").is_err());
        let ticket = identity.begin_approval(&replacement, IdentityMode::LocalDeviceOnly, false).unwrap();
        let renewed = identity.finish_approval(&replacement, ticket, Duration::from_secs(30), |_| Ok(true), || Ok(replacement.clone())).unwrap();
        assert_eq!(identity.get(&replacement, &renewed, "lifetime").unwrap().id, "lifetime");
        identity.revoke(&replacement).unwrap();
        assert!(identity.get(&replacement, &renewed, "lifetime").is_err());
        assert!(identity.host.get(&replacement.caller, &renewed, "lifetime").is_err());
    }

    #[test]
    fn local_identity_owner_scope_and_purpose_binding_rechecked_at_real_host() {
        let identity = LocalIdentity::open_synthetic(&root()).unwrap();
        let (window, lease) = approved(&identity);
        identity.create(&window, &lease, &entry("binding")).unwrap();
        identity.review(&window, &lease, "binding", 1, "explicit-user/review").unwrap();
        for alteration in 0..3 {
            let mut binding = identity.registry.profile.binding();
            match alteration {
                0 => binding.owner = format!("local-profile/{}", Uuid::new_v4()),
                1 => binding.scope.project = Some(Uuid::new_v4().to_string()),
                _ => binding.purposes.push(Purpose::Context),
            }
            let forged = identity.host.auth.approve(identity.host.auth.ticket().unwrap(), caller(), binding, Duration::from_secs(30)).unwrap();
            assert!(identity.get(&window, &forged, "binding").is_err());
        }
        let second = LocalIdentity::open_synthetic(&root()).unwrap();
        let (other_window, other_lease) = approved(&second);
        assert_ne!(identity.registry.profile.profile, second.registry.profile.profile);
        assert!(second.get(&other_window, &lease, "binding").is_err());
        assert!(second.get(&other_window, &other_lease, "binding").is_err());
    }

    #[test]
    fn local_identity_registry_exclusive_corrupt_and_linked_fail_closed() {
        let path = root();
        let identity = LocalIdentity::open_synthetic(&path).unwrap();
        assert!(LocalIdentity::open_synthetic(&path).is_err());
        drop(identity);
        let registry = path.join("identity/local-profile.json");
        fs::write(&registry, b"{\"version\":1,\"mode\":\"account\"}").unwrap();
        let corrupt = fs::read(&registry).unwrap();
        assert!(LocalIdentity::open_synthetic(&path).is_err());
        assert_eq!(fs::read(&registry).unwrap(), corrupt);
        let linked = root();
        drop(LocalIdentity::open_synthetic(&linked).unwrap());
        fs::hard_link(linked.join("identity/local-profile.json"), linked.join("registry-alias.json")).unwrap();
        assert!(LocalIdentity::open_synthetic(&linked).is_err());
    }

    #[cfg(feature="encrypted-storage")]
    fn candidate_approval(identity: &LocalIdentity, window: &NativeWindow) -> Lease {
        let ticket = identity.begin_approval(window, IdentityMode::LocalDeviceOnly, false).unwrap();
        identity.finish_approval(window, ticket, Duration::from_secs(120), |_| Ok(true), || Ok(window.clone())).unwrap()
    }

    #[cfg(feature="encrypted-storage")]
    fn snapshot_fixture() -> (PathBuf, LocalIdentity, NativeWindow, Lease) {
        let path = root();
        let identity = LocalIdentity::open_isolated_candidate(&path).unwrap();
        let window = identity.attach_native_window(Caller { app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into() }).unwrap();
        let lease = candidate_approval(&identity, &window);
        (path, identity, window, lease)
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn native_snapshot_step_up_never_widens_generic_lease_and_delivery_is_one_use() {
        let (_path, identity, window, lease) = snapshot_fixture();
        identity.create(&window, &lease, &entry("snapshot-note")).unwrap();
        assert!(identity.host.backup(&window.caller, &lease).is_err());
        assert!(identity.host.restore(&window.caller, &lease, &"0".repeat(32)).is_err());
        assert!(identity.snapshot_catalog(&window, &lease).unwrap().is_empty());
        let pending = identity.begin_operation(&window, &lease, Purpose::Read).unwrap();
        let result = identity.execute_snapshot(&window, &lease, SnapshotAction::Create, |description| {
            assert_eq!(description.profile, identity.registry.profile.profile);
            assert_eq!(description.scope, identity.scope());
            assert_eq!(description.action, SnapshotAction::Create);
            assert!(description.recovery_limit.contains("DPAPI CurrentUser"));
            assert!(description.recovery_limit.contains("external freshness witness"));
            Ok(true)
        }, || Ok(window.clone())).unwrap();
        assert!(identity.storage_locked());
        assert!(pending.cancelled());
        assert!(identity.complete_operation(&pending, "stale protected content").is_err());
        assert!(identity.current_lease(&window).unwrap().is_none());
        assert!(identity.manage_list(&window, &lease).is_err());
        let id = identity.complete_snapshot(&result).unwrap();
        assert_eq!(id.len(), 32);
        assert!(identity.complete_snapshot(&result).is_err());
        let fresh = candidate_approval(&identity, &window);
        let catalog = identity.snapshot_catalog(&window, &fresh).unwrap();
        assert_eq!(catalog.len(), 1); assert_eq!(catalog[0].id, id); assert!(catalog[0].fresh);
        assert!(identity.host.backup(&window.caller, &fresh).is_err());
        assert!(identity.host.restore(&window.caller, &fresh, &id).is_err());
        assert_eq!(identity.registry.profile.binding().purposes,
            vec![Purpose::Read, Purpose::Write, Purpose::Delete, Purpose::Review, Purpose::Library, Purpose::Index]);
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn native_snapshot_approved_restore_stale_deletion_and_current_user_reopen() {
        let (path, identity, window, lease) = snapshot_fixture();
        identity.create(&window, &lease, &entry("snapshot-deleted")).unwrap();
        identity.review(&window, &lease, "snapshot-deleted", 1, "explicit-user/review").unwrap();
        let created = identity.execute_snapshot(&window, &lease, SnapshotAction::Create,
            |_| Ok(true), || Ok(window.clone())).unwrap();
        let id = identity.complete_snapshot(&created).unwrap();
        let read = candidate_approval(&identity, &window);
        let restored = identity.execute_snapshot(&window, &read, SnapshotAction::Restore(id.clone()), |description| {
            assert_eq!(description.action, SnapshotAction::Restore(id.clone())); Ok(true)
        }, || Ok(window.clone())).unwrap();
        assert_eq!(identity.complete_snapshot(&restored).unwrap(), id);
        assert!(identity.storage_locked());
        let read = candidate_approval(&identity, &window);
        assert_eq!(identity.get(&window, &read, "snapshot-deleted").unwrap().status, "verified");
        identity.delete(&window, &read, "snapshot-deleted", 2).unwrap();
        assert!(!identity.snapshot_catalog(&window, &read).unwrap()[0].fresh);
        assert!(identity.execute_snapshot(&window, &read, SnapshotAction::Restore(id.clone()),
            |_| Ok(true), || Ok(window.clone())).is_err());
        assert!(identity.storage_locked()); drop(identity);
        let reopened = LocalIdentity::open_isolated_candidate(&path).unwrap();
        assert!(reopened.storage_locked());
        let current = reopened.attach_native_window(Caller { app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into() }).unwrap();
        let fresh = candidate_approval(&reopened, &current);
        assert!(reopened.get(&current, &fresh, "snapshot-deleted").is_err());
        assert!(!reopened.snapshot_catalog(&current, &fresh).unwrap()[0].fresh);
        assert!(reopened.execute_snapshot(&current, &fresh, SnapshotAction::Restore(id),
            |_| Ok(true), || Ok(current.clone())).is_err());
        assert!(reopened.storage_locked());
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn native_snapshot_decline_callback_error_window_change_revocation_and_expiry_fail_closed() {
        let (path, identity, window, mut lease) = snapshot_fixture();
        identity.create(&window, &lease, &entry("snapshot-negative")).unwrap();
        for case in 0..6 {
            if case > 0 { lease = candidate_approval(&identity, &window); }
            let result = identity.execute_snapshot(&window, &lease, SnapshotAction::Create, |_| {
                match case {
                    0 => Ok(false),
                    1 => Err("native approval adapter failed".into()),
                    2 => { identity.revoke(&window)?; Ok(true) },
                    3 => { identity.state.lock().unwrap().until = Some(Instant::now()); Ok(true) },
                    _ => Ok(true),
                }
            }, || match case {
                4 => Ok(NativeWindow { trace_window: 0, caller: window.caller.clone(), nonce: Uuid::new_v4(), lifetime:Arc::new(AtomicU64::new(0)), commit_gate:Arc::new(std::sync::RwLock::new(())) }),
                5 => Err("native window unavailable".into()),
                _ => Ok(window.clone()),
            });
            assert!(result.is_err(), "negative snapshot case {case}");
            assert!(identity.storage_locked(), "profile not locked for case {case}");
            assert!(identity.begin_operation(&window, &lease, Purpose::Read).is_err());
        }
        assert_eq!(fs::read_dir(path.join("encrypted-storage/snapshots")).unwrap().count(), 0);
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn native_snapshot_result_cannot_cross_lock_reapproval_or_replacement_window() {
        for transition in 0..3 {
            let (_path, identity, window, lease) = snapshot_fixture();
            identity.create(&window, &lease, &entry("snapshot-delivery")).unwrap();
            let result = identity.execute_snapshot(&window, &lease, SnapshotAction::Create,
                |_| Ok(true), || Ok(window.clone())).unwrap();
            match transition {
                0 => identity.revoke(&window).unwrap(),
                1 => {
                    let current = candidate_approval(&identity, &window);
                    assert!(identity.complete_snapshot(&result).is_err());
                    assert!(identity.begin_operation(&window, &current, Purpose::Read).is_ok());
                },
                _ => {
                    let replacement = identity.attach_native_window(window.caller.clone()).unwrap();
                    assert_ne!(replacement.nonce, window.nonce);
                },
            }
            assert!(identity.complete_snapshot(&result).is_err());
        }
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn native_snapshot_forged_missing_expired_and_plaintext_access_never_prompt() {
        let plain = LocalIdentity::open_synthetic(&root()).unwrap();
        let (plain_window, plain_lease) = approved(&plain);
        assert!(plain.execute_snapshot(&plain_window, &plain_lease, SnapshotAction::Create,
            |_| panic!("plaintext approval invoked"), || panic!("plaintext window callback invoked")).is_err());
        let (_path, identity, window, lease) = snapshot_fixture();
        for forged in [Lease { token: Uuid::new_v4().to_string(), generation: lease.generation },
                       Lease { token: lease.token.clone(), generation: lease.generation + 1 }] {
            assert!(identity.execute_snapshot(&window, &forged, SnapshotAction::Create,
                |_| panic!("forged approval invoked"), || panic!("forged window callback invoked")).is_err());
        }
        let ticket = identity.begin_approval(&window, IdentityMode::LocalDeviceOnly, false).unwrap();
        let expired = identity.finish_approval(&window, ticket, Duration::ZERO, |_| Ok(true), || Ok(window.clone())).unwrap();
        assert!(identity.execute_snapshot(&window, &expired, SnapshotAction::Create,
            |_| panic!("expired approval invoked"), || panic!("expired window callback invoked")).is_err());
        identity.revoke(&window).unwrap();
        assert!(identity.execute_snapshot(&window, &lease, SnapshotAction::Create,
            |_| panic!("locked approval invoked"), || panic!("locked window callback invoked")).is_err());
        let fresh = candidate_approval(&identity, &window);
        assert!(identity.execute_snapshot(&window, &fresh, SnapshotAction::Restore("../foreign.sqlite".into()),
            |_| panic!("path-like snapshot approval invoked"), || panic!("invalid snapshot window callback invoked")).is_err());
        assert!(identity.storage_locked());
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn native_snapshot_old_dialog_cannot_cancel_or_authorize_a_newer_session() {
        for approved_old in [false, true] {
            let (_path, identity, window, old) = snapshot_fixture();
            let mut newer = None;
            assert!(identity.execute_snapshot(&window, &old, SnapshotAction::Create, |_| {
                newer = Some(candidate_approval(&identity, &window)); Ok(approved_old)
            }, || Ok(window.clone())).is_err());
            let newer = newer.unwrap();
            assert!(!identity.storage_locked());
            assert!(identity.begin_operation(&window, &newer, Purpose::Read).is_ok());
            assert!(identity.begin_operation(&window, &old, Purpose::Read).is_err());
            assert!(identity.host.backup(&window.caller, &newer).is_err());
            assert!(identity.snapshot_catalog(&window, &newer).unwrap().is_empty());
        }
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn native_revocation_cancels_before_identity_lock_and_survives_grant_reseeding() {
        let (_path, identity, window, _lease) = snapshot_fixture();
        let identity = Arc::new(identity);
        let held = identity.state.lock().unwrap();
        let expected = identity.native_cancellation.load(Ordering::Acquire);
        let mut foreign = window.clone(); foreign.nonce = Uuid::new_v4();
        assert!(identity.cancel_native_window(&foreign, false).is_err());
        assert_eq!(identity.native_cancellation.load(Ordering::Acquire), expected);
        let worker = Arc::clone(&identity); let old = window.clone();
        let revoking = std::thread::spawn(move || worker.revoke(&old));
        let deadline = Instant::now() + Duration::from_secs(2);
        while identity.native_cancellation.load(Ordering::Acquire) == expected {
            assert!(Instant::now() < deadline, "native revocation waited for identity state");
            std::thread::sleep(Duration::from_millis(1));
        }
        // The caller resolver can still reach the exact deny-only window
        // capability while the repository transition retains identity state.
        assert_eq!(identity.current_window().unwrap(), window);
        // Reproduce the one-action reset after the early revocation but before
        // the transition releases state. A fresh purpose grant cannot erase
        // the native cancellation that happened while state was held.
        identity.host.unlock_profile().unwrap();
        let grant = identity.host.auth.approve(identity.host.auth.ticket().unwrap(), window.caller.clone(),
            identity.registry.profile.binding(), Duration::from_secs(30)).unwrap();
        identity.host.auth.guard(&window.caller, &grant, Purpose::Read, |_| Ok(())).unwrap();
        assert!(identity.require_native_cancellation(expected).is_err());
        drop(held);
        revoking.join().unwrap().unwrap();
        assert!(identity.storage_locked());
        assert!(identity.host.auth.guard(&window.caller, &grant, Purpose::Read, |_| Ok(())).is_err());
    }

    #[cfg(feature="encrypted-storage")]
    #[test]
    fn native_snapshot_catalog_rechecks_native_owner_scope_and_other_profile_separation() {
        let (_path, identity, window, lease) = snapshot_fixture();
        identity.create(&window, &lease, &entry("catalog-owner")).unwrap();
        let result = identity.execute_snapshot(&window, &lease, SnapshotAction::Create,
            |_| Ok(true), || Ok(window.clone())).unwrap();
        let id = identity.complete_snapshot(&result).unwrap();
        for change_owner in [true, false] {
            let current = candidate_approval(&identity, &window);
            assert_eq!(identity.snapshot_catalog(&window, &current).unwrap()[0].id, id);
            let mut binding = identity.registry.profile.binding();
            if change_owner { binding.owner = format!("local-profile/{}", Uuid::new_v4()); }
            else { binding.scope.project = Some(Uuid::new_v4().to_string()); }
            let forged = identity.host.auth.approve(identity.host.auth.ticket().unwrap(),
                window.caller.clone(), binding, Duration::from_secs(30)).unwrap();
            assert!(identity.snapshot_catalog(&window, &forged).is_err());
            if change_owner { assert!(identity.host.snapshot_catalog(&window.caller, &forged).is_err()); }
        }
        let (_other_path, other, other_window, other_lease) = snapshot_fixture();
        assert!(other.snapshot_catalog(&other_window, &other_lease).unwrap().is_empty());
        assert!(other.snapshot_catalog(&other_window, &lease).is_err());
        assert!(other.execute_snapshot(&other_window, &other_lease, SnapshotAction::Restore(id),
            |_| Ok(true), || Ok(other_window.clone())).is_err());
        assert!(other.storage_locked());
    }
}

#[cfg(all(test,feature="encrypted-storage"))]
#[path="local_identity/closure_tests.rs"]
mod closure_tests;

#[cfg(all(test, feature="encrypted-storage"))]
#[path="local_identity/prompt_race_tests.rs"]
mod prompt_race_tests;
