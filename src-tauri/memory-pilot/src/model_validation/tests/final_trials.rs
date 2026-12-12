// Evaluation consumes only frozen synthetic catalogs and committed, hash-bound vectors.
fn final_rank(split:&str){
    let root=profile();
    let corpus_file=root.join(format!("source/src-tauri/memory-pilot/evaluation/final/{split}.json"));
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
    let mut out=Vec::new();
    for (i,q) in corpus["queries"].as_array().unwrap().iter().enumerate(){
        let v:Vec<f32>=serde_json::from_value(data["queries"][i].clone()).unwrap();
        let row=h.evaluate_evidence(&c,&l,q["text"].as_str().unwrap(),&v,4096).unwrap();
        for stage in ["candidate","reranked","eligible"]{
            for id in row[stage].as_array().unwrap(){
                assert!(records.iter().any(|r|r["state"]=="active" && r["id"]==*id));
            }
        }
        for stage in ["context","control"]{assert!(row[stage].to_string().len()<=4096);}
        out.push(row);
    }
    store(&format!("final-{split}-ranking.json"),&json!(out));
}
#[test] fn final_development_rank(){final_rank("development")}
#[test] fn final_held_rank(){final_rank("held")}

fn validate_final_model(model:&str){
    let root=profile();
    let cases:Value=serde_json::from_slice(&fs::read(root.join("source/src-tauri/memory-pilot/evaluation/closure/held-generation.json")).unwrap()).unwrap();
    let outputs:Value=serde_json::from_slice(&fs::read(root.join(format!("results/generate-{model}.json"))).unwrap()).unwrap();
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
    store(&format!("{model}-validated.json"),&json!(result));
}

#[test] fn final_validate_qwen3(){validate_final_model("qwen3")}
#[test] fn final_validate_baseline(){validate_final_model("qwen")}
