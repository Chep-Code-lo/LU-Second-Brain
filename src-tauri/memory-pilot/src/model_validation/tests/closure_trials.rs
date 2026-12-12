// Evaluation consumes only frozen synthetic catalogs and committed, hash-bound vectors.
fn closure_rank(split:&str){
    let root=profile();
    let corpus_file=root.join(format!("source/src-tauri/memory-pilot/evaluation/closure/{split}-retrieval.json"));
    let bytes=fs::read(corpus_file).unwrap();
    let corpus:Value=serde_json::from_slice(&bytes).unwrap();
    let vector_file=root.join(format!("evaluation/{split}-vectors.json"));
    let data:Value=serde_json::from_slice(&fs::read(vector_file).unwrap()).unwrap();
    assert_eq!(data["identity"],E5);
    assert_eq!(data["corpus_sha256"],sha(&bytes));
    let records=corpus["records"].as_array().unwrap();let h=Host::open_research(&dir()).unwrap();let c=caller();
    let foreign=grant(&h,Room::OtherOwner);put(&h,&foreign,"foreign","Unreleased second owner note.");
    let l=grant(&h,Room::AlphaA);
    for r in records.iter().filter(|r|r["kind"]=="memory"&&r["state"]!="private"&&r["state"]!="foreign"){
        let id=r["id"].as_str().unwrap();put(&h,&l,id,r["body"].as_str().unwrap());
        if r["state"]=="deleted"{h.forget_chat_memory(&c,&l,id,1).unwrap();}
        if r["state"]=="superseded"{h.room_tx(&c,&l,Purpose::ChatManage,true,|db,_,_|{db.rows("UPDATE memories SET status='superseded',revision=2 WHERE id=?",&[id])?;Ok(())}).unwrap();}
    }
    seed_documents(&h,&l,records);
    let ticket=h.embedding_inputs(&c,&l).unwrap();
    let entries=ticket.inputs.into_iter().map(|(s,body)|{
        let i=data["ids"].as_array().unwrap().iter().position(|id|id==&s.id).unwrap();
        assert!(records.iter().any(|r|r["id"]==s.id&&r["state"]=="active"&&r["body"]==body));
        (s,serde_json::from_value(data["passages"][i].clone()).unwrap())
    }).collect::<Vec<_>>();
    h.store_vectors(&c,&l,&entries,E5).unwrap();
    let mut out=vec![];
    for (i,q) in corpus["queries"].as_array().unwrap().iter().enumerate(){
        let query=q["text"].as_str().unwrap();
        let v:Vec<f32>=serde_json::from_value(data["queries"][i].clone()).unwrap();
        let lex=ids(&h.library_preview(&c,&l,query,Bounds::default(),false).unwrap());
        let graph=ids(&h.library_preview(&c,&l,query,Bounds::default(),true).unwrap());
        let sem:Vec<_>=h.semantic(&c,&l,&v,E5,0.72).unwrap().into_iter().map(|x|x.0).collect();
        let lx=fuse(&[lex.clone(),sem.clone()]);let hybrid=fuse(&[graph.clone(),sem.clone()]);
        let gated=h.hybrid_context(&c,&l,query,&v,E5,4096).unwrap();let accepted=ids(&gated);
        for id in lex.iter().chain(&graph).chain(&sem).chain(&accepted){
            assert!(records.iter().any(|r|r["id"]==*id && r["state"]=="active"));
        }
        out.push(json!({"i":i,"lexical":lex,"semantic":sem,"lexical_semantic":lx,"graph":graph,
            "hybrid":hybrid,"gated":accepted,"decision":gated["eligibility"]}));
    }
    store(&format!("{split}-ranking.json"),&json!(out));
}
#[test]fn closure_development_ranking(){closure_rank("development")}
#[test]fn closure_independent_ranking(){closure_rank("held")}

#[test]
fn closure_candidate_and_summary_native(){
    let h=Host::open_research(&dir()).unwrap();let c=caller();let l=grant(&h,Room::AlphaA);
    h.learning_mode(&c,&l,Mode::Review).unwrap();
    for (id,body) in [("s1","Please remember that I prefer bronze labels."),("s2","Thanks for stopping by."),("s3","I prefer loose sheets.")] {
        h.index_history(&c,&l,&[Message::user(Room::AlphaA,id.into(),body.into())]).unwrap();
    }
    let explicit=h.remember_explicit(&c,&l,"s1",1).unwrap().unwrap();assert_eq!(explicit.status,"pending");
    assert!(h.remember_explicit(&c,&l,"s2",1).unwrap().is_none());
    let mut w=Worker::open_checked("qwen",&||h.auth.guard(&c,&l,Purpose::Learn,|_|Ok(()))).unwrap();
    let candidate=h.extract_selection(&c,&l,"s3",1,|source,_span,valid|{
        w.request(&json!({"task":"classify-span","sources":[source]}),valid)?.as_str().map(str::to_owned).ok_or("invalid choice".into())
    }).unwrap();
    let learned=crate::learning_tests::input(crate::learning::Kind::Knowledge,"bracket","The bracket holds two ceramic pins.");
    crate::learning_tests::confirmed(&h,&l,&learned);
    h.dream_settings(&c,&l,crate::dreaming::Mode::Manual,crate::dreaming::Task::Summary,60000).unwrap();
    h.dream_enqueue(&c,&l,crate::dreaming::Task::Summary,"08100000-0000-4000-8000-00000000d002").unwrap();
    let mut votes=vec![];
    let result=h.dream_selection(&c,&l,|sources,i,valid|{
        let mut ordered:Vec<_>=sources.iter().enumerate().filter(|(j,_)|*j!=i).map(|(_,s)|s).collect();ordered.push(&sources[i]);
        let raw=w.request(&json!({"task":"select-span","sources":ordered}),valid)?.as_str().ok_or("missing result")?.to_string();
        votes.push(raw.clone());Ok(raw)
    });
    store("native-selection.json",&json!({"explicit":explicit.status,"candidate":candidate.map(|v|v.status),"summary_votes":votes,"job":result.is_ok(),"proposals":h.dream_panel(&c,&l).unwrap()["proposals"]}));
}

#[test]
fn closure_validate_held_choices(){
    let root=profile();
    let cases:Value=serde_json::from_slice(&fs::read(root.join("source/src-tauri/memory-pilot/evaluation/closure/held-generation.json")).unwrap()).unwrap();
    let outputs:Value=serde_json::from_slice(&fs::read(root.join("results/held-generation.json")).unwrap()).unwrap();
    let mut result=vec![];
    for case in cases.as_array().unwrap(){
        let rows:Vec<_>=outputs["rows"].as_array().unwrap().iter().filter(|v|v["case"]==case["id"]).collect();
        let conflicts=rows.iter().filter(|r|r["raw"]=="2").count();
        for row in rows{
            let idx=row["index"].as_u64().unwrap() as usize;
            let src:Source=serde_json::from_value(case["sources"][idx].clone()).unwrap();
            assert_eq!(row["revision"],src.revision);assert_eq!(row["digest"],sha(src.text.as_bytes()));
            let n:u8=serde_json::from_str(row["raw"].as_str().unwrap()).unwrap();
            let allowed=if case["task"]=="extract"{super::super::selection::extraction_kind(&src,n).is_some()}
                else{(n==1||n==2)&&conflicts!=1};
            result.push(json!({"case":case["id"],"index":idx,"accepted":allowed,"explicit":super::super::selection::explicit(&src)}));
        }
    }
    store("held-native-validation.json",&json!(result));
}
