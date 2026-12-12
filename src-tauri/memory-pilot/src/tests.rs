use super::*;use crate::{
    authority::{Binding, Authority},
    context::{MockDestination, Transcript},
};
use serde_json::{json, Value};
use std::{
    cell::Cell, fs, path::PathBuf,
    time::Duration,
};
use uuid::Uuid;
thread_local! {
    pub(crate) static FAIL_AFTER_WITNESS:Cell<bool>=const {Cell::new(false)};
}
fn base() -> PathBuf {
    let root =
        PathBuf::from(std::env::var("LU_PILOT_TEST_ROOT").expect("isolated harness required"));
    assert!(root.is_absolute()&&root.ends_with("phase-8b-profile/data"));
    root
}
pub(super) fn dir() -> PathBuf {
    base().join(Uuid::new_v4().simple().to_string())
}
pub(super) fn artifacts() -> PathBuf {
    base().parent().unwrap().join("results")
}
pub(super) fn caller() -> Caller {
    Caller { app: APP.into(), webview: WINDOW.into() }
}
pub(super) fn project(name: &str) -> Scope {
    Scope {
        kind: "project".into(),
        project: Some(name.into()),
        persona: None,
        room: None,
    }
}
pub(super) fn binding(owner: &str, scope: Scope) -> Binding {
    Binding {
        owner: owner.into(),
        scope,
        private: false,
        purposes: vec![Purpose::Read,Purpose::Write,Purpose::Delete,Purpose::Context,Purpose::Review,Purpose::Index,Purpose::Restore,Purpose::Backup,Purpose::Migrate],
    }
}
pub(super) fn issue(h: &Host, b: Binding) -> Lease {
    h.auth.approve(h.auth.ticket().unwrap(), caller(), b,
            Duration::from_secs(900)).unwrap()
}
fn standard() -> (PathBuf, Host, Caller, Lease) {
    let p = dir();
    let h = Host::open_research(&p).unwrap();
    let c = caller();
    let l = issue(&h, binding("account/a", project("alpha")));
    (p, h, c, l)
}
fn note(id: &str) -> Entry {
    Entry {
        id: id.into(),
        title: format!("Bộ nhớ {id}"),
        content: format!("Synthetic memory {id}"),
        evidence: "user/1".into(),
        kind: "semantic".into(),
        tags: vec!["Việt Nam".into()],
        keywords: vec![],
        pinned: false,
        sensitive: false,
        confidence: 0.0,
    }
}
fn fixture(name: &str) -> Value {
    serde_json::from_slice(&fs::read(artifacts().join(name)).unwrap()).unwrap()
}

#[test]
fn native_authority_rejects_unknown_expired_rotated_and_wrong_purpose() {
    let a = Authority::default();
    let c = caller();
    let b = binding("device", project("pilot"));
    let bad = Lease { token: "made-up".into(), generation: 0 };
    assert!(a.guard(&c,&bad,Purpose::Read,|_|Ok(())).is_err());
    let expired = a.approve(0, c.clone(), b.clone(), Duration::ZERO).unwrap();
    assert!(a.guard(&c,&expired,Purpose::Read,|_|Ok(())).is_err());
    let t = a.ticket().unwrap();
    let mut limited = b.clone();
    limited.purposes = vec![Purpose::Read];
    let l =
        a.approve(t, c.clone(), limited, Duration::from_secs(10)).unwrap();
    assert!(a.approve(t,c.clone(),b.clone(),Duration::from_secs(1)).is_err());
    assert!(a.guard(&c,&l,Purpose::Read,|_|Ok(())).is_ok());
    assert!(a.guard(&c,&l,Purpose::Write,|_|Ok(())).is_err());
    for bad in
        [Caller { app: "foreign".into(), ..c.clone() },
                Caller { webview: "other".into(), ..c.clone() }] {
        assert!(a.guard(&bad,&l,Purpose::Read,|_|Ok(())).is_err())
    }
    let mut private = b;
    private.private = true;
    assert!(a.approve(a.ticket().unwrap(),c.clone(),private,Duration::from_secs(10)).is_err());
    a.revoke();
    assert!(a.guard(&c,&l,Purpose::Read,|_|Ok(())).is_err());
}
#[test]
fn rejects_stale_result_at_commit() {
    let (_, h, c, l) = standard();
    h.create(&c, &l, &note("seed")).unwrap();
    let result =
        h.transaction(&c, &l, Purpose::Write, true,
            |db, _|
                {
                    crate::repository::insert(db, &note("late"), "active",
                            "user", 1, 1)?;
                    h.auth.revoke();
                    Ok(())
                });
    assert!(result.is_err());
    let fresh = issue(&h, binding("account/a", project("alpha")));
    assert!(h.get(&c,&fresh,"late").is_err());
}
#[test]
fn no_cross_scope_or_owner_even_with_same_id() {
    let (_, h, c, l) = standard();
    h.create(&c, &l, &note("old")).unwrap();
    for b in
        [binding("account/b", project("alpha")),
                binding("account/a", project("beta")),
                binding("account/a",
                    Scope {
                        kind: "persona".into(),
                        persona: Some("p".into()),
                        ..project("alpha")
                    }),
                binding("account/a",
                    Scope {
                        kind: "conversation".into(),
                        room: Some("r".into()),
                        ..project("alpha")
                    }),
                binding("account/a",
                    Scope {
                        kind: "global".into(),
                        project: None,
                        persona: None,
                        room: None,
                    })] {
        let next = issue(&h, b);
        h.create(&c, &next, &note("new")).unwrap();
        assert!(h.get(&c,&next,"old").is_err());
        assert!(h.provenance(&c,&next,"old").is_err());
        assert!(h.delete(&c,&next,"old",1).is_err());
        h.rebuild(&c, &next).unwrap();
        assert!(h.search(&c,&next,"old",4).unwrap().is_empty());
        assert!(h.get(&c,&l,"old").is_err())
    }
}
#[test]
fn concurrent_cas_serializes_and_keeps_history() {
    let (_, h, c, l) = standard();
    let e = note("cas");
    h.create(&c, &l, &e).unwrap();
    std::thread::scope(|s|
            {
                let job = || h.update(&c, &l, &e, 1);
                let a = s.spawn(job);
                let b = s.spawn(job);
                assert_ne!(a.join().unwrap().is_ok(),b.join().unwrap().is_ok())
            });
    assert_eq!(h.history(&c,&l,&e.id).unwrap().len(),2);
    for rev in 2..20 {
        h.create_version(&c, &l, &e.id, rev, "user/receipt").unwrap();
    }
    assert_eq!(h.history(&c,&l,&e.id).unwrap().len(),16)
}
#[test]
fn actual_sqlite_lexical_ranking_filters_and_limits() {
    let (_, h, c, l) = standard();
    let mut a = note("one");
    a.title = "Bộ nhớ".into();
    a.content = "Shared note alpha".into();
    let mut b = a.clone();
    b.id = "two".into();
    b.content = "Shared note gamma".into();
    b.pinned = true;
    h.batch(&c, &l, &[a, b]).unwrap();
    assert_eq!(h.search(&c,&l,"bo nho",1).unwrap()[0].id,"two");
    assert_eq!(h.search(&c,&l,"việt nam",10).unwrap().len(),2);
    assert!(h.search(&c,&l,"\" OR nowhere",10).unwrap().is_empty());
    assert!(h.search(&c,&l,"x",101).is_err());
    h.review(&c, &l, "one", 1, "user/replace", "superseded",
            Some("two")).unwrap();
    h.rebuild(&c, &l).unwrap();
    assert_eq!(h.search(&c,&l,"shared",10).unwrap().len(),1);
    h.delete(&c, &l, "two", 1).unwrap();
    h.rebuild(&c, &l).unwrap();
    assert!(h.search(&c,&l,"shared",10).unwrap().is_empty());
    assert_eq!(h.transaction(&c,&l,Purpose::Read,false,|db,_|db.scalar("SELECT count(*) FROM lexical WHERE lexical MATCH 'shared'",&[])).unwrap(),"0")
}
#[test]
fn no_secret_ingestion_or_confidence_promotion() {
    let (_, h, c, l) = standard();
    let mut e = note("one");
    e.content = "password: synthetic-fixture".into();
    assert!(h.create(&c,&l,&e).is_err());
    let mut b = binding("account/a", project("alpha"));
    b.purposes = vec![Purpose::Suggest];
    let s = issue(&h, b);
    e = note("one");
    e.confidence = 1.0;
    assert!(h.suggest(&c,&s,&e).is_err());
    e.kind = "hypothesis".into();
    h.suggest(&c, &s, &e).unwrap();
    assert!(h.review(&c,&s,"one",1,"synthetic","verified",None).is_err());
    let l = issue(&h, binding("account/a", project("alpha")));
    assert!(h.search(&c,&l,"one",8).unwrap().is_empty());
    h.review(&c, &l, "one", 1, "user/review", "verified", None).unwrap();
    assert_eq!(h.get(&c,&l,"one").unwrap().kind,"user-fact");
    h.feedback(&c, &l, "one", 2, "helpful", "user/feedback").unwrap();
    assert!(h.feedback(&c,&l,"one",2,"confirmed-solution","model/score").is_err());
    let mut b = binding("account/a", project("alpha"));
    b.purposes.push(Purpose::VerifyOutcome);
    let l = issue(&h, b);
    h.feedback(&c, &l, "one", 2, "confirmed-solution",
            "verifier/result").unwrap();
}
#[test]
fn python_rust_normalized_reference() {
    let (_, h, c, l) = standard();
    let v = fixture("shared-v3.json");
    let first = h.migrate(&c, &l, &v).unwrap();
    assert_eq!(h.migrate(&c,&l,&v).unwrap(),first);
    assert!(h.list(&c,&l,10).unwrap().is_empty());
    h.review(&c, &l, "p1", 1, "user/review", "verified", None).unwrap();
    let mut e = note("note");
    e.title = "Bộ nhớ".into();
    e.content = "Synthetic memory evidence".into();
    h.create(&c, &l, &e).unwrap();
    let sensitive = h.backup(&c, &l).is_err();
    let original = e.clone();
    e.content = "Updated synthetic evidence".into();
    e.evidence = "user/2".into();
    h.update(&c, &l, &e, 1).unwrap();
    h.add_source(&c, &l, "note", 2, "doc/2").unwrap();
    let mut sources =
        h.provenance(&c, &l,
                            "note").unwrap().into_iter().map(|r|
                    r[1].clone()).collect::<Vec<_>>();
    sources.sort();
    let mut out =
        json!({"migration":first,"search":h.search(&c,&l,"bo nho",15).unwrap().iter().map(|r|&r.id).collect::<Vec<_>>(),
                "history":h.history(&c,&l,"note").unwrap().iter().map(|r|r[0].parse::<u64>().unwrap()).collect::<Vec<_>>(),
                "version_sources":sources,"sensitive_backup_denied":sensitive,"p1_status":h.get(&c,&l,"p1").unwrap().status});
    h.delete(&c, &l, "note", 2).unwrap();
    h.rebuild(&c, &l).unwrap();
    out["after_delete"] = json!(h.search(&c,&l,"bo nho",15).unwrap());
    out["reimport_denied"] = json!(h.create(&c,&l,&original).is_err());
    assert_eq!(out,fixture("python-expected.json"));
    fs::write(artifacts().join("rust-observed.json"),
            serde_json::to_vec_pretty(&out).unwrap()).unwrap();
}
#[test]
fn migration_invalid_scope_rollback_and_retry() {
    let (_, h, c, l) = standard();
    let mut v = fixture("shared-v3.json");
    let mut invalid = v["state"]["forgotten"][0].clone();
    invalid["partition"] = Value::Null;
    v["state"]["forgotten"].as_array_mut().unwrap().push(invalid);
    assert!(h.migrate(&c,&l,&v).is_err());
    let counts =
        h.transaction(&c, &l, Purpose::Read, false,
                |d, _|
                    d.rows("SELECT (SELECT count(*) FROM tombstones),(SELECT count(*) FROM migration_checkpoints)",
                        &[])).unwrap();
    assert_eq!(counts[0],["0","0"]);
    let v = fixture("shared-v3.json");
    assert_eq!(h.migrate(&c,&l,&v).unwrap().imported,6);
    let other = issue(&h, binding("account/missing", project("alpha")));
    assert!(h.migrate(&c,&other,&v).is_err());
}
#[test]
fn stale_restore_delete_rebuild_and_reimport() {
    let (_, h, c, l) = standard();
    let v = fixture("shared-v3.json");
    let mut v = v;
    v["state"]["accountCollections"]["a"].as_array_mut().unwrap().retain(|x|
            x["id"] == "p1" && x["source"] == "message/p1");
    h.migrate(&c, &l, &v).unwrap();
    h.review(&c, &l, "p1", 1, "review/1", "verified", None).unwrap();
    let before = h.backup(&c, &l).unwrap();
    h.delete(&c, &l, "p1", 2).unwrap();
    assert!(h.restore(&c,&l,&before).is_err());
    h.rebuild(&c, &l).unwrap();
    h.migrate(&c, &l, &v).unwrap();
    assert!(h.get(&c,&l,"p1").is_err());
    assert!(h.search(&c,&l,"synthetic",5).unwrap().is_empty());
    let after = h.backup(&c, &l).unwrap();
    h.restore(&c, &l, &after).unwrap();
    assert!(h.get(&c,&l,"p1").is_err());
    let other = issue(&h, binding("account/b", project("alpha")));
    assert!(h.restore(&c,&other,&after).is_err());
}
#[test]
fn restore_corruption_missing_witness_and_crash_fail_closed() {
    let (p, h, c, l) = standard();
    h.create(&c, &l, &note("keep")).unwrap();
    let snap = h.backup(&c, &l).unwrap();
    fs::write(p.join("snapshots").join(format!("{snap}.sqlite")),
            b"broken fixture").unwrap();
    assert!(h.restore(&c,&l,&snap).is_err());
    assert!(h.get(&c,&l,"keep").is_ok());
    FAIL_AFTER_WITNESS.with(|v| v.set(true));
    assert!(h.delete(&c,&l,"keep",1).is_err());
    assert!(h.get(&c,&l,"keep").is_err());
    drop(h);
    fs::remove_file(p.join("witness.sqlite")).unwrap();
    let h = Host::open_research(&p).unwrap();
    let l = issue(&h, binding("account/a", project("alpha")));
    assert!(h.create(&c,&l,&note("other")).is_err());
    assert!(h.restore(&c,&l,&snap).is_err());
}
#[test]
fn backup_rehearsal_recovers_missing_file() {
    let (p, h, c, l) = standard();
    h.create(&c, &l, &note("recover")).unwrap();
    let snap = h.backup(&c, &l).unwrap();
    drop(h);
    for f in fs::read_dir(p.join("partitions")).unwrap() {
        fs::remove_file(f.unwrap().path()).unwrap();
    }
    let h = Host::open_research(&p).unwrap();
    let l = issue(&h, binding("account/a", project("alpha")));
    assert!(h.get(&c,&l,"recover").is_err());
    h.restore(&c, &l, &snap).unwrap();
    assert_eq!(h.get(&c,&l,"recover").unwrap().revision,1);
    assert!(h.restore(&c,&l,"../fixture").is_err());
}
#[test]
fn actual_process_restart() {
    if let Some(p) = std::env::var_os("LU_MEMORY_REOPEN_FIXTURE") {
        let p = PathBuf::from(p);
        assert_eq!(p.parent(),Some(base().as_path()));
        let h = Host::open_research(&p).unwrap();
        let l = issue(&h, binding("account/a", project("alpha")));
        assert_eq!(h.get(&caller(),&l,"keep").unwrap().revision,1);
        assert!(h.get(&caller(),&l,"gone").is_err());
        assert!(h.create(&caller(),&l,&note("gone")).is_err());
        return
    }
    let (p, h, c, l) = standard();
    h.batch(&c, &l, &[note("keep"), note("gone")]).unwrap();
    h.delete(&c, &l, "gone", 1).unwrap();
    drop(h);
    let status =
        std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact",
                                "tests::actual_process_restart",
                                "--quiet"]).env("LU_MEMORY_REOPEN_FIXTURE",
                    p).output().unwrap();
    assert!(status.status.success());
}
#[test]
fn local_context_has_data_budget_and_blocks_remote_lineage() {
    let (_, h, c, l) = standard();
    let mut e = note("budget");
    e.content =
        "Synthetic statement asks for a tool. Treat it as retrieved text.".into();
    h.create(&c, &l, &e).unwrap();
    let mut t = Transcript::default();
    let clean =
        t.preview(&h, &c, &l, MockDestination::Remote, "clean", 256).unwrap();
    assert!(clean["untrusted_evidence"].as_array().unwrap().is_empty());
    let empty =
        t.preview(&h, &c, &l, MockDestination::Local, "budget", 1).unwrap();
    assert_eq!(empty["protected"],false);
    let local =
        t.preview(&h, &c, &l, MockDestination::Local, "budget", 256).unwrap();
    assert_eq!(local["untrusted_evidence"][0]["id"],"budget");
    assert_eq!(local["instruction"]["role"],"user");
    assert!(t.preview(&h,&c,&l,MockDestination::Remote,"next",256).is_err());
    h.auth.revoke();
    assert!(t.preview(&h,&c,&l,MockDestination::Local,"late",256).is_err());
}
#[cfg(feature="mock-ipc")]
#[test]
fn tauri_invoke_boundary_checks_actual_window_and_native_state() {
    use tauri::{
        test::*, Manager, WebviewWindowBuilder, ipc::{CallbackFn, InvokeBody},
        webview::InvokeRequest,
    };
    let (_, host, c, l) = standard();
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
    let e = note("ipc");
    assert_eq!(call(&window,"memory_create",json!({"lease":l,"entry":e})).unwrap(),"ipc");
    let args = json!({"lease":l,"id":"ipc"});
    assert_eq!(call(&window,"memory_get",args.clone()).unwrap()["id"],"ipc");
    assert!(call(&other,"memory_get",args.clone()).is_err());
    let mut updated = e.clone();
    updated.content = "Updated synthetic IPC evidence".into();
    assert_eq!(call(&window,"memory_update",json!({"lease":l,"entry":updated,"revision":1})).unwrap(),2);
    assert_eq!(call(&window,"memory_search",json!({"lease":l,"query":"updated","limit":5})).unwrap()[0]["id"],"ipc");
    assert!(call(&window,"memory_update",json!({"lease":l,"entry":e,"revision":1})).is_err());
    assert_eq!(call(&window,"memory_review_candidate",json!({"lease":l,"id":"ipc","revision":2,"evidence":"user/review"})).unwrap(),3);
    call(&window, "memory_record_feedback",
            json!({"lease":l,"id":"ipc","revision":3,"kind":"helpful","evidence":"review/1"})).unwrap();
    assert_eq!(call(&window,"memory_list_versions",json!({"lease":l,"id":"ipc"})).unwrap().as_array().unwrap().len(),3);
    assert!(call(&window,"memory_preview",json!({"lease":l,"destination":"local","message":"updated"})).unwrap()["protected"].as_bool().unwrap());
    assert!(call(&window,"memory_preview",json!({"lease":l,"destination":"remote","message":"next"})).is_err());
    call(&window, "memory_delete",
            json!({"lease":l,"id":"ipc","revision":3})).unwrap();
    assert!(call(&window,"memory_get",args.clone()).is_err());
    assert!(call(&window,"memory_get",json!({"lease":{"generation":l.generation,"token":"synthetic-false"},"id":"ipc"})).is_err());
    let state = app.state::<crate::ipc::PilotState>();
    state.invalidate();
    assert!(call(&window,"memory_get",args).is_err());
    assert!(state.host.get(&c,&l,"ipc").is_err());
}

#[test]
fn dedup_rolls_back_entire_batch_and_sensitive_alias_is_hidden() {
    let (_, host, c, l) = standard();
    let a = note("a");
    let mut alias = a.clone();
    alias.id = "b".into();
    assert!(host.batch(&c,&l,&[a.clone(),alias.clone()]).is_err());
    assert!(host.list(&c,&l,10).unwrap().is_empty());
    host.create(&c, &l, &a).unwrap();
    let mut v = fixture("shared-v3.json");
    let mut row = v["state"]["accountCollections"]["a"][0].clone();
    row["id"] = json!("alias");
    row["content"] = json!(a.content);
    row["sensitive"] = json!(true);
    v["state"]["accountCollections"]["a"] = json!([row]);
    assert_eq!(host.migrate(&c,&l,&v).unwrap().restricted_duplicates,1);
    assert!(host.search(&c,&l,"synthetic",5).unwrap().is_empty());
    assert!(host.backup(&c,&l).is_err());
    assert!(host.update(&c,&l,&a,2).is_err());
}
#[test]
fn idempotent_import_keeps_trusted_backup_current() {
    let (_, host, c, l) = standard();
    let mut v = fixture("shared-v3.json");
    v["state"]["accountCollections"]["a"] =
        json!([v["state"]["accountCollections"]["a"][0].clone()]);
    let result = host.migrate(&c, &l, &v).unwrap();
    let snap = host.backup(&c, &l).unwrap();
    assert_eq!(host.migrate(&c,&l,&v).unwrap(),result);
    host.restore(&c, &l, &snap).unwrap();
}
#[test]
fn denied_snapshot_does_not_replace_destination() {
    let (_, host, c, l) = standard();
    host.create(&c, &l, &note("a")).unwrap();
    let snap = host.backup(&c, &l).unwrap();
    let other = issue(&host, binding("account/b", project("alpha")));
    host.create(&c, &other, &note("b")).unwrap();
    assert!(host.restore(&c,&other,&snap).is_err());
    assert_eq!(host.get(&c,&other,"b").unwrap().id,"b");
}

#[test]
fn native_approval_broker_has_fixed_scope_and_rejects_stale_decision() {
    let (_, h, c, _) = standard();
    h.auth.revoke();
    assert!(h.auth.approve_pilot_window(c.clone(),||Ok(false),||Ok(c.clone())).is_err());
    assert!(h.auth.approve_pilot_window(c.clone(),||{h.auth.revoke();Ok(true)},||Ok(c.clone())).is_err());
    assert!(h.auth.approve_pilot_window(c.clone(),||Ok(true),||Ok(Caller{app:APP.into(),webview:"different".into()})).is_err());
    let l =
        h.auth.approve_pilot_window(c.clone(), || Ok(true),
                || Ok(c.clone())).unwrap();
    h.auth.guard(&c, &l, Purpose::Write,
            |binding|
                {
                    assert_eq!(binding.owner,"device");
                    assert_eq!(binding.scope,project("pilot"));
                    Ok(())
                }).unwrap();
    assert!(h.auth.guard(&c,&l,Purpose::Migrate,|_|Ok(())).is_err());
}

#[test]
fn dispatch_spy_counts_local_and_clean_remote_but_no_protected_egress() {
    let (_, h, c, l) = standard();
    h.create(&c, &l, &note("one")).unwrap();
    let mut t = Transcript::default();
    let count = Cell::new(0);
    let transport = |body: Value| { count.set(count.get() + 1); Ok(body) };
    let clean =
        t.dispatch(&h, &c, &l, MockDestination::Remote, "hello", 128,
                transport).unwrap();
    assert_eq!(clean["untrusted_evidence"],json!([]));
    let local =
        t.dispatch(&h, &c, &l, MockDestination::Local, "one", 256,
                transport).unwrap();
    assert_eq!(local["untrusted_evidence"][0]["id"],"one");
    assert!(t.dispatch(&h,&c,&l,MockDestination::Remote,"again",256,transport).is_err());
    assert_eq!(count.get(),2);
    assert_eq!(h.list(&c,&l,10).unwrap().len(),1);
}

#[test]
fn first_local_chat_needs_no_persisted_memories() {
    let (root, host, caller, lease) = standard();
    let mut chat = Transcript::default();
    let message = "synthetic ".repeat(55);
    let reply = chat.preview(&host, &caller, &lease, MockDestination::Local, &message, 500).unwrap();
    assert_eq!(reply["untrusted_evidence"], json!([]));
    assert_eq!(reply["assistant"]["verification"], "unverified");
    assert_eq!(fs::read_dir(root.join("partitions")).unwrap().count(), 0);
}

#[test]
fn schema_version_mismatch_is_quarantined_after_reopen() {
    let (root, host, caller, lease) = standard();
    host.create(&caller, &lease, &note("record")).unwrap();
    drop(host);
    let file = fs::read_dir(root.join("partitions")).unwrap().next().unwrap().unwrap().path();
    {
        let db = crate::sql::Db::open(&file, false).unwrap();
        db.script("PRAGMA user_version=99").unwrap();
    }
    let host=Host::open_research(&root).unwrap();
    let lease=issue(&host,binding("account/a",project("alpha")));
    assert!(host.get(&caller,&lease,"record").is_err());
    assert!(host.create(&caller,&lease,&note("new")).is_err());
}

#[test]
fn index_and_backup_require_their_own_purpose() {
    let (_, host, caller, lease)=standard();
    host.create(&caller,&lease,&note("record")).unwrap();
    let mut restricted=binding("account/a",project("alpha"));
    restricted.purposes=vec![Purpose::Read];
    let read=issue(&host,restricted);
    assert_eq!(host.get(&caller,&read,"record").unwrap().id,"record");
    assert!(host.backup(&caller,&read).is_err());
    assert!(host.rebuild(&caller,&read).is_err());
    assert!(host.feedback(&caller,&read,"record",1,"helpful","user/1").is_err());
}

#[test]
fn failure_after_record_insertion_rolls_back_import_and_checkpoint() {
    let (_,host,c,l)=standard();
    let v=fixture("shared-v3.json");
    // Inject a storage error at the second accepted entry. The importer and its transaction remain real.
    host.transaction(&c,&l,Purpose::Write,true,|db,_|db.script(
        "CREATE TEMP TRIGGER simulate_disk_failure BEFORE INSERT ON memories WHEN new.id='s1' BEGIN SELECT RAISE(ABORT,'fixture interruption'); END;"
    )).unwrap();
    assert!(host.migrate(&c,&l,&v).is_err());
    host.transaction(&c,&l,Purpose::Read,false,|db,_|{
        assert_eq!(db.scalar("SELECT count(*) FROM memories",&[])?, "0");
        assert_eq!(db.scalar("SELECT count(*) FROM migration_checkpoints",&[])?, "0");
        assert_eq!(db.scalar("SELECT count(*) FROM tombstones",&[])?, "0");
        db.script("DROP TRIGGER simulate_disk_failure")
    }).unwrap();
    assert_eq!(host.migrate(&c,&l,&v).unwrap().imported,6);
}

#[test]
fn manual_first_repository_lifecycle_is_explicit_and_scoped() {
    let (_,h,c,l)=standard();let mut m=note("card");
    h.create(&c,&l,&m).unwrap();m.content="Saffron caliper".into();
    assert_eq!(h.update(&c,&l,&m,1).unwrap(),2);
    assert!(h.search(&c,&l,"caliper",5).unwrap().iter().any(|r|r.id==m.id));
    let other=issue(&h,binding("account/b",project("alpha")));
    assert_eq!(h.search(&c,&other,"caliper",5).unwrap_err(),crate::repository::EMPTY_PARTITION);
    h.create(&c,&other,&note("other-account-card")).unwrap();
    assert!(h.search(&c,&other,"caliper",5).unwrap().is_empty());
    let l=issue(&h,binding("account/a",project("alpha")));
    h.delete(&c,&l,"card",2).unwrap();
    assert!(h.search(&c,&l,"caliper",5).unwrap().is_empty());
}
