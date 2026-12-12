//! Actual Tauri adapter for the isolated encrypted Manual-first candidate.
//! The default plugin is closed and performs no storage/credential I/O.
use crate::{local_identity::{LocalIdentity, NativeWindow, SnapshotAction, SnapshotApprovalDescription, CANDIDATE_APP, CANDIDATE_WINDOW, PRODUCTION_APP, PRODUCTION_WINDOW}, sql::R, Caller, Entry, Lease, Purpose, Record};
use crate::diagnostics::{Event, Operation};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}}, time::Duration};
use tauri::{Emitter, Manager, Runtime, State, WebviewWindow};

const INVALIDATED: &str = "second-brain://invalidated";
const TTL: Duration = Duration::from_secs(900);

#[derive(Clone, Serialize)]
#[serde(rename_all="camelCase")]
pub struct ScopeDisplay { project: String, label: &'static str }
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct Capabilities { manual_crud: bool, review: bool, lexical_search: bool, semantic_search: bool, documents: bool, graph: bool, protected_inference: bool, protected_network_blocked: bool }
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct Status {
    available: bool, locked: bool, reason: &'static str, identity_mode: &'static str, profile: &'static str,
    scope: Option<ScopeDisplay>, capabilities: Capabilities, generation: Option<u64>,
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct UnlockResult { lease: Lease, scope: ScopeDisplay, expires_in_ms: u64 }
#[derive(Serialize)]
pub struct SnapshotReply { id: String, locked: bool }
#[derive(Serialize)]
pub struct SnapshotSummary { id: String, head: String, fresh: bool }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyRequest {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseRequest { lease: Lease }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdRequest { lease: Lease, id: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionRequest { lease: Lease, id: String, revision: u64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest { lease: Lease, query: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InferenceRequest { lease: Lease, query: String, question: String, model: String, conversation: Option<String>, parent: Option<String>, #[serde(default)] consolidate: bool }
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all="camelCase")]
pub struct ChatSource { conversation_id: String, message_id: String, revision: u64, digest: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRequest { lease: Lease, title: String, content: String, source: Option<ChatSource> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRequest { lease: Lease, id: String, revision: u64, title: String, content: String }
#[derive(Serialize)]
pub struct SourceEvidence { actor: String, evidence: String, revision: u64, at: u64 }
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct UserSuppliedSource {
    conversation_id: String, message_id: String, revision: u64, digest: String, trust: &'static str,
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct Sources { id: String, revision: u64, evidence: Vec<SourceEvidence>, #[serde(skip_serializing_if="Option::is_none")] chat_source: Option<UserSuppliedSource> }

struct BoundWindow { native: NativeWindow, handle: isize }
struct ProductionInstance { backend: Arc<LocalIdentity>, browser: crate::production_runtime::LiveProductionBrowser }
pub struct CandidateState {
    backend: Option<Arc<LocalIdentity>>, window: Mutex<Option<BoundWindow>>, pending: AtomicUsize,
    production: Mutex<Option<ProductionInstance>>,
    draft: Mutex<Option<serde_json::Value>>,
    sources: Arc<SourceChanges>,
    // MockRuntime has no native browser. This control exists only in tests;
    // deployed code always calls the live native browser gate below.
    #[cfg(test)]
    browser_ready: std::sync::atomic::AtomicBool,
}
impl CandidateState {
    fn new(backend: Option<LocalIdentity>) -> Self {
        Self { backend: backend.map(Arc::new), window: Mutex::new(None), pending: AtomicUsize::new(0), production: Mutex::new(None), draft: Mutex::new(None), sources: Default::default(),
            #[cfg(test)] browser_ready: std::sync::atomic::AtomicBool::new(true) }
    }
    fn backend(&self) -> R<Arc<LocalIdentity>> {
        if let Some(backend) = &self.backend { return Ok(Arc::clone(backend)); }
        self.production.lock().map_err(|_| "native production state unavailable")?.as_ref()
            .map(|instance| Arc::clone(&instance.backend)).ok_or_else(|| "encrypted native backend unavailable".into())
    }
    fn is_production(&self) -> bool { self.production.lock().map(|instance| instance.is_some()).unwrap_or(false) }
    fn register(&self, caller: Caller, handle: isize) -> R<NativeWindow> {
        let backend = self.backend()?;
        let native = backend.attach_native_window(caller)?;
        *self.window.lock().map_err(|_| "native window registry unavailable")? = Some(BoundWindow { native: native.clone(), handle });
        Ok(native)
    }
    fn resolve_registered<Rt: Runtime>(&self, window: &WebviewWindow<Rt>) -> R<(Arc<LocalIdentity>, NativeWindow)> {
        trusted_caller(window)?;
        let backend = self.backend()?;
        let handle = window.hwnd().map_err(|_| "native window handle unavailable")?.0 as isize;
        let bound = self.window.lock().map_err(|_| "native window registry unavailable")?;
        let current = bound.as_ref().ok_or("native window not registered")?;
        if current.handle != handle || backend.current_window()? != current.native {
            return Err("native window lifetime changed".into());
        }
        Ok((backend, current.native.clone()))
    }
    fn require_browser_boundary(&self) -> R<()> {
        let production = self.production.lock().map_err(|_| "native production state unavailable")?
            .as_ref().map(|instance| Arc::clone(&instance.browser));
        if let Some(check) = production { return check(); }
        #[cfg(not(test))]
        { crate::runtime_isolation::require_browser_ready() }
        #[cfg(test)]
        { if self.browser_ready.load(Ordering::Acquire) { Ok(()) }
          else { Err("synthetic native browser boundary unavailable".into()) } }
    }
    fn resolve<Rt: Runtime>(&self, window: &WebviewWindow<Rt>) -> R<(Arc<LocalIdentity>, NativeWindow)> {
        let (backend, native) = self.resolve_registered(window)?;
        // Revocation is not authority: a lost boundary must close the key and
        // consume existing grants, so recovery cannot revive an old token.
        // Every protected operation still requires the live native gate.
        if let Err(error) = self.require_browser_boundary() {
            self.invalidate(Some(&native), false)?;
            let _ = window.emit(INVALIDATED, ());
            return Err(error);
        }
        Ok((backend, native))
    }
    fn invalidate(&self, expected: Option<&NativeWindow>, destroy: bool) -> R<()> {
        let backend = self.backend()?;
        let mut bound = self.window.lock().map_err(|_| "native window registry unavailable")?;
        let current = bound.as_ref().ok_or("native window unavailable")?;
        if expected.is_some_and(|expected| expected != &current.native) { return Err("stale window invalidation".into()); }
        *self.draft.lock().map_err(|_| "native draft state unavailable")? = None;
        if destroy { backend.destroy_native_window(&current.native)?; *bound = None; }
        else { backend.revoke(&current.native)?; }
        Ok(())
    }
}

fn trusted_caller<Rt: Runtime>(window: &WebviewWindow<Rt>) -> R<Caller> {
    let app = &window.config().identifier;
    let source = window.url().map_err(|_| "native caller unavailable")?;
    let candidate = app == CANDIDATE_APP && window.label() == CANDIDATE_WINDOW;
    let production = app == PRODUCTION_APP && window.label() == PRODUCTION_WINDOW
        && source.path() == "/second-brain.html" && source.query().is_none() && source.fragment().is_none();
    if !(candidate || production) || !crate::ipc::local_url(&source) {
        return Err("isolated native candidate window required".into());
    }
    Ok(Caller { app: app.clone(), webview: window.label().into() })
}
fn scope(identity: &LocalIdentity) -> R<ScopeDisplay> {
    Ok(ScopeDisplay { project: identity.scope().project.ok_or("native project unavailable")?, label: "Local Second Brain" })
}
fn unavailable(reason: &'static str) -> Status {
    Status { available: false, locked: true, reason, identity_mode: "local-device-only", profile: "manual-first-c", scope: None,
        capabilities: Capabilities { manual_crud: false, review: false, lexical_search: false, semantic_search: false, documents: false, graph: false, protected_inference: false, protected_network_blocked:false }, generation: None }
}
/// One-shot untrusted chat input, consumed only by the admitted native page.
/// This does not read the repository and cannot issue a lease or provenance.
#[tauri::command]
pub fn second_brain_draft<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>) -> R<Option<serde_json::Value>> {
    let (_, native) = state.resolve(&window)?;
    let draft = state.draft.lock().map_err(|_| "native draft state unavailable")?.take();
    let (_, current) = state.resolve(&window)?;
    if native != current { return Err("native draft lifetime changed".into()); }
    Ok(draft)
}

#[tauri::command]
pub fn second_brain_status<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>) -> Status {
    if state.backend().is_err() { return unavailable("encrypted-native-storage-unavailable"); }
    let Ok((backend, native)) = state.resolve(&window) else { return unavailable("isolated-native-window-or-browser-boundary-unverified"); };
    let active = backend.current_lease(&native).ok().flatten();
    Status { available: true, locked: active.is_none(), reason: if active.is_none() { "explicit-native-approval-required" } else { "local-encrypted-candidate" },
        identity_mode: "local-device-only", profile: "manual-first-c", scope: active.as_ref().and_then(|_| scope(&backend).ok()),
        capabilities: Capabilities { manual_crud: true, review: true, lexical_search: true, semantic_search: false, documents: backend.encrypted_backend(), graph: backend.encrypted_backend(), protected_inference: state.is_production(),
            protected_network_blocked: state.is_production() && crate::production_runtime::inference::require_network_filter().is_err() },
        generation: active.map(|lease| lease.generation) }
}

fn native_prompt<Rt: Runtime>(window: &WebviewWindow<Rt>, description: &crate::local_identity::ApprovalDescription,
    alive: &dyn Fn() -> R<()>) -> R<bool> {
    trusted_caller(window)?;
    #[cfg(test)]
    { let _ = description; return Err("physical native approval is not invoked in MockRuntime tests".into()); }
    #[cfg(not(test))]
    {
        let text = format!("Unlock this isolated local-device Second Brain for 15 minutes?\nLocal profile: {}\nScope: Local Second Brain ({})\n{}\nThis approval applies only to the listed actions in this local project.", description.profile, description.scope.project.as_deref().ok_or("native project unavailable")?, description.purposes);
        let owner = window.hwnd().map_err(|_| "native owner window unavailable")?;
        crate::native_approval::approve(owner.0 as isize, "LU · Isolated Second Brain approval", &text,
            || { description.prompt_lifetime.check()?; alive() })
    }
}

fn native_snapshot_prompt<Rt: Runtime>(window: &WebviewWindow<Rt>, description: &SnapshotApprovalDescription) -> R<bool> {
    trusted_caller(window)?;
    #[cfg(test)]
    { let _ = description; Err("physical snapshot approval is not invoked in MockRuntime tests".into()) }
    #[cfg(not(test))]
    {
        let action = match &description.action {
            SnapshotAction::Create => "Create a consistent encrypted snapshot of this local partition?".to_owned(),
            SnapshotAction::Restore(id) => format!("Restore this exact encrypted snapshot?\nSnapshot: {id}\nA missing, stale or invalid freshness witness will deny activation."),
        };
        let text = format!("{action}\nLocal profile: {}\nScope: Local Second Brain ({})\n{}\nThis one action locks the profile afterward. It grants no memory reads, automatic learning, export or remote transfer.",
            description.profile, description.scope.project.as_deref().ok_or("native project unavailable")?, description.recovery_limit);
        let owner = window.hwnd().map_err(|_| "native owner window unavailable")?;
        crate::native_approval::approve(owner.0 as isize, "LU · Encrypted snapshot approval", &text,
            || description.prompt_lifetime.check())
    }
}

#[tauri::command]
pub async fn second_brain_unlock<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: EmptyRequest) -> R<UnlockResult> {
    let _ = request;
    let (backend, native) = state.resolve(&window)?;
    let approval = backend.begin_approval(&native, crate::local_identity::IdentityMode::LocalDeviceOnly, false)?;
    let worker_backend = backend.clone(); let worker_window = window.clone(); let expected = native.clone();
    let lease = tauri::async_runtime::spawn_blocking(move || worker_backend.finish_approval(&expected, approval, TTL,
        |description| native_prompt(&worker_window, description, &|| description.prompt_lifetime.check()), || {
            let current = worker_window.state::<CandidateState>();
            let (_, native) = current.resolve(&worker_window)?; Ok(native)
        })).await.map_err(|_| "native approval worker unavailable")??;
    let (_, current) = state.resolve(&window)?;
    if current != native { return Err("native window changed during approval".into()); }
    let check = backend.begin_operation(&native, &lease, Purpose::Read)?;
    backend.complete_operation(&check, UnlockResult { lease, scope: scope(&backend)?, expires_in_ms: TTL.as_millis() as u64 })
}

#[tauri::command]
pub fn second_brain_lock<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: EmptyRequest) -> R<()> {
    let _ = request;
    // The registered native window may always relinquish its grant, including
    // when the browser/network/artifact gate no longer permits protected work.
    let (_, native) = state.resolve_registered(&window)?;
    state.invalidate(Some(&native), false)?;
    let _ = window.emit(INVALIDATED, ());
    Ok(())
}

// Stable trace vocabulary; unknown commands map to zero. Caller-supplied
// command strings never enter an event.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Command {
    Unknown = 0,
    Draft = 1,
    Status = 2,
    Unlock = 3,
    Lock = 4,
    List = 5,
    Snapshots = 6,
    SnapshotCreate = 7,
    SnapshotRestore = 8,
    Get = 9,
    Create = 10,
    Review = 11,
    Update = 12,
    Delete = 13,
    Search = 14,
    Source = 15,
    Projects = 16,
    ProjectChange = 17,
    DocumentSelect = 18,
    DocumentImport = 19,
    Documents = 20,
    Document = 21,
    DocumentChange = 22,
    DocumentSearch = 23,
    GraphSearch = 24,
    GraphNode = 25,
    GraphWalk = 26,
    GraphChange = 27,
    ContextPreview = 29,
    LocalInference = 30, Conversations, Transcript, ForgetConversation, SuggestTurn,
    Maintenance = 28,
}
impl Command {
    fn classify(name: &str) -> Self {
        match name {
            "second_brain_draft" => Self::Draft,
            "second_brain_status" => Self::Status,
            "second_brain_unlock" => Self::Unlock,
            "second_brain_lock" => Self::Lock,
            "second_brain_list" => Self::List,
            "second_brain_snapshots" => Self::Snapshots,
            "second_brain_snapshot_create" => Self::SnapshotCreate,
            "second_brain_snapshot_restore" => Self::SnapshotRestore,
            "second_brain_get" => Self::Get,
            "second_brain_create" => Self::Create,
            "second_brain_review" => Self::Review,
            "second_brain_update" => Self::Update,
            "second_brain_delete" => Self::Delete,
            "second_brain_search" => Self::Search,
            "second_brain_source" => Self::Source,
            "second_brain_projects" => Self::Projects,
            "second_brain_project_change" => Self::ProjectChange,
            "second_brain_document_select" => Self::DocumentSelect,
            "second_brain_document_import" => Self::DocumentImport,
            "second_brain_documents" => Self::Documents,
            "second_brain_document" => Self::Document,
            "second_brain_document_change" => Self::DocumentChange,
            "second_brain_context_preview" => Self::ContextPreview,
            "second_brain_local_inference" => Self::LocalInference,
            "second_brain_conversations" => Self::Conversations,
            "second_brain_transcript" => Self::Transcript,
            "second_brain_forget_conversation" => Self::ForgetConversation,
            "second_brain_suggest_turn" => Self::SuggestTurn,
            "second_brain_document_search" => Self::DocumentSearch,
            "second_brain_graph_search" => Self::GraphSearch,
            "second_brain_graph_node" => Self::GraphNode,
            "second_brain_graph_walk" => Self::GraphWalk,
            "second_brain_graph_change" => Self::GraphChange,
            "second_brain_maintenance" => Self::Maintenance,
            _ => Self::Unknown,
        }
    }
}

struct Pending<'a>(&'a AtomicUsize);
impl Drop for Pending<'_> { fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); } }
struct RequestTrace(Operation);
#[derive(Default)]
struct SourceChanges {
    writers: AtomicUsize,
    generation: AtomicUsize,
    gate: std::sync::RwLock<()>,
}
impl Drop for RequestTrace {
    fn drop(&mut self) { self.0.event(Event::RequestEnded); }
}
async fn dispatch<Rt: Runtime, T: Send + 'static>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, lease: Lease, purpose: Purpose, command: Command,
    work: impl FnOnce(&LocalIdentity, &NativeWindow, &Lease) -> R<T> + Send + 'static) -> R<T> {
    let trace = Operation::new(0).command(command as u8);
    let mut request_trace = RequestTrace(trace);
    trace.event(Event::CommandStarted);
    let (backend, native) = state.resolve(&window).inspect_err(|_| trace.event(Event::CallerDenied))?;
    let trace = trace.for_window(native.trace_window);
    request_trace.0 = trace;
    trace.event(Event::BrowserAdmitted);
    let ticket = backend.begin_operation(&native, &lease, purpose).inspect_err(|_| trace.event(Event::GrantDenied))?;
    let trace = trace.with_grant(lease.generation);
    request_trace.0 = trace;
    trace.event(Event::GrantAdmitted);
    if state.pending.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < 8).then_some(n + 1)).is_err() { return Err("native candidate queue full".into()); }
    let _pending = Pending(&state.pending);
    let worker_backend = backend.clone(); let worker_native = native.clone(); let worker_ticket = ticket.clone();
    let sources = state.sources.clone();
    let generation = sources.generation.load(Ordering::Acquire);
    let writing = matches!(command, Command::Create | Command::Review | Command::Update | Command::Delete |
        Command::DocumentImport | Command::DocumentChange | Command::GraphChange | Command::Maintenance | Command::ForgetConversation | Command::SuggestTurn);
    let outcome = async {
        let value = tauri::async_runtime::spawn_blocking(move || trace.within(|| {
            if worker_ticket.cancelled() {
                trace.event(Event::WorkerCancelled);
                return Err("native operation cancelled before dispatch".into());
            }
            trace.event(Event::NativeWorkStarted);
            let _pending_write = writing.then(|| {
                sources.writers.fetch_add(1, Ordering::AcqRel);
                Pending(&sources.writers)
            });
            let _write = if writing {
                sources.generation.fetch_add(1, Ordering::AcqRel);
                Some(sources.gate.write().map_err(|_| "source state unavailable")?)
            } else { None };
            let result = work(&worker_backend, &worker_native, &lease);
            trace.event(Event::NativeWorkEnded);
            result
        })).await.map_err(|_| "native candidate worker unavailable")??;
        let (_, current) = state.resolve(&window)?;
        if current != native { return Err("native window changed before delivery".into()); }
        if matches!(command, Command::LocalInference) && state.sources.generation.load(Ordering::Acquire) != generation {
            return Err("sources changed before delivery".into());
        }
        backend.complete_operation(&ticket, value)
    }.await;
    trace.event(if outcome.is_ok() { Event::DeliveryAllowed } else { Event::DeliverySuppressed });
    outcome
}

#[tauri::command]
pub async fn second_brain_list<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: LeaseRequest) -> R<Vec<Record>> {
    dispatch(window, state, request.lease, Purpose::Read, Command::List, |identity, native, lease| identity.manage_list(native, lease)).await
}

#[tauri::command]
pub async fn second_brain_snapshots<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: LeaseRequest) -> R<Vec<SnapshotSummary>> {
    dispatch(window, state, request.lease, Purpose::Read, Command::Snapshots, |identity, native, lease| {
        Ok(identity.snapshot_catalog(native, lease)?.into_iter().map(|row| SnapshotSummary { id: row.id, head: row.head, fresh: row.fresh }).collect())
    }).await
}

// The prompt is a native function supplied by the command adapter. Neither a
// renderer flag nor a generic memory lease can grant Backup/Restore authority.
async fn snapshot_action<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, lease: Lease, action: SnapshotAction,
    prompt: impl FnOnce(&SnapshotApprovalDescription) -> R<bool> + Send + 'static) -> R<SnapshotReply> {
    let (backend, native) = state.resolve(&window)?;
    let ticket = backend.begin_operation(&native, &lease, Purpose::Read)?;
    if state.pending.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < 8).then_some(n + 1)).is_err() {
        return Err("native candidate queue full".into());
    }
    let _pending = Pending(&state.pending);
    let consumed_generation = lease.generation;
    let worker_backend = backend.clone(); let worker_window = window.clone(); let expected = native.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        if ticket.cancelled() { return Err("snapshot action cancelled before dispatch".into()); }
        worker_backend.execute_snapshot(&expected, &lease, action, prompt, || {
            let current = worker_window.state::<CandidateState>();
            Ok(current.resolve(&worker_window)?.1)
        })
    }).await.map_err(|_| "native snapshot worker unavailable");
    // Clear all clients, even if the user declined or the witness denied the
    // action. The result contains only an opaque ID, never protected records.
    // An old dialog may finish after a new approval. Clear only clients whose
    // lease could have been consumed, never a newer approved session.
    let _ = window.emit(INVALIDATED, serde_json::json!({"throughGeneration": consumed_generation}));
    let result = result??;
    let (_, current) = state.resolve(&window)?;
    if current != native { return Err("native window changed before snapshot delivery".into()); }
    let id = backend.complete_snapshot(&result)?;
    Ok(SnapshotReply { id, locked: true })
}

#[tauri::command]
pub async fn second_brain_snapshot_create<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: LeaseRequest) -> R<SnapshotReply> {
    let prompt_window = window.clone();
    snapshot_action(window, state, request.lease, SnapshotAction::Create, move |description| native_snapshot_prompt(&prompt_window, description)).await
}

#[tauri::command]
pub async fn second_brain_snapshot_restore<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: IdRequest) -> R<SnapshotReply> {
    let prompt_window = window.clone();
    snapshot_action(window, state, request.lease, SnapshotAction::Restore(request.id), move |description| native_snapshot_prompt(&prompt_window, description)).await
}
#[tauri::command]
pub async fn second_brain_get<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: IdRequest) -> R<Record> {
    dispatch(window, state, request.lease, Purpose::Read, Command::Get, move |identity, native, lease| identity.manage_get(native, lease, &request.id)).await
}
fn evidence(source: &Option<ChatSource>, content: &str) -> R<String> {
    if let Some(source) = source {
        if source.conversation_id.len() > 64 || source.message_id.len() > 64 || !crate::valid_id(&source.conversation_id)
            || !crate::valid_id(&source.message_id) || source.revision == 0 || source.digest != crate::sha(content.as_bytes()) {
            return Err("user-supplied source snapshot invalid".into());
        }
        let encoded = serde_json::to_string(source).map_err(|_| "source snapshot invalid")?;
        let encoded = format!("user-supplied-chat:{encoded}");
        crate::text(&encoded, 512)?; Ok(encoded)
    } else { Ok("explicit-user/manual-note".into()) }
}
#[tauri::command]
pub async fn second_brain_create<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: CreateRequest) -> R<Record> {
    let source = evidence(&request.source, &request.content)?;
    let entry = Entry { id: uuid::Uuid::new_v4().to_string(), title: request.title, content: request.content, evidence: source,
        kind: "user-fact".into(), tags: vec![], keywords: vec![], confidence: 0.0, pinned: false, sensitive: false };
    dispatch(window, state, request.lease, Purpose::Write, Command::Create, move |identity, native, lease| {
        identity.create(native, lease, &entry)?; identity.manage_get(native, lease, &entry.id)
    }).await
}
#[tauri::command]
pub async fn second_brain_review<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: RevisionRequest) -> R<Record> {
    dispatch(window, state, request.lease, Purpose::Review, Command::Review, move |identity, native, lease| {
        identity.review(native, lease, &request.id, request.revision, "explicit-user/native-review")?;
        identity.manage_get(native, lease, &request.id)
    }).await
}
#[tauri::command]
pub async fn second_brain_update<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: UpdateRequest) -> R<Record> {
    dispatch(window, state, request.lease, Purpose::Write, Command::Update, move |identity, native, lease| {
        let current = identity.manage_get(native, lease, &request.id)?;
        if current.revision != request.revision { return Err("stale revision".into()); }
        let entry = Entry { id: current.id.clone(), title: request.title, content: request.content, evidence: "explicit-user/native-edit".into(),
            kind: "user-fact".into(), tags: current.tags, keywords: current.keywords, confidence: 0.0, pinned: current.pinned, sensitive: current.sensitive };
        identity.manage_update(native, lease, &entry, request.revision)?;
        identity.manage_get(native, lease, &request.id)
    }).await
}
#[tauri::command]
pub async fn second_brain_delete<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: RevisionRequest) -> R<()> {
    dispatch(window, state, request.lease, Purpose::Delete, Command::Delete, move |identity, native, lease| identity.delete(native, lease, &request.id, request.revision)).await
}
#[tauri::command]
pub async fn second_brain_search<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: SearchRequest) -> R<Vec<Record>> {
    dispatch(window, state, request.lease, Purpose::Read, Command::Search, move |identity, native, lease| identity.search(native, lease, &request.query)).await
}
#[tauri::command]
pub async fn second_brain_source<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>, request: IdRequest) -> R<Sources> {
    dispatch(window, state, request.lease, Purpose::Read, Command::Source, move |identity, native, lease| {
        // Record revision and citation rows must come from the same snapshot.
        let (record, rows) = identity.manage_sources(native, lease, &request.id)?;
        let mut supplied = None;
        let evidence = rows.into_iter().map(|row| {
            if row.len() != 4 { return Err("native evidence unavailable".into()); }
            if let Some(value) = row[1].strip_prefix("user-supplied-chat:").and_then(|value| serde_json::from_str::<ChatSource>(value).ok()) {
                // Only expose a chat reference for the exact displayed content.
                if value.digest == crate::sha(record.content.as_bytes()) {
                    supplied = Some(UserSuppliedSource { conversation_id: value.conversation_id, message_id: value.message_id,
                        revision: value.revision, digest: value.digest, trust: "user-supplied" });
                }
            }
            Ok(SourceEvidence { actor: row[0].clone(), evidence: row[1].clone(), revision: row[2].parse().map_err(|_| "evidence revision")?, at: row[3].parse().map_err(|_| "evidence timestamp")? })
        }).collect::<R<Vec<_>>>()?;
        Ok(Sources { id: record.id, revision: record.revision, evidence, chat_source: supplied })
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportDocumentRequest { lease:Lease, selection_id:String, revision:u64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentChangeRequest { lease:Lease, id:String, revision:u64, action:crate::library::DocAction }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphChangeRequest { lease:Lease, action:crate::library::GraphAction }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectChangeRequest { lease:Lease, op:String, id:Option<String> }
#[tauri::command]
pub async fn second_brain_projects<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:LeaseRequest)->R<Vec<String>> {
    dispatch(window,state,request.lease,Purpose::Read, Command::Projects,|i,w,l|i.projects(w,l)).await
}
fn native_project_prompt<Rt:Runtime>(window:&WebviewWindow<Rt>,d:&crate::local_identity::projects::ProjectApproval)->R<bool> {
    trusted_caller(window)?;
    #[cfg(test)] {let _=d;return Err("physical native project approval not invoked in tests".into());}
    #[cfg(not(test))] {
        let text=format!("{}?\nLocal profile: {}\nNative local project: {}\nThis is an isolated native scope, not LU/cloud project ownership. All current grants and selected files are revoked. Unlock separately after this action. Deletion permanently removes access to this project, including old snapshots.",d.action,d.profile,d.project);
        let owner=window.hwnd().map_err(|_|"native project window unavailable")?.0 as isize;
        crate::native_approval::approve(owner,"Second Brain local scope approval",&text,
            ||d.prompt_lifetime.check())
    }
}
async fn project_action<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:ProjectChangeRequest,
    prompt:impl FnOnce(&crate::local_identity::projects::ProjectApproval)->R<bool>+Send+'static)->R<()> {
    use crate::local_identity::projects::ProjectAction;
    let action=match (request.op.as_str(),request.id) {("create",None)=>ProjectAction::Create,("switch",Some(id))=>ProjectAction::Switch(id),("delete",Some(id))=>ProjectAction::Delete(id),_=>return Err("native project action invalid".into())};
    let (backend,native)=state.resolve(&window)?;let ticket=backend.begin_operation(&native,&request.lease,Purpose::Read)?;
    if state.pending.try_update(Ordering::AcqRel,Ordering::Acquire,|n|(n<8).then_some(n+1)).is_err(){return Err("native candidate queue full".into());}
    let _pending=Pending(&state.pending);let original_generation=request.lease.generation;let worker_window=window.clone();
    let result=tauri::async_runtime::spawn_blocking(move||{if ticket.cancelled(){return Err("native project action cancelled".into());}
        backend.change_project(&native,&request.lease,action,prompt,||Ok(worker_window.state::<CandidateState>().resolve(&worker_window)?.1))
    }).await.map_err(|_|"native project worker unavailable");
    let _=window.emit(INVALIDATED,serde_json::json!({"throughGeneration":original_generation}));result?
}
#[tauri::command]
pub async fn second_brain_project_change<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:ProjectChangeRequest)->R<()> {
    let prompt_window=window.clone();project_action(window,state,request,move|d|native_project_prompt(&prompt_window,d)).await
}
#[tauri::command]
pub async fn second_brain_document_select<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:LeaseRequest)->R<crate::library::selection::SelectionReceipt> {
    let picker_window=window.clone();
    dispatch(window,state,request.lease,Purpose::Library, Command::DocumentSelect,move|i,w,l|i.select_document(w,l,||{
        #[cfg(not(test))] {i.pick_document(&picker_window)}
        #[cfg(test)] {let _=&picker_window;Err("native file picker unavailable in this runtime".into())}
    },||Ok(picker_window.state::<CandidateState>().resolve(&picker_window)?.1))).await
}
#[tauri::command]
pub async fn second_brain_document_import<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:ImportDocumentRequest)->R<String> {
    dispatch(window,state,request.lease,Purpose::Library, Command::DocumentImport,move|i,w,l|i.import_document(w,l,&request.selection_id,request.revision)).await
}
#[tauri::command]
pub async fn second_brain_documents<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:LeaseRequest)->R<serde_json::Value> {
    dispatch(window,state,request.lease,Purpose::Library, Command::Documents,|i,w,l|i.documents(w,l)).await
}
#[tauri::command]
pub async fn second_brain_document<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:RevisionRequest)->R<serde_json::Value> {
    dispatch(window,state,request.lease,Purpose::Library, Command::Document,move|i,w,l|i.document(w,l,&request.id,request.revision)).await
}
#[tauri::command]
pub async fn second_brain_document_change<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:DocumentChangeRequest)->R<()> {
    dispatch(window,state,request.lease,Purpose::Library, Command::DocumentChange,move|i,w,l|i.change_document(w,l,&request.id,request.revision,request.action)).await
}
#[tauri::command]
pub async fn second_brain_context_preview<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:SearchRequest)->R<Vec<serde_json::Value>> {
    dispatch(window,state,request.lease,Purpose::Library,Command::ContextPreview,move |i,w,l| i.protected_preview(w,l,&request.query)).await
}

#[tauri::command]
pub async fn second_brain_local_inference<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, CandidateState>,
    request: InferenceRequest) -> R<serde_json::Value> {
    use crate::production_runtime::inference;
    if !state.is_production() || request.model != inference::MODEL {
        return Err("local inference requires the admitted protected workspace and pinned model".into());
    }
    let changes = state.sources.clone();
    let browser = state.production.lock().map_err(|_| "native production state unavailable")?
        .as_ref().map(|instance| instance.browser.clone()).ok_or("native browser unavailable")?;
    dispatch(window, state, request.lease, Purpose::Library, Command::LocalInference, move |identity, native, lease| {
        let generation = changes.generation.load(Ordering::Acquire);
        let _read = changes.gate.try_read().map_err(|_| "sources changing")?;
        let ticket = identity.begin_operation(native, lease, Purpose::Library)?;
        let conversation=request.conversation.clone().unwrap_or_else(||uuid::Uuid::new_v4().to_string());
        inference::require_network_filter()?;
        let turns=if request.conversation.is_some() {
            identity.access(native,lease,Purpose::Read,|h,c|h.transcript(c,lease,&conversation))?
        } else {vec![]};
        if turns.last().map(|t|t.id.as_str())!=request.parent.as_deref(){return Err("conversation changed".into())}
        let history=crate::protected_chat::history_context(&turns);
        let sources=if request.consolidate && request.query.trim().is_empty(){
            identity.access(native,lease,Purpose::Read,|h,c|h.consolidation_sources(c,lease))?
        }else if request.query.trim().is_empty(){vec![]}
        else{identity.protected_preview(native,lease,&request.query)?};
        if request.consolidate && sources.is_empty(){ return Err("no eligible sources to consolidate".into()) }
        let last_check = std::cell::Cell::new(std::time::Instant::now());
        let check = || {
            if ticket.cancelled() || changes.writers.load(Ordering::Acquire) != 0 || changes.generation.load(Ordering::Acquire) != generation {
                return Err("local inference cancelled".into());
            }
            if last_check.get().elapsed() >= Duration::from_millis(250) {
                browser()?;
                last_check.set(std::time::Instant::now());
            }
            Ok(())
        };
        let answer=inference::answer_in_conversation(&request.question,&sources,&history,&check, || if ticket.cancelled() { Err("grant ended during generation".into()) } else { Ok(()) },
        || identity.complete_operation(&ticket, ()))?;
        check()?;
        browser()?;
        let turn=identity.commit_chat(native,lease,|h,c|h.store_turn(c,lease,&conversation,request.parent.as_deref(),
            &request.question,&answer,&sources,||{
                let window_guard = native.transcript_publication()?;
                if ticket.cancelled() || changes.writers.load(Ordering::Acquire)!=0 { return Err("turn cancelled before save".into()) }
                Ok(window_guard)
            }))?;
        Ok(serde_json::json!({"answer":answer,"sources":sources,"conversation":conversation,"turn":turn}))
    }).await
}
#[tauri::command]
pub async fn second_brain_conversations<Rt: Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:LeaseRequest)->R<Vec<Vec<String>>>{
    dispatch(window,state,request.lease,Purpose::Read,Command::Conversations,|i,w,l|i.access(w,l,Purpose::Read,|h,c|h.conversations(c,l))).await
}
#[tauri::command]
pub async fn second_brain_transcript<Rt: Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:IdRequest)->R<serde_json::Value>{
    dispatch(window,state,request.lease,Purpose::Read,Command::Transcript,move|i,w,l|i.access(w,l,Purpose::Read,|h,c|Ok(serde_json::json!(h.transcript(c,l,&request.id)?)))).await
}
#[tauri::command]
pub async fn second_brain_forget_conversation<Rt: Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:IdRequest)->R<()>{
    dispatch(window,state,request.lease,Purpose::Delete,Command::ForgetConversation,move|i,w,l|i.access(w,l,Purpose::Delete,|h,c|h.forget_conversation(c,l,&request.id))).await
}
#[tauri::command]
pub async fn second_brain_suggest_turn<Rt: Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:IdRequest)->R<String>{
    dispatch(window,state,request.lease,Purpose::Write,Command::SuggestTurn,move|i,w,l|i.access(w,l,Purpose::Write,|h,c|h.propose_turn(c,l,&request.id))).await
}
#[tauri::command]
pub async fn second_brain_document_search<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:SearchRequest)->R<Vec<serde_json::Value>> {
    dispatch(window,state,request.lease,Purpose::Library, Command::DocumentSearch,move|i,w,l|i.search_documents(w,l,&request.query)).await
}
#[tauri::command]
pub async fn second_brain_graph_search<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:SearchRequest)->R<serde_json::Value> {
    dispatch(window,state,request.lease,Purpose::Library, Command::GraphSearch,move|i,w,l|i.graph_nodes(w,l,&request.query)).await
}
#[tauri::command]
pub async fn second_brain_graph_node<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:IdRequest)->R<serde_json::Value> {
    dispatch(window,state,request.lease,Purpose::Library, Command::GraphNode,move|i,w,l|i.graph_node(w,l,&request.id)).await
}
#[tauri::command]
pub async fn second_brain_graph_walk<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:IdRequest)->R<serde_json::Value> {
    dispatch(window,state,request.lease,Purpose::Library, Command::GraphWalk,move|i,w,l|i.graph_walk(w,l,&request.id)).await
}
#[tauri::command]
pub async fn second_brain_graph_change<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:GraphChangeRequest)->R<String> {
    dispatch(window,state,request.lease,Purpose::Library, Command::GraphChange,move|i,w,l|i.graph_change(w,l,request.action)).await
}

#[tauri::command]
pub async fn second_brain_maintenance<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,CandidateState>,request:LeaseRequest)->R<serde_json::Value> {
    dispatch(window,state,request.lease,Purpose::Index, Command::Maintenance,|i,w,l|i.maintenance(w,l)).await
}
/// Safe default for the real application's feature-gated plugin registration.
pub fn init<Rt: Runtime>() -> tauri::plugin::TauriPlugin<Rt> { plugin(None) }

/// Native-only installation after actual browser observation and separate
/// physical artifact enrollment. This grants no repository purpose or lease.
#[cfg(feature="encrypted-storage")]
pub fn install_production<Rt: Runtime>(app: &tauri::AppHandle<Rt>, window: &WebviewWindow<Rt>,
    runtime: crate::production_runtime::ApprovedProductionRuntime,
    browser: crate::production_runtime::LiveProductionBrowser, draft: Option<serde_json::Value>) -> R<()> {
    static INSTALL: Mutex<()> = Mutex::new(());
    let _install = INSTALL.lock().map_err(|_| "native production installation unavailable")?;
    let caller = trusted_caller(window)?;
    if caller.app != PRODUCTION_APP || caller.webview != PRODUCTION_WINDOW {
        return Err("fresh admitted production window required".into());
    }
    browser()?;
    runtime.revalidate()?;
    if app.try_state::<CandidateState>().is_none() { app.manage(CandidateState::new(None)); }
    let state = app.state::<CandidateState>();
    if state.backend.is_some() || state.is_production() { return Err("native production state already installed".into()); }
    let backend = LocalIdentity::from_production(runtime)?;
    *state.production.lock().map_err(|_| "native production state unavailable")? = Some(ProductionInstance { backend: Arc::new(backend), browser });
    let native = match state.register(caller, window.hwnd().map_err(|_| "production native HWND unavailable")?.0 as isize) {
        Ok(native) => native,
        Err(error) => { let _ = state.production.lock().map(|mut value| value.take()); return Err(error); }
    };
    if let Err(error) = state.require_browser_boundary() {
        let _ = state.invalidate(None, true);
        let _ = state.production.lock().map(|mut value| value.take());
        return Err(error);
    }
    *state.draft.lock().map_err(|_| "native draft state unavailable")? = draft;
    // The production workspace owner registers weak, epoch-bound native
    // close callbacks. They atomically revoke browser proof on the UI thread
    // and perform key closure off-thread. No synchronous repository lock is
    // acquired by this window event, and an old window cannot close a new one.
    let _ = native;
    Ok(())
}

/// Revocation remains callable when proof has failed. Never use the live gate
/// to decide whether a lost boundary may close keys and invalidate results.
pub fn revoke_production<Rt: Runtime>(app: &tauri::AppHandle<Rt>) {
    if let Some(state) = app.try_state::<CandidateState>() {
        if state.is_production() { let _ = state.invalidate(None, false); }
    }
    if let Some(window) = app.get_webview_window(PRODUCTION_WINDOW) { let _ = window.emit(INVALIDATED, ()); }
}

/// A new protected lifetime requires new native artifact/browser admission.
/// Pending users of the old State retain only revoked operation tickets.
pub fn close_production<Rt: Runtime>(app: &tauri::AppHandle<Rt>) -> R<()> {
    if let Some(state) = app.try_state::<CandidateState>() {
        if state.backend.is_some() { return Err("not a production native state".into()); }
        if state.is_production() {
            // A native close event may already have removed the registration.
            // Backend locking is still evaluated before dropping its handles.
            let backend = state.backend()?;
            if state.window.lock().map_err(|_| "native window registry unavailable")?.is_some() {
                state.invalidate(None, true)?;
            } else { backend.lock_host()?; }
            let _ = state.production.lock().map_err(|_| "native production state unavailable")?.take();
        }
    }
    Ok(())
}

/// The full application's dispatcher calls this surface only for protected
/// commands. Ordinary windows, sub-WebViews, remote sources and a closed state
/// cannot reach even a permissive downstream protected command implementation.
pub fn production_handler<Rt: Runtime>() -> impl Fn(tauri::ipc::Invoke<Rt>) -> bool + Send + Sync + 'static {
    let commands = handler();
    move |invoke| {
        let caller = invoke.message.webview_ref();
        let allowed = caller.config().identifier == PRODUCTION_APP && caller.label() == PRODUCTION_WINDOW
            && caller.window_ref().label() == PRODUCTION_WINDOW
            && invoke.message.command().starts_with("second_brain_");
        let routed_window = allowed.then(|| caller.app_handle().get_webview_window(PRODUCTION_WINDOW))
            .flatten().and_then(|window| {
                let state = window.try_state::<CandidateState>()?;
                if !state.is_production() { return None; }
                state.resolve(&window).ok().map(|(_, native)| native.trace_window)
            });
        let command = Command::classify(invoke.message.command());
        let trace = Operation::new(0).command(command as u8);
        trace.for_window(routed_window.unwrap_or(0)).event(if !allowed { Event::CallerDenied } else if routed_window.is_none() { Event::BrowserDenied } else { Event::RouteAdmitted });
        if routed_window.is_none() {
            invoke.resolver.reject("admitted native protected workspace required");
            return true;
        }
        commands(invoke)
    }
}
/// Native-only guest startup. It constructs no GUI, imports no data and grants
/// no session; the encrypted repository starts locked until physical approval
/// after the separate actual-WebView boundary check.
pub fn init_guest_candidate<Rt: Runtime>() -> R<tauri::plugin::TauriPlugin<Rt>> {
    crate::runtime_isolation::require_launch(CANDIDATE_APP)?;
    let root = crate::runtime_isolation::candidate_profile_root()?;
    init_encrypted_candidate(&root)
}
/// Explicit roots are cross-checked against the native guest root as well.
/// A renderer/environment-selected or nested profile cannot reach storage I/O.
pub fn init_encrypted_candidate<Rt: Runtime>(root: &Path) -> R<tauri::plugin::TauriPlugin<Rt>> {
    crate::runtime_isolation::require_launch(CANDIDATE_APP)?;
    crate::runtime_isolation::native_verified_profile_path(root)?;
    if root != crate::runtime_isolation::candidate_profile_root()? {
        return Err("exact native synthetic guest profile required".into());
    }
    Ok(plugin(Some(LocalIdentity::open_isolated_candidate(root)?)))
}
/// The real app registers these as app commands in its existing handler. The
/// lifecycle plugin intentionally has no separate plugin ACL/invoke surface.
pub fn handler<Rt: Runtime>() -> impl Fn(tauri::ipc::Invoke<Rt>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![second_brain_draft,second_brain_status,second_brain_unlock,second_brain_lock,second_brain_list,
        second_brain_get,second_brain_create,second_brain_review,second_brain_update,second_brain_delete,second_brain_search,second_brain_source,
        second_brain_snapshots,second_brain_snapshot_create,second_brain_snapshot_restore,second_brain_projects,second_brain_project_change,second_brain_document_select,second_brain_document_import,second_brain_documents,second_brain_document,second_brain_document_change,second_brain_context_preview,second_brain_local_inference,second_brain_conversations,second_brain_transcript,second_brain_forget_conversation,second_brain_suggest_turn,second_brain_document_search,second_brain_graph_search,second_brain_graph_node,second_brain_graph_walk,second_brain_graph_change,second_brain_maintenance]
}
fn plugin<Rt: Runtime>(backend: Option<LocalIdentity>) -> tauri::plugin::TauriPlugin<Rt> {
    tauri::plugin::Builder::new("second-brain")
        .setup(move |app, _| { app.manage(CandidateState::new(backend)); Ok(()) })
        .on_webview_ready(|webview| {
            if webview.config().identifier != CANDIDATE_APP || webview.label() != CANDIDATE_WINDOW { return; }
            let window = webview.window(); let Ok(handle) = window.hwnd() else { return; };
            let state = webview.state::<CandidateState>();
            let Ok(native) = state.register(Caller { app: CANDIDATE_APP.into(), webview: CANDIDATE_WINDOW.into() }, handle.0 as isize) else { return; };
            let app = webview.app_handle().clone();
            window.on_window_event(move |event| {
                if matches!(event, tauri::WindowEvent::Destroyed | tauri::WindowEvent::CloseRequested { .. }) {
                    if let Some(state) = app.try_state::<CandidateState>() { let _ = state.invalidate(Some(&native), true); }
                    let _ = app.emit(INVALIDATED, ());
                }
            });
        })
        .on_navigation(|webview, url| {
            if webview.config().identifier == CANDIDATE_APP && webview.label() == CANDIDATE_WINDOW {
                if let Some(state) = webview.try_state::<CandidateState>() { let _ = state.invalidate(None, false); }
                let _ = webview.emit(INVALIDATED, ());
                return crate::ipc::local_url(url);
            }
            true
        })
        .on_page_load(|webview, _| {
            if webview.config().identifier == CANDIDATE_APP && webview.label() == CANDIDATE_WINDOW {
                if let Some(state) = webview.try_state::<CandidateState>() { let _ = state.invalidate(None, false); }
                let _ = webview.emit(INVALIDATED, ());
            }
        }).build()
}

#[cfg(all(test,feature="mock-ipc"))]
mod tests;
