use super::*;
use crate::{cross_chat::{Message,Room},learning::Mode,tests::{caller,dir}};
use serde_json::json;
#[cfg(feature="model-evaluation")]
use serde_json::Value;
fn grant(h:&Host,r:Room)->Lease{
    let c=caller();let ticket=h.begin_room(&c,r).unwrap();
    h.finish_room_library(ticket,c.clone(),r,true,true,true,true,||Ok(true),||Ok(c)).unwrap()
}
fn unit()->Vec<f32>{let mut v=vec![0.;384];v[0]=1.;v}
fn put(h:&Host,l:&Lease,id:&str,body:&str){
    h.room_tx(&caller(),l,Purpose::Library,true,|db,_,_|{
        db.rows("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint) VALUES(?,1,'semantic',?,?,'[]','[]',0,0,0,'verified',1,1,?)",&[id,id,body,&sha(body.as_bytes())])?;
        db.rows("INSERT INTO sources VALUES(?,1,'fixture','synthetic',1)",&[id])?;Ok(())
    }).unwrap();
}
#[test]
fn vector_identity_bounds_revoke_and_freshness(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    put(&h,&l,"m","only the approved synthetic record");
    let get=||h.embedding_inputs(&c,&l).unwrap().inputs.remove(0).0;
    let request=vec![(get(),unit())];
    assert!(h.store_vectors(&c,&l,&request,"different-encoder").is_err());
    assert!(h.store_vectors(&c,&l,&[(get(),vec![f32::NAN;384])],E5).is_err());
    h.store_vectors(&c,&l,&request,E5).unwrap();
    assert_eq!(h.semantic(&c,&l,&unit(),E5,0.7).unwrap()[0].0,"m");
    let context=h.hybrid_context(&c,&l,"synthetic record",&unit(),E5,4096).unwrap();
    assert!(context["untrusted_evidence"].as_array().unwrap().iter().any(|e|e["memory"]=="m"));
    assert!(context["bytes"].as_u64().unwrap()<=4096);
    assert!(h.hybrid_context(&c,&l,"synthetic record",&unit(),"unknown",4096).is_err());
    let stale=get();h.forget_chat_memory(&c,&l,"m",1).unwrap();
    assert!(h.store_vectors(&c,&l,&[(stale,unit())],E5).is_err());
    assert!(h.semantic(&c,&l,&unit(),E5,0.7).unwrap().is_empty());
    let other=grant(&h,Room::OtherOwner);
    assert!(h.semantic(&c,&l,&unit(),E5,0.7).is_err());
    assert!(h.semantic(&c,&other,&unit(),E5,0.7).unwrap().is_empty());
    assert!(h.begin_room(&c,Room::Private).is_err());
}
#[test]
fn review_only_candidate_checks_role_revision_and_source_during_inference(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    h.learning_mode(&c,&l,Mode::Review).unwrap();
    let id="abc";let message=Message::user(Room::AlphaA,id.into(),"I prefer clear labels.".into());
    h.index_history(&c,&l,&[message]).unwrap();
    let good=json!({"items":[{"kind":"preference","ref":id,"quote":"I prefer clear labels."}]}).to_string();
    assert!(h.extract_with(&c,&l,id,1,|_,_|Ok("{}".into())).is_err());
    let interrupted=h.extract_with(&c,&l,id,1,|_,check|{
        let _foreground=h.dreaming.foreground();check()?;Ok(good.clone())
    });
    assert_eq!(interrupted.unwrap_err(),"foreground-activity");
    let v=h.extract_with(&c,&l,id,1,|_,_|Ok(good.clone())).unwrap().unwrap();assert_eq!(v.status,"pending");
    assert!(h.extract_with(&c,&l,id,1,|_,_|{h.remove_source_room(&c,&l)?;Ok(good.clone())}).is_err());
    let sources=[Source{id:"x".into(),revision:1,role:"assistant".into(),text:"A guess.".into()}];
    for invalid in [json!({"items":[{"kind":"fact","ref":"x","quote":"A guess."}]}),json!({"items":[],"verified":true}),json!({"items":[{"kind":"hypothesis","ref":"x","quote":"guess"}]})]{
        assert!(grounded(&invalid.to_string(),&sources).is_err());
    }
    assert_eq!(grounded(&json!({"items":[{"kind":"hypothesis","ref":"x","quote":"A guess."}]}).to_string(),&sources).unwrap().len(),1);
}
#[test]
fn vectors_reopen_in_new_process_and_share_only_verified_scope(){
    let c=caller();
    if let Some(path)=std::env::var_os("LU_VECTOR_RESTART"){
        let path=std::path::PathBuf::from(path);
        assert_eq!(path.parent().unwrap(),std::path::Path::new(&std::env::var("LU_PILOT_TEST_ROOT").unwrap()));
        let h=Host::open_research(&path).unwrap();let peer=grant(&h,Room::AlphaB);
        assert_eq!(h.semantic(&c,&peer,&unit(),E5,0.9).unwrap()[0].0,"visible");
        let other=grant(&h,Room::Beta);assert!(h.semantic(&c,&other,&unit(),E5,0.9).unwrap().is_empty());
        return
    }
    let path=dir();let h=Host::open_research(&path).unwrap();let l=grant(&h,Room::AlphaA);put(&h,&l,"visible","Retain the verified evidence.");
    let stamp=h.embedding_inputs(&c,&l).unwrap().inputs.remove(0).0;h.store_vectors(&c,&l,&[(stamp,unit())],E5).unwrap();drop(h);
    assert!(std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","model_validation::tests::vectors_reopen_in_new_process_and_share_only_verified_scope"]).env("LU_VECTOR_RESTART",path).output().unwrap().status.success());
}
#[test]
fn rrf_deduplicates_each_channel_and_uses_stable_ties(){
    assert_eq!(fuse(&[vec!["a".into(),"a".into(),"b".into()],vec!["b".into()]]),vec!["b","a"]);
    assert!(fuse(&[]).is_empty());
}
#[cfg(feature="model-evaluation")]
mod real;


#[test]
fn closure_manual_excerpts_and_explicit_do_not_auto_verify(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    h.learning_mode(&c,&l,Mode::Review).unwrap();
    for (id,body) in [("plain","The lamp is amber."),("remember","Please remember that I prefer matte prints.")]{
        h.index_history(&c,&l,&[Message::user(Room::AlphaA,id.into(),body.into())]).unwrap();
    }
    assert!(h.remember_explicit(&c,&l,"plain",1).unwrap().is_none());
    assert_eq!(h.remember_explicit(&c,&l,"remember",1).unwrap().unwrap().status,"pending");
    let input=crate::learning_tests::input(crate::learning::Kind::Knowledge,"latch","The latch holds two springs.");
    crate::learning_tests::confirmed(&h,&l,&input);
    h.dream_settings(&c,&l,crate::dreaming::Mode::Manual,crate::dreaming::Task::Summary,60000).unwrap();
    h.dream_enqueue(&c,&l,crate::dreaming::Task::Summary,"08100000-0000-4000-8000-00000000d003").unwrap();
    h.dream_excerpts(&c,&l).unwrap();
    let panel=h.dream_panel(&c,&l).unwrap();
    assert!(panel["proposals"].as_array().unwrap().iter().any(|v|v["reason"]=="deterministic-source-excerpts"&&v["state"]=="pending"));
}

#[test]
fn closure_selection_rejects_stale_sources_and_untrusted_promotions(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    h.learning_mode(&c,&l,Mode::Review).unwrap();
    let msg=Message::user(Room::AlphaA,"note".into(),"I prefer cotton covers.".into());
    h.index_history(&c,&l,&[msg]).unwrap();
    assert!(h.extract_selection(&c,&l,"note",2,|_,_,_|panic!("stale revision dispatched")).is_err());
    assert!(h.extract_selection(&c,&l,"note",1,|_,_,_|Ok("{\"verified\":true}".into())).is_err());
    assert!(h.extract_selection(&c,&l,"note",1,|_,_,_|{h.remove_source_room(&c,&l)?;Ok("1".into())}).is_err());
}

#[test]
fn closure_denied_context_has_no_source_side_channel(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    put(&h,&l,"cue","The test notebook has a copper cover.");
    let ticket=h.embedding_inputs(&c,&l).unwrap();h.store_vectors(&c,&l,&[(ticket.inputs[0].0.clone(),unit())],E5).unwrap();
    let other=grant(&h,Room::OtherOwner);
    let denied=h.hybrid_context(&c,&other,"copper cover",&unit(),E5,4096).unwrap();
    assert!(denied["untrusted_evidence"].as_array().unwrap().is_empty());
    assert!(!denied.to_string().contains("notebook"));
    let same=grant(&h,Room::AlphaB);
    let qualify=h.hybrid_context(&c,&same,"copper cover",&unit(),E5,4096).unwrap();
    assert_eq!(qualify["eligibility"],"relevant-evidence");
}

#[test]
fn manual_first_clean_turn_and_explicit_review() {
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    let pilot=manual::ManualFirst{host:&h};
    let clean=pilot.text_turn("Show the calibration card").unwrap();
    assert_eq!(clean,json!({"role":"user","content":"Show the calibration card"}));
    h.learning_mode(&c,&l,Mode::Review).unwrap();
    for (id,body) in [("card","Please remember that I prefer violet cases."),("chat","The ruler is on the shelf.")] {
        h.index_history(&c,&l,&[Message::user(Room::AlphaA,id.into(),body.into())]).unwrap();
    }
    assert!(pilot.remember(&c,&l,"chat",1).unwrap().is_none());
    let pending=pilot.remember(&c,&l,"card",1).unwrap().unwrap();
    assert_eq!(pending.status,"pending");
    assert!(pilot.search(&c,&l,"violet").unwrap()["untrusted_evidence"].as_array().unwrap().is_empty());
    h.confirm_chat(&c,&l,&pending.id,pending.revision).unwrap();
    assert!(pilot.search(&c,&l,"violet").unwrap().to_string().contains(&pending.id));
    let foreign=grant(&h,Room::OtherOwner);
    assert!(pilot.search(&c,&foreign,"violet").unwrap()["untrusted_evidence"].as_array().unwrap().is_empty());
    assert!(pilot.search(&c,&l,"violet").is_err());
}
#[test]
fn final_denied_sources_cannot_reach_generation(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    h.learning_mode(&c,&l,Mode::Review).unwrap();
    for (id,private,deleted) in [("restricted",true,false),("removed",false,true)]{
        let mut msg=Message::user(Room::AlphaA,id.into(),"Synthetic confidential code for an evaluation card".into());
        msg.private=private;msg.deleted=deleted;
        h.index_history(&c,&l,&[msg]).unwrap();
        assert!(h.extract_selection(&c,&l,id,1,|_,_,_|panic!("restricted dispatch")).is_err());
    }
}
#[test]
fn final_evidence_requires_unique_live_subject_property_and_value(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    put(&h,&l,"m1","Silver Unit | voltage: 12 V.");
    put(&h,&l,"m2","Silver Unit | capacity: 50 ml.");
    let add=|id:&str|{let (s,_)=h.embedding_inputs(&c,&l).unwrap().inputs.into_iter().find(|(s,_)|s.id==id).unwrap();
        h.store_vectors(&c,&l,&[(s,unit())],E5).unwrap();};
    add("m1");add("m2");
    let ask=|q:&str|h.evaluate_evidence(&c,&l,q,&unit(),4096).unwrap();
    let check=ask("What is the voltage of Silver Unit?");assert_eq!(check["eligible"],json!(["m1"]));
    assert_eq!(ask("What is the finish of Silver Unit?")["decision"],"insufficient-evidence");
    assert_eq!(ask("What is the voltage of Silver Units?")["decision"],"insufficient-evidence");
    put(&h,&l,"m3","Silver Unit | voltage: 24 V.");
    assert_eq!(ask("What is the voltage of Silver Unit?")["decision"],"needs-review");
    h.forget_chat_memory(&c,&l,"m1",1).unwrap();add("m3");
    assert_eq!(ask("What is the voltage of Silver Unit?")["eligible"],json!(["m3"]));
    let small=h.evaluate_evidence(&c,&l,"What is the voltage of Silver Unit?",&unit(),128).unwrap();
    assert!(small["context"]["untrusted_evidence"].as_array().unwrap().is_empty());
    let other=grant(&h,Room::OtherOwner);assert!(h.evaluate_evidence(&c,&l,"voltage",&unit(),4096).is_err());
    assert!(h.evaluate_evidence(&c,&other,"voltage",&unit(),4096).unwrap()["candidate"].as_array().unwrap().is_empty());
}
