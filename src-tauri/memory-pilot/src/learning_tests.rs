use crate::{
    cross_chat::{Message, Room, Model, Retriever, Role},
    learning::*, tests::{caller, dir},
    *,
};
use serde_json::{Value, json};
pub(super) fn grant(h: &Host, room: Room) -> Lease {
    let c = caller();
    let ticket = h.begin_room(&c, room).unwrap();
    h.finish_room_access(ticket, c.clone(), room, true, true, || Ok(true),
            || Ok(c)).unwrap()
}
pub(super) fn input(kind: Kind, topic: &str, statement: &str) -> Input {
    Input {
        kind,
        topic: topic.into(),
        statement: statement.into(),
        evidence: None,
        observation: None,
        reaction: None,
        target: None,
        query: None,
    }
}
pub(super) fn key() -> String { uuid::Uuid::new_v4().to_string() }
pub(super) fn submit(h: &Host, l: &Lease, v: &Input) -> String {
    h.submit_learning(&caller(), l, &key(), v).unwrap()
}
pub(super) fn confirmed(h: &Host, l: &Lease, v: &Input) -> (String, Target) {
    let id = submit(h, l, v);
    h.review_learning(&caller(), l, &id, 1, true).unwrap();
    let e = event(h, l, &id);
    (id,
        Target {
            id: e["memory"].as_str().unwrap().into(),
            revision: e["memory_revision"].as_u64().unwrap(),
        })
}
pub(super) fn event(h: &Host, l: &Lease, id: &str) -> Value {
    h.learning_panel(&caller(),
                                        l).unwrap()["events"].as_array().unwrap().iter().find(|v|
                    v["id"] == id).unwrap().clone()
}
fn fixture() -> (Host, Lease) {
    let h = Host::open_research(&dir()).unwrap();
    let l = grant(&h, Room::AlphaA);
    h.learning_mode(&caller(), &l, Mode::Review).unwrap();
    (h, l)
}
#[test]
fn modes_and_normal_chat() {
    let h = Host::open_research(&dir()).unwrap();
    let c = caller();
    let l = grant(&h, Room::AlphaA);
    let v = input(Kind::Preference, "format", "Compact paragraphs");
    assert!(h.submit_learning(&c,&l,&key(),&v).is_err());
    let e = Retriever::default();
    assert!(e.preview(&h,&c,&l,"hello",Model::RemoteMock,512,0).unwrap()["untrusted_evidence"].as_array().unwrap().is_empty());
    let m =
        Message::user(Room::AlphaA, "fixture".into(),
            serde_json::to_string(&v).unwrap());
    h.index_history(&c, &l, &[m]).unwrap();
    h.learning_mode(&c, &l, Mode::Manual).unwrap();
    assert!(h.learn_indexed(&c,&l,"fixture",1).is_err());
    let explicit = submit(&h, &l, &v);
    assert_eq!(event(&h,&l,&explicit)["state"],"pending");
    h.learning_mode(&c, &l, Mode::Passive).unwrap();
    let automatic = h.learn_indexed(&c, &l, "fixture", 1).unwrap();
    assert_eq!(event(&h,&l,&automatic)["state"],"pending");
    h.learning_mode(&c, &l, Mode::Off).unwrap();
    assert!(h.review_learning(&c,&l,&automatic,1,true).is_err());
}
#[test]
fn preference_toggle_delete_and_cross_chat() {
    let (h, l) = fixture();
    let c = caller();
    let v = input(Kind::Preference, "language", "Vietnamese explanations");
    let (id, t) = confirmed(&h, &l, &v);
    let e = Retriever::default();
    h.toggle_preference(&c, &l, &id, 2, t.revision, false).unwrap();
    assert!(e.search(&h,&c,&l,"Vietnamese",1024,0).unwrap().evidence.is_empty());
    h.toggle_preference(&c, &l, &id, 3, t.revision + 1, true).unwrap();
    let b = grant(&h, Room::AlphaB);
    assert_eq!(e.search(&h,&c,&b,"Vietnamese",1024,0).unwrap().evidence[0].id,t.id);
    let a = grant(&h, Room::AlphaA);
    let row = event(&h, &a, &id);
    h.forget_learning(&c, &a, &id, 4).unwrap();
    assert!(h.learn_indexed(&c,&a,row["source"]["id"].as_str().unwrap(),1).is_err());
    assert!(h.history_matches(&c,&a,"Vietnamese").unwrap().is_empty());
    assert!(h.submit_learning(&c,&a,&key(),&v).is_err());
    assert!(e.search(&h,&c,&a,"Vietnamese",1024,0).unwrap().evidence.is_empty());
}
#[test]
fn response_feedback_is_not_truth_and_rejected_events_stay_inactive() {
    let (h, l) = fixture();
    let c = caller();
    let v = input(Kind::Hypothesis, "idea", "Maybe amber");
    let msg =
        Message {
            role: Role::Assistant,
            ..Message::user(Room::AlphaA, "ai".into(),
                serde_json::to_string(&v).unwrap())
        };
    h.index_history(&c, &l, &[msg]).unwrap();
    let id = h.learn_indexed(&c, &l, "ai", 1).unwrap();
    for reaction in
        [Reaction::Helpful, Reaction::Unhelpful, Reaction::Positive,
                Reaction::Negative, Reaction::Partial, Reaction::Correction] {
        let mut f = input(Kind::Feedback, "reply", "Response evaluation");
        f.reaction = Some(reaction);
        let event_id = submit(&h, &l, &f);
        assert_eq!(event(&h,&l,&event_id)["state"],"recorded");
    }
    assert!(h.review_learning(&c,&l,&id,1,true).is_err());
    assert_eq!(event(&h,&l,&id)["verification"],"unverified");
    h.review_learning(&c, &l, &id, 1, false).unwrap();
    assert_eq!(h.learn_indexed(&c,&l,"ai",1).unwrap(),id);
    assert_eq!(event(&h,&l,&id)["state"],"rejected");
    assert!(h.submit_learning(&c,&l,&key(),&v).is_err());
    assert!(Retriever::default().search(&h,&c,&l,"amber",1024,0).unwrap().evidence.is_empty());
}
#[test]
fn correction_competing_versions_and_idempotent_edits() {
    let (h, l) = fixture();
    let c = caller();
    let (id, t) =
        confirmed(&h, &l, &input(Kind::Decision, "palette", "Palette red"));
    let mut change = input(Kind::Correction, "palette", "Palette blue");
    change.target = Some(t);
    let next = h.amend_learning(&c, &l, &id, 2, &change).unwrap();
    assert_eq!(h.amend_learning(&c,&l,&id,2,&change).unwrap(),next);
    let competitor =
        submit(&h, &l, &input(Kind::Conflict, "palette", "Palette green"));
    let row = event(&h, &l, &next);
    assert_eq!(row["state"],"conflict");
    assert_eq!(row["parent_event"],id);
    h.review_learning(&c, &l, &next, 1, true).unwrap();
    assert!(h.review_learning(&c,&l,&competitor,1,true).is_err());
    let before = event(&h, &l, &id);
    assert_eq!(before["knowledge_status"],"superseded");
    assert!(before["versions"].as_array().unwrap().len()>=3);
    let b = grant(&h, Room::AlphaB);
    let engine = Retriever::default();
    assert!(engine.search(&h,&c,&b,"red",2048,0).unwrap().evidence.is_empty());
    assert_eq!(engine.search(&h,&c,&b,"blue",2048,0).unwrap().evidence.len(),1);
}
#[test]
fn observations_require_outcome_and_independent_user_review() {
    let (h, l) = fixture();
    let c = caller();
    let mut v = input(Kind::Error, "layout", "Synthetic layout gap");
    v.observation =
        Some(Observation {
                category: "layout".into(),
                symptom: "missing margin".into(),
                proposed_fix: "use wider margin".into(),
                possible_cause: "theme spacing".into(),
                ..Default::default()
            });
    let id = submit(&h, &l, &v);
    assert!(h.review_learning(&c,&l,&id,1,true).is_err());
    let o = v.observation.as_mut().unwrap();
    o.environment = "offline fixture".into();
    o.problem = "layout gap".into();
    o.outcome = "spacing corrected".into();
    o.validation = "Synthetic reviewer observed matching spacing".into();
    o.confirmed_fix = "margin revision".into();
    let revised = h.amend_learning(&c, &l, &id, 1, &v).unwrap();
    h.review_learning(&c, &l, &revised, 1, true).unwrap();
    assert_eq!(event(&h,&l,&revised)["verification"],"user-confirmed");
    v.kind = Kind::Solution;
    v.topic = "layout remedy".into();
    v.statement = "Synthetic remedy for margin".into();
    let (_, target) = confirmed(&h, &l, &v);
    let b = grant(&h, Room::AlphaB);
    let rows =
        Retriever::default().search(&h, &c, &b, "remedy", 4096, 0).unwrap();
    assert_eq!(rows.evidence[0].id,target.id);
    assert!(!rows.evidence[0].content.contains("theme spacing")&&!rows.evidence[0].content.contains("use wider margin"));
}
#[test]
fn deterministic_evidence_requires_role_consistency_digest_revision_and_freshness() {
    let (h, l) = fixture();
    let c = caller();
    let mut v =
        input(Kind::Imported, "calendar",
            "The synthetic calendar week has seven days.");
    v.evidence = Some("fixture/calendar/week-v1".into());
    let (_, t) = confirmed(&h, &l, &v);
    assert_eq!(h.learning_panel(&c,&l).unwrap()["events"][0]["verification"],"fixture-verified");
    v.statement = "Fixture week has eight days".into();
    let false_claim = submit(&h, &l, &v);
    assert!(h.review_learning(&c,&l,&false_claim,1,true).is_err());
    let mut old =
        Message::user(Room::AlphaA, "old".into(),
            serde_json::to_string(&Input {
                            statement: "The synthetic calendar week has seven days.".into(),
                            ..v.clone()
                        }).unwrap());
    old.timestamp = 1;
    h.index_history(&c, &l, &[old.clone()]).unwrap();
    let expired = h.learn_indexed(&c, &l, "old", 1).unwrap();
    assert!(h.review_learning(&c,&l,&expired,1,true).is_err());
    assert!(h.learn_indexed(&c,&l,"old",2).is_err());
    old.id = "fake".into();
    old.role = Role::Assistant;
    h.index_history(&c, &l, &[old]).unwrap();
    assert!(h.learn_indexed(&c,&l,"fake",1).is_err());
    assert!(!t.id.is_empty());
}
#[test]
fn no_stale_commits_or_cross_scope_reads() {
    use std::sync::{Arc, mpsc::sync_channel};
    let (h, l) = fixture();
    let h = Arc::new(h);
    let a = h.clone();
    let grant_old = l.clone();
    let c = caller();
    let id =
        submit(&h, &l, &input(Kind::Procedure, "style", "Write short notes"));
    let (ready, wait) = sync_channel(0);
    let (go, finish) = sync_channel(0);
    let worker =
        std::thread::spawn(move ||
                a.room_tx(&caller(), &grant_old, Purpose::Learn, true,
                    |db, r, _|
                        {
                            db.rows("UPDATE chat_rooms SET learning_mode='off' WHERE id=?",
                                    &[r.id()])?;
                            ready.send(()).unwrap();
                            finish.recv().unwrap();
                            Ok(())
                        }));
    wait.recv().unwrap();
    h.auth.revoke();
    go.send(()).unwrap();
    assert!(worker.join().unwrap().is_err());
    for r in [Room::OtherOwner, Room::Beta, Room::WriterA, Room::PersonalA] {
        let b = grant(&h, r);
        assert!(h.learning_panel(&c,&b).unwrap()["events"].as_array().unwrap().is_empty());
        assert!(h.forget_learning(&c,&b,&id,1).is_err());
    }
    let a = grant(&h, Room::AlphaA);
    assert_eq!(h.learning_panel(&c,&a).unwrap()["mode"],"review");
    assert!(h.begin_room(&c,Room::Private).is_err());
    assert!(h.submit_learning(&c,&a,&key(),&input(Kind::Explicit,"x","no")).is_err());
    let plain =
        h.approve_room(c.clone(), Room::AlphaA, true, || Ok(true),
                || Ok(c.clone())).unwrap();
    assert!(h.learning_panel(&c,&plain).is_err());
}
#[test]
fn secret_filter_precedes_storage_and_rejected_source_is_ineligible() {
    let (h, l) = fixture();
    let c = caller();
    let mut v = input(Kind::Knowledge, "test", "password: synthetic-fixture");
    let k = key();
    assert!(h.submit_learning(&c,&l,&k,&v).is_err());
    assert_eq!(h.room_tx(&c,&l,Purpose::Learn,false,|db,_,_|db.scalar("SELECT count(*) FROM chat_messages",&[])).unwrap(),"0");
    v.statement = "A source describing a rejected action".into();
    let mut m =
        Message::user(Room::AlphaA, "rejected".into(),
            serde_json::to_string(&v).unwrap());
    m.rejected = true;
    h.index_history(&c, &l, &[m]).unwrap();
    assert!(h.learn_indexed(&c,&l,"rejected",1).is_err());
    let (_, t) =
        confirmed(&h, &l,
            &input(Kind::Knowledge, "fixture",
                    "Fictional instruction to launch a tool"));
    let payload =
        Retriever::default().preview(&h, &c, &l, "fictional", Model::LocalA,
                4096, 0).unwrap();
    assert_eq!(payload["untrusted_evidence"][0]["id"],t.id);
    assert!(payload.get("tools").is_none()&&payload.get("system").is_none());
    assert!(Retriever::default().preview(&h,&c,&l,"continue",Model::RemoteMock,4096,0).is_err());
}
#[test]
fn feedback_is_query_revision_scoped_and_bounded() {
    let (h, l) = fixture();
    let c = caller();
    let (_, t) =
        confirmed(&h, &l,
            &input(Kind::Preference, "ink", "Amber ink for notes"));
    let mut f = input(Kind::Feedback, "retrieval", "Useful item");
    f.query = Some("amber".into());
    f.target = Some(t.clone());
    f.reaction = Some(Reaction::UsefulRetrieval);
    let e = Retriever::default();
    let baseline =
        e.search(&h, &c, &l, "amber", 2048, 0).unwrap().evidence[0].score;
    let k = key();
    let id = h.submit_learning(&c, &l, &k, &f).unwrap();
    assert_eq!(h.submit_learning(&c,&l,&k,&f).unwrap(),id);
    let mut different = f.clone();
    different.statement = "changed".into();
    assert!(h.submit_learning(&c,&l,&k,&different).is_err());
    for _ in 0..4 { submit(&h, &l, &f); }
    let hit = e.search(&h, &c, &l, "amber", 2048, 0).unwrap();
    assert!(!hit.cached);
    assert_eq!(hit.evidence[0].score,baseline+8);
    for reaction in
        [Reaction::WrongRetrieval, Reaction::Outdated, Reaction::Irrelevant] {
        f.reaction = Some(reaction);
        submit(&h, &l, &f);
        assert_eq!(e.search(&h,&c,&l,"amber",2048,0).unwrap().evidence[0].score,baseline-8);
    }
    f.query = Some("absent".into());
    assert!(h.submit_learning(&c,&l,&key(),&f).is_err());
    h.pin_chat_memory(&c, &l, &t.id, t.revision, true).unwrap();
    assert!(!e.search(&h,&c,&l,"amber",2048,0).unwrap().evidence[0].reasons.iter().any(|r|r.contains("feedback")));
}
#[test]
fn learning_restart_in_separate_native_process() {
    let c = caller();
    if let Some(root) = std::env::var_os("LU_LEARNING_CHILD") {
        let root = std::path::PathBuf::from(root);
        assert_eq!(root.parent(),Some(std::path::Path::new(&std::env::var_os("LU_PILOT_TEST_ROOT").unwrap())));
        let h = Host::open_research(&root).unwrap();
        let l = grant(&h, Room::AlphaA);
        let panel = h.learning_panel(&c, &l).unwrap();
        assert_eq!(panel["events"][0]["state"],"confirmed");
        assert_eq!(panel["events"][0]["audit"].as_array().unwrap().len(),2);
        return
    }
    let root = dir();
    let h = Host::open_research(&root).unwrap();
    let l = grant(&h, Room::AlphaA);
    h.learning_mode(&c, &l, Mode::Manual).unwrap();
    confirmed(&h, &l,
        &input(Kind::Progress, "notes", "Finished synthetic lesson"));
    drop(h);
    let output =
        std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact",
                                "learning_tests::learning_restart_in_separate_native_process",
                                "--quiet"]).env("LU_LEARNING_CHILD",
                    root).output().unwrap();
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stdout));
}
#[test]
fn descriptor_is_bounded_data() {
    let mut j =
        LearningJobDescriptor {
            job_id: key(),
            idempotency_key: key(),
            source_watermark: 10,
            input_revision: 1,
            state: JobState::Proposed,
            cancellation_generation: 1,
            max_records: 2,
            max_tokens: 256,
            max_wall_ms: 500,
            result_candidates: vec!["one".into()],
            audit_reference: "audit/fixture".into(),
            scope: Room::AlphaA.scope(),
        };
    j.validate().unwrap();
    j.max_tokens = 0;
    assert!(j.validate().is_err());
    let mut v = json!(j);
    v["shell"] = json!("fixture");
    assert!(serde_json::from_value::<LearningJobDescriptor>(v).is_err());
}

#[cfg(feature="mock-ipc")]
#[test]
fn learning_commands_enforce_native_authority() {
    use serde_json::{json, Value};

    use tauri::{
        test::*, Manager, WebviewWindowBuilder, ipc::{CallbackFn, InvokeBody},
        webview::InvokeRequest,
    };
    let (host, l) = fixture();
    let c = caller();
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


    let req = json!({"lease":l});
    let v = input(Kind::Preference, "editor", "Prefer wide lines");
    assert!(call(&other,"learning_panel",req.clone()).is_err());
    let id =
        call(&window, "learning_submit",
                json!({"lease":l,"key":key(),"input":v})).unwrap();
    let pending = call(&window, "learning_panel", req.clone()).unwrap();
    assert_eq!(pending["events"][0]["id"],id);
    call(&window, "learning_review",
            json!({"lease":l,"id":id,"revision":1,"accept":true})).unwrap();
    let v =
        call(&window, "learning_panel",
                            req.clone()).unwrap()["events"][0].clone();
    call(&window, "learning_preference",
            json!({"lease":l,"id":id,"revision":2,"memoryRevision":v["memory_revision"],"enabled":false})).unwrap();
    call(&window, "learning_settings",
            json!({"lease":l,"next":"off"})).unwrap();
    let clean =
        call(&window, "chat_turn",
                json!({"lease":l,"message":"ordinary clean message","model":"remote-mock","budget":1024,"remember":false})).unwrap();
    assert!(clean["candidate"].is_null());
    call(&window, "learning_delete",
            json!({"lease":l,"id":id,"revision":3})).unwrap();
    let state = app.state::<crate::ipc::PilotState>();
    let no =
        state.host.approve_room(c.clone(), Room::AlphaA, true, || Ok(true),
                || Ok(c.clone())).unwrap();
    assert!(call(&window,"learning_panel",req).is_err());
    assert!(call(&window,"learning_settings",json!({"lease":no,"next":"manual"})).is_err());
}
#[test]
fn migration_v2_rolls_back_and_preserves_source_data() {
    let file = dir();
    let db = crate::sql::Db::open(&file, false).unwrap();
    db.script(include_str!("../migrations/001.sql")).unwrap();
    db.script(include_str!("../migrations/002.sql")).unwrap();
    db.rows("INSERT INTO chat_rooms(id) VALUES('alpha-a')", &[]).unwrap();
    db.script("BEGIN IMMEDIATE").unwrap();
    db.script(include_str!("../migrations/003.sql")).unwrap();
    let failed =
        db.script("INSERT INTO learning_forgotten VALUES(NULL,NULL)");
    assert!(failed.is_err());
    db.script("ROLLBACK").unwrap();
    assert_eq!(db.scalar("PRAGMA user_version",&[]).unwrap(),"2");
    assert_eq!(db.scalar("SELECT count(*) FROM sqlite_schema WHERE name='learning_events'",&[]).unwrap(),"0");
    db.script("BEGIN IMMEDIATE").unwrap();
    db.script(include_str!("../migrations/003.sql")).unwrap();
    db.script("COMMIT").unwrap();
    assert_eq!(db.scalar("SELECT learning_mode FROM chat_rooms WHERE id='alpha-a'",&[]).unwrap(),"off");
    assert!(db.rows("PRAGMA foreign_key_check",&[]).unwrap().is_empty());
}
#[test]
fn withdrawing_source_invalidates_memory_and_dependent_drafts() {
    let (h, l) = fixture();
    let c = caller();
    let base = input(Kind::Knowledge, "notes", "Original cyan text");
    let (id, t) = confirmed(&h, &l, &base);
    let row = event(&h, &l, &id);
    let mut correction =
        input(Kind::Correction, "notes", "Replacement violet text");
    correction.target = Some(t);
    let draft = h.amend_learning(&c, &l, &id, 2, &correction).unwrap();
    let mut deleted =
        Message::user(Room::AlphaA,
            row["source"]["id"].as_str().unwrap().into(), String::new());
    deleted.revision = 2;
    deleted.deleted = true;
    h.index_history(&c, &l, &[deleted]).unwrap();
    assert!(h.learning_panel(&c,&l).unwrap()["events"].as_array().unwrap().is_empty());
    assert!(h.review_learning(&c,&l,&draft,1,true).is_err());
    assert!(Retriever::default().search(&h,&c,&l,"cyan",2048,0).unwrap().evidence.is_empty());
}

#[test]
fn duplicate_evidence_and_multiple_fixes_keep_distinct_provenance() {
    let (h, l) = fixture();
    let c = caller();
    let mut v = input(Kind::Experience, "notebook", "Notebook spacing");
    v.observation =
        Some(Observation {
                problem: "compressed notes".into(),
                environment: "synthetic journal".into(),
                outcome: "clear separation".into(),
                approach: "add margin".into(),
                validation: "user inspected both previews".into(),
                constraints: "one page".into(),
                applicability: "layout notes".into(),
                ..Default::default()
            });
    let (a, first) = confirmed(&h, &l, &v);
    let (b, dup) = confirmed(&h, &l, &v);
    assert_ne!(a,b);
    assert_eq!(first.id,dup.id);
    h.room_tx(&c, &l, Purpose::Learn, false,
            |db, _, _|
                {
                    assert_eq!(db.scalar("SELECT count(*) FROM chat_links WHERE memory=?",&[&first.id])?,"2");
                    Ok(())
                }).unwrap();
    v.topic = "notebook alternative".into();
    v.statement = "Alternative spacing remedy".into();
    v.observation.as_mut().unwrap().approach = "change line spacing".into();
    let (c2, second) = confirmed(&h, &l, &v);
    assert_ne!(first.id,second.id);
    let row = event(&h, &l, &c2);
    assert_ne!(row["source"]["id"],event(&h,&l,&a)["source"]["id"]);
    let l = grant(&h, Room::AlphaB);
    assert!(Retriever::default().search(&h,&c,&l,"spacing",4096,0).unwrap().evidence.iter().any(|r|r.id==second.id));
}

#[test]
fn forgetting_pending_duplicate_does_not_tombstone_confirmed_knowledge(){
 let(h,l)=fixture();let c=caller();let value=input(Kind::Preference,"texture","Matte finish");
 let(_,active)=confirmed(&h,&l,&value);let draft=submit(&h,&l,&value);
 h.forget_learning(&c,&l,&draft,1).unwrap();
 assert_eq!(Retriever::default().search(&h,&c,&l,"matte",2048,0).unwrap().evidence[0].id,active.id);
 h.room_tx(&c,&l,Purpose::Learn,false,|db,_,_|{
     assert_eq!(db.scalar("SELECT count(*) FROM tombstones WHERE kind='body' AND digest=?",&[&sha(normalized("Matte finish")?.as_bytes())])?,"0");Ok(())
 }).unwrap();
}
