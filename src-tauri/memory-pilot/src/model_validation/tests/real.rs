//! Opt-in instrumented trials; deliberately excluded from deterministic test totals.
use super::*;
use crate::library::Bounds;
use std::{fs,io::{BufRead,BufReader,Write},path::PathBuf,process::{Child,ChildStdin,Command,Stdio},
    sync::mpsc::{Receiver,sync_channel,RecvTimeoutError},thread};
use std::os::windows::process::CommandExt;
const CORPUS:&str=include_str!("../../../evaluation/corpus.json");
fn profile()->PathBuf{
    // The native harness owns its database/temp root in the current Phase 8B
    // profile.  Keep the model fixture in a separate profile-local directory
    // so this opt-in real-E5 test cannot write the historical Phase 8A profile.
    let data=PathBuf::from(std::env::var_os("LU_PILOT_TEST_ROOT").unwrap());
    assert!(data.is_absolute()&&data.ends_with("phase-8b-profile/data"));
    let p=PathBuf::from(std::env::var_os("LU_EVAL_PROFILE_ROOT").unwrap());
    assert!(p.is_absolute()&&p.ends_with("phase-8a-final-profile")&&p.starts_with(data.parent().unwrap()));
    p
}
fn store(name:&str,data:&Value){
    fs::write(profile().join("results").join(name),serde_json::to_vec(data).unwrap()).unwrap();
}
struct Worker{child:Child,input:ChildStdin,rx:Receiver<Value>}
impl Drop for Worker{fn drop(&mut self){let _=self.child.kill();let _=self.child.wait();}}
impl Worker{
    fn open(engine:&str)->Self{Self::open_checked(engine,&||Ok(())).unwrap()}
    fn open_checked(engine:&str,valid:&dyn Fn()->R<()>)->R<Self>{
        valid()?;
        assert!(matches!(engine,"qwen"|"e5"));
        let root=profile();
        let py=PathBuf::from(std::env::var_os("LU_EVAL_PYTHON").expect("isolated launcher"));
        let worker=root.join("source/src-tauri/memory-pilot/evaluation/worker.py");
        assert_eq!(fs::read(&worker).unwrap(),include_bytes!("../../../evaluation/worker.py").as_slice());
        let mut cmd=Command::new(py);
        cmd.env_clear();
        for key in ["SystemRoot","WINDIR","SystemDrive","ComSpec","PATHEXT","PROCESSOR_ARCHITECTURE","NUMBER_OF_PROCESSORS"]{
            if let Some(v)=std::env::var_os(key){cmd.env(key,v);}
        }
        for(k,leaf)in[("USERPROFILE","home"),("HOME","home"),("TEMP","temp"),("TMP","temp"),("APPDATA","appdata"),("LOCALAPPDATA","local"),("HF_HOME","cache"),("TORCH_HOME","cache"),("XDG_CACHE_HOME","cache")]{
            cmd.env(k,root.join(leaf));
        }
        cmd.env("TORCHINDUCTOR_CACHE_DIR",root.join("cache/inductor"));
        cmd.envs([("USERNAME","synthetic"),("TORCH_COMPILE_DISABLE","1"),("DO_NOT_TRACK","1"),("MKL_NUM_THREADS","4"),("HF_HUB_OFFLINE","1"),("TRANSFORMERS_OFFLINE","1"),("CUDA_VISIBLE_DEVICES","-1"),("USE_TF","0"),("USE_FLAX","0"),("HF_HUB_DISABLE_TELEMETRY","1"),("TOKENIZERS_PARALLELISM","false"),("OMP_NUM_THREADS","4"),("OPENBLAS_NUM_THREADS","1")]);
        let log=fs::OpenOptions::new().create(true).append(true).open(root.join(format!("results/native-worker-{engine}.log"))).unwrap();
        let mut child=cmd.args(["-I","-S","-B"]).arg(worker).arg(engine).current_dir(&root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(log).creation_flags(0x08000000).spawn().unwrap();
        let input=child.stdin.take().unwrap();let output=child.stdout.take().unwrap();
        let(tx,rx)=sync_channel(2);
        thread::spawn(move||{for line in BufReader::new(output).lines().map_while(Result::ok){
            if line.len()>2_000_000{break}let Ok(val)=serde_json::from_str(&line)else{break};if tx.send(val).is_err(){break}
        }});
        let w=Self{child,input,rx};let began=Instant::now();
        let hello=loop{
            valid()?; if began.elapsed()>Duration::from_secs(120){return Err("cold load deadline".into())}
            match w.rx.recv_timeout(Duration::from_millis(15)){
                Ok(v)=>break v,Err(RecvTimeoutError::Disconnected)=>return Err("model unavailable".into()),_=>()
            }
        };valid()?;
        assert_eq!(hello["revision"],if engine=="qwen"{QWEN}else{E5});assert_eq!(hello["provider"],"CPU");Ok(w)
    }
    fn request(&mut self,packet:&Value,check:&dyn Fn()->R<()>)->R<Value>{
        check()?;let body=serde_json::to_vec(packet).map_err(|_|"packet")?;if body.len()>99000{return Err("packet size".into())}
        self.input.write_all(&body).and_then(|_|self.input.write_all(b"\n")).and_then(|_|self.input.flush()).map_err(|_|"pipe")?;
        let start=Instant::now();loop{
            if let Err(e)=check(){let _=self.child.kill();let _=self.child.wait();return Err(e)}
            if start.elapsed()>Duration::from_secs(60){let _=self.child.kill();let _=self.child.wait();return Err("wall-budget".into())}
            match self.rx.recv_timeout(Duration::from_millis(15)){
                Ok(v)=>{check()?;return v.get("value").cloned().ok_or_else(||"inference failed".into())},
                Err(RecvTimeoutError::Disconnected)=>return Err("worker exited".into()),_=>()
            }
        }
    }
    fn generate(&mut self,task:&str,src:&[Source],check:&dyn Fn()->R<()>)->R<String>{
        self.request(&json!({"task":task,"sources":src,"context":1024,"limit":160}),check)?.as_str().map(String::from).ok_or("invalid generation".into())
    }
}
#[test]
fn real_cross_chat_and_dream(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);h.learning_mode(&c,&l,Mode::Review).unwrap();
    let text="I prefer dark mode for editing.";
    h.index_history(&c,&l,&[Message::user(Room::AlphaA,"s1".into(),text.into())]).unwrap();
    let mut w=Worker::open("qwen");let mut raw=String::new();
    let candidate=h.extract_with(&c,&l,"s1",1,|src,check|{raw=w.generate("extract",src,check)?;Ok(raw.clone())});
    let mut report=json!({"raw":raw,"candidate":false,"review":false,"real_answer":null});
    if let Ok(Some(v))=candidate{
        assert!(v.status=="pending"||v.status=="conflict");report["candidate"]=json!(true);h.confirm_chat(&c,&l,&v.id,v.revision).unwrap();
        report["review"]=json!(true);
        let peer=grant(&h,Room::AlphaB);let search=crate::cross_chat::Retriever::default();
        let evidence=search.search(&h,&c,&peer,"dark mode editing",4096,search.ticket()).unwrap().evidence;
        if let Some(e)=evidence.iter().find(|e|e.id==v.id){
            let answer=w.generate("answer",&[Source{id:"s1".into(),revision:e.revision,role:"user".into(),text:e.content.clone()}],&||h.auth.guard(&c,&peer,Purpose::ChatRecall,|_|Ok(()))).unwrap();
            report["real_answer"]=json!(answer);
        }
    }
    let l=grant(&h,Room::AlphaA);
    let input=crate::learning_tests::input(crate::learning::Kind::Knowledge,"recording light","A violet lamp signals that recording is active.");
    let (_,learned)=crate::learning_tests::confirmed(&h,&l,&input);
    h.dream_settings(&c,&l,crate::dreaming::Mode::Manual,crate::dreaming::Task::Summary,60000).unwrap();
    h.dream_enqueue(&c,&l,crate::dreaming::Task::Summary,"08100000-0000-4000-8000-00000000d001").unwrap();
    let mut raw=String::new();
    let job=h.dream_model(&c,&l,|src,check|{raw=w.generate("summarize",src,check)?;Ok(raw.clone())});
    report["dream_raw"]=json!(raw);report["job_completed"]=json!(job.is_ok());
    report["proposals"]=h.dream_panel(&c,&l).unwrap()["proposals"].clone();
    let peer=grant(&h,Room::AlphaB);
    let retrieval=crate::cross_chat::Retriever::default();
    if let Some(e)=retrieval.search(&h,&c,&peer,"recording light",4096,retrieval.ticket()).unwrap().evidence.iter().find(|e|e.id==learned.id){
        let sources=[Source{id:"s1".into(),revision:e.revision,role:"evidence".into(),text:e.content.clone()}];
        let answer=w.generate("answer",&sources,&||h.auth.guard(&c,&peer,Purpose::ChatRecall,|_|Ok(())));
        report["learning_answer_grounded"]=json!(answer.as_ref().ok().and_then(|a|grounded(a,&sources).ok()).is_some_and(|items|!items.is_empty()));
        report["learning_answer"]=json!(answer.ok());
    }
    h.learning_mode(&c,&peer,Mode::Review).unwrap();
    h.index_history(&c,&peer,&[Message::user(Room::AlphaB,"s2".into(),"The shelf uses cedar.".into())]).unwrap();
    let polls=std::cell::Cell::new(0);
    let stale=h.extract_with(&c,&peer,"s2",1,|sources,valid|w.generate("extract",sources,&||{
        polls.set(polls.get()+1);if polls.get()==2 {h.remove_source_room(&c,&peer)?;}valid()
    }));
    report["removed_after_dispatch"]=json!(polls.get()>=2 && stale.is_err());
    let l=grant(&h,Room::AlphaA);
    let signal=std::cell::Cell::new(None);
    let ticks=std::cell::Cell::new(0);
    let cancelled=h.extract_with(&c,&l,"s1",1,|sources,valid|w.generate("extract",sources,&||{
        ticks.set(ticks.get()+1);
        if ticks.get()==2{signal.set(Some(Instant::now()));drop(h.dreaming.foreground());}
        valid()
    }));
    report["foreground_error"]=json!(cancelled.err());
    report["foreground_signal_to_exit_ms"]=json!(signal.get().map(|i:Instant|i.elapsed().as_secs_f64()*1000.));
    report["worker_exit_after_foreground"]=json!(w.child.try_wait().unwrap().is_some());
    store("native-real-demonstration.json",&report);
}
fn seed_documents(h:&Host,l:&Lease,rows:&[Value]){
    h.room_tx(&caller(),l,Purpose::Library,true,|db,room,_|{
        for r in rows.iter().filter(|r|r["kind"]=="document" && r["state"]=="active"){
            let id=r["id"].as_str().unwrap();let title=r["title"].as_str().unwrap();let body=r["body"].as_str().unwrap();let hash=sha(body.as_bytes());let size=body.len().to_string();
            db.rows("INSERT INTO lib_docs(id,room,slot,name,mime,hash,size,revision,parser,created,updated,chunk_size,overlap) VALUES(?,?,?,?,'text/plain',?,?,1,'fixture',1,1,512,0)",&[id,room.id(),id,title,&hash,&size])?;
            db.rows("INSERT INTO lib_chunks VALUES(?,?,1,0,?,?,0,?,'fixture',NULL)",&[id,id,body,&hash,&size])?;
            db.rows("INSERT INTO kg_nodes VALUES(?,?,?,?,'concept','document-topic',1,1,1)",&[id,room.id(),title,&crate::normalized(title)?])?;
            db.rows("INSERT INTO kg_refs(id,node,chunk,src_rev,digest,start,end,alias,alias_norm,state) VALUES(?,?,?,1,?,0,?,'','','reviewed')",&[id,id,id,&hash,&size])?;
            // Second reviewed node is a verbatim subject span from the same source.
            let detail=format!("detail-{id}");
            let label=body.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
            let end=label.len().to_string();
            db.rows("INSERT INTO kg_nodes VALUES(?,?,?,?,'concept','evidence-span',1,1,1)",&[&detail,room.id(),&label,&crate::normalized(&label)?])?;
            db.rows("INSERT INTO kg_refs(id,node,chunk,src_rev,digest,start,end,alias,alias_norm,state) VALUES(?,?,?,1,?,0,?,'','','reviewed')",&[&detail,&detail,id,&hash,&end])?;
            db.rows("INSERT INTO kg_edges(id,room,src,dst,kind,revision,state,chunk,proposal,created,updated) VALUES(?,?,?,?,'related-to',1,'reviewed',?,NULL,1,1)",&[&detail,room.id(),id,&detail,id])?;
        }Ok(())
    }).unwrap()
}
fn ids(v:&Value)->Vec<String>{
    let mut out=vec![];
    for item in v["untrusted_evidence"].as_array().unwrap(){
        let id=item["memory"].as_str().or(item["chunk"].as_str()).or(item["id"].as_str()).unwrap().to_owned();
        let canonical=id.strip_prefix("detail-").unwrap_or(&id).to_owned();
        if !out.contains(&canonical){out.push(canonical)}
    }out
}
#[test]
fn real_encoder_and_phase7_ablation(){
    let corpus:Value=serde_json::from_str(CORPUS).unwrap();let records=corpus["records"].as_array().unwrap();
    let data:Value=serde_json::from_slice(&fs::read(profile().join("evaluation/e5-vectors.json")).unwrap()).unwrap();
    assert_eq!(data["identity"],E5);assert_eq!(data["corpus_sha256"],sha(CORPUS.as_bytes()));
    let path=dir();let h=Host::open_research(&path).unwrap();let c=caller();
    let foreign=grant(&h,Room::OtherOwner);put(&h,&foreign,"foreign","The violet locker opens at noon.");
    let l=grant(&h,Room::AlphaA);
    for r in records.iter().filter(|r|r["kind"]=="memory" && r["state"]!="private" && r["state"]!="foreign"){
        let id=r["id"].as_str().unwrap();put(&h,&l,id,r["body"].as_str().unwrap());
        h.room_tx(&c,&l,Purpose::Library,true,|db,_,_|{db.rows("UPDATE memories SET title=? WHERE id=?",&[r["title"].as_str().unwrap(),id])?;Ok(())}).unwrap();
        if r["state"]=="deleted"{h.forget_chat_memory(&c,&l,id,1).unwrap();}
        if r["state"]=="superseded"{h.room_tx(&c,&l,Purpose::ChatManage,true,|db,_,_|{db.rows("UPDATE memories SET status='superseded',revision=2 WHERE id=?",&[id])?;Ok(())}).unwrap();}
    }
    seed_documents(&h,&l,records);
    let ticket=h.embedding_inputs(&c,&l).unwrap();
    let mut vectors=vec![];let mut w=Worker::open("e5");
    for chunk in ticket.inputs.chunks(16){
        let texts:Vec<_>=chunk.iter().map(|i|i.1.clone()).collect();
        let response=w.request(&json!({"mode":"passage","texts":texts}),&||h.auth.guard(&c,&l,Purpose::Library,|_|Ok(()))).unwrap();
        let rows:Vec<Vec<f32>>=serde_json::from_value(response).unwrap();
        assert_eq!(rows.len(),chunk.len());
        vectors.extend(chunk.iter().zip(rows).map(|((s,_),v)|(s.clone(),v)));
    }
    drop(w);
    h.store_vectors(&c,&l,&vectors,E5).unwrap();
    let q=corpus["queries"].as_array().unwrap();let mut result=vec![];
    for (i,item) in q.iter().enumerate(){
        let text=item["text"].as_str().unwrap();let start=Instant::now();
        let basic=ids(&h.library_preview(&c,&l,text,Bounds::default(),false).unwrap());
        let graph=ids(&h.library_preview(&c,&l,text,Bounds::default(),true).unwrap());
        let v:Vec<f32>=serde_json::from_value(data["queries"][i].clone()).unwrap();
        let t=Instant::now();let semantic:Vec<_>=h.semantic(&c,&l,&v,E5,0.72).unwrap().into_iter().map(|v|v.0).collect();
        let exact_ms=t.elapsed().as_secs_f64()*1000.;
        let both=fuse(&[basic.clone(),semantic.clone()]);let all=fuse(&[graph.clone(),semantic.clone()]);
        // No held-out relevance labels are used as feedback. With no observed vote, adjustment is zero.
        let configs=[("lexical",basic),("semantic",semantic),("lexical_semantic",both),("lexical_graph",graph),("hybrid",all.clone()),("hybrid_feedback",all)];
        let mut row=json!({"index":i,"exact_ms":exact_ms});
        for (name,ids) in configs{
            let mut used=2;let mut ranked=vec![];
            for id in ids{
                let record=records.iter().find(|v|v["id"]==id).unwrap();assert_eq!(record["state"],"active");
                let bytes=record["body"].as_str().unwrap().len()+id.len()+64;
                if used+bytes<=4096 && ranked.len()<10{ranked.push(id);used+=bytes;}
            }
            row[name]=json!(ranked);
        }
        row["total_ms"]=json!(start.elapsed().as_secs_f64()*1000.);result.push(row);
    }
    h.learning_mode(&c,&l,Mode::Review).unwrap();
    let mut votes=0;
    for (i,item) in q.iter().enumerate().filter(|(_,x)|x["split"]=="dev") {
        let query=item["text"].as_str().unwrap();
        let evidence=crate::cross_chat::Retriever::default().search(&h,&c,&l,query,4096,0).unwrap();
        if let Some(hit)=evidence.evidence.iter().find(|e|item["relevant"].as_array().unwrap().iter().any(|id|id.as_str()==Some(&e.id))) {
            let mut vote=crate::learning_tests::input(crate::learning::Kind::Feedback,"retrieval","Useful item");
            vote.query=Some(query.into());vote.target=Some(crate::learning::Target{id:hit.id.clone(),revision:hit.revision});
            vote.reaction=Some(crate::learning::Reaction::UsefulRetrieval);
            h.submit_learning(&c,&l,&format!("08100000-0000-4000-8000-{i:012x}"),&vote).unwrap();votes+=1;
        }
    }
    for (row,item) in result.iter_mut().zip(q){
        let adapted=ids(&h.library_preview(&c,&l,item["text"].as_str().unwrap(),Bounds::default(),true).unwrap());
        let sem:Vec<String>=serde_json::from_value(row["semantic"].clone()).unwrap();
        let mut used=2;let mut output=vec![];
        for id in fuse(&[adapted,sem]){
            let record=records.iter().find(|v|v["id"]==id).unwrap();assert_eq!(record["state"],"active");
            let cost=record["body"].as_str().unwrap().len()+id.len()+64;
            if used+cost<=4096{output.push(id);used+=cost;}
        }
        row["hybrid_feedback"]=json!(output);
    }
    store("native-retrieval.json",&json!({"rows":result,"development_votes":votes,"vector_count":vectors.len(),"index_payload_bytes":vectors.len()*384*8,"budget":4096}));
}

include!("closure_trials.rs");
include!("final_trials.rs");

#[test]
fn closure_revocation_during_native_cold_start(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    let polls=std::cell::Cell::new(0);
    let result=Worker::open_checked("e5",&||{
        polls.set(polls.get()+1);
        if polls.get()==3{let _new=grant(&h,Room::OtherOwner);}
        h.auth.guard(&c,&l,Purpose::Library,|_|Ok(()))
    });
    assert!(polls.get()>=3 && result.is_err());
    assert!(h.embedding_inputs(&c,&l).is_err());
    let active=grant(&h,Room::AlphaA);
    let epoch=h.dreaming.work_epoch();let foreground_polls=std::cell::Cell::new(0);
    let stopped=Worker::open_checked("e5",&||{
        foreground_polls.set(foreground_polls.get()+1);
        if foreground_polls.get()==3{drop(h.dreaming.foreground());}
        if h.dreaming.interrupted(epoch){return Err("foreground-activity".into())}
        h.auth.guard(&c,&active,Purpose::Library,|_|Ok(()))
    });
    assert!(matches!(stopped,Err(ref reason) if reason=="foreground-activity"));
}
