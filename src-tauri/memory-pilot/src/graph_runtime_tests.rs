//! Synthetic encrypted traversal through the real caller/lease/commit path.
//! The extra metadata observer forwards native process/path checks; it never
//! constructs an ApprovedProductionRuntime or claims physical artifact approval.
use super::*;
use crate::library::{Bounds, GraphAction};
use crate::local_identity::{PRODUCTION_APP, PRODUCTION_WINDOW};
use std::sync::atomic::{AtomicUsize, Ordering};

type ProgressAction = Box<dyn FnOnce(&Authority, &Caller, &Lease)>;
thread_local! {
    static QUERY_CHECKPOINT: std::cell::RefCell<Option<(usize, ProgressAction)>> = const { std::cell::RefCell::new(None) };
}
struct QueryCheckpoint;
impl Drop for QueryCheckpoint {
    fn drop(&mut self) { QUERY_CHECKPOINT.with(|value| { value.borrow_mut().take(); }); }
}
fn at_progress(count: usize, action: impl FnOnce(&Authority, &Caller, &Lease) + 'static) -> QueryCheckpoint {
    QUERY_CHECKPOINT.with(|value| {
        assert!(value.borrow().is_none(), "one isolated traversal checkpoint at a time");
        *value.borrow_mut() = Some((count, Box::new(action)));
    });
    QueryCheckpoint
}
pub(crate) fn checkpoint(authority: &Authority, caller: &Caller, lease: &Lease) {
    let action = QUERY_CHECKPOINT.with(|value| {
        let mut value = value.borrow_mut();
        let Some((remaining, _)) = value.as_mut() else { return None };
        if *remaining > 0 { *remaining -= 1; return None }
        value.take().map(|(_, action)| action)
    });
    // Real cancellation can acquire authority locks. No observer/authority
    // mutex or RefCell borrow is retained while the injected event occurs.
    if let Some(action) = action { action(authority, caller, lease); }
}

fn fixture() -> (crate::Host, Caller, Lease, String) {
    let caller = Caller { app: PRODUCTION_APP.into(), webview: PRODUCTION_WINDOW.into() };
    let root = crate::tests::dir();
    std::fs::create_dir_all(&root).unwrap();
    let authority = crate::production_runtime::repository_authority::RepositoryAuthority::fixture(&root, "graph-native-repository", true).unwrap();
    let binding = Binding { owner: authority.owner().into(), scope: Scope { kind: "project".into(), project: Some(authority.initial_project().into()), persona: None, room: None },
        private: false, purposes: vec![Purpose::Read, Purpose::Write, Purpose::Library, Purpose::Index] };
    let host = crate::Host::open_bound(authority).unwrap();
    host.auth.state.lock().unwrap().native_caller = Some(caller.clone());
    let lease = host.auth.approve(host.auth.ticket().unwrap(), caller.clone(), binding, Duration::from_secs(60)).unwrap();
    let selected_root = root.join("selected-files");
    std::fs::create_dir_all(&selected_root).unwrap();
    let selected = crate::library::selection::SelectedFiles::isolated_synthetic(&selected_root).unwrap();
    let file = selected_root.join("native-library.txt");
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
    host.graph_change(&caller, &lease, GraphAction::FromDocument { id, revision: 1 }).unwrap();
    // The native document detail already supplied this exact candidate node.
    // Setup does not need a separate bounded search before testing traversal.
    let node_id = detail["candidates"].as_array().unwrap().iter()
        .find(|r| r[2] == "PHASE8C R3 Alpha Parser").unwrap()[1].as_str().unwrap().to_owned();
    let node = host.graph_node(&caller, &lease, &node_id).unwrap();
    let edge = &node["edges"][0];
    host.graph_change(&caller, &lease, GraphAction::ReviewEdge {
        id: edge[0].as_str().unwrap().into(), revision: edge[5].as_str().unwrap().parse().unwrap(), accept: true,
    }).unwrap();
    (host, caller, lease, node_id)
}

#[test]
fn encrypted_native_graph_forwarded_observation_is_bounded() {
    let (host, caller, lease, node) = fixture();
    let observed = Arc::new(crate::production_runtime::NativeProductionRuntime::observe().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let cost_ns = Arc::new(AtomicU64::new(0));
    let (count, measured) = (calls.clone(), cost_ns.clone());
    *host.auth.boundary_probe.lock().unwrap() = Some(Arc::new(move || {
        let at = Instant::now();
        let result = observed.webview2_directory().map(|_| ());
        measured.fetch_add(at.elapsed().as_nanos() as u64, Ordering::Relaxed);
        count.fetch_add(1, Ordering::Relaxed);
        result
    }));
    let at = Instant::now();
    let result = host.graph_walk(&caller, &lease, &node, Bounds::default(), None);
    eprintln!("GRAPH_NATIVE_METADATA traversal_ms={} observations={} metadata_ms={} result={:?}",
        at.elapsed().as_millis(), calls.load(Ordering::Relaxed), cost_ns.load(Ordering::Relaxed) / 1_000_000,
        result.as_ref().map(|v| (v["nodes"].as_array().unwrap().len(), v["edges"].as_array().unwrap().len())));
    let walk = result.expect("valid reviewed21chunk graph must finish with native observation forwarding");
    assert_eq!(walk["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(walk["edges"].as_array().unwrap().len(), 1);
    assert_eq!(walk["edges"][0]["verification"], "reviewed-relation");
    assert!(calls.load(Ordering::Relaxed) > 0);
    assert_eq!(walk["scope"], serde_json::to_value(host.auth.guard(&caller, &lease, Purpose::Library,
        |b| Ok(b.scope.clone())).unwrap()).unwrap());
    assert_eq!(host.graph_search(&caller, &lease, "PHASE8C R3 Alpha Parser", None).unwrap().as_array().unwrap().len(), 1);
}

fn fresh(host: &crate::Host, caller: &Caller, binding: &Binding) -> Lease {
    host.auth.revoke();
    host.auth.approve(host.auth.ticket().unwrap(), caller.clone(), binding.clone(), Duration::from_secs(60)).unwrap()
}
fn valid(host: &crate::Host, caller: &Caller, lease: &Lease, node: &str) {
    let walk = host.graph_walk(caller, lease, node, Bounds::default(), None).unwrap();
    assert_eq!(walk["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(walk["edges"].as_array().unwrap().len(), 1);
}

#[test]
fn encrypted_native_graph_deadline_cancellation_expiry_revocation_and_cleanup() {
    let (host, caller, mut lease, node) = fixture();
    let binding = host.auth.guard(&caller, &lease, Purpose::Library, |b| Ok(b.clone())).unwrap();
    // The first two checkpoints are the interruptible entry and BFS node
    // fence. Fire the third during the SQLite progress path, after setup.
    {
        let _checkpoint = at_progress(2, |_, _, _| std::thread::sleep(Duration::from_millis(550)));
        let error = host.graph_walk(&caller, &lease, &node, Bounds::default(), None).unwrap_err();
        assert_eq!(error, "SQLite status 9", "the existing500ms bound must interrupt native SQLite work");
    }
    valid(&host, &caller, &lease, &node); // Same connection: progress handler and read transaction cleaned up.
    for event in ["lease-cancel", "grant-expiry", "authority-revoke"] {
        let _checkpoint = at_progress(2, move |auth, _, lease| match event {
            "lease-cancel" => auth.revoke_lease(lease),
            "grant-expiry" => auth.state.lock().unwrap().session.as_mut().unwrap().until = Instant::now(),
            _ => auth.revoke(),
        });
        assert!(host.graph_walk(&caller, &lease, &node, Bounds::default(), None).is_err(), "{event}");
        drop(_checkpoint);
        assert!(host.graph_walk(&caller, &lease, &node, Bounds::default(), None).is_err(), "old lease remains denied after{event}");
        lease = fresh(&host, &caller, &binding);
        valid(&host, &caller, &lease, &node);
    }
    let denied = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let gate = denied.clone();
    let observed = Arc::new(crate::production_runtime::NativeProductionRuntime::observe().unwrap());
    *host.auth.boundary_probe.lock().unwrap() = Some(Arc::new(move || {
        observed.webview2_directory()?;
        if gate.load(Ordering::Acquire) { Err("synthetic native boundary revoked".into()) } else { Ok(()) }
    }));
    {
        let denied = denied.clone();
        let _checkpoint = at_progress(2, move |_, _, _| denied.store(true, Ordering::Release));
        assert!(host.graph_walk(&caller, &lease, &node, Bounds::default(), None).is_err());
    }
    denied.store(false, Ordering::Release);
    valid(&host, &caller, &lease, &node);

    // A real project reissue cancels the old operation. Its old lease cannot
    // cancel the new project, and that project cannot traverse Alpha's node.
    let replacement = Arc::new(Mutex::new(None));
    let issued = replacement.clone();
    let mut other = binding.clone();
    other.scope.project = Some(Uuid::new_v4().to_string());
    {
        let _checkpoint = at_progress(2, move |auth, caller, _| {
            auth.revoke();
            *issued.lock().unwrap() = Some(auth.approve(auth.ticket().unwrap(), caller.clone(), other, Duration::from_secs(60)).unwrap());
        });
        assert!(host.graph_walk(&caller, &lease, &node, Bounds::default(), None).is_err());
    }
    let newer = replacement.lock().unwrap().take().unwrap();
    host.auth.revoke_lease(&lease);
    host.auth.guard(&caller, &newer, Purpose::Library, |_| Ok(())).unwrap();
    assert!(host.graph_walk(&caller, &newer, &node, Bounds::default(), None).is_err());
    lease = fresh(&host, &caller, &binding);
    valid(&host, &caller, &lease, &node);

    // Two independent operations share only the repository serialization;
    // neither inherits the previous call's cancelled SQLite progress state.
    let host = Arc::new(host);
    let joins: Vec<_> = (0..2).map(|_| {
        let (host, caller, lease, node) = (host.clone(), caller.clone(), lease.clone(), node.clone());
        std::thread::spawn(move || valid(&host, &caller, &lease, &node))
    }).collect();
    for worker in joins { worker.join().unwrap(); }
    valid(&host, &caller, &lease, &node);
}

#[test]
fn protected_preview_limits_sources_and_rejects_revoked_grant() {
    let (host, caller, lease, _) = fixture();
    let items = host.protected_preview(&caller, &lease, "Alpha").unwrap();
    assert!(!items.is_empty() && items.len() <= 6);
    assert!(serde_json::to_vec(&items).unwrap().len() <= 4096);
    for item in items {
        assert_eq!(item["kind"], "document");
        assert_eq!(item["revision"], 1);
        assert_eq!(item["hash"].as_str().unwrap().len(), 64);
        assert!(item["excerpt"].as_str().unwrap().chars().count() <= 240);
    }
    host.auth.revoke();
    assert!(host.protected_preview(&caller, &lease, "Alpha").is_err());
}

#[cfg(feature="pilot-ipc")]
#[test]
#[ignore = "requires installed pinned LU runtime and Qwen2.5 Coder GGUF"]
fn protected_inference_answers_from_encrypted_fixture() {
    let (host, caller, initial, _) = fixture();
    let binding = host.auth.guard(&caller, &initial, Purpose::Library, |b| Ok(b.clone())).unwrap();
    let lease = host.auth.approve(host.auth.ticket().unwrap(), caller.clone(), binding, Duration::from_secs(240)).unwrap();
    let items = host.protected_preview(&caller, &lease, "PHASE8C R3 Alpha Parser").unwrap();
    assert!(items.iter().any(|v| v["kind"] == "relation"));
    let result = crate::production_runtime::inference::answer(
        "What is the exact name of the entity the Alpha Parser depends on? Answer only with the entity name.",
        &items, || Ok(()), || Ok(()), || host.auth.guard(&caller, &lease, Purpose::Library, |_| Ok(()))).unwrap();
    assert!(result.to_lowercase().contains("r3 scope"));
}

#[cfg(feature="pilot-ipc")]
#[test]
#[ignore = "requires installed pinned LU runtime and Qwen2.5 Coder GGUF"]
fn protected_inference_revokes_during_actual_stream() {
    let (host, caller, initial, _) = fixture();
    let binding = host.auth.guard(&caller, &initial, Purpose::Library, |b| Ok(b.clone())).unwrap();
    let lease = host.auth.approve(host.auth.ticket().unwrap(), caller.clone(), binding, Duration::from_secs(240)).unwrap();
    let items = host.protected_preview(&caller, &lease, "Alpha").unwrap();
    let seen = std::cell::Cell::new(false);
    let result = crate::production_runtime::inference::answer("Describe the retrieved material.", &items,
        || Ok(()), || {
            seen.set(true);
            host.auth.revoke();
            host.auth.guard(&caller, &lease, Purpose::Library, |_| Ok(()))
        }, || host.auth.guard(&caller, &lease, Purpose::Library, |_| Ok(())));
    assert!(seen.get() && result.is_err());
}

#[test]
fn protected_preview_relation_cites_active_document_only() {
    let (host, caller, lease, _) = fixture();
    let query = "PHASE8C R3 Alpha Parser";
    let rows = host.protected_preview(&caller, &lease, query).unwrap();
    assert!(rows.len() <= 6 && serde_json::to_vec(&rows).unwrap().len() <= 4096);
    let edges: Vec<_> = rows.iter().filter(|item| item["kind"] == "relation").collect();
    assert_eq!(edges.len(), 1);
    let edge = edges[0];
    assert!(edge["excerpt"].as_str().unwrap().contains("PHASE8C R3 Scope"));
    let doc = edge["document"].as_str().unwrap();
    let detail = host.library_detail(&caller, &lease, doc, 1).unwrap();
    assert!(detail["chunks"].as_array().unwrap().iter().any(|chunk|
        chunk["chunk"] == edge["chunk"] && chunk["hash"] == edge["hash"] && chunk["revision"] == edge["document_revision"]));
    host.library_change(&caller, &lease, doc, 1, crate::library::DocAction::Archive).unwrap();
    assert!(host.protected_preview(&caller, &lease, query).unwrap().is_empty());
}

#[test]
fn protected_preview_memory_review_forget_and_project_scope() {
    let (host, caller, initial, _) = fixture();
    let mut binding = host.auth.guard(&caller,&initial,Purpose::Read,|b| Ok(b.clone())).unwrap();
    binding.purposes.extend([Purpose::Review, Purpose::Delete]);
    let lease = fresh(&host,&caller,&binding);
    let note = crate::Entry {
        id: "preview-memory".into(), title: "Synthetic policy".into(),
        content: "ReviewMarker synthetic protected preview".into(), evidence: "synthetic-source".into(),
        kind: "user-fact".into(), tags: vec![], keywords: vec![], pinned: false,
        sensitive: false, confidence: 0.0,
    };
    host.create(&caller,&lease,&note).unwrap();
    assert!(host.protected_preview(&caller,&lease,"ReviewMarker").unwrap().is_empty());
    host.review(&caller,&lease,&note.id,1,"synthetic user review","verified",None).unwrap();
    let rows = host.protected_preview(&caller,&lease,"ReviewMarker").unwrap();
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0]["source"], note.id);
    assert_eq!(rows[0]["revision"],2);
    let mut other = binding.clone();
    other.scope.project = Some(Uuid::new_v4().to_string());
    let foreign = fresh(&host,&caller,&other);
    match host.protected_preview(&caller,&foreign,"ReviewMarker") {
        Ok(rows) => assert!(rows.is_empty()),
        Err(reason) => assert_eq!(reason, crate::repository::EMPTY_PARTITION),
    }
    assert!(host.protected_preview(&caller,&lease,"ReviewMarker").is_err());
    let restored = fresh(&host,&caller,&binding);
    host.delete(&caller,&restored,&note.id,2).unwrap();
    assert!(host.protected_preview(&caller,&restored,"ReviewMarker").unwrap().is_empty());
}

#[test]
fn persistent_chat_order_authorization_snapshot_and_forget() {
    let (host,c,initial,_) = fixture();
    let mut b=host.auth.guard(&c,&initial,Purpose::Read,|b|Ok(b.clone())).unwrap();
    b.purposes.extend([Purpose::Delete,Purpose::Review,Purpose::Backup,Purpose::Restore]);
    let l=fresh(&host,&c,&b);
    let id=Uuid::new_v4().to_string();
    let sources=host.protected_preview(&c,&l,"Alpha").unwrap();
    let doc=sources[0]["source"].as_str().unwrap();
    let t=host.store_turn(&c,&l,&id,None,"Name the test marker","Orchid synthetic marker",&sources,||Ok(())).unwrap();
    let tail=host.store_turn(&c,&l,&id,Some(&t),"Repeat it","Orchid synthetic marker",&[],||Ok(())).unwrap();
    assert!(host.store_turn(&c,&l,&id,Some(&t),"stale","stale",&[],||Ok(())).is_err());
    assert!(host.store_turn(&c,&l,&id,Some(&tail),"cancel","late",&[],||Err::<(),_>("cancelled".into())).is_err());
    assert!(host.store_turn(&c,&l,&id,Some(&tail),"secret","password=synthetic-value",&[],||Ok(())).is_err());
    let proposed=host.propose_turn(&c,&l,&tail).unwrap();
    assert!(host.protected_preview(&c,&l,"Orchid").unwrap().is_empty());
    host.review(&c,&l,&proposed,1,"explicit synthetic confirmation","verified",None).unwrap();
    assert_eq!(host.protected_preview(&c,&l,"Orchid").unwrap()[0]["source"],proposed);
    let snapshot=host.backup(&c,&l).unwrap();
    host.restore(&c,&l,&snapshot).unwrap();
    host.lock_profile().unwrap();
    assert!(host.transcript(&c,&l,&id).is_err());
    host.unlock_profile().unwrap();
    let mut other=b.clone(); other.scope.project=Some(Uuid::new_v4().to_string());
    let foreign=fresh(&host,&c,&other);
    assert!(host.conversations(&c,&foreign).unwrap().is_empty());
    assert!(host.transcript(&c,&foreign,&id).is_err());
    let l=fresh(&host,&c,&b);
    let turns=host.transcript(&c,&l,&id).unwrap();
    assert_eq!(turns.iter().map(|t|t.sequence).collect::<Vec<_>>(),[1,2]);
    assert_eq!(turns[0].sources,sources);
    host.library_change(&c,&l,doc,1,crate::library::DocAction::Delete).unwrap();
    assert!(host.transcript(&c,&l,&id).is_err());
    assert!(host.get(&c,&l,&proposed).is_err());
    assert!(host.restore(&c,&l,&snapshot).is_err());
}

#[test]
fn persistent_chat_revocation_during_store_rolls_back() {
    let (host,c,l,_) = fixture();
    let sources=host.protected_preview(&c,&l,"Alpha").unwrap();
    let id=Uuid::new_v4().to_string();
    let b=host.auth.guard(&c,&l,Purpose::Read,|b|Ok(b.clone())).unwrap();
    let calls=std::cell::Cell::new(0);
    let write=host.store_turn(&c,&l,&id,None,"synthetic question","synthetic response",&sources,||{
        calls.set(calls.get()+1);
        if calls.get()==2{host.auth.revoke()}
        Ok(())
    });
    assert!(write.is_err() && calls.get()==2);
    assert!(host.conversations(&c,&fresh(&host,&c,&b)).unwrap().is_empty());
}

#[test]
fn persistent_chat_restarts_in_another_process_and_migrates_v5() {
    use crate::production_runtime::repository_authority::RepositoryAuthority;
    const ID: &str = "87e43e1a-9a69-4472-a841-ec7b89880c01";
    let inherited = std::env::var_os("LU_CHAT_RESTART_FIXTURE");
    let root = inherited.as_ref().map(std::path::PathBuf::from).unwrap_or_else(crate::tests::dir);
    if inherited.is_none() { std::fs::create_dir_all(&root).unwrap(); }
    let authority = RepositoryAuthority::fixture(&root, "chat-restart", inherited.is_none()).unwrap();
    let caller = Caller { app: PRODUCTION_APP.into(), webview: PRODUCTION_WINDOW.into() };
    let binding = Binding { owner: authority.owner().into(), scope: Scope { kind: "project".into(),
        project: Some(authority.initial_project().into()), persona: None, room: None },
        private: false, purposes: vec![Purpose::Read,Purpose::Write,Purpose::Review,Purpose::Library,Purpose::Delete] };
    let host = crate::Host::open_bound(authority).unwrap();
    host.auth.state.lock().unwrap().native_caller = Some(caller.clone());
    let lease = fresh(&host,&caller,&binding);
    if inherited.is_some() {
        let history = host.transcript(&caller,&lease,ID).unwrap();
        assert_eq!(history.len(),1);
        assert_eq!(history[0].question,"Which synthetic marker?");
        assert_eq!(history[0].sources[0]["source"],"restart-memory");
        let context = crate::protected_chat::history_context(&history);
        assert_eq!(context[0]["answer"],"Amber synthetic label");
        host.store_turn(&caller,&lease,ID,Some(&history[0].id),"Use prior context","Amber synthetic label",&[],||Ok(())).unwrap();
        assert_eq!(host.transcript(&caller,&lease,ID).unwrap()[1].sequence,2);
        host.delete(&caller,&lease,"restart-memory",2).unwrap();
        assert!(host.conversations(&caller,&lease).unwrap().is_empty());
        return
    }
    let entry = crate::Entry { id:"restart-memory".into(),title:"Synthetic restart".into(),
        content:"Amber synthetic label".into(),kind:"user-fact".into(),evidence:"synthetic input".into(),
        tags:vec![],keywords:vec![],confidence:0.,pinned:false,sensitive:false };
    host.create(&caller,&lease,&entry).unwrap();
    host.review(&caller,&lease,&entry.id,1,"Synthetic manual confirmation","verified",None).unwrap();
    host.fixture_legacy_chat_schema().unwrap();
    assert!(host.conversations(&caller,&lease).unwrap().is_empty());
    let sources=host.consolidation_sources(&caller,&lease).unwrap();
    assert_eq!(sources.len(),1);
    host.store_turn(&caller,&lease,ID,None,"Which synthetic marker?","Amber synthetic label",&sources,||Ok(())).unwrap();
    drop(host);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact","authority::graph_runtime_tests::persistent_chat_restarts_in_another_process_and_migrates_v5","--nocapture"])
        .env("LU_CHAT_RESTART_FIXTURE",&root).status().unwrap();
    assert!(child.success());
}

#[cfg(feature="pilot-ipc")]
#[test]
#[ignore = "requires the installed pinned local Qwen2.5 Coder runtime"]
fn persistent_model_consolidates_reviewed_memory_and_saved_history() {
    let (host,c,initial,_) = fixture();
    let mut binding=host.auth.guard(&c,&initial,Purpose::Read,|b|Ok(b.clone())).unwrap();
    binding.purposes.push(Purpose::Review);
    let lease=host.auth.approve(host.auth.ticket().unwrap(),c.clone(),binding,Duration::from_secs(300)).unwrap();
    let entry=crate::Entry {id:"memory-consolidation".into(),title:"Synthetic shipping".into(),
        content:"The synthetic package color is lilac.".into(),kind:"user-fact".into(),evidence:"synthetic fixture".into(),
        tags:vec![],keywords:vec![],confidence:0.,pinned:false,sensitive:false};
    host.create(&c,&lease,&entry).unwrap();
    assert!(host.consolidation_sources(&c,&lease).unwrap().is_empty());
    host.review(&c,&lease,&entry.id,1,"Explicit fixture review","verified",None).unwrap();
    let id=Uuid::new_v4().to_string();
    let parent=host.store_turn(&c,&lease,&id,None,"Which synthetic animal is the mascot?","The synthetic mascot is a badger.",&[],||Ok(())).unwrap();
    let history=crate::protected_chat::history_context(&host.transcript(&c,&lease,&id).unwrap());
    let evidence=host.consolidation_sources(&c,&lease).unwrap();
    let question="Summarize the package color and mascot animal together in one sentence.";
    let answer=crate::production_runtime::inference::answer_in_conversation(question,&evidence,&history,||Ok(()),||Ok(()),
        ||host.auth.guard(&c,&lease,Purpose::Library,|_|Ok(()))).unwrap();
    let lower=answer.to_lowercase();
    assert!(lower.contains("lilac") && lower.contains("badger"),"missing a source in synthetic consolidation");
    let saved=host.store_turn(&c,&lease,&id,Some(&parent),question,&answer,&evidence,||Ok(())).unwrap();
    let proposed=host.propose_turn(&c,&lease,&saved).unwrap();
    assert_eq!(host.transaction(&c,&lease,Purpose::Review,false,|db,_|crate::repository::row(db,&proposed,false)).unwrap().status,"pending");
}
