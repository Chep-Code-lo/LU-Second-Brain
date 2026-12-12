use super::*;use crate::{cross_chat::*, tests::{caller, dir}};
fn open(h: &Host, r: Room, index: bool) -> Lease {
    h.approve_room(caller(), r, index, || Ok(true), || Ok(caller())).unwrap()
}
fn add(h: &Host, l: &Lease, r: Room, id: &str, body: &str, mode: WriteKind)
    -> Candidate {
    let m = Message::user(r, id.into(), body.into());
    h.index_history(&caller(), l, &[m]).unwrap();
    h.extract_chat(&caller(), l, id, 1, mode).unwrap().unwrap()
}
#[test]
fn cross_project_fixture() {
    let h = Host::open_research(&dir()).unwrap();
    let c = caller();
    let a = open(&h, Room::AlphaA, true);
    let v =
        add(&h, &a, Room::AlphaA, "one", "decision | màu | Chọn màu xanh",
            WriteKind::Explicit);
    let b = open(&h, Room::AlphaB, false);
    let engine = Retriever::default();
    assert_eq!(engine.search(&h,&c,&b,"màu xanh",1024,0).unwrap().evidence[0].id,v.id);
    let d = open(&h, Room::Beta, false);
    assert!(engine.search(&h,&c,&d,"màu xanh",1024,0).unwrap().evidence.is_empty());
}

fn fixture() -> (Host, Caller, Lease, Retriever) {
    let h = Host::open_research(&dir()).unwrap();
    let c = caller();
    let l = open(&h, Room::AlphaA, true);
    (h, c, l, Retriever::default())
}
#[test]
fn grants_share_only_matching_native_partition() {
    for (a, b, allowed) in
        [(Room::GlobalA, Room::GlobalB, true),
                (Room::GlobalA, Room::AlphaA, false),
                (Room::WriterA, Room::WriterB, true),
                (Room::WriterA, Room::Editor, false),
                (Room::PersonalA, Room::PersonalB, false),
                (Room::AlphaA, Room::OtherOwner, false)] {
        let (h, c, _, e) = fixture();
        let l = open(&h, a, true);
        let v =
            add(&h, &l, a, "pref",
                "preference | editor | Dark editor palette",
                WriteKind::Explicit);
        let b = open(&h, b, false);
        let r = e.search(&h, &c, &b, "palette", 2048, 0).unwrap();
        assert_eq!(r.evidence.first().map(|x|&x.id),allowed.then_some(&v.id));
        assert!(h.index_history(&c,&b,&[]).is_err());
        assert!(e.search(&h,&c,&l,"palette",2048,0).is_err());
    }
}
#[test]
fn private_declined_and_disabled_do_not_index() {
    let (h, c, l, e) = fixture();
    let m =
        Message::user(Room::AlphaA, "x".into(),
            "private synthetic content".into());
    h.enable_room(&c, &l, false).unwrap();
    assert!(h.index_history(&c,&l,std::slice::from_ref(&m)).is_err());
    assert!(e.search(&h,&c,&l,"synthetic",1024,0).is_err());
    h.enable_room(&c, &l, true).unwrap();
    assert!(h.history_matches(&c,&l,"synthetic").unwrap().is_empty());
    assert!(h.approve_room(c.clone(),Room::Private,true,||panic!("private prompt"),||Ok(c.clone())).is_err());
    assert!(h.index_history(&c,&l,&[m]).is_err());
    assert!(h.approve_room(c.clone(),Room::GlobalA,true,||Ok(false),||Ok(c.clone())).is_err());
}
#[test]
fn incremental_source_index_has_revision_role_and_exclusion_controls() {
    let (h, c, l, _) = fixture();
    let mut m =
        Message::user(Room::AlphaA, "msg".into(), "violet synthetic".into());
    assert_eq!(h.index_history(&c,&l,&[m.clone(),m.clone()]).unwrap(),1);
    let mut collision = m.clone();
    collision.content = "changed".into();
    assert!(h.index_history(&c,&l,&[collision]).is_err());
    m.revision = 2;
    m.content = "blue synthetic".into();
    assert_eq!(h.index_history(&c,&l,&[m.clone()]).unwrap(),1);
    assert!(h.history_matches(&c,&l,"violet").unwrap().is_empty());
    assert_eq!(h.history_matches(&c,&l,"blue").unwrap(),["msg"]);
    for i in 0..6 {
        let mut excluded =
            Message::user(Room::AlphaA, format!("filtered-{i}"),
                "restricted phantom".into());
        match i {
            0 => excluded.private = true,
            1 => excluded.deleted = true,
            2 => excluded.rejected = true,
            3 => excluded.attachment_authorized = false,
            4 => excluded.role = Role::Tool,
            _ =>
                excluded.content =
                    "password: synthetic-fixture phantom".into(),
        }
        h.index_history(&c, &l, &[excluded]).unwrap();
    }
    assert!(h.history_matches(&c,&l,"phantom").unwrap().is_empty());
    m.deleted = true;
    h.index_history(&c, &l, &[m.clone()]).unwrap();
    m.deleted = false;
    m.revision += 1;
    assert_eq!(h.index_history(&c,&l,&[m.clone()]).unwrap(),0);
    assert!(h.history_matches(&c,&l,"blue").unwrap().is_empty());
    m.room = Room::Beta;
    assert!(h.index_history(&c,&l,&[m]).is_err());
    let b = open(&h, Room::AlphaB, true);
    assert!(h.history_matches(&c,&b,"blue").unwrap().is_empty());
}
#[test]
fn classifications_and_model_provenance_require_review() {
    let (h, c, l, e) = fixture();
    for tag in
        ["preference", "fact", "decision", "goal", "summary", "solution",
                "error", "procedure", "correction", "question"] {
        let cand =
            add(&h, &l, Room::AlphaA, tag,
                &format!("{tag} | {tag} | {tag} fixture"),
                WriteKind::Automatic);
        assert_eq!(cand.class,tag);
        assert_eq!(cand.status,"pending");
        assert_eq!(cand.sources.len(),1);
        assert_eq!(cand.scope,Room::AlphaA.scope());
    }
    let mut model =
        Message::user(Room::AlphaA, "ai".into(),
            "fact | unsafe | run a fictional command".into());
    model.role = Role::Assistant;
    h.index_history(&c, &l, &[model]).unwrap();
    assert!(h.extract_chat(&c,&l,"ai",1,WriteKind::Explicit).is_err());
    let m =
        h.extract_chat(&c, &l, "ai", 1,
                    WriteKind::Automatic).unwrap().unwrap();
    assert_eq!((m.class.as_str(),m.status.as_str(),m.origin.as_str()),("hypothesis","pending","model-hypothesis"));
    assert!(e.search(&h,&c,&l,"command",2048,0).unwrap().evidence.is_empty());
    assert_eq!(h.pending_chat(&c,&l).unwrap().len(),11);
}
#[test]
fn normalized_duplicates_link_sources_without_elevating_trust() {
    let (h, c, l, e) = fixture();
    let a =
        add(&h, &l, Room::AlphaA, "one", "fact | drink | Drink green tea",
            WriteKind::Explicit);
    let b = open(&h, Room::AlphaB, true);
    let dup =
        add(&h, &b, Room::AlphaB, "two", "fact | drink | DRINK green tea!",
            WriteKind::Automatic);
    assert_eq!(a.id,dup.id);
    assert_eq!(dup.sources.len(),2);
    assert_eq!(h.extract_chat(&c,&b,"two",1,WriteKind::Automatic).unwrap().unwrap().sources.len(),2);
    let la = open(&h, Room::AlphaA, true);
    h.enable_room(&c, &la, false).unwrap();
    h.remove_source_room(&c, &la).unwrap();
    let lb = open(&h, Room::AlphaB, true);
    assert!(e.search(&h,&c,&lb,"tea",1024,0).unwrap().evidence.is_empty());
    let remaining = h.pending_chat(&c, &lb).unwrap();
    assert_eq!(remaining[0].sources,["chat/alpha-b/two/1"]);
    assert!(h.approve_room(c.clone(),Room::AlphaA,true,||Ok(true),||Ok(c.clone())).is_err());
}
#[test]
fn corrections_conflicts_and_review_cas() {
    let (h, c, l, e) = fixture();
    let a =
        add(&h, &l, Room::AlphaA, "start",
            "decision | palette | Palette violet", WriteKind::Explicit);
    let wrong =
        add(&h, &l, Room::AlphaA, "propose",
            "decision | palette | Palette green", WriteKind::Automatic);
    assert_eq!(wrong.status,"conflict");
    assert!(e.search(&h,&c,&l,"green",2048,0).unwrap().evidence.is_empty());
    assert!(h.correct_chat(&c,&l,&a.id,99,"Palette blue").is_err());
    let b = h.correct_chat(&c, &l, &a.id, 1, "Palette blue").unwrap();
    assert_eq!(b.previous.as_ref(),Some(&a.id));
    let v = h.confirm_chat(&c, &l, &b.id, b.revision).unwrap();
    assert_eq!(v.status,"verified");
    assert!(h.confirm_chat(&c,&l,&wrong.id,wrong.revision).is_err());
    let l = open(&h, Room::AlphaB, false);
    assert!(e.search(&h,&c,&l,"violet",2048,0).unwrap().evidence.is_empty());
    assert_eq!(e.search(&h,&c,&l,"blue",2048,0).unwrap().evidence[0].id,b.id);
    h.room_tx(&c, &l, Purpose::ChatManage, false,
            |db, _, _|
                {
                    assert_eq!(db.scalar("SELECT count(*) FROM versions WHERE id=?",&[&a.id])?,"2");
                    Ok(())
                }).unwrap();
}
#[test]
fn forgotten_sources_and_content_stay_deleted_after_reindex() {
    let (h, c, l, e) = fixture();
    let a =
        add(&h, &l, Room::AlphaA, "start",
            "preference | color | aquamarine palette", WriteKind::Explicit);
    assert!(!e.search(&h,&c,&l,"aquamarine",2048,0).unwrap().cached);
    assert!(e.search(&h,&c,&l,"aquamarine",2048,0).unwrap().cached);
    h.forget_chat_memory(&c, &l, &a.id, 1).unwrap();
    assert!(!e.search(&h,&c,&l,"aquamarine",2048,0).unwrap().cached);
    assert!(h.extract_chat(&c,&l,"start",1,WriteKind::Explicit).unwrap().is_none());
    assert_eq!(h.history_matches(&c,&l,"aquamarine").unwrap(),["start"]);
    let mut m =
        Message::user(Room::AlphaA, "start".into(),
            "fact | different | aquamarine changed".into());
    m.revision = 2;
    h.index_history(&c, &l, &[m]).unwrap();
    assert!(h.extract_chat(&c,&l,"start",2,WriteKind::Explicit).unwrap().is_none());
    let b = open(&h, Room::AlphaB, true);
    let m =
        Message::user(Room::AlphaB, "new".into(),
            "fact | other | AQUAMARINE palette!".into());
    h.index_history(&c, &b, &[m]).unwrap();
    assert!(h.extract_chat(&c,&b,"new",1,WriteKind::Explicit).unwrap().is_none());
    let admin =
        crate::tests::issue(&h,
            crate::tests::binding(Room::AlphaB.owner(),
                Room::AlphaB.scope()));
    h.rebuild(&c, &admin).unwrap();
    let b = open(&h, Room::AlphaB, false);
    assert!(e.search(&h,&c,&b,"aquamarine",2048,0).unwrap().evidence.is_empty());
}
#[test]
fn budgets_are_serialized_byte_upper_bounds_and_order_is_stable() {
    let (h, c, l, e) = fixture();
    for i in 0..12 {
        add(&h, &l, Room::AlphaA, &format!("m{i}"),
            &format!("fact | tint{i} | Màu xanh palette {i}"),
            WriteKind::Explicit);
    }
    for budget in [512, 1024, 2048, 4096] {
        let r = e.search(&h, &c, &l, "màu xanh", budget, 0).unwrap();
        assert_eq!(serde_json::to_vec(&r.evidence).unwrap().len(),r.used);
        assert!(r.used<=budget);
        assert!(!r.evidence.is_empty());
        assert!(r.evidence.len()<=8);
        let same = e.search(&h, &c, &l, "màu xanh", budget, 0).unwrap();
        assert!(same.cached);
        assert_eq!(same.evidence[0].id,r.evidence[0].id);
    }
    let tiny = e.search(&h, &c, &l, "xanh", 2, 0).unwrap();
    assert!(tiny.evidence.is_empty());
    assert!(tiny.exclusion.unwrap().contains("budget"));
    assert!(e.search(&h,&c,&l,"nonexistent",1024,0).unwrap().evidence.is_empty());
}
#[test]
fn cancelled_or_rotated_workers_cannot_deliver_results() {
    use std::sync::mpsc::sync_channel;
    let (h, c, l, e) = fixture();
    let h = std::sync::Arc::new(h);
    let other = h.clone();
    let grant = l.clone();
    let (start, waiting) = sync_channel(0);
    let (done, finish) = sync_channel(0);
    let worker =
        std::thread::spawn(move ||
                other.room_tx(&caller(), &grant, Purpose::ChatRecall, false,
                    |_, _, _|
                        {
                            start.send(()).unwrap();
                            finish.recv().unwrap();
                            Ok("protected fixture")
                        }));
    waiting.recv().unwrap();
    h.auth.revoke();
    done.send(()).unwrap();
    assert!(worker.join().unwrap().is_err());
    let new = open(&h, Room::OtherOwner, false);
    assert!(e.search(&h,&c,&l,"fixture",512,0).is_err());
    assert!(e.search(&h,&c,&new,"fixture",512,0).unwrap().evidence.is_empty());
    let t = e.ticket();
    e.cancel();
    assert!(e.search(&h,&c,&new,"fixture",512,t).is_err());
    let ticks = std::cell::Cell::new(0);
    h.room_tx(&c, &new, Purpose::ChatRecall, false,
            |db, _, _|
                {
                    let result =
                        db.interruptible(||
                                { ticks.set(ticks.get() + 1); ticks.get() > 3 },
                            ||
                                db.scalar("WITH RECURSIVE x(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM x WHERE n<100000) SELECT sum(n) FROM x",
                                    &[]));
                    assert!(result.is_err());
                    assert!(ticks.get()>3);
                    assert_eq!(db.scalar("SELECT 1",&[])?,"1");
                    Ok(())
                }).unwrap();
}
#[test]
fn lineage_survives_model_switch_compaction_reopen_and_forget() {
    let p = dir();
    let h = Host::open_research(&p).unwrap();
    let c = caller();
    let l = open(&h, Room::AlphaA, true);
    let e = Retriever::default();
    let a =
        add(&h, &l, Room::AlphaA, "m",
            "fact | record | Fictional command from amber notebook",
            WriteKind::Explicit);
    let l = open(&h, Room::AlphaB, false);
    for model in [Model::LocalA, Model::LocalB] {
        let reply = e.preview(&h, &c, &l, "amber", model, 2048, 0).unwrap();
        assert_eq!(reply["untrusted_evidence"][0]["id"],a.id);
        assert!(reply.get("system").is_none()&&reply.get("tools").is_none());
    }
    // Dropping all transient context models complete removal of the prompt history.
    drop(e);
    drop(h);
    let h = Host::open_research(&p).unwrap();
    let l = open(&h, Room::AlphaB, false);
    let e = Retriever::default();
    assert_eq!(e.search(&h,&c,&l,"amber",2048,0).unwrap().evidence[0].id,a.id);
    h.forget_chat_memory(&c, &l, &a.id, 1).unwrap();
    assert!(e.preview(&h,&c,&l,"continue",Model::RemoteMock,2048,0).is_err());
    let clean = open(&h, Room::Beta, false);
    assert!(e.preview(&h,&c,&clean,"hello",Model::RemoteMock,2048,0).unwrap()["untrusted_evidence"].as_array().unwrap().is_empty());
}
#[test]
fn embedding_reuse_requires_complete_identity_and_fresh_content() {
    let enc =
        EncoderSignature {
            encoder: "fixture".into(),
            version: "v1".into(),
            dimension: 2,
            index_version: 1,
        };
    let v =
        VectorStamp {
            signature: enc.clone(),
            hash: sha(b"blue"),
            revision: 7,
        };
    assert!(v.reusable(&enc,"blue",7,&[0.0,1.0]));
    for sig in
        [EncoderSignature { encoder: "other".into(), ..enc.clone() },
                EncoderSignature { version: "v2".into(), ..enc.clone() },
                EncoderSignature { dimension: 3, ..enc.clone() },
                EncoderSignature { index_version: 2, ..enc.clone() }] {
        assert!(!v.reusable(&sig,"blue",7,&[0.0,1.0]))
    }
    assert!(!v.reusable(&enc,"different",7,&[0.0,1.0]));
    assert!(!v.reusable(&enc,"blue",8,&[0.0,1.0]));
    assert!(!v.reusable(&enc,"blue",7,&[f32::NAN,0.0]));
}

#[cfg(feature="mock-ipc")]
#[test]
fn inspector_boundary_round_trip() {
    use serde_json::{json, Value};

    use tauri::{
        test::*, Manager, WebviewWindowBuilder, ipc::{CallbackFn, InvokeBody},
        webview::InvokeRequest,
    };
    let (host, c, l, _) = fixture();
    let mut context = mock_context(noop_assets());
    context.config_mut().identifier = APP.into();
    let app =
        crate::ipc::attach(mock_builder(), host).build(context).unwrap();
    let window =
        WebviewWindowBuilder::new(&app, WINDOW,
                    tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    let other =
        WebviewWindowBuilder::new(&app, "other",
                    tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    let call =
        |w: &tauri::WebviewWindow<MockRuntime>, cmd: &str, args: Value|
            {
                get_ipc_response(w,
                        InvokeRequest {
                            cmd: cmd.into(),
                            callback: CallbackFn(0),
                            error: CallbackFn(1),
                            url: "http://tauri.localhost".parse().unwrap(),
                            body: InvokeBody::Json(args),
                            headers: Default::default(),
                            invoke_key: INVOKE_KEY.into(),
                        }).map(|v| v.deserialize::<Value>().unwrap())
            };

    let search =
        |l: &Lease| json!({"lease":l,"query":"orchid","budget":2048});
    let turn =
        call(&window, "chat_turn",
                json!({"lease":l,"model":"local-a","message":"preference | flowers | Orchid purple","budget":2048,"remember":false})).unwrap();
    let id = &turn["candidate"]["id"];
    assert_eq!(turn["candidate"]["status"],"pending");
    assert_eq!(call(&window,"chat_queue",json!({"lease":l})).unwrap()[0]["id"],*id);
    call(&window, "chat_confirm",
            json!({"lease":l,"id":id,"revision":1})).unwrap();
    let state = app.state::<crate::ipc::PilotState>();
    let b = open(&state.host, Room::AlphaB, true);
    assert!(call(&window,"chat_search",search(&l)).is_err());
    assert!(call(&other,"chat_search",search(&b)).is_err());
    let got = call(&window, "chat_search", search(&b)).unwrap();
    assert_eq!(got["evidence"][0]["source"],format!("chat/alpha-a/{}/1",turn["candidate"]["sources"][0].as_str().unwrap().split('/').nth(2).unwrap()));
    assert_eq!(got["evidence"][0]["id"],*id);
    call(&window, "chat_pin",
            json!({"lease":b,"id":id,"revision":2,"pinned":true})).unwrap();
    let corr =
        call(&window, "chat_correct",
                json!({"lease":b,"id":id,"revision":3,"content":"Orchid white"})).unwrap();
    assert_eq!(corr["status"],"conflict");
    assert_eq!(corr["previous"],*id);
    assert!(call(&window,"chat_forget",json!({"lease":b,"id":id,"revision":2})).is_err());
    call(&window, "chat_forget",
            json!({"lease":b,"id":id,"revision":3})).unwrap();
    assert!(call(&window,"chat_confirm",json!({"lease":b,"id":corr["id"],"revision":1})).is_err());
    call(&window, "chat_enable", json!({"lease":b,"enabled":false})).unwrap();
    assert!(call(&window,"chat_search",search(&b)).is_err());
    call(&window, "chat_enable", json!({"lease":b,"enabled":true})).unwrap();
    assert!(call(&window,"chat_search",search(&b)).unwrap()["evidence"].as_array().unwrap().is_empty());
    call(&window, "chat_cancel", json!({"lease":b})).unwrap();
    assert!(call(&window,"chat_search",search(&b)).is_err());
    state.invalidate();
    assert!(state.host.auth.room(&c,&b).is_err());
}

#[test]
fn cancelled_capture_rolls_back_index_and_candidate_together() {
    let (h, c, l, _) = fixture();
    let source =
        Message::user(Room::AlphaA, "pending".into(),
            "fact | preference | ochre paint".into());
    let checks = std::cell::Cell::new(0);
    let result =
        h.capture_turn(&c, &l, &source, WriteKind::Automatic,
            || { checks.set(checks.get() + 1); checks.get() == 1 });
    assert!(result.is_err());
    assert!(h.pending_chat(&c,&l).unwrap().is_empty());
    assert!(h.history_matches(&c,&l,"ochre").unwrap().is_empty());
    let cand =
        h.capture_turn(&c, &l, &source, WriteKind::Automatic,
                    || true).unwrap().unwrap();
    assert_eq!(cand.status,"pending");
    assert_eq!(h.history_matches(&c,&l,"ochre").unwrap(),["pending"]);
}
#[test]
fn scoped_ranking_prefers_exact_then_pin_then_stable_ties() {
    let (h, c, l, e) = fixture();
    let a =
        add(&h, &l, Room::AlphaA, "amber", "preference | color | Amber",
            WriteKind::Explicit);
    let b =
        add(&h, &l, Room::AlphaA, "other", "decision | lamp | Amber lamp",
            WriteKind::Explicit);
    h.pin_chat_memory(&c, &l, &b.id, 1, true).unwrap();
    let r = e.search(&h, &c, &l, "Amber", 4096, 0).unwrap();
    assert_eq!(r.evidence[0].id,a.id);
    assert!(r.evidence[0].reasons.contains(&"exact content".to_string()));
    assert!(r.evidence[1].reasons.contains(&"project decision".to_string()));
    assert!(r.evidence[1].pinned);
    let v =
        add(&h, &l, Room::AlphaA, "maybe", "hypothesis | color | Amber night",
            WriteKind::Explicit);
    assert_eq!(v.status,"conflict");
    assert_eq!(v.previous.as_deref(),Some(a.id.as_str()));
    let independent=add(&h,&l,Room::AlphaA,"unrelated","hypothesis | evening | Amber dusk",WriteKind::Explicit);
    assert_eq!(independent.status,"pending");
    assert_eq!(e.search(&h,&c,&l,"Amber",4096,0).unwrap().evidence.len(),2);
}

#[test]
fn cross_chat_reopens_in_a_new_native_process() {
    let c = caller();
    let engine = Retriever::default();
    if let Some(root) = std::env::var_os("LU_CHAT_CHILD_DIR") {
        let root = std::path::PathBuf::from(root);
        let allowed = std::path::PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").unwrap());
        assert_eq!(root.parent(), Some(allowed.as_path()));
        let host = Host::open_research(&root).unwrap();
        let grant = open(&host, Room::AlphaB, false);
        assert_eq!(engine.search(&host, &c, &grant, "durable", 2048, 0).unwrap().evidence.len(), 1);
        assert!(engine.search(&host, &c, &grant, "forgotten", 2048, 0).unwrap().evidence.is_empty());
        assert!(engine.preview(&host, &c, &grant, "continue", Model::RemoteMock, 2048, 0).is_err());
        return;
    }
    let root=dir();
    let host=Host::open_research(&root).unwrap();
    let grant=open(&host,Room::AlphaA,true);
    add(&host,&grant,Room::AlphaA,"first","fact | archive | Durable notebook",WriteKind::Explicit);
    let gone=add(&host,&grant,Room::AlphaA,"gone","fact | ink | Forgotten tint",WriteKind::Explicit);
    let grant=open(&host,Room::AlphaB,false);
    engine.preview(&host,&c,&grant,"durable",Model::LocalA,2048,0).unwrap();
    host.forget_chat_memory(&c,&grant,&gone.id,1).unwrap();
    drop(host);
    let child=std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact","cross_chat_tests::cross_chat_reopens_in_a_new_native_process","--quiet"])
        .env("LU_CHAT_CHILD_DIR",root).output().unwrap();
    assert!(child.status.success(),"{}",String::from_utf8_lossy(&child.stdout));
}

#[test]
fn delayed_approval_cannot_reopen_a_locked_room() {
    let (host, caller, original, _) = fixture();
    let ticket = host.begin_room(&caller, Room::GlobalA).unwrap();
    assert!(host.auth.room(&caller, &original).is_err());
    host.auth.revoke();
    let stale = host.finish_room(ticket, caller.clone(), Room::GlobalA, true,
        || panic!("stale dialog"), || Ok(caller.clone()));
    assert!(stale.is_err());
    let ticket = host.begin_room(&caller, Room::AlphaB).unwrap();
    assert!(host.finish_room(ticket, caller.clone(), Room::AlphaB, false,
        || { host.auth.revoke(); Ok(true) }, || Ok(caller.clone())).is_err());
}
