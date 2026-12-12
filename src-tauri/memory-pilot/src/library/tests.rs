use super::*;
use crate::tests::{caller,dir};
use std::{fs,path::Path,process::Command};

pub(super) fn grant(h:&Host,room:Room)->Lease {
    let c=caller();let t=h.begin_room(&c,room).unwrap();
    h.finish_room_library(t,c.clone(),room,true,true,true,true,||Ok(true),||Ok(c)).unwrap()
}
pub(super) fn setup()->(Host,Lease){let h=Host::open_research(&dir()).unwrap();let l=grant(&h,Room::AlphaA);(h,l)}
fn import(h:&Host,l:&Lease,name:&str,rev:u64)->String{h.library_import(&caller(),l,name,rev,512,0).unwrap()}
fn review(h:&Host,l:&Lease,id:&str){
    loop {
        let detail=h.library_detail(&caller(),l,id,1).unwrap();
        let Some(r)=detail["candidates"].as_array().unwrap().iter().find(|r|r[4]=="pending") else {break};
        h.graph_change(&caller(),l,GraphAction::ReviewSource{id:s(&r[0]),revision:rev(&r[5]),accept:true}).unwrap();
    }
}
fn s(v:&Value)->String{v.as_str().unwrap().to_owned()}
fn rev(v:&Value)->u64{v.as_str().unwrap().parse().unwrap()}
fn lookup(h:&Host,l:&Lease,q:&str)->Value{h.graph_search(&caller(),l,q,None).unwrap()}
fn first_node(h:&Host,l:&Lease,q:&str)->String{s(&lookup(h,l,q)[0][0])}
fn atlas(h:&Host,l:&Lease)->(String,String,String){
    let id=import(h,l,"atlas.md",0);review(h,l,&id);
    h.graph_change(&caller(),l,GraphAction::FromDocument{id:id.clone(),revision:1}).unwrap();
    let java=first_node(h,l,"JVM");let n=h.graph_node(&caller(),l,&java).unwrap();
    let edge=&n["edges"][0];assert_eq!(edge[4],"pending");
    let edge_id=s(&edge[0]);h.graph_change(&caller(),l,GraphAction::ReviewEdge{id:edge_id.clone(),revision:rev(&edge[5]),accept:true}).unwrap();
    (id,java,edge_id)
}
#[test]
fn markdown_candidates_spans_and_untrusted_context(){
    let(h,l)=setup();let c=caller();let id=import(&h,&l,"atlas.md",0);
    let detail=h.library_detail(&c,&l,&id,1).unwrap();assert_eq!(detail["candidates"].as_array().unwrap().len(),3);
    assert_eq!(lookup(&h,&l,"Java"),json!([]));
    let ch=&detail["chunks"][0];let raw=fs::read(h.fixture_dir.join("atlas.md")).unwrap();
    for r in detail["candidates"].as_array().unwrap(){assert_eq!(&raw[rev(&r[6]) as usize..rev(&r[7]) as usize],s(&r[2]).as_bytes());}
    assert_eq!(ch["hash"],sha(ch["text"].as_str().unwrap().as_bytes()));assert_eq!(ch["section"],"Atlas pilot");
    assert!(ch["page"].is_null());assert_eq!(ch["verification"],"document-assertion");
    let preview=h.library_preview(&c,&l,"Atlas",Bounds::default(),true).unwrap();
    assert_eq!(preview["destination"],"local-mock");assert!(preview.get("tools").is_none());
    assert_eq!(preview["untrusted_evidence"][0]["chunk"],ch["chunk"]);assert!(preview.get("system").is_none());
    assert!(Retriever::default().preview(&h,&c,&l,"clean",crate::cross_chat::Model::RemoteMock,512,0).is_err());
}
#[test]
fn dedup_in_both_orders_revision_cas_and_archive(){
    for first in ["atlas.md","atlas-copy.md"]{
        let(h,l)=setup();let c=caller();let id=import(&h,&l,first,0);let copy=import(&h,&l,if first=="atlas.md"{"atlas-copy.md"}else{"atlas.md"},0);assert_eq!(id,copy);
        let before=h.library_search(&c,&l,"Atlas",Some(1)).unwrap();assert!(!before.is_empty());
        assert!(h.library_import(&c,&l,"atlas-v2.md",7,512,0).is_err());assert_eq!(import(&h,&l,"atlas-v2.md",1),id);
        assert!(h.library_detail(&c,&l,&id,1).is_err());assert!(h.library_search(&c,&l,"Atlas",Some(1)).unwrap().is_empty());
        assert_ne!(before[0]["chunk"],h.library_search(&c,&l,"Atlas",Some(2)).unwrap()[0]["chunk"]);
        assert!(h.library_import(&c,&l,"atlas.md",2,512,0).is_err());
        h.library_change(&c,&l,&id,2,DocAction::Reindex).unwrap();h.library_change(&c,&l,&id,2,DocAction::Archive).unwrap();
        assert!(h.library_search(&c,&l,"Atlas",None).unwrap().is_empty());assert_eq!(h.library_list(&c,&l).unwrap()["documents"][0]["status"],"archived");
        h.library_change(&c,&l,&id,3,DocAction::Delete).unwrap();assert!(h.library_import(&c,&l,"atlas-v2.md",0,512,0).is_err());
    }
}
#[test]
fn binary_formats_real_parser_and_text_code(){
    let(h,l)=setup();let c=caller();
    for(name,excerpt,page)in [("brief.pdf","Atlas synthetic PDF evidence.",Some(1)),("brief.docx","Atlas synthetic DOCX evidence.",None),("sample.rs","fn illustrative()",None),("guide.txt","Read the scoped library.",None)]{
        let d=import(&h,&l,name,0);let v=h.library_detail(&c,&l,&d,1).unwrap();let ch=&v["chunks"][0];
        assert!(ch["text"].as_str().unwrap().contains(excerpt));assert_eq!(ch["page"].as_u64(),page);
        assert!(!h.library_search(&c,&l,excerpt,None).unwrap().is_empty());
    }
}
#[test]
fn bounded_ingestion_invalid_bytes_and_containment(){
    let(h,l)=setup();let c=caller();
    for name in ["missing.txt","../atlas.md","sample.exe","nested/guide.txt"]{assert!(h.library_import(&c,&l,name,0,512,0).is_err());}
    let folder=dir().join("phase-8b-profile").join("synthetic-documents");fs::create_dir_all(&folder).unwrap();
    for payload in [vec![0xff],vec![0;131073],b"altered synthetic file".to_vec()]{
        fs::write(folder.join("guide.txt"),payload).unwrap();assert!(parse::parse(&folder,"guide.txt",512,0,||Ok(())).is_err());
    }
    assert!(parse::parse(&h.fixture_dir,"atlas.md",128,40,||Ok(())).is_err());
    let p=parse::parse(&h.fixture_dir,"atlas.md",128,24,||Ok(())).unwrap();assert!(p.chunks.len()>1);
    let raw=fs::read(h.fixture_dir.join("atlas.md")).unwrap();
    for ch in p.chunks{assert_eq!(&raw[ch.start..ch.end],ch.text.as_bytes());assert!(ch.text.len()<=128);}
    assert!(h.library_list(&c,&l).unwrap()["documents"].as_array().unwrap().is_empty());
}
#[test]
fn homonyms_forged_provenance_and_independent_survival(){
    let(h,l)=setup();let c=caller();let(a,java,_)=atlas(&h,&l);let i=import(&h,&l,"island.txt",0);review(&h,&l,&i);
    let rows=lookup(&h,&l,"Java");assert_eq!(rows.as_array().unwrap().len(),2);let island=first_node(&h,&l,"Jawa");let code=first_node(&h,&l,"Bytecode");
    let n=|id:&str|h.graph_node(&c,&l,id).unwrap()["revision"].as_u64().unwrap();
    assert!(h.graph_change(&c,&l,GraphAction::Merge{keep:java.clone(),revision:n(&java),other:island.clone(),other_revision:n(&island)}).is_err());
    let chunk=s(&h.library_detail(&c,&l,&a,1).unwrap()["chunks"][0]["chunk"]);
    assert!(h.graph_change(&c,&l,GraphAction::Propose{src:island.clone(),src_rev:n(&island),dst:code.clone(),dst_rev:n(&code),kind:Relation::DependsOn,chunk}).is_err());
    let fact=first_node(&h,&l,"Atlas compiles Java to portable instructions.");assert_eq!(h.graph_node(&c,&l,&fact).unwrap()["sources"].as_array().unwrap().len(),2);
    h.library_change(&c,&l,&a,1,DocAction::Delete).unwrap();assert!(h.graph_node(&c,&l,&java).is_err());assert!(h.graph_node(&c,&l,&code).is_err());
    assert_eq!(h.graph_node(&c,&l,&fact).unwrap()["sources"].as_array().unwrap().len(),1);
    assert!(h.library_import(&c,&l,"atlas-copy.md",0,512,0).is_err());h.library_change(&c,&l,&i,1,DocAction::Delete).unwrap();assert!(h.graph_node(&c,&l,&fact).is_err());
}
#[test]
fn relationship_traversal_cas_rejection_and_tombstones(){
    let(h,l)=setup();let c=caller();let(d,java,edge)=atlas(&h,&l);
    let w=h.graph_walk(&c,&l,&java,Bounds::default(),None).unwrap();
    assert_eq!(w["nodes"].as_array().unwrap().len(),2);assert_eq!(w["edges"].as_array().unwrap().len(),1);
    assert_eq!(w["edges"][0]["proof"]["document"],d);assert_eq!(w["edges"][0]["src"],java);
    let ctx=h.library_preview(&c,&l,"JVM",Bounds::default(),true).unwrap();assert!(ctx["untrusted_evidence"].as_array().unwrap().iter().any(|v|v["label"]=="Bytecode"));
    assert!(h.graph_walk(&c,&l,&java,Bounds{depth:3,..Default::default()},None).is_err());
    assert_eq!(h.graph_walk(&c,&l,&java,Bounds{nodes:1,..Default::default()},None).unwrap()["edges"],json!([]));
    assert!(h.graph_change(&c,&l,GraphAction::DeleteEdge{id:edge.clone(),revision:1}).is_err());
    h.graph_change(&c,&l,GraphAction::DeleteEdge{id:edge,revision:2}).unwrap();h.graph_change(&c,&l,GraphAction::FromDocument{id:d,revision:1}).unwrap();
    let n=h.graph_node(&c,&l,&java).unwrap();assert_eq!(n["edges"],json!([]));h.graph_change(&c,&l,GraphAction::DeleteNode{id:java.clone(),revision:n["revision"].as_u64().unwrap()}).unwrap();assert!(h.graph_node(&c,&l,&java).is_err());
}
#[test]
fn session_scope_privacy_and_revocation_during_indexing(){
    let(h,l)=setup();let c=caller();let(d,java,_)=atlas(&h,&l);
    let doc=parse::parse(&h.fixture_dir,"guide.txt",512,0,||Ok(())).unwrap();
    for room in [Room::OtherOwner,Room::Beta,Room::AlphaB]{let other=grant(&h,room);
        assert!(h.library_detail(&c,&other,&d,1).is_err());assert_eq!(lookup(&h,&other,"Java"),json!([]));assert!(h.graph_walk(&c,&other,&java,Bounds::default(),None).is_err());
        assert_eq!(h.library_list(&c,&other).unwrap()["documents"],json!([]));
        let local_doc=import(&h,&other,"atlas.md",0);review(&h,&other,&local_doc);
        let local=first_node(&h,&other,"Bytecode");
        let local_rev=h.graph_node(&c,&other,&local).unwrap()["revision"].as_u64().unwrap();
        let chunk=s(&h.library_detail(&c,&other,&local_doc,1).unwrap()["chunks"][0]["chunk"]);
        assert!(h.graph_change(&c,&other,GraphAction::Propose{src:java.clone(),src_rev:2,dst:local.clone(),dst_rev:local_rev,kind:Relation::DependsOn,chunk}).is_err());
        assert_eq!(h.graph_node(&c,&other,&local).unwrap()["edges"],json!([]));
    }
    assert!(h.install_document(&c,&l,&doc,0,512,0,h.dreaming.work_epoch()).is_err());assert!(h.begin_room(&c,Room::Private).is_err());
    let ordinary=crate::learning_tests::grant(&h,Room::AlphaA);assert!(h.library_files(&c,&ordinary).is_err());
    assert!(Retriever::default().preview(&h,&c,&ordinary,"hello",crate::cross_chat::Model::LocalA,512,0).is_ok());
}
#[test]
fn dreaming_two_reviews_and_source_withdrawal(){
    use crate::{learning::{Kind,Mode as LearningMode},learning_tests::{input,confirmed},dreaming::{Mode,Task}};
    let(h,l)=setup();let c=caller();h.library_files(&c,&l).unwrap();h.learning_mode(&c,&l,LearningMode::Review).unwrap();
    let (event,target)=confirmed(&h,&l,&input(Kind::Decision,"atlas parser","Check source offsets"));
    confirmed(&h,&l,&input(Kind::Decision,"atlas indexing","Keep page citations"));
    h.dream_settings(&c,&l,Mode::Manual,Task::Relationship,60000).unwrap();
    h.dream_enqueue(&c,&l,Task::Relationship,&uuid::Uuid::new_v4().to_string()).unwrap();assert!(h.dream_work(&c,&l).unwrap().is_some());
    let p=h.dream_panel(&c,&l).unwrap();let p=p["proposals"].as_array().unwrap().iter().find(|v|v["kind"]=="relationship").unwrap();let id=s(&p["id"]);
    assert!(h.graph_change(&c,&l,GraphAction::Dream{proposal:id.clone()}).is_err());
    h.dream_review(&c,&l,&id,rev(&p["revision"]),true).unwrap();
    let e=h.graph_change(&c,&l,GraphAction::Dream{proposal:id.clone()}).unwrap();assert_eq!(e,h.graph_change(&c,&l,GraphAction::Dream{proposal:id}).unwrap());
    let n=first_node(&h,&l,"Keep page citations");let walk=||h.graph_walk(&c,&l,&n,Bounds::default(),None).unwrap();
    assert_eq!(walk()["edges"],json!([]));h.graph_change(&c,&l,GraphAction::ReviewEdge{id:e,revision:1,accept:true}).unwrap();assert_eq!(walk()["edges"].as_array().unwrap().len(),1);
    // A sensitivity change invalidates dependent evidence even while the other endpoint remains reviewed.
    h.room_tx(&c,&l,Purpose::Learn,true,|db,_,_|{db.rows("UPDATE memories SET sensitive=1,revision=revision+1 WHERE id=?",&[&target.id])?;Ok(())}).unwrap();
    assert_eq!(walk()["edges"],json!([]));assert!(lookup(&h,&l,"Check source offsets").as_array().unwrap().is_empty());
    h.forget_learning(&c,&l,&event,2).unwrap();assert_eq!(walk()["edges"],json!([]));
}
#[test]
fn process_restart_revalidates_review_states(){
    let root=if let Ok(p)=std::env::var("LU_GRAPH_REOPEN"){let p=std::path::PathBuf::from(p);assert!(p.starts_with(Path::new(&std::env::var("LU_PILOT_TEST_ROOT").unwrap())));
        let h=Host::open_research(&p).unwrap();let l=grant(&h,Room::AlphaA);let java=first_node(&h,&l,"JVM");
        assert_eq!(h.graph_walk(&caller(),&l,&java,Bounds::default(),None).unwrap()["edges"][0]["verification"],"reviewed-relation");return
    }else{dir()};
    {let h=Host::open_research(&root).unwrap();let l=grant(&h,Room::AlphaA);atlas(&h,&l);}
    let out=Command::new(std::env::current_exe().unwrap()).args(["--exact","library::tests::process_restart_revalidates_review_states"]).env("LU_GRAPH_REOPEN",&root).output().unwrap();
    assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stdout));
}

#[cfg(feature="mock-ipc")]
#[test]
fn library_ipc_checks_native_window_session_and_purpose() {
    use serde_json::{json, Value};

    use tauri::{
        test::*, Manager, WebviewWindowBuilder, ipc::{CallbackFn, InvokeBody},
        webview::InvokeRequest,
    };
    let (host, l) = setup();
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


    for command in ["dashboard_overview","dashboard_session"] {
        assert!(call(&other,command,json!({"lease":l})).is_err());
        assert!(call(&window,command,json!({"lease":l})).is_ok());
    }
    assert!(call(&other,"library_files",json!({"lease":l})).is_err());
    let id=call(&window,"library_import",json!({"lease":l,"file":"guide.txt","expected":0,"size":512,"overlap":0})).unwrap();
    let detail=call(&window,"library_detail",json!({"lease":l,"id":id,"revision":1})).unwrap();
    let r=&detail["candidates"][0];
    let request=json!({"lease":l,"id":r[0],"revision":rev(&r[5]),"edge":false});
    assert!(call(&other,"dashboard_library_evidence",request.clone()).is_err());
    assert_eq!(call(&window,"dashboard_library_evidence",request).unwrap()["proof"]["name"],"guide.txt");
    let n=call(&window,"graph_change",json!({"lease":l,"action":{"op":"review-source","id":r[0],"revision":rev(&r[5]),"accept":true}})).unwrap();
    assert_eq!(call(&window,"graph_walk",json!({"lease":l,"id":n,"limits":{}})).unwrap()["nodes"][0]["label"],"Index");
    assert!(call(&window,"library_export",json!({"lease":l})).is_err());
    let totals=call(&window,"dashboard_overview",json!({"lease":l})).unwrap();
    assert_eq!(totals["library"]["nodes"],1);
    assert!(call(&window,"dashboard_feed",json!({"lease":l,"kind":"activity","page":{"owner":"other"}})).is_err());
    let state=app.state::<crate::ipc::PilotState>();let ordinary=crate::learning_tests::grant(&state.host,Room::AlphaA);
    assert!(call(&window,"library_search",json!({"lease":ordinary,"query":"Index"})).is_err());
    assert!(call(&window,"graph_node",json!({"lease":l,"id":n})).is_err());
}

#[test]
fn reviewed_cycle_remains_bounded_and_explicit_merge_keeps_sources(){
    let(h,l)=setup();let c=caller();let d=import(&h,&l,"cycle.md",0);review(&h,&l,&d);
    let guide=import(&h,&l,"guide.txt",0);review(&h,&l,&guide);
    let a=first_node(&h,&l,"lookup");let b=first_node(&h,&l,"catalog");
    let revision=|id:&str|h.graph_node(&c,&l,id).unwrap()["revision"].as_u64().unwrap();
    h.graph_change(&c,&l,GraphAction::Merge{keep:a.clone(),revision:revision(&a),other:b.clone(),other_revision:revision(&b)}).unwrap();
    let merged=h.graph_node(&c,&l,&a).unwrap();assert_eq!(merged["sources"].as_array().unwrap().len(),2);
    assert!(merged["history"].to_string().contains("merge/"));assert!(h.graph_node(&c,&l,&b).is_err());
    h.graph_change(&c,&l,GraphAction::FromDocument{id:d.clone(),revision:1}).unwrap();
    for name in ["Index","Map","Path"] {
        let n=h.graph_node(&c,&l,&first_node(&h,&l,name)).unwrap();
        for e in n["edges"].as_array().unwrap().iter().filter(|e|e[4]=="pending"){
            h.graph_change(&c,&l,GraphAction::ReviewEdge{id:s(&e[0]),revision:rev(&e[5]),accept:true}).unwrap();
        }
    }
    let walk=h.graph_walk(&c,&l,&a,Bounds::default(),None).unwrap();assert_eq!(walk["nodes"].as_array().unwrap().len(),3);assert_eq!(walk["edges"].as_array().unwrap().len(),3);
    let small=Bounds{depth:1,edges:1,nodes:2,items:1,budget:128};
    let w=h.graph_walk(&c,&l,&a,small,None).unwrap();assert_eq!(w["edges"].as_array().unwrap().len(),1);assert_eq!(w["nodes"].as_array().unwrap().len(),2);
    h.library_change(&c,&l,&d,1,DocAction::Delete).unwrap();let n=h.graph_node(&c,&l,&a).unwrap();assert_eq!(n["sources"].as_array().unwrap().len(),1);assert_eq!(n["edges"],json!([]));
}

#[test]
fn schema_upgrade_rolls_back_without_losing_legacy_records(){
    let root=dir();fs::create_dir_all(&root).unwrap();let db=Db::open(&root.join("upgrade.sqlite"),false).unwrap();
    for sql in [include_str!("../../migrations/001.sql"),include_str!("../../migrations/002.sql"),include_str!("../../migrations/003.sql"),include_str!("../../migrations/004.sql")]{db.script(sql).unwrap();}
    db.script("INSERT INTO chat_rooms(id) VALUES('alpha-a'); BEGIN IMMEDIATE").unwrap();db.script(include_str!("../../migrations/005.sql")).unwrap();
    db.script("ROLLBACK").unwrap();assert_eq!(db.scalar("PRAGMA user_version",&[]).unwrap(),"4");
    assert!(db.rows("SELECT id FROM kg_nodes",&[]).is_err());db.script("BEGIN IMMEDIATE").unwrap();
    db.script(include_str!("../../migrations/005.sql")).unwrap();db.script("COMMIT").unwrap();
    assert_eq!(db.scalar("PRAGMA user_version",&[]).unwrap(),"5");assert_eq!(db.scalar("SELECT id FROM chat_rooms",&[]).unwrap(),"alpha-a");assert!(db.rows("PRAGMA foreign_key_check",&[]).unwrap().is_empty());
}
#[test]
fn old_snapshot_and_partition_export_cannot_recreate_library(){
    use crate::tests::{binding,issue};
    let(h,_initial)=setup();let c=caller();let room=Room::AlphaA;
    let admin=issue(&h,binding(room.owner(),room.scope()));let old=h.backup(&c,&admin).unwrap();
    let l=grant(&h,room);let d=import(&h,&l,"guide.txt",0);h.library_change(&c,&l,&d,1,DocAction::Delete).unwrap();
    assert!(h.backup(&c,&l).is_err());let admin=issue(&h,binding(room.owner(),room.scope()));
    assert!(h.backup(&c,&admin).is_err());assert!(h.restore(&c,&admin,&old).is_err());let l=grant(&h,room);assert!(h.library_import(&c,&l,"guide.txt",0,512,0).is_err());
}
#[test]
fn rejected_source_and_edge_stay_withdrawn_after_reindex(){
    let(h,l)=setup();let c=caller();let d=import(&h,&l,"atlas.md",0);
    let detail=h.library_detail(&c,&l,&d,1).unwrap();let r=detail["candidates"].as_array().unwrap().iter().find(|r|r[3]=="knowledge-fact").unwrap();
    h.graph_change(&c,&l,GraphAction::ReviewSource{id:s(&r[0]),revision:rev(&r[5]),accept:false}).unwrap();
    review(&h,&l,&d);h.graph_change(&c,&l,GraphAction::FromDocument{id:d.clone(),revision:1}).unwrap();
    let java=first_node(&h,&l,"JVM");let node=h.graph_node(&c,&l,&java).unwrap();let e=&node["edges"][0];
    h.graph_change(&c,&l,GraphAction::ReviewEdge{id:s(&e[0]),revision:rev(&e[5]),accept:false}).unwrap();
    h.library_change(&c,&l,&d,1,DocAction::Reindex).unwrap();h.graph_change(&c,&l,GraphAction::FromDocument{id:d.clone(),revision:1}).unwrap();
    assert_eq!(h.graph_node(&c,&l,&java).unwrap()["edges"],json!([]));assert_eq!(h.library_detail(&c,&l,&d,1).unwrap()["candidates"].as_array().unwrap().len(),2);
}

#[test]
fn editing_node_requires_current_evidence_and_revision(){
    let(h,l)=setup();let c=caller();let d=import(&h,&l,"guide.txt",0);review(&h,&l,&d);
    let id=first_node(&h,&l,"Index");let rev=h.graph_node(&c,&l,&id).unwrap()["revision"].as_u64().unwrap();
    let rename=|label:&str|h.graph_change(&c,&l,GraphAction::Relabel{id:id.clone(),revision:rev,label:label.into()});
    assert!(rename("Unrelated label").is_err());rename("catalog").unwrap();assert!(rename("Index").is_err());
    let n=h.graph_node(&c,&l,&id).unwrap();assert_eq!(n["label"],"catalog");assert_eq!(n["revision"],rev+1);
    assert!(n["history"].to_string().contains("source-backed-relabel"));
}
#[test]
fn revoke_after_index_write_rolls_back_chunks_refs_fts_and_history(){
    use std::{sync::mpsc,thread};
    let(h,l)=setup();let c=caller();let parsed=parse::parse(&h.fixture_dir,"guide.txt",128,0,||Ok(())).unwrap();
    thread::scope(|scope|{
        let(tx,rx)=mpsc::sync_channel(0);let(go,run)=mpsc::sync_channel(0);
        let worker=scope.spawn(||h.install_checked(&c,&l,&parsed,0,128,0,h.dreaming.work_epoch(),move||{tx.send(()).unwrap();run.recv().unwrap();}));
        rx.recv().unwrap();h.auth.revoke_lease(&l);go.send(()).unwrap();assert!(worker.join().unwrap().is_err());
    });
    let l=grant(&h,Room::AlphaA);assert_eq!(h.library_list(&c,&l).unwrap()["documents"],json!([]));assert!(h.library_search(&c,&l,"Index",None).unwrap().is_empty());
    h.room_tx(&c,&l,Purpose::Library,false,|db,_,_|{
        assert_eq!(db.scalar("SELECT (SELECT count(*) FROM kg_nodes)+(SELECT count(*) FROM kg_source_log)+(SELECT count(*) FROM lib_history)",&[])?, "0");Ok(())
    }).unwrap();
}
