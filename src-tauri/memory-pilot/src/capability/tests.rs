use super::*;
use crate::{tests::{caller,dir,binding,project,issue}, Entry, context::{Transcript,MockDestination},
    cross_chat::{Room,WriteKind,Message,Retriever,Model}, learning::Mode};

fn grant(h:&Host)->crate::Lease {
    let c=caller();
    let ticket=h.begin_room(&c,Room::AlphaA).unwrap();
    // Even an otherwise fully authorized research grant cannot override product policy.
    h.finish_room_library(ticket,c.clone(),Room::AlphaA,true,true,true,true,
        ||Ok(true),||Ok(c)).unwrap()
}
fn note()->Entry { Entry { id:"manual".into(),title:"Manual decision".into(),
    content:"Use the blue theme".into(),kind:"user-fact".into(),evidence:"manual/user".into(),
    tags:vec![],keywords:vec![],confidence:0.0,pinned:false,sensitive:false } }

#[test]
fn default_native_host_manual_crud_review_search_and_revoke() {
    let h=Host::open(&dir()).unwrap();let c=caller();
    assert_eq!(h.product_profile(),Profile::ManualFirstC);
    let l=issue(&h,binding("device/manual",project("manual")));
    h.create(&c,&l,&note()).unwrap();
    // Pending records do not appear in recall until an explicit review.
    assert!(h.search(&c,&l,"blue",8).unwrap().is_empty());
    h.review(&c,&l,"manual",1,"manual/review","verified",None).unwrap();
    assert_eq!(h.search(&c,&l,"blue",8).unwrap().len(),1);
    h.auth.revoke();
    assert!(h.get(&c,&l,"manual").is_err());
}
#[test]
fn native_boundary_denies_automatic_extraction_and_callbacks_even_with_valid_grant() {
    let h=Host::open(&dir()).unwrap();let c=caller();let l=grant(&h);
    h.learning_mode(&c,&l,Mode::Manual).unwrap();
    h.index_history(&c,&l,&[Message::user(Room::AlphaA,"turn".into(),
        "preference | palette | Use the blue theme".into())]).unwrap();
    assert!(h.extract_with(&c,&l,"turn",1,|_,_|panic!("forbidden model callback")).is_err());
    assert!(h.dream_model(&c,&l,|_,_|panic!("forbidden Dreaming callback")).is_err());
    assert!(h.extract_chat(&c,&l,"turn",1,WriteKind::Automatic).is_err());
    assert!(h.learn_indexed(&c,&l,"turn",1).is_err());
    assert!(h.learning_mode(&c,&l,Mode::Passive).is_err());
    assert!(h.pending_chat(&c,&l).unwrap().is_empty());
    let explicit=h.extract_chat(&c,&l,"turn",1,WriteKind::Explicit).unwrap().unwrap();
    assert_eq!(explicit.status,"pending");
    h.confirm_chat(&c,&l,&explicit.id,explicit.revision).unwrap();
}
#[test]
fn native_boundary_denies_context_and_transport_but_allows_explicit_scoped_search() {
    let h=Host::open(&dir()).unwrap();let c=caller();let l=grant(&h);
    let mut t=Transcript::default();
    assert!(t.dispatch(&h,&c,&l,MockDestination::Local,"hello",1000,
        |_|panic!("forbidden protected transport")).is_err());
    let r=Retriever::default();
    assert!(r.preview(&h,&c,&l,"hello",Model::LocalA,1000,r.ticket()).is_err());
    assert!(r.search(&h,&c,&l,"hello",1000,r.ticket()).is_ok());
    let availability=h.capability_availability();
    for cap in [Capability::AutomaticContextInjection,Capability::AutomaticExtraction,
        Capability::ModelDreaming,Capability::AutonomousPublication,Capability::BackgroundInference,
        Capability::RemoteEnrichment,Capability::CloudSync,Capability::LearnedExecution,
        Capability::EncryptedBackupRestore] {
        assert!(!availability.iter().find(|s|s.capability==cap).unwrap().policy_allowed);
        assert!(h.require_capability(cap).is_err());
    }
    let semantic=availability.iter().find(|s|s.capability==Capability::SemanticSearch).unwrap();
    assert!(semantic.policy_allowed && !semantic.backend_ready);
    assert!(semantic.reason.contains("lexical"));
}

#[cfg(feature="mock-ipc")]
#[test]
fn tauri_manual_policy_denies_direct_commands_with_valid_native_grants() {
    use tauri::{test::*, WebviewWindowBuilder, ipc::{CallbackFn,InvokeBody}, webview::InvokeRequest};
    use serde_json::{json,Value};
    let h=Host::open(&dir()).unwrap();let c=caller();
    let l=issue(&h,binding("device/manual-ipc",project("manual-ipc")));
    let mut context=mock_context(noop_assets());context.config_mut().identifier=crate::APP.into();
    let app=crate::ipc::attach(mock_builder(),h).build(context).unwrap();
    let window=WebviewWindowBuilder::new(&app,crate::WINDOW,
        tauri::WebviewUrl::External("http://tauri.localhost".parse().unwrap())).build().unwrap();
    let call=|cmd:&str,args:Value| get_ipc_response(&window,InvokeRequest {
        cmd:cmd.into(),callback:CallbackFn(0),error:CallbackFn(1),url:"http://tauri.localhost".parse().unwrap(),
        body:InvokeBody::Json(args),headers:Default::default(),invoke_key:INVOKE_KEY.into(),
    }).map(|v|v.deserialize::<Value>().unwrap());
    assert_eq!(call("memory_create",json!({"lease":l,"entry":note()})).unwrap(),"manual");
    assert!(call("memory_preview",json!({"lease":l,"destination":"local","message":"blue"})).is_err());
    assert!(call("memory_preview",json!({"lease":l,"destination":"remote","message":"blue"})).is_err());
    assert!(call("memory_capabilities",json!({})).unwrap().as_array().unwrap().iter()
        .any(|v|v["capability"]=="automatic-extraction" && v["policyAllowed"]==false));
    call("memory_lock",json!({})).unwrap();
    assert!(call("memory_get",json!({"lease":l,"id":"manual"})).is_err());
    let _=c;
}
