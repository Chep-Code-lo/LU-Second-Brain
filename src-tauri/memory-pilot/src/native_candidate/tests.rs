use super::*;
use serde_json::{json, Value};
use tauri::{test::*, ipc::{CallbackFn, InvokeBody}, webview::InvokeRequest, WebviewWindowBuilder};

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").expect("isolated Phase 8B tests"))
        .join(format!("native-candidate-{}", uuid::Uuid::new_v4()))
}
fn fixture() -> (tauri::App<MockRuntime>, WebviewWindow<MockRuntime>) {
    let identity = LocalIdentity::open_adapter_fixture(&root()).unwrap();
    let mut context = mock_context(noop_assets()); context.config_mut().identifier = CANDIDATE_APP.into();
    let app = mock_builder().plugin(plugin(Some(identity))).invoke_handler(handler()).build(context).unwrap();
    let window = WebviewWindowBuilder::new(&app, CANDIDATE_WINDOW,
        tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    (app, window)
}
fn call(window: &WebviewWindow<MockRuntime>, command: &str, args: Value) -> Result<Value, Value> {
    get_ipc_response(window, InvokeRequest { cmd: format!("second_brain_{command}"),
        callback: CallbackFn(0), error: CallbackFn(1), url: window.url().unwrap(), body: InvokeBody::Json(args),
        headers: Default::default(), invoke_key: INVOKE_KEY.into() }).map(|value| value.deserialize::<Value>().unwrap())
}
fn approve(window: &WebviewWindow<MockRuntime>) -> Lease {
    let state = window.state::<CandidateState>(); let (identity, native) = state.resolve(window).unwrap();
    let ticket = identity.begin_approval(&native, crate::local_identity::IdentityMode::LocalDeviceOnly, false).unwrap();
    identity.finish_approval(&native, ticket, TTL, |_| Ok(true), || Ok(state.resolve(window)?.1)).unwrap()
}

#[test]
fn production_dispatch_rejects_unadmitted_windows_and_renderer_receipts() {
    for (label, source) in [("main", "http://tauri.localhost/"), ("onboarding", "http://tauri.localhost/second-brain.html"),
        (PRODUCTION_WINDOW, "https://example.invalid/second-brain.html"),
        (PRODUCTION_WINDOW, "http://tauri.localhost/second-brain.html")] {
        let mut context = mock_context(noop_assets()); context.config_mut().identifier = PRODUCTION_APP.into();
        // A correct application label/source still carries no actual browser,
        // artifact enrollment, repository or native approval capability.
        let app = mock_builder().invoke_handler(production_handler()).build(context).unwrap();
        let window = WebviewWindowBuilder::new(&app, label, tauri::WebviewUrl::External(source.parse().unwrap())).build().unwrap();
        for command in ["status", "draft", "unlock", "get", "snapshot_restore"] {
            let result = call(&window, command, json!({"request":{"approved":true,"production":true,"runtimeGeneration":1,
                "browserReady":true,"window":PRODUCTION_WINDOW,"artifactSha256":"0".repeat(64)}}));
            assert_eq!(result.unwrap_err().as_str(), Some("admitted native protected workspace required"), "{label} {source} {command}");
        }
    }
}

#[test]
fn native_draft_is_one_shot_and_revocation_clears_undelivered_text() {
    let (_app, window) = fixture();
    let state = window.state::<CandidateState>();
    let value = json!({"title":"Synthetic draft","content":"untrusted input only"});
    *state.draft.lock().unwrap() = Some(value.clone());
    assert_eq!(call(&window,"draft",json!({})).unwrap(),value);
    assert!(call(&window,"draft",json!({})).unwrap().is_null());
    *state.draft.lock().unwrap() = Some(value);
    state.invalidate(None,false).unwrap();
    assert!(call(&window,"draft",json!({})).unwrap().is_null());
}

#[test]
fn candidate_ipc_pending_crud_user_supplied_source_digest_and_cas() {
    let (_app, window) = fixture(); let lease = approve(&window);
    let content = "Synthetic explicit blue project choice";
    let source = json!({"conversationId":"conversation-1","messageId":"message-1","revision":1,"digest":crate::sha(content.as_bytes())});
    let created = call(&window, "create", json!({"request":{"lease":lease,"title":"User decision","content":content,"source":source}})).unwrap();
    let id = created["id"].as_str().unwrap();
    assert_eq!(created["status"], "pending"); assert_eq!(created["revision"], 1);
    assert_eq!(call(&window,"list",json!({"request":{"lease":lease}})).unwrap().as_array().unwrap().len(),1);
    assert_eq!(call(&window,"get",json!({"request":{"lease":lease,"id":id}})).unwrap()["status"],"pending");
    assert!(call(&window,"search",json!({"request":{"lease":lease,"query":"blue"}})).unwrap().as_array().unwrap().is_empty());
    let sources = call(&window,"source",json!({"request":{"lease":lease,"id":id}})).unwrap();
    assert_eq!(sources["chatSource"]["trust"],"user-supplied");
    assert_eq!(sources["chatSource"]["digest"],source["digest"]);
    let changed = call(&window,"update",json!({"request":{"lease":lease,"id":id,"revision":1,"title":"Edited decision","content":"Synthetic explicit green project choice"}})).unwrap();
    assert_eq!(changed["status"],"pending"); assert_eq!(changed["revision"],2);
    assert!(call(&window,"review",json!({"request":{"lease":lease,"id":id,"revision":1}})).is_err());
    let reviewed = call(&window,"review",json!({"request":{"lease":lease,"id":id,"revision":2}})).unwrap();
    assert_eq!(reviewed["status"],"verified"); assert_eq!(reviewed["revision"],3);
    assert_eq!(call(&window,"search",json!({"request":{"lease":lease,"query":"green"}})).unwrap().as_array().unwrap().len(),1);
    assert!(call(&window,"source",json!({"request":{"lease":lease,"id":id}})).unwrap().get("chatSource").is_none());
    call(&window,"delete",json!({"request":{"lease":lease,"id":id,"revision":3}})).unwrap();
    assert!(call(&window,"get",json!({"request":{"lease":lease,"id":id}})).is_err());
}

#[test]
fn candidate_ipc_rejects_forged_owner_scope_origin_and_locked_requests() {
    let (app, window) = fixture(); let lease = approve(&window);
    let base = json!({"request":{"lease":lease,"title":"Synthetic note","content":"Synthetic source-bound candidate data"}});
    let mut owner = base.clone(); owner["request"]["owner"] = json!("account/forged");
    assert!(call(&window,"create",owner).is_err());
    let mut partition = base.clone(); partition["request"]["partition"] = json!("forged");
    assert!(call(&window,"create",partition).is_err());
    let mut source = base.clone(); source["request"]["source"] = json!({"conversationId":"c","messageId":"m","revision":1,"digest":"0".repeat(64)});
    assert!(call(&window,"create",source).is_err());
    let other = WebviewWindowBuilder::new(&app,"other",tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    assert!(call(&other,"list",json!({"request":{"lease":lease}})).is_err());
    let external = WebviewWindowBuilder::new(&app,"external",tauri::WebviewUrl::External("https://example.invalid".parse().unwrap())).build().unwrap();
    assert!(call(&external,"list",json!({"request":{"lease":lease}})).is_err());
    call(&window,"lock",json!({"request":{}})).unwrap();
    assert!(call(&window,"list",json!({"request":{"lease":lease}})).is_err());
    assert_eq!(call(&window,"status",json!({})).unwrap()["locked"],true);
    let stale = json!({"request":{"lease":{"token":lease.token,"generation":lease.generation+1}}});
    assert!(call(&window,"list",stale).is_err());
}

#[test]
fn queued_native_result_is_cancelled_by_context_transition_and_cannot_revive_aba() {
    let (_app, window) = fixture(); let lease = approve(&window);
    let state = window.state::<CandidateState>(); let (identity, native) = state.resolve(&window).unwrap();
    let ticket = identity.begin_operation(&native,&lease,Purpose::Read).unwrap();
    let (ready, wait) = std::sync::mpsc::channel(); let (release, resume) = std::sync::mpsc::channel();
    let worker_identity=identity.clone(); let worker_native=native.clone(); let worker_lease=lease.clone(); let stale=ticket.clone();
    let worker=std::thread::spawn(move || {
        let result=worker_identity.manage_list(&worker_native,&worker_lease)?;
        ready.send(()).map_err(|_|"test signal unavailable")?;
        resume.recv_timeout(Duration::from_secs(2)).map_err(|_|"test signal deadline")?;
        worker_identity.complete_operation(&stale,result)
    });
    wait.recv_timeout(Duration::from_secs(2)).unwrap();
    identity.revoke(&native).unwrap();
    assert!(ticket.cancelled());
    release.send(()).unwrap(); assert!(worker.join().unwrap().is_err());
    let current = identity.attach_native_window(Caller { app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into() }).unwrap();
    let next=identity.begin_approval(&current,crate::local_identity::IdentityMode::LocalDeviceOnly,false).unwrap();
    let next_lease=identity.finish_approval(&current,next,TTL,|_|Ok(true),||Ok(current.clone())).unwrap();
    assert!(identity.begin_operation(&native,&lease,Purpose::Read).is_err());
    assert!(identity.complete_operation(&ticket,()).is_err());
    assert!(identity.begin_operation(&current,&next_lease,Purpose::Read).is_ok());
}

#[test]
fn default_plugin_is_closed_and_renderer_cannot_replace_native_approval() {
    let mut context=mock_context(noop_assets());context.config_mut().identifier="com.purpledoubled.locally-uncensored".into();
    let app=mock_builder().plugin(init()).invoke_handler(handler()).build(context).unwrap();
    let window=WebviewWindowBuilder::new(&app,"main",tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    let status=call(&window,"status",json!({})).unwrap();assert_eq!(status["available"],false);assert_eq!(status["locked"],true);
    assert!(call(&window,"unlock",json!({"request":{}})).is_err());
    assert!(call(&window,"unlock",json!({"request":{"approved":true}})).is_err());
    let (_candidate_app,candidate)=fixture();
    assert!(call(&candidate,"unlock",json!({"request":{}})).is_err());
    assert_eq!(call(&candidate,"status",json!({})).unwrap()["locked"],true);
}

#[test]
fn guest_bootstrap_denies_environment_test_root_before_profile_io() {
    // A valid legacy test namespace is not native guest launch authority. The
    // explicit-root plugin must fail before even creating registry metadata.
    let path=root();
    assert!(!path.exists());
    assert!(init_encrypted_candidate::<MockRuntime>(&path).is_err());
    assert!(!path.exists());
    assert!(init_guest_candidate::<MockRuntime>().is_err());
    assert!(!path.exists());
}

#[cfg(feature="encrypted-storage")]
#[test]
fn guest_named_storage_paths_cannot_fall_back_to_legacy_environment_authority() {
    let base=root();
    for name in ["LU-Phase8B-Candidate","lu-phase8b-candidate","LU-PHASE8B-CANDIDATE"] {
        let profile=base.join(name).join("data/synthetic-profile");
        assert!(!profile.exists());
        assert!(LocalIdentity::open_isolated_candidate(&profile).is_err());
        assert!(!profile.exists(),"failed native profile preflight must not create identity/key metadata");
        let storage=profile.join("encrypted-storage");
        let owner=format!("local-profile/{}",uuid::Uuid::new_v4());
        assert!(crate::Host::open_encrypted_candidate(&storage,&owner).is_err());
        assert!(!storage.exists(),"failed native key path preflight must not create encrypted/plain storage");
        let selection=profile.join("selected-files");
        assert!(crate::library::selection::SelectedFiles::isolated_synthetic(&selection).is_err());
        assert!(!selection.exists());
    }
}

#[cfg(feature="encrypted-storage")]
#[test]
fn encrypted_candidate_native_approval_key_lock_reopen_and_actual_management_bridge() {
    let path=root(); let identity=LocalIdentity::open_isolated_candidate(&path).unwrap();
    assert!(identity.storage_locked());
    let native=identity.attach_native_window(Caller { app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into() }).unwrap();
    let declined=identity.begin_approval(&native,crate::local_identity::IdentityMode::LocalDeviceOnly,false).unwrap();
    assert!(identity.finish_approval(&native,declined,TTL,|_|Ok(false),||Ok(native.clone())).is_err());
    assert!(identity.storage_locked());
    let approved=identity.begin_approval(&native,crate::local_identity::IdentityMode::LocalDeviceOnly,false).unwrap();
    let lease=identity.finish_approval(&native,approved,TTL,|_|Ok(true),||Ok(native.clone())).unwrap();
    assert!(!identity.storage_locked());
    let note=Entry { id:"encrypted-native-note".into(),title:"Encrypted explicit note".into(),content:"Synthetic encrypted candidate integration evidence".into(),
        evidence:"explicit-user/encrypted-bridge-fixture".into(),kind:"user-fact".into(),tags:vec![],keywords:vec![],confidence:0.0,pinned:false,sensitive:false };
    identity.create(&native,&lease,&note).unwrap();identity.review(&native,&lease,&note.id,1,"explicit-user/native-review").unwrap();
    let pending=identity.begin_operation(&native,&lease,Purpose::Read).unwrap();
    let value=identity.manage_get(&native,&lease,&note.id).unwrap();
    identity.revoke(&native).unwrap();assert!(identity.storage_locked());assert!(pending.cancelled());
    assert!(identity.complete_operation(&pending,value).is_err());
    assert!(identity.manage_get(&native,&lease,&note.id).is_err());
    drop(identity);
    let identity=LocalIdentity::open_isolated_candidate(&path).unwrap();assert!(identity.storage_locked());
    let mut context=mock_context(noop_assets());context.config_mut().identifier=CANDIDATE_APP.into();
    let app=mock_builder().plugin(plugin(Some(identity))).invoke_handler(handler()).build(context).unwrap();
    let window=WebviewWindowBuilder::new(&app,CANDIDATE_WINDOW,tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    assert!(call(&window,"get",json!({"request":{"lease":lease,"id":note.id}})).is_err());
    let fresh=approve(&window);
    let restored=call(&window,"get",json!({"request":{"lease":fresh,"id":note.id}})).unwrap();
    assert_eq!(restored["content"],note.content);assert_eq!(restored["status"],"verified");
    call(&window,"lock",json!({"request":{}})).unwrap();
    let state=window.state::<CandidateState>();assert!(state.backend.as_ref().unwrap().storage_locked());
    assert!(call(&window,"get",json!({"request":{"lease":fresh,"id":note.id}})).is_err());
}

#[cfg(feature="encrypted-storage")]
fn encrypted_fixture() -> (tauri::App<MockRuntime>, WebviewWindow<MockRuntime>) {
    encrypted_fixture_at(&root())
}

#[cfg(feature="encrypted-storage")]
fn encrypted_fixture_at(path: &std::path::Path) -> (tauri::App<MockRuntime>, WebviewWindow<MockRuntime>) {
    let identity = LocalIdentity::open_isolated_candidate(path).unwrap();
    let mut context = mock_context(noop_assets()); context.config_mut().identifier = CANDIDATE_APP.into();
    let app = mock_builder().plugin(plugin(Some(identity))).invoke_handler(handler()).build(context).unwrap();
    let window = WebviewWindowBuilder::new(&app, CANDIDATE_WINDOW,
        tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    (app, window)
}

#[cfg(feature="encrypted-storage")]
#[test]
fn browser_boundary_loss_revokes_key_grants_and_pending_results_before_recovery() {
    let (_app, window) = encrypted_fixture(); let old = approve(&window);
    let state = window.state::<CandidateState>(); let (identity, native) = state.resolve(&window).unwrap();
    let pending = identity.begin_operation(&native, &old, Purpose::Read).unwrap();
    assert!(!identity.storage_locked());
    state.browser_ready.store(false, Ordering::Release);
    // Status used to return unavailable before revoking the still-open key.
    let status = call(&window, "status", json!({})).unwrap();
    assert_eq!(status["available"], false); assert_eq!(status["locked"], true);
    assert!(identity.storage_locked()); assert!(identity.current_lease(&native).unwrap().is_none());
    assert!(pending.cancelled()); assert!(identity.complete_operation(&pending, ()).is_err());
    assert!(call(&window, "list", json!({"request":{"lease":old}})).is_err());
    state.browser_ready.store(true, Ordering::Release);
    assert!(call(&window, "list", json!({"request":{"lease":old}})).is_err(), "a recovered boundary must not revive a revoked lease");
    let fresh = approve(&window);
    assert!(fresh.generation > old.generation);
    assert!(call(&window, "list", json!({"request":{"lease":fresh}})).is_ok());
    // Protected dispatch must independently consume a new grant on failure,
    // without relying on a preceding status request or renderer lock.
    state.browser_ready.store(false, Ordering::Release);
    assert!(call(&window, "list", json!({"request":{"lease":fresh}})).is_err());
    assert!(identity.storage_locked()); assert!(identity.current_lease(&native).unwrap().is_none());
    state.browser_ready.store(true, Ordering::Release);
    assert!(call(&window, "list", json!({"request":{"lease":fresh}})).is_err());
}

#[cfg(feature="encrypted-storage")]
#[test]
fn registered_window_can_lock_while_browser_boundary_is_unavailable() {
    let (app, window) = encrypted_fixture(); let old = approve(&window);
    let state = window.state::<CandidateState>(); let (identity, native) = state.resolve(&window).unwrap();
    state.browser_ready.store(false, Ordering::Release);
    let other = WebviewWindowBuilder::new(&app, "other", tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    assert!(call(&other, "lock", json!({"request":{}})).is_err());
    assert!(!identity.storage_locked(), "an unregistered window cannot revoke another window's grant");
    call(&window, "lock", json!({"request":{}})).unwrap();
    assert!(identity.storage_locked()); assert!(identity.current_lease(&native).unwrap().is_none());
    state.browser_ready.store(true, Ordering::Release);
    assert!(call(&window, "list", json!({"request":{"lease":old}})).is_err());
    let fresh = approve(&window);
    assert!(call(&window, "list", json!({"request":{"lease":fresh}})).is_ok());
    call(&window, "lock", json!({"request":{}})).unwrap();
}

#[cfg(feature="encrypted-storage")]
fn approved_snapshot(window: &WebviewWindow<MockRuntime>, lease: Lease, action: SnapshotAction) -> R<Value> {
    // Uses the same resolve/queue/worker/post-await/stamped-delivery adapter as
    // the actual commands. Only the physical native prompt is a test callback.
    let state = window.state::<CandidateState>();
    let reply = tauri::async_runtime::block_on(snapshot_action(window.clone(), state, lease, action, |description| {
        assert!(description.recovery_limit.contains("DPAPI CurrentUser"));
        assert!(description.scope.project.is_some()); Ok(true)
    }))?;
    serde_json::to_value(reply).map_err(|_| "synthetic snapshot reply".into())
}

#[cfg(feature="encrypted-storage")]
#[test]
fn encrypted_snapshot_adapter_catalog_create_restore_and_reapproval() {
    let (_app, window) = encrypted_fixture(); let lease = approve(&window);
    assert!(call(&window,"snapshots",json!({"request":{"lease":lease}})).unwrap().as_array().unwrap().is_empty());
    let record = call(&window,"create",json!({"request":{"lease":lease,"title":"Synthetic snapshot note","content":"Synthetic encrypted snapshot adapter fixture"}})).unwrap();
    let id = record["id"].as_str().unwrap();
    let receipt = approved_snapshot(&window,lease.clone(),SnapshotAction::Create).unwrap();
    assert_eq!(receipt.as_object().unwrap().len(),2); assert_eq!(receipt["locked"],true);
    let snapshot = receipt["id"].as_str().unwrap(); assert_eq!(snapshot.len(),32);
    assert_eq!(call(&window,"status",json!({})).unwrap()["locked"],true);
    assert!(call(&window,"get",json!({"request":{"lease":lease,"id":id}})).is_err());
    let fresh = approve(&window);
    let catalog = call(&window,"snapshots",json!({"request":{"lease":fresh}})).unwrap();
    assert_eq!(catalog.as_array().unwrap().len(),1); assert_eq!(catalog[0]["id"],snapshot); assert_eq!(catalog[0]["fresh"],true);
    assert_eq!(catalog[0].as_object().unwrap().len(),3); assert_eq!(catalog[0]["head"].as_str().unwrap().len(),36);
    let restored = approved_snapshot(&window,fresh.clone(),SnapshotAction::Restore(snapshot.into())).unwrap();
    assert_eq!(restored["id"],snapshot); assert_eq!(restored["locked"],true);
    assert!(call(&window,"list",json!({"request":{"lease":fresh}})).is_err());
    let current = approve(&window);
    assert_eq!(call(&window,"get",json!({"request":{"lease":current,"id":id}})).unwrap()["content"],record["content"]);
    call(&window,"lock",json!({"request":{}})).unwrap();
}

#[cfg(feature="encrypted-storage")]
#[test]
fn encrypted_snapshot_adapter_stale_delete_foreign_profile_and_forged_input_denied() {
    let (_app, window) = encrypted_fixture(); let lease = approve(&window);
    let record = call(&window,"create",json!({"request":{"lease":lease,"title":"Synthetic deleted note","content":"Synthetic adapter anti resurrection record"}})).unwrap();
    let id = record["id"].as_str().unwrap();
    let receipt = approved_snapshot(&window,lease,SnapshotAction::Create).unwrap(); let snapshot = receipt["id"].as_str().unwrap();
    let fresh = approve(&window);
    call(&window,"delete",json!({"request":{"lease":fresh,"id":id,"revision":1}})).unwrap();
    assert_eq!(call(&window,"snapshots",json!({"request":{"lease":fresh}})).unwrap()[0]["fresh"],false);
    assert!(approved_snapshot(&window,fresh,SnapshotAction::Restore(snapshot.into())).is_err());
    assert!(window.state::<CandidateState>().backend.as_ref().unwrap().storage_locked());
    let current = approve(&window);
    assert!(call(&window,"get",json!({"request":{"lease":current,"id":id}})).is_err());
    let (_other_app, other) = encrypted_fixture(); let other_lease = approve(&other);
    assert!(approved_snapshot(&other,other_lease,SnapshotAction::Restore(snapshot.into())).is_err());
    let other_lease = approve(&other);
    for extra in ["approved","owner","path","destination"] {
        let mut request = json!({"request":{"lease":other_lease,"id":snapshot}}); request["request"][extra] = json!("renderer-forgery");
        assert!(call(&other,"snapshot_restore",request).is_err());
    }
    assert!(call(&other,"snapshot_restore",json!({"request":{"lease":other_lease,"id":"../escape"}})).is_err());
    assert!(other.state::<CandidateState>().backend.as_ref().unwrap().storage_locked());
}

#[cfg(feature="encrypted-storage")]
#[test]
fn actual_snapshot_commands_cannot_use_renderer_approval_or_skip_native_prompt() {
    let (_app, window) = encrypted_fixture(); let lease = approve(&window);
    assert!(call(&window,"snapshot_create",json!({"request":{"lease":lease,"approved":true}})).is_err());
    assert!(call(&window,"snapshot_create",json!({"request":{"lease":lease}})).is_err());
    assert!(window.state::<CandidateState>().backend.as_ref().unwrap().storage_locked());
    assert!(call(&window,"snapshots",json!({"request":{"lease":lease}})).is_err());
    let lease = approve(&window);
    assert!(call(&window,"snapshot_restore",json!({"request":{"lease":lease,"id":"a".repeat(32)}})).is_err());
    assert!(window.state::<CandidateState>().backend.as_ref().unwrap().storage_locked());
}

#[cfg(feature="encrypted-storage")]
#[test]
fn old_snapshot_adapter_invalidation_is_generation_bounded_and_preserves_new_approval() {
    use tauri::Listener;
    let (_app, window) = encrypted_fixture(); let old = approve(&window);
    let generation = old.generation;
    let (event_tx, event_rx) = std::sync::mpsc::channel();
    window.listen(INVALIDATED, move |event| { let _ = event_tx.send(event.payload().to_owned()); });
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
    let worker_window = window.clone();
    let worker = std::thread::spawn(move || {
        let state = worker_window.state::<CandidateState>();
        tauri::async_runtime::block_on(snapshot_action(worker_window.clone(), state, old, SnapshotAction::Create, move |_| {
            ready_tx.send(()).map_err(|_| "synthetic prompt signal")?;
            release_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "synthetic prompt release deadline")?;
            Ok(true)
        }))
    });
    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let fresh = approve(&window); assert!(fresh.generation > generation);
    release_tx.send(()).unwrap(); assert!(worker.join().unwrap().is_err());
    let event: Value = serde_json::from_str(&event_rx.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
    assert_eq!(event,json!({"throughGeneration":generation}));
    assert!(fresh.generation > event["throughGeneration"].as_u64().unwrap());
    assert!(!window.state::<CandidateState>().backend.as_ref().unwrap().storage_locked());
    assert!(call(&window,"list",json!({"request":{"lease":fresh}})).unwrap().as_array().unwrap().is_empty());
    call(&window,"lock",json!({"request":{}})).unwrap();
}

#[cfg(feature="encrypted-storage")]
#[test]
fn encrypted_snapshot_witness_catalog_and_approved_restore_recover_corrupt_primary() {
    use std::io::Write;
    let path = root(); let (_app, window) = encrypted_fixture_at(&path); let lease = approve(&window);
    let record = call(&window,"create",json!({"request":{"lease":lease,"title":"Synthetic recoverable note","content":"Synthetic intact encrypted snapshot recovery evidence"}})).unwrap();
    let receipt = approved_snapshot(&window,lease,SnapshotAction::Create).unwrap();
    let files = std::fs::read_dir(path.join("encrypted-storage/partitions")).unwrap()
        .map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|ext| ext == "sqlite")).collect::<Vec<_>>();
    assert_eq!(files.len(),1);
    let mut primary = std::fs::OpenOptions::new().write(true).open(&files[0]).unwrap();
    primary.write_all(b"SYNTHETIC CORRUPTION CONTROL").unwrap(); primary.sync_all().unwrap(); drop(primary);
    let recovery = approve(&window);
    let catalog = call(&window,"snapshots",json!({"request":{"lease":recovery}})).unwrap();
    assert_eq!(catalog[0]["id"],receipt["id"]); assert_eq!(catalog[0]["fresh"],true);
    assert!(call(&window,"get",json!({"request":{"lease":recovery,"id":record["id"]}})).is_err());
    approved_snapshot(&window,recovery,SnapshotAction::Restore(receipt["id"].as_str().unwrap().into())).unwrap();
    let current = approve(&window);
    assert_eq!(call(&window,"get",json!({"request":{"lease":current,"id":record["id"]}})).unwrap()["content"],record["content"]);
    call(&window,"lock",json!({"request":{}})).unwrap();
}

#[cfg(feature="encrypted-storage")]
fn encrypted_app()->(std::path::PathBuf,tauri::App<MockRuntime>,WebviewWindow<MockRuntime>){
 let path=root();let identity=LocalIdentity::open_isolated_candidate(&path).unwrap();let mut context=mock_context(noop_assets());context.config_mut().identifier=CANDIDATE_APP.into();
 let app=mock_builder().plugin(plugin(Some(identity))).invoke_handler(handler()).build(context).unwrap();let window=WebviewWindowBuilder::new(&app,CANDIDATE_WINDOW,tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();(path,app,window)
}
#[cfg(feature="encrypted-storage")]
#[test]
fn actual_native_library_graph_and_maintenance_commands_use_encrypted_scope(){
 let(path,_app,w)=encrypted_app();let l=approve(&w);let state=w.state::<CandidateState>();let(i,n)=state.resolve(&w).unwrap();
 assert_eq!(call(&w,"status",json!({})).unwrap()["capabilities"]["documents"],true);
 let file=path.join("selected-files").join("ipc.md");std::fs::write(&file,"# Native IPC\nentity | technology | Alpha | compiler | A\nentity | concept | Beta | target | B\nedge | Alpha | DEPENDS_ON | Beta\n").unwrap();
 let receipt=i.select_document(&n,&l,||Ok(Some(file.clone())),||Ok(n.clone())).unwrap();
 assert!(call(&w,"document_import",json!({"request":{"lease":l,"selection_id":receipt.selection_id,"revision":0,"path":file.to_string_lossy()}})).is_err());
 let id=call(&w,"document_import",json!({"request":{"lease":l,"selection_id":receipt.selection_id,"revision":0}})).unwrap();let id=id.as_str().unwrap();
 assert_eq!(call(&w,"documents",json!({"request":{"lease":l}})).unwrap()["documents"].as_array().unwrap().len(),1);
 assert!(!call(&w,"document_search",json!({"request":{"lease":l,"query":"Native IPC"}})).unwrap().as_array().unwrap().is_empty());
 loop{let d=call(&w,"document",json!({"request":{"lease":l,"id":id,"revision":1}})).unwrap();let Some(r)=d["candidates"].as_array().unwrap().iter().find(|r|r[4]=="pending")else{break};
  call(&w,"graph_change",json!({"request":{"lease":l,"action":{"op":"review-source","id":r[0],"revision":r[5].as_str().unwrap().parse::<u64>().unwrap(),"accept":true}}})).unwrap();}
 call(&w,"graph_change",json!({"request":{"lease":l,"action":{"op":"from-document","id":id,"revision":1}}})).unwrap();let nodes=call(&w,"graph_search",json!({"request":{"lease":l,"query":"Alpha"}})).unwrap();let node=nodes[0][0].as_str().unwrap();
 let evidence=call(&w,"graph_node",json!({"request":{"lease":l,"id":node}})).unwrap();let edge=&evidence["edges"][0];
 call(&w,"graph_change",json!({"request":{"lease":l,"action":{"op":"review-edge","id":edge[0],"revision":edge[5].as_str().unwrap().parse::<u64>().unwrap(),"accept":true}}})).unwrap();
 assert_eq!(call(&w,"graph_walk",json!({"request":{"lease":l,"id":node}})).unwrap()["nodes"].as_array().unwrap().len(),2);
 assert!(call(&w,"graph_change",json!({"request":{"lease":l,"action":{"op":"dream","proposal":"fake"}}})).is_err());
 assert!(i.begin_operation(&n,&l,Purpose::Index).is_ok());
 let head=i.document(&n,&l,id,1).unwrap();let maintenance=call(&w,"maintenance",json!({"request":{"lease":l}})).unwrap();assert_eq!(maintenance["documents"],1);assert_eq!(head,i.document(&n,&l,id,1).unwrap());
 call(&w,"document_change",json!({"request":{"lease":l,"id":id,"revision":1,"action":"delete"}})).unwrap();assert!(call(&w,"graph_node",json!({"request":{"lease":l,"id":node}})).is_err());
 assert!(call(&w,"document_select",json!({"request":{"lease":l,"path":file.to_string_lossy()}})).is_err());call(&w,"lock",json!({"request":{}})).unwrap();assert!(call(&w,"documents",json!({"request":{"lease":l}})).is_err());
}
#[cfg(feature="encrypted-storage")]
#[test]
fn actual_native_project_command_requires_native_approval_and_revokes_old_scope(){
 let(_path,_app,w)=encrypted_app();let l=approve(&w);let state=w.state::<CandidateState>();let(i,n)=state.resolve(&w).unwrap();let original=i.scope().project.unwrap();
 assert!(call(&w,"project_change",json!({"request":{"lease":l,"op":"create","approved":true}})).is_err());
 let result=tauri::async_runtime::block_on(project_action(w.clone(),w.state::<CandidateState>(),ProjectChangeRequest{lease:l.clone(),op:"create".into(),id:None},|_|Ok(true)));assert!(result.is_ok());assert!(i.current_lease(&n).unwrap().is_none());assert!(i.begin_operation(&n,&l,Purpose::Read).is_err());
 let next=approve(&w);let projects=call(&w,"projects",json!({"request":{"lease":next}})).unwrap();assert_eq!(projects.as_array().unwrap().len(),2);assert_ne!(i.scope().project.as_deref(),Some(original.as_str()));
 assert!(call(&w,"project_change",json!({"request":{"lease":next,"op":"switch","id":original}})).is_err());assert!(i.current_lease(&n).unwrap().is_none());
}

#[cfg(feature="encrypted-storage")]
#[test]
fn native_maintenance_requires_index_even_when_library_purpose_is_valid(){
 let(_path,_app,w)=encrypted_app();let l=approve(&w);let state=w.state::<CandidateState>();let(i,n)=state.resolve(&w).unwrap();
 let altered=i.without_index_test_grant(&n,&l).unwrap();
 assert!(i.library_grant_test(&n,&altered));
 assert!(call(&w,"maintenance",json!({"request":{"lease":altered}})).is_err());
}
