use super::*;
use super::tests::grant;
use crate::{tests::{caller,dir,artifacts},dreaming::{Mode,Task}};
use std::{collections::BTreeMap,fs,path::Path,sync::mpsc,thread};
fn ms(t:Instant)->f64{t.elapsed().as_secs_f64()*1000.0}
fn stats(mut times:Vec<f64>)->Value{
    times.sort_by(f64::total_cmp);let n=times.len();
    json!({"samples":n,"p50_ms":times[n.div_ceil(2)-1],"p95_ms":times[(95*n).div_ceil(100)-1]})
}
fn size(dir:&Path)->u64{fs::read_dir(dir).unwrap().flatten().map(|f|if f.path().is_dir(){size(&f.path())}else{f.metadata().unwrap().len()}).sum()}
fn label(i:usize)->String{format!("Atlas{i:06}")}
fn seed(h:&Host,l:&Lease,n:usize,degree:usize)->R<()>{
    // Repository fixture loader for scale only. Each node has an exact span. Edge evidence
    // explicitly names both endpoints. Manual import/review runs separately on the catalog.
    h.room_tx(&caller(),l,Purpose::Library,true,|db,r,_|{
        let mut docs=db.prepare("INSERT INTO lib_docs(id,room,slot,name,mime,hash,size,revision,parser,created,updated,chunk_size,overlap) VALUES(?,?,?,?,'text/plain',?,?,1,'benchmark/1',1,1,512,0)")?;
        let mut chunks=db.prepare("INSERT INTO lib_chunks VALUES(?,?,1,?,?,?,0,?,'fixture',NULL)")?;
        let mut nodes=db.prepare("INSERT INTO kg_nodes VALUES(?,?,?,?,'concept','synthetic',1,1,1)")?;
        let mut refs=db.prepare("INSERT INTO kg_refs(id,node,chunk,src_rev,digest,start,end,alias,alias_norm,state) VALUES(?,?,?,1,?,0,?,'','','reviewed')")?;
        for group in (0..n).step_by(100) {
            let doc=format!("bundle{group}");let mut parts=vec![];
            for i in group..(group+100).min(n){
                let name=label(i);let mut body=format!("{name}\n{}\n",if i%2==0{"Tài liệu tổng hợp"}else{"Synthetic notes"});
                for offset in 1..=degree{body.push_str(&format!("edge | {name} | RELATED_TO | {}\n",label((i+offset)%n)))}
                parts.push(body);
            }
            let contents=parts.concat();docs.run(&[&doc,r.id(),&doc,&doc,&sha(contents.as_bytes()),&contents.len().to_string()])?;
            let mut offset=0;
            for (k,body) in parts.iter().enumerate(){
                let i=group+k;let id=i.to_string();let name=label(i);let digest=sha(body.as_bytes());
                chunks.run(&[&id,&doc,&k.to_string(),body,&digest,&body.len().to_string()])?;
                db.rows("UPDATE lib_chunks SET start=?,end=? WHERE id=?",&[&offset.to_string(),&(offset+body.len()).to_string(),&id])?;
                nodes.run(&[&id,r.id(),&name,&name.to_ascii_lowercase()])?;
                refs.run(&[&id,&id,&id,&digest,&(offset+name.len()).to_string()])?;
                db.rows("UPDATE kg_refs SET start=? WHERE id=?",&[&offset.to_string(),&id])?;
                offset+=body.len();
            }
        }
        let mut edges=db.prepare("INSERT INTO kg_edges VALUES(?,?,?,?,'RELATED_TO',1,'reviewed',?,NULL,1,1)")?;
        for i in 0..n {let src=i.to_string();for k in 1..=degree{edges.run(&[&format!("{i}-{k}"),r.id(),&src,&((i+k)%n).to_string(),&src])?;}}
        Ok(())
    })
}
fn quality(out:&Value,expected:&[String])->(f64,f64){
    let mut ids=vec![];for v in out["untrusted_evidence"].as_array().unwrap(){if let Some(id)=v["id"].as_str().or(v["chunk"].as_str()){if !ids.contains(&id){ids.push(id);}}if ids.len()==5{break}}
    let matches=ids.iter().filter(|id|expected.iter().any(|e|e==**id)).count() as f64;
    (matches/5., matches/expected.len() as f64)
}
fn foreground(h:&Host,l:&Lease)->Value {
    let c=caller();h.dream_settings(&c,l,Mode::Manual,Task::Summary,60000).unwrap();
    let mut ack=vec![];let mut read=vec![];let mut both=vec![];let mut index_ack=vec![];let mut index_wait=vec![];
    for _ in 0..12 {
        let id=h.dream_enqueue(&c,l,Task::Summary,&uuid::Uuid::new_v4().to_string()).unwrap();
        thread::scope(|scope|{
            let(tx,rx)=mpsc::sync_channel(0);let(go,run)=mpsc::sync_channel(0);
            let worker=scope.spawn(||{let result=h.measured_worker(&caller(),l,move||{tx.send(()).unwrap();run.recv().unwrap();});(Instant::now(),result)});
            rx.recv().unwrap();let signal=Instant::now();let _activity=h.dreaming.foreground();go.send(()).unwrap();
            let t=Instant::now();let found=h.library_search(&c,l,"Atlas000005",None).unwrap();assert!(!found.is_empty());read.push(ms(t));
            let (end,result)=worker.join().unwrap();assert_eq!(result.unwrap_err(),"foreground-activity");
            ack.push((end-signal).as_secs_f64()*1000.);both.push(ms(signal));
        });
        let p=h.dream_panel(&c,l).unwrap();let paused=p["jobs"].as_array().unwrap().iter().find(|p|p["id"]==id).unwrap();assert_eq!(paused["state"],"paused");
        h.dream_control(&c,l,&id,paused["revision"].as_str().unwrap().parse().unwrap(),crate::dreaming::Control::Cancel).unwrap();
        thread::scope(|scope|{
            let(tx,rx)=mpsc::sync_channel(0);let(go,run)=mpsc::sync_channel(0);
            let worker=scope.spawn(||{
                let epoch=h.dreaming.work_epoch();let parsed=parse::parse(&h.fixture_dir,"guide.txt",128,0,||Ok(())).unwrap();
                let mut first=true;
                let result=h.install_checked(&caller(),l,&parsed,0,128,0,epoch,move||{
                    if first {first=false;tx.send(()).unwrap();run.recv().unwrap();}
                });
                assert_eq!(result.unwrap_err(),"indexing paused for foreground");Instant::now()
            });rx.recv().unwrap();let signal=Instant::now();let _fg=h.dreaming.foreground();go.send(()).unwrap();
            assert!(!h.library_search(&c,l,"Atlas000005",None).unwrap().is_empty());
            index_ack.push((worker.join().unwrap()-signal).as_secs_f64()*1000.);index_wait.push(ms(signal));
        });
    }
    json!({"dream_signal_to_persisted_pause":stats(ack),"foreground_query_while_pausing":stats(read),"foreground_until_both":stats(both),"index_signal_to_rollback_ack":stats(index_ack),"index_foreground_until_both":stats(index_wait)})
}
#[test]
fn graph_scale_benchmark(){
    let mut results=vec![];let file=artifacts().join("graph-benchmark.json");
    for n in [1000,10000,100000]{for degree in [1,3]{
        let c=caller();let root=dir();let h=Host::open_research(&root).unwrap();let l=grant(&h,Room::AlphaA);
        let t=Instant::now();seed(&h,&l,n,degree).unwrap();let seed_ms=ms(t);let mut times:BTreeMap<&str,Vec<f64>>=BTreeMap::new();
        let mut scores=[[0.;2];2];let mut quality_queries=0;
        for k in 0..24{
            let i=(13+79*k)%n;let id=i.to_string();let name=label(i);
            let mut record=|key,t|times.entry(key).or_default().push(ms(t));
            let t=Instant::now();let look=h.graph_search(&c,&l,&name,None).unwrap();assert_eq!(look[0][0],id);record("node_lookup",t);
            let t=Instant::now();let node=h.graph_node(&c,&l,&id).unwrap();assert_eq!(node["edges"].as_array().unwrap().len(),degree*2);record("edge_detail_with_citations",t);
            for depth in [1,2]{let t=Instant::now();let w=h.graph_walk(&c,&l,&id,Bounds{depth,..Default::default()},None).unwrap();assert!(!w["edges"].as_array().unwrap().is_empty());record(if depth==1{"one_hop"}else{"two_hop"},t);}
            let t=Instant::now();let docs=h.library_search(&c,&l,&name,None).unwrap();assert!(!docs.is_empty());record("document_fts_citations",t);
            let t=Instant::now();h.room_tx(&c,&l,Purpose::Library,false,|db,r,_|citation(db,r,&id)).unwrap();record("citation",t);
            let gold=if k%2==0{vec![id.clone()]}else{vec![id.clone(),((i+1)%n).to_string()]};
            for (j,expand) in [false,true].into_iter().enumerate(){let t=Instant::now();let v=h.library_preview(&c,&l,&name,Bounds::default(),expand).unwrap();record(if expand{"hybrid"}else{"lexical_only"},t);let(p,r)=quality(&v,&gold);scores[j][0]+=p;scores[j][1]+=r;}
            quality_queries+=1;
        }
        let mut lifecycle=BTreeMap::new();let t=Instant::now();parse::parse(&h.fixture_dir,"atlas.md",128,16,||Ok(())).unwrap();lifecycle.insert("parse_and_chunk_ms",ms(t));
        let t=Instant::now();let catalog_doc=h.library_import(&c,&l,"atlas.md",0,512,0).unwrap();lifecycle.insert("import_parse_chunk_index_ms",ms(t));
        let t=Instant::now();assert_eq!(h.library_import(&c,&l,"atlas-copy.md",0,512,0).unwrap(),catalog_doc);lifecycle.insert("duplicate_ms",ms(t));
        let t=Instant::now();h.library_change(&c,&l,&catalog_doc,1,DocAction::Reindex).unwrap();lifecycle.insert("incremental_reindex_ms",ms(t));
        let t=Instant::now();h.library_change(&c,&l,&catalog_doc,1,DocAction::Delete).unwrap();lifecycle.insert("delete_propagation_ms",ms(t));
        let t=Instant::now();assert!(h.library_search(&c,&l,"Ghi chú",None).unwrap().is_empty());lifecycle.insert("post_delete_revalidation_query_ms",ms(t));
        let contention=foreground(&h,&l);for s in &mut scores{for m in s{*m/=quality_queries as f64;}}
        let timings:BTreeMap<_,_>=times.into_iter().map(|(k,v)|(k,stats(v))).collect();
        results.push(json!({"nodes":n,"edges":degree*n,"out_degree":degree,"fixture_load_ms":seed_ms,"bytes_with_sidecars":size(&root),"peak_process_MiB":crate::bench::peak_mib(),"timings":timings,"foreground":contention,"catalog_lifecycle":lifecycle,"quality_queries":quality_queries,"lexical_precision5_recall5":scores[0],"hybrid_precision5_recall5":scores[1]}));
        fs::write(&file,serde_json::to_vec_pretty(&results).unwrap()).unwrap();
    }}
}

#[test]
fn dashboard_scale_benchmark() {
    use crate::dashboard::{Page,Feed};
    let mut results=vec![];
    for n in [1000,10000,100000] {
        let c=caller();let root=dir();let h=Host::open_research(&root).unwrap();let l=grant(&h,Room::AlphaA);
        seed(&h,&l,n,3).unwrap();
        h.room_tx(&c,&l,Purpose::ChatManage,true,|db,_,_| {
            let mut insert=db.prepare("INSERT INTO memories(id,revision,kind,title,content,tags,keywords,confidence,pinned,sensitive,status,created,updated,fingerprint) VALUES(?,1,'semantic',?,?,'[]','[]',0,0,0,'verified',1,?,?)")?;
            for i in 0..n {let id=format!("memory-{i}");let name=format!("Atlas {i}");insert.run(&[&id,&name,"Ghi chú tổng hợp",&i.to_string(),&id])?;}
            Ok(())
        }).unwrap();
        let mut metrics:BTreeMap<&str,Vec<f64>>=BTreeMap::new();
        for i in 0..12 {
            let t=Instant::now();let first=h.dashboard_memories(&c,&l,&Page::default()).unwrap();metrics.entry("initial").or_default().push(ms(t));
            let t=Instant::now();h.dashboard_memories(&c,&l,&Page{offset:20,head:first["head"].as_str().map(String::from),..Default::default()}).unwrap();metrics.entry("page2").or_default().push(ms(t));
            let t=Instant::now();h.dashboard_memories(&c,&l,&Page{query:format!("Atlas {i}"),status:"verified".into(),..Default::default()}).unwrap();metrics.entry("filter").or_default().push(ms(t));
            let t=Instant::now();h.dashboard_memory(&c,&l,&format!("memory-{i}"),1).unwrap();metrics.entry("detail").or_default().push(ms(t));
            if i<5 {
                let t=Instant::now();let v=h.dashboard_overview(&c,&l).unwrap();assert_eq!(v["library"]["edges"],3*n);assert_eq!(v["memories"],n);metrics.entry("authorized_summary").or_default().push(ms(t));
                let t=Instant::now();h.dashboard_feed(&c,&l,Feed::Activity,&Page::default()).unwrap();metrics.entry("timeline").or_default().push(ms(t));
            }
            let t=Instant::now();let graph=h.graph_walk(&c,&l,&i.to_string(),Bounds::default(),None).unwrap();assert!(graph["nodes"].as_array().unwrap().len()<=64);metrics.entry("two_hops").or_default().push(ms(t));
        }
        let times:BTreeMap<_,_>=metrics.into_iter().map(|(k,v)|(k,stats(v))).collect();
        results.push(json!({"records":n,"nodes":n,"edges":3*n,"bytes":size(&root),"peak_mib":crate::bench::peak_mib(),"times":times}));
        fs::write(artifacts().join("dashboard-benchmark.json"),serde_json::to_vec_pretty(&results).unwrap()).unwrap();
    }
}
