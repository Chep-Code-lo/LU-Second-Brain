//! Same-machine storage comparison of the current dashboard SQL inside actual
//! authorized owner/scope Host transactions. Not production Room/UI acceptance.
use super::*;
use crate::{authority::Binding,Entry,Scope,sha};
use std::{collections::BTreeMap,path::Path,time::{Duration,Instant}};
fn size(p:&Path)->u64{std::fs::read_dir(p).unwrap().map(|e|{let p=e.unwrap().path();if p.is_dir(){size(&p)}else{std::fs::metadata(p).unwrap().len()}}).sum()}
fn stats(mut v:Vec<f64>)->Value{v.sort_by(f64::total_cmp);let n=v.len();json!({"samples":n,"p50_ms":v[n.div_ceil(2)-1],"p95_ms":v[(95*n).div_ceil(100)-1]})}
fn label(i:usize)->String{format!("Atlas{i:06}")}
fn seed(db:&Db,room:&str,n:usize)->R<()>{
    db.rows("INSERT INTO chat_rooms(id) VALUES(?)",&[room])?;
    let mut mem=db.prepare("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint) VALUES(?,1,'semantic',?,?,'[]','[]',0,0,0,'verified',1,?,?)")?;
    let mut docs=db.prepare("INSERT INTO lib_docs(id,room,slot,name,mime,hash,size,revision,parser,created,updated,chunk_size,overlap) VALUES(?,?,?,?,'text/plain',?,?,1,'benchmark/1',1,1,512,0)")?;
    let mut chunks=db.prepare("INSERT INTO lib_chunks VALUES(?,?,1,?,?,?,0,?,'fixture',NULL)")?;
    let mut nodes=db.prepare("INSERT INTO kg_nodes VALUES(?,?,?,?,'concept','synthetic',1,1,1)")?;
    let mut refs=db.prepare("INSERT INTO kg_refs(id,node,chunk,src_rev,digest,start,end,alias,alias_norm,state) VALUES(?,?,?,1,?,0,?,'','','reviewed')")?;
    for group in (0..n).step_by(100){
        let doc=format!("bundle{group}");let mut parts=vec![];
        for i in group..(group+100).min(n){let name=label(i);let mut body=format!("{name}\n{}\n",if i%2==0{"Tài liệu tổng hợp"}else{"Synthetic notes"});for k in 1..=3{body.push_str(&format!("edge | {name} | RELATED_TO | {}\n",label((i+k)%n)))}parts.push(body);}
        let all=parts.concat();docs.run(&[&doc,room,&doc,&doc,&sha(all.as_bytes()),&all.len().to_string()])?;
        let mut offset=0;
        for (k,body) in parts.iter().enumerate(){let i=group+k;let id=i.to_string();let name=label(i);let digest=sha(body.as_bytes());
            chunks.run(&[&id,&doc,&k.to_string(),body,&digest,&body.len().to_string()])?;
            db.rows("UPDATE lib_chunks SET start=?,end=? WHERE id=?",&[&offset.to_string(),&(offset+body.len()).to_string(),&id])?;
            nodes.run(&[&id,room,&name,&name.to_ascii_lowercase()])?;refs.run(&[&id,&id,&id,&digest,&(offset+name.len()).to_string()])?;db.rows("UPDATE kg_refs SET start=? WHERE id=?",&[&offset.to_string(),&id])?;
            let mid=format!("memory-{i}");mem.run(&[&mid,&format!("Atlas {i}"),"Ghi chú tổng hợp",&i.to_string(),&mid])?;offset+=body.len();
        }
    }
    let mut edges=db.prepare("INSERT INTO kg_edges VALUES(?,?,?,?,'RELATED_TO',1,'reviewed',?,NULL,1,1)")?;
    for i in 0..n{let id=i.to_string();for k in 1..=3{edges.run(&[&format!("{i}-{k}"),room,&id,&((i+k)%n).to_string(),&id])?;}}Ok(())
}
#[test]
fn encrypted_dashboard_storage_comparison(){
    let mut results=vec![];let artifact=crate::tests::artifacts().join("encryption-dashboard-comparison.json");assert!(!artifact.exists(),"preserve earlier benchmark");
    for n in [1000,10000,100000]{
        let own=format!("local-profile/{}",uuid::Uuid::new_v4());let room=uuid::Uuid::new_v4().to_string();let mut expected=None;
        for encrypted in [false,true]{
            let root=crate::tests::dir();let host=if encrypted{Host::open_encrypted_candidate(&root,&own).unwrap()}else{Host::open(&root).unwrap()};let c=crate::tests::caller();
            let b=Binding{owner:own.clone(),scope:Scope{kind:"project".into(),project:Some(room.clone()),persona:None,room:None},private:false,purposes:vec![Purpose::Read,Purpose::Write,Purpose::Delete,Purpose::Library,Purpose::Learn]};
            let l=host.auth.approve(host.auth.ticket().unwrap(),c.clone(),b.clone(),Duration::from_secs(900)).unwrap();
            let boot=Entry{id:"bootstrap".into(),title:"Synthetic bootstrap".into(),content:"Synthetic fixture initialization".into(),evidence:"synthetic:benchmark".into(),kind:"semantic".into(),tags:vec![],keywords:vec![],confidence:0.0,pinned:false,sensitive:false};host.create(&c,&l,&boot).unwrap();
            let start=Instant::now();host.transaction(&c,&l,Purpose::Library,true,|db,_|{crate::repository::erase(db,"bootstrap")?;seed(db,&room,n)}).unwrap();let seed_ms=start.elapsed().as_secs_f64()*1000.;
            let mut times:BTreeMap<&str,Vec<f64>>=BTreeMap::new();let mut digest=String::new();
            for i in 0..12{let t=Instant::now();let first=host.transaction(&c,&l,Purpose::Read,false,|db,_|db.rows(&format!("{MEMORY_FIELDS}{MEMORY} ORDER BY m.updated DESC,m.id LIMIT 21"),&[&room])).unwrap();times.entry("first_page_sql").or_default().push(t.elapsed().as_secs_f64()*1000.);
                if i<5{let t=Instant::now();let counts=host.transaction(&c,&l,Purpose::Read,false,|db,_|{let total=count(db,"SELECT count(*) FROM memories WHERE sensitive=0 AND status IN('active','verified')",&[])?;Ok((total,library_counts(db,&room)?))}).unwrap();assert_eq!(counts,(n as u64,[(n/100)as u64,n as u64,(3*n)as u64]));times.entry("overview_core_sql").or_default().push(t.elapsed().as_secs_f64()*1000.);
                    let t=Instant::now();let feed=host.transaction(&c,&l,Purpose::Read,false,|db,_|db.rows(&feed_sql(&feed_queries(Feed::Activity,&b,5)),&[&room,"","0","21"])).unwrap();times.entry("timeline_sql").or_default().push(t.elapsed().as_secs_f64()*1000.);digest=sha(json!([first,counts,feed]).to_string().as_bytes());}
            }
            if let Some(ref want)=expected{assert_eq!(&digest,want)}else{expected=Some(digest.clone())}
            let times:BTreeMap<_,_>=times.into_iter().map(|(k,v)|(k,stats(v))).collect();results.push(json!({"records":n,"nodes":n,"edges":3*n,"encrypted":encrypted,"bytes":size(&root),"peak_process_mib_cumulative":crate::bench::peak_mib(),"seed_ms":seed_ms,"output_digest":digest,"times":times}));
            std::fs::write(&artifact,serde_json::to_vec_pretty(&json!({"scope":"same current SQLCipher3.54.1 binary, plaintext synthetic control vs keyed native Host; owner/scope authenticated; inner current dashboard SQL, not production Room/UI benchmark or old817.97ms comparable absolute latency","results":results})).unwrap()).unwrap();
        }
    }
}
