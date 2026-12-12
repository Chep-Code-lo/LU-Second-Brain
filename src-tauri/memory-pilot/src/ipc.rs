use crate::{
    context::{MockDestination, Transcript},
    sql::R, Caller, Entry, Host, Lease, Purpose, Record, APP, WINDOW,
};
use crate::cross_chat::{Retriever,Model,Message,WriteKind,SearchReport,Candidate};
#[cfg(feature="desktop-pilot")] use crate::cross_chat::Room;
use serde_json::{json,Value};
use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};
use tauri::{Manager, Runtime, State, WebviewWindow};

pub struct PilotState {
    pub(crate) host: Arc<Host>,
    retrieval: Arc<Retriever>,
    chat_busy: Arc<std::sync::atomic::AtomicBool>,
    pending: Arc<AtomicUsize>,
    transcript: Arc<Mutex<Transcript>>,
}
impl PilotState {
    pub fn new(host: Host) -> Self {
        Self {
            host: Arc::new(host),
            chat_busy:Default::default(),
            retrieval: Default::default(),
            pending: Default::default(),
            transcript: Default::default(),
        }
    }
    pub fn invalidate(&self) { self.host.auth.revoke(); self.retrieval.cancel() }
}
pub fn local_url(url: &tauri::Url) -> bool {
    matches!((url.scheme(),url.host_str()),("http"|"https",Some("tauri.localhost"))|("tauri",Some("localhost")))
                && url.port().is_none() && url.username().is_empty() &&
        url.password().is_none()
}
#[tauri::command]
fn memory_capabilities<Rt: Runtime>(window: WebviewWindow<Rt>, state: State<'_, PilotState>)
    -> R<Vec<crate::capability::Availability>> {
    caller(&window)?;
    Ok(state.host.capability_availability())
}
fn caller<Rt: Runtime>(window: &WebviewWindow<Rt>) -> R<Caller> {
    if window.config().identifier != APP || window.label() != WINDOW ||
            !local_url(&window.url().map_err(|_| "unavailable webview")?) {
        return Err("untrusted pilot caller".into())
    }
    Ok(Caller {
            app: window.config().identifier.clone(),
            webview: window.label().into(),
        })
}
struct Pending(Arc<AtomicUsize>);
impl Drop for Pending {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); }
}
async fn dispatch<Rt: Runtime, T: Send +
    'static>(window: WebviewWindow<Rt>, state: State<'_, PilotState>,
    lease: Lease, p: Purpose,
    work: impl FnOnce(&Host, &Caller, &Lease) -> R<T> + Send + 'static)
    -> R<T> {
    let c = caller(&window)?;
    state.host.require_purpose(p)?;
    state.host.auth.guard(&c, &lease, p, |_| Ok(()))?;
    if state.pending.try_update(Ordering::AcqRel, Ordering::Acquire,
                |n| (n < 16).then_some(n + 1)).is_err() {
        return Err("pilot queue full".into())
    }
    let permit = Pending(state.pending.clone());
    let host = state.host.clone();
    let bound = c.clone();
    let grant = lease.clone();
    let value =
        tauri::async_runtime::spawn_blocking(move ||
                                {
                                    let _permit = permit;
                                    work(&host, &bound, &grant)
                                }).await.map_err(|_| "worker unavailable")??;
    if caller(&window)? != c { return Err("caller changed".into()) }
    state.host.auth.guard(&c, &lease, p, |_| Ok(value))
}
#[tauri::command]
async fn memory_create<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, entry: Entry) -> R<String> {
    dispatch(window, state, lease, Purpose::Write,
            move |h, c, l| h.create(c, l, &entry)).await
}
#[tauri::command]
async fn memory_get<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String) -> R<Record> {
    dispatch(window, state, lease, Purpose::Read,
            move |h, c, l| h.get(c, l, &id)).await
}
#[tauri::command]
async fn memory_search<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, query: String, limit: u32)
    -> R<Vec<Record>> {
    dispatch(window, state, lease, Purpose::Read,
            move |h, c, l| h.search(c, l, &query, limit)).await
}
#[tauri::command]
async fn memory_update<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, entry: Entry, revision: u64)
    -> R<u64> {
    dispatch(window, state, lease, Purpose::Write,
            move |h, c, l| h.update(c, l, &entry, revision)).await
}
#[tauri::command]
async fn memory_delete<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String, revision: u64)
    -> R<()> {
    dispatch(window, state, lease, Purpose::Delete,
            move |h, c, l| h.delete(c, l, &id, revision)).await
}
#[tauri::command]
async fn memory_list_versions<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String)
    -> R<Vec<Vec<String>>> {
    dispatch(window, state, lease, Purpose::Read,
            move |h, c, l| h.history(c, l, &id)).await
}
#[tauri::command]
async fn memory_add_provenance<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String, revision: u64,
    evidence: String) -> R<()> {
    dispatch(window, state, lease, Purpose::Write,
            move |h, c, l| h.add_source(c, l, &id, revision, &evidence)).await
}
#[tauri::command]
async fn memory_review_candidate<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String, revision: u64,
    evidence: String) -> R<u64> {
    dispatch(window, state, lease, Purpose::Review,
            move |h, c, l|
                h.review(c, l, &id, revision, &evidence, "verified",
                    None)).await
}
#[tauri::command]
async fn memory_record_feedback<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String, revision: u64,
    kind: String, evidence: String) -> R<()> {
    dispatch(window, state, lease, Purpose::Review,
            move |h, c, l|
                h.feedback(c, l, &id, revision, &kind, &evidence)).await
}
#[tauri::command]
async fn memory_preview<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, destination: MockDestination,
    message: String) -> R<Value> {
    let t = state.transcript.clone();
    dispatch(window, state, lease, Purpose::Context,
            move |h, c, l|
                t.lock().map_err(|_|
                                "preview unavailable".to_string())?.preview(h, c, l,
                    destination, &message, 1024)).await
}
#[tauri::command]
fn memory_lock<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>) -> R<()> {
    caller(&window)?;
    state.invalidate();
    Ok(())
}

#[cfg(feature="desktop-pilot")]
#[tauri::command]
fn memory_request_access<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>) -> R<Lease> {
    let c = caller(&window)?;
    state.host.auth.approve_pilot_window(c,
        || native_dialog(&window,"Allow local synthetic memory management in project pilot for 15 minutes?"),||caller(&window))
}
#[cfg(feature="desktop-pilot")]
fn native_dialog<Rt:Runtime>(window:&WebviewWindow<Rt>,message:&str)->R<bool>{
    #[link(name="user32")]
    extern "system" {
        fn MessageBoxW(owner: *mut std::ffi::c_void, text: *const u16,
        title: *const u16, flags: u32)
        -> i32;
    }
    let title:Vec<_>="LU · Synthetic pilot approval\0".encode_utf16().collect();
    let body:Vec<_>=message.encode_utf16().chain(Some(0)).collect();
    let hwnd=window.hwnd().map_err(|_|"window unavailable")?;
    Ok(unsafe{MessageBoxW(hwnd.0 as _,body.as_ptr(),title.as_ptr(),0x4|0x100|0x20)}==6)
}
#[cfg(feature="desktop-pilot")]
#[tauri::command]
async fn chat_open<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,room:Room,index:bool,learning:Option<bool>,dream:Option<bool>,library:Option<bool>)->R<Lease>{
    let learning=learning.unwrap_or(false);
    let dream=dream.unwrap_or(false);
    let library=library.unwrap_or(false);
    let c=caller(&window)?;
    let label=format!("Allow reading and managing synthetic memories in conversation {} for 15 minutes? Scope: {}. Owner: {}. Index this conversation: {}. Allow learning review and feedback: {}. Allow manual, idle and scheduled local processing of this room’s nonsensitive learning events for consolidation, summaries, conflicts, aging, relationships, gaps, review and scoped index maintenance: {}. Limit one worker, 128 records, 50 proposals, 4096 estimated tokens, 60 seconds per job. Allow local synthetic document import, graph traversal, scoped review and deletion in this room: {}.",room.id(),room.scope().key().unwrap_or_default(),room.owner(),index,learning,dream,library);
    let ticket=state.host.begin_room(&c,room)?;
    state.retrieval.cancel();
    let worker_window=window.clone();
    let host=state.host.clone();
    let bound=c.clone();
    let lease=tauri::async_runtime::spawn_blocking(move||
        host.finish_room_library(ticket,bound,room,index,learning,dream,library,||native_dialog(&worker_window,&label),||caller(&worker_window))
    ).await.map_err(|_|"approval worker unavailable")??;
    if caller(&window)?!=c || state.host.auth.room(&c,&lease)?!=room{return Err("approval expired".into())}
    Ok(lease)
}

pub fn attach<Rt: Runtime>(builder: tauri::Builder<Rt>, host: Host)
    -> tauri::Builder<Rt> {
    builder.manage(PilotState::new(host)).invoke_handler(tauri::generate_handler![memory_capabilities,dashboard_session,dashboard_overview,dashboard_memories,dashboard_memory,dashboard_feed,dashboard_learning,dashboard_library_evidence,memory_create,memory_get,memory_search,memory_update,memory_delete,memory_list_versions,memory_add_provenance,memory_review_candidate,memory_record_feedback,memory_preview,memory_lock,chat_search,chat_turn,chat_queue,chat_confirm,chat_correct,chat_forget,chat_pin,chat_enable,chat_cancel,learning_settings,learning_submit,learning_index,learning_review,learning_amend,learning_delete,learning_preference,learning_panel,dream_settings,dream_enqueue,dream_pulse,dream_control,dream_review,dream_inspect,dream_panel,library_files,library_import,library_change,library_list,library_detail,library_search,library_preview,graph_change,graph_search,graph_node,graph_walk,
            #[cfg(feature="desktop-pilot")] chat_open,
            #[cfg(feature="desktop-pilot")] memory_request_access])
}

// Serialize inspector operations through their post-await delivery check. Cancel and native
// navigation remain available while an operation is in flight.
struct ChatPermit(Arc<std::sync::atomic::AtomicBool>);
impl Drop for ChatPermit {
    fn drop(&mut self) { self.0.store(false, Ordering::Release) }
}
async fn chat_dispatch<Rt: Runtime, T: Send +
    'static>(w: WebviewWindow<Rt>, s: State<'_, PilotState>, l: Lease,
    p: Purpose,
    work:
        impl FnOnce(&Host, &Caller, &Lease, &Retriever, u64) -> R<T> + Send +
        'static) -> R<T> {
    let c = caller(&w)?;
    s.host.auth.room(&c, &l)?;
    s.host.auth.guard(&c, &l, p, |_| Ok(()))?;
    s.chat_busy.compare_exchange(false, true, Ordering::AcqRel,
                Ordering::Acquire).map_err(|_| "inspector busy")?;
    let _permit = ChatPermit(s.chat_busy.clone());
    let engine = s.retrieval.clone();
    let ticket = engine.ticket();
    let active = engine.clone();
    let foreground_host=s.host.clone();
    let _foreground=foreground_host.dreaming.foreground();
    let result =
        dispatch(w, s, l, p,
                    move |h, c, l| work(h, c, l, &active, ticket)).await?;
    if engine.ticket() != ticket { return Err("operation cancelled".into()) }
    Ok(result)
}
#[tauri::command]
async fn chat_search<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, query: String, budget: usize)
    -> R<SearchReport> {
    chat_dispatch(window, state, lease, Purpose::ChatRecall,
            move |h, c, l, e, t| e.search(h, c, l, &query, budget, t)).await
}
#[tauri::command]
async fn chat_turn<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, message: String,
    budget: usize, model: Model, remember: bool) -> R<Value> {
    chat_dispatch(window, state, lease, Purpose::ChatRecall,
            move |h, c, l, e, t|
                {
                    if remember && h.auth.guard(c,l,Purpose::Learn,|_|Ok(())).is_ok(){return Err("use the learning review form".into())}
                    if remember && model == Model::RemoteMock {
                        return Err("remembering requires a local synthetic turn".into())
                    }
                    if remember {
                        h.auth.guard(c, l, Purpose::ChatIndex, |_| Ok(()))?;
                    }
                    let reply = e.preview(h, c, l, &message, model, budget, t)?;
                    let mut candidate = None;
                    if model != Model::RemoteMock && h.auth.guard(c,l,Purpose::Learn,|_|Ok(())).is_err() &&
                            h.auth.guard(c, l, Purpose::ChatIndex, |_| Ok(())).is_ok() {
                        let source =
                            Message::user(h.auth.room(c, l)?,
                                uuid::Uuid::new_v4().to_string(), message);
                        if e.ticket() != t { return Err("turn cancelled".into()) }
                        candidate =
                            h.capture_turn(c, l, &source,
                                    if remember {
                                        WriteKind::Explicit
                                    } else { WriteKind::Automatic }, || e.ticket() == t)?;
                    }
                    Ok(json!({"reply":reply,"candidate":candidate}))
                }).await
}
#[tauri::command]
async fn chat_queue<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease) -> R<Vec<Candidate>> {
    chat_dispatch(window, state, lease, Purpose::ChatManage,
            |h, c, l, _, _| h.pending_chat(c, l)).await
}
#[tauri::command]
async fn chat_confirm<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String, revision: u64)
    -> R<Candidate> {
    chat_dispatch(window, state, lease, Purpose::ChatManage,
            move |h, c, l, _, _| h.confirm_chat(c, l, &id, revision)).await
}
#[tauri::command]
async fn chat_correct<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String, revision: u64,
    content: String) -> R<Candidate> {
    chat_dispatch(window, state, lease, Purpose::ChatIndex,
            move |h, c, l, _, _|
                h.correct_chat(c, l, &id, revision, &content)).await
}
#[tauri::command]
async fn chat_forget<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String, revision: u64)
    -> R<()> {
    chat_dispatch(window, state, lease, Purpose::ChatManage,
            move |h, c, l, _, _|
                h.forget_chat_memory(c, l, &id, revision)).await
}
#[tauri::command]
async fn chat_pin<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, id: String, revision: u64,
    pinned: bool) -> R<()> {
    chat_dispatch(window, state, lease, Purpose::ChatManage,
            move |h, c, l, _, _|
                h.pin_chat_memory(c, l, &id, revision, pinned)).await
}
#[tauri::command]
async fn chat_enable<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease, enabled: bool) -> R<()> {
    chat_dispatch(window, state, lease, Purpose::ChatManage,
            move |h, c, l, _, _| h.enable_room(c, l, enabled)).await
}
#[tauri::command]
fn chat_cancel<Rt: Runtime>(window: WebviewWindow<Rt>,
    state: State<'_, PilotState>, lease: Lease) -> R<()> {
    state.host.auth.room(&caller(&window)?, &lease)?;
    state.host.auth.revoke_lease(&lease);
    state.retrieval.cancel();
    Ok(())
}
#[tauri::command]
async fn learning_settings<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,next:crate::learning::Mode)->R<()>{
    chat_dispatch(window,state,lease,Purpose::Learn,move|h,c,l,_,_|h.learning_mode(c,l,next)).await
}

#[tauri::command]
async fn learning_submit<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,key:String,input:crate::learning::Input)->R<String>{
    chat_dispatch(window,state,lease,Purpose::Learn,move|h,c,l,_,_|h.submit_learning(c,l,&key,&input)).await
}

#[tauri::command]
async fn learning_index<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,msg:String,revision:u64)->R<String>{
    chat_dispatch(window,state,lease,Purpose::Learn,move|h,c,l,_,_|h.learn_indexed(c,l,&msg,revision)).await
}

#[tauri::command]
async fn learning_review<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,id:String,revision:u64,accept:bool)->R<()>{
    chat_dispatch(window,state,lease,Purpose::Learn,move|h,c,l,_,_|h.review_learning(c,l,&id,revision,accept)).await
}

#[tauri::command]
async fn learning_amend<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,id:String,revision:u64,input:crate::learning::Input)->R<String>{
    chat_dispatch(window,state,lease,Purpose::Learn,move|h,c,l,_,_|h.amend_learning(c,l,&id,revision,&input)).await
}

#[tauri::command]
async fn learning_delete<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,id:String,revision:u64)->R<()>{
    chat_dispatch(window,state,lease,Purpose::Learn,move|h,c,l,_,_|h.forget_learning(c,l,&id,revision)).await
}

#[tauri::command]
async fn learning_preference<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,id:String,revision:u64,memory_revision:u64,enabled:bool)->R<()>{
    chat_dispatch(window,state,lease,Purpose::Learn,move|h,c,l,_,_|h.toggle_preference(c,l,&id,revision,memory_revision,enabled)).await
}

#[tauri::command]
async fn learning_panel<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease)->R<Value>{
    chat_dispatch(window,state,lease,Purpose::Learn,move|h,c,l,_,_|h.learning_panel(c,l)).await
}

#[tauri::command]
async fn dream_settings<Rt: Runtime>(window:WebviewWindow<Rt>, state:State<'_,PilotState>, lease:Lease, mode:crate::dreaming::Mode, task:crate::dreaming::Task, interval:u64)->R<()>{
    dispatch(window,state,lease,Purpose::Dream,move |h,c,l|h.dream_settings(c,l,mode,task,interval)).await
}

#[tauri::command]
async fn dream_enqueue<Rt: Runtime>(window:WebviewWindow<Rt>, state:State<'_,PilotState>, lease:Lease, task:crate::dreaming::Task, key:String)->R<String>{
    dispatch(window,state,lease,Purpose::Dream,move |h,c,l|h.dream_enqueue(c,l,task,&key)).await
}

#[tauri::command]
async fn dream_pulse<Rt: Runtime>(window:WebviewWindow<Rt>, state:State<'_,PilotState>, lease:Lease)->R<Option<String>>{
    dispatch(window,state,lease,Purpose::Dream,move |h,c,l|{h.dream_trigger(c,l)?; h.dream_work(c,l)}).await
}

#[tauri::command]
async fn dream_control<Rt: Runtime>(window:WebviewWindow<Rt>, state:State<'_,PilotState>, lease:Lease, id:String, revision:u64, action:crate::dreaming::Control)->R<()>{
    dispatch(window,state,lease,Purpose::Dream,move |h,c,l|h.dream_control(c,l,&id,revision,action)).await
}

#[tauri::command]
async fn dream_review<Rt: Runtime>(window:WebviewWindow<Rt>, state:State<'_,PilotState>, lease:Lease, id:String, revision:u64, accept:bool)->R<()>{
    dispatch(window,state,lease,Purpose::Dream,move |h,c,l|h.dream_review(c,l,&id,revision,accept)).await
}

#[tauri::command]
async fn dream_inspect<Rt: Runtime>(window:WebviewWindow<Rt>, state:State<'_,PilotState>, lease:Lease, id:String)->R<Value>{
    dispatch(window,state,lease,Purpose::Dream,move |h,c,l|h.dream_inspect(c,l,&id)).await
}

#[tauri::command]
async fn dream_panel<Rt: Runtime>(window:WebviewWindow<Rt>, state:State<'_,PilotState>, lease:Lease)->R<Value>{
    dispatch(window,state,lease,Purpose::Dream,move |h,c,l|h.dream_panel(c,l)).await
}

#[tauri::command]
async fn library_files<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease)->R<Vec<String>>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.library_files(c,l)).await
}

#[tauri::command]
async fn library_import<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, file:String, expected:u64, size:usize, overlap:usize)->R<String>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.library_import(c,l,&file,expected,size,overlap)).await
}

#[tauri::command]
async fn library_change<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, id:String,revision:u64,action:crate::library::DocAction)->R<()>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.library_change(c,l,&id,revision,action)).await
}

#[tauri::command]
async fn library_list<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease)->R<Value>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.library_list(c,l)).await
}

#[tauri::command]
async fn library_detail<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, id:String,revision:u64)->R<Value>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.library_detail(c,l,&id,revision)).await
}

#[tauri::command]
async fn library_search<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, query:String,revision:Option<u64>)->R<Vec<Value>>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.library_search(c,l,&query,revision)).await
}

#[tauri::command]
async fn library_preview<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, query:String,limits:crate::library::Bounds,expand:bool)->R<Value>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.library_preview(c,l,&query,limits,expand)).await
}

#[tauri::command]
async fn graph_change<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, action:crate::library::GraphAction)->R<String>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.graph_change(c,l,action)).await
}

#[tauri::command]
async fn graph_search<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, query:String,kind:Option<crate::library::NodeKind>)->R<Value>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.graph_search(c,l,&query,kind)).await
}

#[tauri::command]
async fn graph_node<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, id:String)->R<Value>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.graph_node(c,l,&id)).await
}

#[tauri::command]
async fn graph_walk<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease, id:String,limits:crate::library::Bounds,relation:Option<crate::library::Relation>)->R<Value>{
    dispatch(window,state,lease,Purpose::Library,move |h,c,l| h.graph_walk(c,l,&id,limits,relation)).await
}

#[tauri::command]
async fn dashboard_session<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease)->R<Value>{
    dispatch(window,state,lease,Purpose::ChatRecall,move |host,c,l|host.dashboard_session(c,l)).await
}

#[tauri::command]
async fn dashboard_overview<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease)->R<Value>{
    dispatch(window,state,lease,Purpose::ChatRecall,move |host,c,l|host.dashboard_overview(c,l)).await
}

#[tauri::command]
async fn dashboard_memories<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,page:crate::dashboard::Page)->R<Value>{
    dispatch(window,state,lease,Purpose::ChatRecall,move |host,c,l|host.dashboard_memories(c,l,&page)).await
}

#[tauri::command]
async fn dashboard_memory<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,id:String,revision:u64)->R<Value>{
    dispatch(window,state,lease,Purpose::ChatRecall,move |host,c,l|host.dashboard_memory(c,l,&id,revision)).await
}

#[tauri::command]
async fn dashboard_library_evidence<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,id:String,revision:u64,edge:bool)->R<Value>{
    dispatch(window,state,lease,Purpose::Library,move |host,c,l|host.dashboard_library_evidence(c,l,&id,revision,edge)).await
}

#[tauri::command]
async fn dashboard_learning<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,id:String,revision:u64)->R<Value>{
    dispatch(window,state,lease,Purpose::Learn,move |host,c,l|host.dashboard_learning(c,l,&id,revision)).await
}

#[tauri::command]
async fn dashboard_feed<Rt:Runtime>(window:WebviewWindow<Rt>,state:State<'_,PilotState>,lease:Lease,kind:crate::dashboard::Feed,page:crate::dashboard::Page)->R<Value>{
    dispatch(window,state,lease,Purpose::ChatRecall,move |host,c,l|host.dashboard_feed(c,l,kind,&page)).await
}
