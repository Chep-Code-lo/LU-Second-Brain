use super::*;
use super::projects::ProjectAction;
use crate::library::{DocAction,GraphAction};
fn root()->PathBuf {PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").unwrap()).join(format!("closure-{}",Uuid::new_v4()))}
fn open()->(PathBuf,LocalIdentity,NativeWindow,Lease){let p=root();let i=LocalIdentity::open_isolated_candidate(&p).unwrap();let w=i.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();let l=unlock(&i,&w);(p,i,w,l)}
fn unlock(i:&LocalIdentity,w:&NativeWindow)->Lease {let t=i.begin_approval(w,IdentityMode::LocalDeviceOnly,false).unwrap();i.finish_approval(w,t,Duration::from_secs(120),|d|{assert!(d.scope.project.is_some());Ok(true)},||Ok(w.clone())).unwrap()}
fn note()->Entry {Entry{id:"local-note".into(),title:"Synthetic scope note".into(),content:"Manual isolated source".into(),kind:"user-fact".into(),evidence:"explicit-user".into(),tags:vec![],keywords:vec![],confidence:0.0,pinned:false,sensitive:false}}
fn change(i:&LocalIdentity,w:&NativeWindow,l:&Lease,a:ProjectAction){i.change_project(w,l,a,|d|{assert!(Uuid::parse_str(&d.project).is_ok());Ok(true)},||Ok(w.clone())).unwrap();assert!(i.storage_locked());}
fn select(i:&LocalIdentity,w:&NativeWindow,l:&Lease,p:&Path)->crate::library::selection::SelectionReceipt {i.select_document(w,l,||Ok(Some(p.into())),||Ok(w.clone())).unwrap()}
fn import(i:&LocalIdentity,w:&NativeWindow,l:&Lease,p:&Path,rev:u64)->String {let s=select(i,w,l,p);i.import_document(w,l,&s.selection_id,rev).unwrap()}
fn review(i:&LocalIdentity,w:&NativeWindow,l:&Lease,id:&str,rev:u64){loop{let d=i.document(w,l,id,rev).unwrap();let Some(r)=d["candidates"].as_array().unwrap().iter().find(|r|r[4]=="pending") else {break};i.graph_change(w,l,GraphAction::ReviewSource{id:r[0].as_str().unwrap().into(),revision:r[5].as_str().unwrap().parse().unwrap(),accept:true}).unwrap();}}
fn graphtext()->&'static str {"# Synthetic native document\nentity | technology | Alpha | compiler | A\nentity | concept | Beta | target | B\nedge | Alpha | DEPENDS_ON | Beta\n"}
#[test]
fn native_project_library_graph_scopes_survive_aba_without_old_grants(){
 let(p,i,w,a)=open();let project_a=i.scope().project.unwrap();i.create(&w,&a,&note()).unwrap();
 let file=p.join("selected-files").join("evidence.md");fs::write(&file,graphtext()).unwrap();let doc=import(&i,&w,&a,&file,0);review(&i,&w,&a,&doc,1);
 i.graph_change(&w,&a,GraphAction::FromDocument{id:doc.clone(),revision:1}).unwrap();
 let node=i.graph_nodes(&w,&a,"Alpha").unwrap()[0][0].as_str().unwrap().to_owned();let detail=i.graph_node(&w,&a,&node).unwrap();let edge=&detail["edges"][0];
 i.graph_change(&w,&a,GraphAction::ReviewEdge{id:edge[0].as_str().unwrap().into(),revision:edge[5].as_str().unwrap().parse().unwrap(),accept:true}).unwrap();
 assert_eq!(i.graph_walk(&w,&a,&node).unwrap()["nodes"].as_array().unwrap().len(),2);
 let old=i.begin_operation(&w,&a,Purpose::Library).unwrap();change(&i,&w,&a,ProjectAction::Create);let b=unlock(&i,&w);let project_b=i.scope().project.unwrap();assert_ne!(project_a,project_b);
 assert!(i.document(&w,&b,&doc,1).is_err());assert!(i.graph_node(&w,&b,&node).is_err());assert!(i.manage_get(&w,&b,"local-note").is_err());assert!(i.complete_operation(&old,()).is_err());
 let other=import(&i,&w,&b,&file,0);assert_ne!(doc,other);assert!(i.graph_nodes(&w,&b,"Alpha").unwrap().as_array().unwrap().is_empty());
 change(&i,&w,&b,ProjectAction::Switch(project_a.clone()));let a2=unlock(&i,&w);assert_eq!(i.document(&w,&a2,&doc,1).unwrap()["id"],doc);assert!(i.document(&w,&a,&doc,1).is_err());assert!(i.complete_operation(&old,()).is_err());assert!(i.graph_node(&w,&a2,&node).is_ok());
 change(&i,&w,&a2,ProjectAction::Delete(project_a.clone()));let b2=unlock(&i,&w);assert_eq!(i.scope().project.as_deref(),Some(project_b.as_str()));assert!(!i.projects(&w,&b2).unwrap().contains(&project_a));assert!(i.change_project(&w,&b2,ProjectAction::Switch(project_a.clone()),|_|panic!("deleted project must not prompt"),||Ok(w.clone())).is_err());
 drop(i);let i=LocalIdentity::open_isolated_candidate(&p).unwrap();let w=i.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();let b=unlock(&i,&w);assert!(!i.projects(&w,&b).unwrap().contains(&project_a));assert_eq!(i.scope().project.as_deref(),Some(project_b.as_str()));assert!(i.document(&w,&b,&doc,1).is_err());
}
#[test]
fn native_document_revisions_citations_delete_and_stale_snapshot_are_bound(){
 let(p,i,w,l)=open();let file=p.join("selected-files").join("source.md");fs::write(&file,graphtext()).unwrap();let doc=import(&i,&w,&l,&file,0);review(&i,&w,&l,&doc,1);
 let node=i.graph_nodes(&w,&l,"Alpha").unwrap()[0][0].as_str().unwrap().to_owned();let cite=i.document(&w,&l,&doc,1).unwrap()["chunks"][0].clone();assert_eq!(cite["hash"],crate::sha(cite["text"].as_str().unwrap().as_bytes()));
 fs::write(&file,"# Replacement\nA new synthetic source revision.").unwrap();let s=select(&i,&w,&l,&file);assert!(i.import_document(&w,&l,&s.selection_id,7).is_err());let doc2=import(&i,&w,&l,&file,1);assert_eq!(doc,doc2);assert!(i.document(&w,&l,&doc,1).is_err());assert!(i.graph_node(&w,&l,&node).is_err());
 assert!(i.search_documents(&w,&l,"Replacement").unwrap().len()>0);i.change_document(&w,&l,&doc,2,DocAction::Reindex).unwrap();
 let result=i.execute_snapshot(&w,&l,SnapshotAction::Create,|_|Ok(true),||Ok(w.clone())).unwrap();let snapshot=i.complete_snapshot(&result).unwrap();let l=unlock(&i,&w);i.change_document(&w,&l,&doc,2,DocAction::Delete).unwrap();assert!(i.search_documents(&w,&l,"Replacement").unwrap().is_empty());assert!(i.document(&w,&l,&doc,2).is_err());
 assert!(i.execute_snapshot(&w,&l,SnapshotAction::Restore(snapshot),|_|Ok(true),||Ok(w.clone())).is_err());let l=unlock(&i,&w);let s=select(&i,&w,&l,&file);assert!(i.import_document(&w,&l,&s.selection_id,0).is_err());assert!(i.documents(&w,&l).unwrap()["documents"].as_array().unwrap().is_empty());
}
#[test]
fn native_selected_receipt_cannot_cross_grants_windows_or_projects(){
 let(p,i,w,l)=open();let file=p.join("selected-files").join("one.txt");fs::write(&file,"Synthetic selected source").unwrap();let receipt=select(&i,&w,&l,&file);assert!(fs::write(&file,"mutated").is_err());i.revoke(&w).unwrap();assert!(fs::write(&file,"Synthetic selected source updated").is_ok());
 let fresh=unlock(&i,&w);assert!(i.import_document(&w,&fresh,&receipt.selection_id,0).is_err());let receipt=select(&i,&w,&fresh,&file);change(&i,&w,&fresh,ProjectAction::Create);let next=unlock(&i,&w);assert!(i.import_document(&w,&next,&receipt.selection_id,0).is_err());
 let receipt=select(&i,&w,&next,&file);let new=i.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();let n=unlock(&i,&new);assert!(i.import_document(&new,&n,&receipt.selection_id,0).is_err());assert!(i.documents(&w,&n).is_err());
 assert!(i.select_document(&new,&n,||Ok(Some(p.join("outside.txt"))),||Ok(new.clone())).is_err());fs::write(p.join("selected-files").join("binary.pdf"),b"%PDF-synthetic").unwrap();assert!(i.select_document(&new,&n,||Ok(Some(p.join("selected-files").join("binary.pdf"))),||Ok(new.clone())).is_err());
}
#[test]
fn native_project_approval_rejects_forged_expired_private_and_superseded_actions(){
 let(_,i,w,l)=open();let scope=i.scope();let mut called=false;assert!(i.change_project(&w,&l,ProjectAction::Switch(Uuid::new_v4().to_string()),|_|{called=true;Ok(true)},||Ok(w.clone())).is_err());assert!(!called);assert_eq!(i.scope(),scope);
 assert!(i.change_project(&w,&l,ProjectAction::Create,|_|Ok(false),||Ok(w.clone())).is_err());assert!(i.current_lease(&w).unwrap().is_none());
 let l=unlock(&i,&w);let mut newer=None;assert!(i.change_project(&w,&l,ProjectAction::Create,|_|{newer=Some(unlock(&i,&w));Ok(true)},||Ok(w.clone())).is_err());let newer=newer.unwrap();assert!(i.begin_operation(&w,&newer,Purpose::Read).is_ok());assert_eq!(i.projects(&w,&newer).unwrap().len(),1);
 assert!(i.begin_approval(&w,IdentityMode::LocalDeviceOnly,true).is_err());assert!(i.projects(&w,&newer).is_err());let t=i.begin_approval(&w,IdentityMode::LocalDeviceOnly,false).unwrap();let expired=i.finish_approval(&w,t,Duration::ZERO,|_|Ok(true),||Ok(w.clone())).unwrap();assert!(i.change_project(&w,&expired,ProjectAction::Create,|_|panic!("expired approval must not prompt"),||Ok(w.clone())).is_err());
}

#[test]
fn native_project_persists_selection_and_deleting_inactive_scope_keeps_active(){
 let(p,i,w,a)=open();let project_a=i.scope().project.unwrap();change(&i,&w,&a,ProjectAction::Create);let b=unlock(&i,&w);let project_b=i.scope().project.unwrap();change(&i,&w,&b,ProjectAction::Create);let c=unlock(&i,&w);let project_c=i.scope().project.unwrap();
 change(&i,&w,&c,ProjectAction::Delete(project_a.clone()));let c=unlock(&i,&w);assert_eq!(i.scope().project.as_deref(),Some(project_c.as_str()));assert_eq!(i.projects(&w,&c).unwrap().len(),2);drop(i);
 let i=LocalIdentity::open_isolated_candidate(&p).unwrap();assert_eq!(i.scope().project.as_deref(),Some(project_c.as_str()));let w=i.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();let c=unlock(&i,&w);
 change(&i,&w,&c,ProjectAction::Switch(project_b.clone()));drop(i);let i=LocalIdentity::open_isolated_candidate(&p).unwrap();assert_eq!(i.scope().project.as_deref(),Some(project_b.as_str()));
 let w=i.attach_native_window(Caller{app:CANDIDATE_APP.into(),webview:CANDIDATE_WINDOW.into()}).unwrap();let b=unlock(&i,&w);assert!(i.change_project(&w,&b,ProjectAction::Switch(project_a),|_|panic!("deleted cannot prompt"),||Ok(w.clone())).is_err());
}
#[test]
fn native_profile_missing_witness_never_recreates_project_registry_or_activates(){
 let(p,i,w,l)=open();i.create(&w,&l,&note()).unwrap();i.revoke(&w).unwrap();drop(i);let witness=p.join("encrypted-storage").join("witness.sqlite");fs::rename(&witness,witness.with_extension("held-missing")).unwrap();
 assert!(LocalIdentity::open_isolated_candidate(&p).is_err());assert!(!witness.exists());
}

#[test]
fn native_project_missing_corrupt_deleted_active_state_is_never_reseeded(){
 for sql in ["DELETE FROM native_project_state", "UPDATE native_project_state SET current='00000000-0000-4000-8000-000000000000'", "UPDATE native_projects SET deleted=1", "DROP TABLE native_project_state"] {
  let(p,i,w,_l)=open();let owner=i.registry.profile.binding().owner;i.revoke(&w).unwrap();drop(i);let storage=p.join("encrypted-storage");let key=crate::keys::open_or_create(&storage,&owner).unwrap();let db=crate::sql::Db::open_keyed(&storage.join("witness.sqlite"),false,&key).unwrap();db.script("PRAGMA foreign_keys=OFF;").unwrap();db.script(sql).unwrap();drop(db);drop(key);
  assert!(LocalIdentity::open_isolated_candidate(&p).is_err(),"corrupt active project state must quarantine");
 }
}
#[test]
fn native_project_failed_registry_commit_locks_and_preserves_roster(){
 let(p,i,w,_l)=open();let owner=i.registry.profile.binding().owner;let original=i.scope();i.revoke(&w).unwrap();let storage=p.join("encrypted-storage");let key=crate::keys::open_or_create(&storage,&owner).unwrap();let db=crate::sql::Db::open_keyed(&storage.join("witness.sqlite"),false,&key).unwrap();
 db.script("CREATE TRIGGER synthetic_project_failure BEFORE INSERT ON native_projects BEGIN SELECT RAISE(ABORT,'synthetic interrupted registry commit'); END;").unwrap();drop(db);drop(key);
 let l=unlock(&i,&w);assert!(i.change_project(&w,&l,ProjectAction::Create,|_|Ok(true),||Ok(w.clone())).is_err());assert!(i.storage_locked());assert!(i.current_lease(&w).unwrap().is_none());let l=unlock(&i,&w);assert_eq!(i.projects(&w,&l).unwrap().len(),1);assert_eq!(i.scope(),original);drop(i);
 let i=LocalIdentity::open_isolated_candidate(&p).unwrap();assert_eq!(i.scope(),original);
}

#[test]
fn native_crossed_project_snapshot_approvals_and_deleted_project_snapshot_fail_closed(){
 let(p,i,w,l)=open();let project_a=i.scope().project.unwrap();i.create(&w,&l,&note()).unwrap();
 let r=i.execute_snapshot(&w,&l,SnapshotAction::Create,|_|Ok(true),||Ok(w.clone())).unwrap();let snapshot=i.complete_snapshot(&r).unwrap();let l=unlock(&i,&w);
 let attempted=i.execute_snapshot(&w,&l,SnapshotAction::Create,|_|{change(&i,&w,&l,ProjectAction::Create);Ok(true)},||Ok(w.clone()));assert!(attempted.is_err());let b=unlock(&i,&w);let project_b=i.scope().project.unwrap();assert_ne!(project_a,project_b);
 assert!(i.snapshot_catalog(&w,&b).unwrap().is_empty());assert!(i.execute_snapshot(&w,&b,SnapshotAction::Restore(snapshot.clone()),|_|Ok(true),||Ok(w.clone())).is_err());let b=unlock(&i,&w);
 change(&i,&w,&b,ProjectAction::Delete(project_a.clone()));let b=unlock(&i,&w);assert!(i.change_project(&w,&b,ProjectAction::Switch(project_a),|_|panic!("deleted project cannot prompt"),||Ok(w.clone())).is_err());
 assert!(i.execute_snapshot(&w,&b,SnapshotAction::Restore(snapshot),|_|Ok(true),||Ok(w.clone())).is_err());let b=unlock(&i,&w);
 i.change_project(&w,&b,ProjectAction::Create,|_|{assert!(i.execute_snapshot(&w,&b,SnapshotAction::Create,|_|panic!("locked snapshot cannot prompt"),||Ok(w.clone())).is_err());Ok(true)},||Ok(w.clone())).unwrap();assert!(i.storage_locked());drop(i);assert!(p.is_dir());
}

#[cfg(feature = "pilot-ipc")]
#[test]
#[ignore = "requires the pinned Windows Qwen runtime and effective filtering"]
fn protected_stream_stop_locks_and_discards_the_native_answer() {
    let (_, identity, window, lease) = open();
    let ticket = identity.begin_operation(&window, &lease, Purpose::Library).unwrap();
    let stopped = std::cell::Cell::new(false);
    let check = || {
        if ticket.cancelled() { Err("local inference cancelled".into()) } else { Ok(()) }
    };
    let answer = crate::production_runtime::inference::answer(
        "Name a synthetic color.", &[], check,
        || {
            // The workspace Stop button uses the same native revoke-and-lock path.
            identity.revoke(&window)?;
            stopped.set(true);
            check()
        },
        || identity.access(&window, &lease, Purpose::Library, |_, _| Ok(())),
    );
    assert!(stopped.get() && answer.is_err());
    assert!(identity.storage_locked() && ticket.cancelled());
    assert!(identity.begin_operation(&window, &lease, Purpose::Library).is_err());
    let fresh = unlock(&identity, &window);
    let saved = identity.access(&window, &fresh, Purpose::Read, |host, caller| {
        host.conversations(caller, &fresh)
    }).unwrap();
    assert!(saved.is_empty());
}
