//! Isolated synthetic evaluation. No renderer command can select a runtime or path.
use crate::{Caller, Host, Lease, Purpose, chat_history::Class, sql::{Db,R}, text, sha};
use serde::{Deserialize,Serialize};
use std::collections::{BTreeMap,HashSet};
use std::time::{Duration,Instant};
mod eligibility;
#[cfg(test)] mod evidence;
mod selection;
pub mod manual;

pub const QWEN:&str="989aa7980e4cf806f80c7fef2b1adb7bc71aa306";
pub const E5:&str="614241f622f53c4eeff9890bdc4f31cfecc418b3";
const SIGNATURE:&str="e5-small/614241f622f53c4eeff9890bdc4f31cfecc418b3/onnx-f32/masked-mean/l2/query-passage/v1";


#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
pub struct Source {pub id:String,pub revision:u64,pub role:String,pub text:String}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suggestions {items:Vec<Item>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {pub kind:String,#[serde(rename="ref")] pub source:String,pub quote:String}

pub fn grounded(raw:&str,sources:&[Source])->R<Vec<Item>> {
    if raw.len()>16384{return Err("output budget".into())}
    let output:Suggestions=serde_json::from_str(raw).map_err(|_|"invalid structured output")?;
    if output.items.len()>8{return Err("output count".into())}
    let mut seen=HashSet::new();
    let mut accepted=Vec::new();
    for item in output.items {
        if !matches!(item.kind.as_str(),"preference"|"fact"|"decision"|"goal"|"correction"|"experience"|"solution"|"error"|"hypothesis"|"conflict"|"summary"|"entity"|"relationship"){return Err("invalid classification".into())}
        let source=sources.iter().find(|v|v.id==item.source).ok_or("unknown citation")?;
        text(&item.quote,3000)?;
        if source.text!=item.quote || source.role=="assistant" && item.kind!="hypothesis" {return Err("unsupported claim".into())}
        if seen.insert(sha(item.quote.as_bytes())){accepted.push(item);}
    }
    Ok(accepted)
}

pub fn vector(values:&[f32])->R<()> {
    let norm:f32=values.iter().map(|v|v*v).sum();
    if values.len()!=384 || !norm.is_finite() || (norm-1.).abs()>0.002{return Err("invalid encoder vector".into())}
    Ok(())
}

const VISIBLE:&str="SELECT 'memory',m.id,m.revision,m.content FROM memories m WHERE m.sensitive=0 AND m.status='verified'
 AND NOT EXISTS(SELECT 1 FROM chat_claims cc JOIN memories p ON p.id=cc.previous WHERE cc.memory=m.id AND p.sensitive=1)
 UNION ALL SELECT 'chunk',c.id,c.rev,c.body FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc WHERE d.room=?1 AND d.archived=0 AND d.revision=c.rev";
#[derive(Clone,Debug)]
pub struct Stamp{pub kind:String,pub id:String,pub revision:String,pub hash:String,head:String,room:String,generation:u64}
pub struct EmbeddingBatch{pub inputs:Vec<(Stamp,String)>}
impl Host {
    pub fn embedding_inputs(&self,c:&Caller,l:&Lease)->R<EmbeddingBatch>{
        self.room_tx(c,l,Purpose::Library,false,|db,room,_|{
            let head=db.scalar("SELECT head FROM partition",&[])?;
            let rows=db.rows(&format!("SELECT * FROM ({VISIBLE}) ORDER BY 1,2 LIMIT 513"),&[room.id()])?;
            if rows.len()>512{return Err("exact pilot corpus limit".into())}
            let mut inputs=vec![];let mut ids=HashSet::new();
            for r in rows{
                if !ids.insert(r[1].clone()){return Err("ambiguous source identifier".into())}
                text(&r[3],4096)?;
                let s=Stamp{kind:r[0].clone(),id:r[1].clone(),revision:r[2].clone(),hash:sha(r[3].as_bytes()),head:head.clone(),generation:l.generation,room:room.id().into()};
                inputs.push((s,r[3].clone()));
            }
            Ok(EmbeddingBatch{inputs})
        })
    }
    pub fn store_vectors(&self,c:&Caller,l:&Lease,batch:&[(Stamp,Vec<f32>)],revision:&str)->R<()>{
        if revision!=E5 || batch.is_empty() || batch.len()>512{return Err("encoder identity or batch".into())}
        self.room_tx(c,l,Purpose::Library,true,|db,room,_|{
            let head=db.scalar("SELECT head FROM partition",&[])?;

            for (s,v) in batch{
                vector(v)?;
                if s.head!=head || s.room!=room.id() || s.generation!=l.generation{return Err("source or grant changed".into())}
                // Ticket was issued by the host under this head. Verify the current body as well.
                let rows=db.rows(&format!("SELECT * FROM ({VISIBLE}) v WHERE v.id=?2"),&[room.id(),&s.id])?;
                if rows.len()!=1 || !rows.iter().any(|r|r[0]==s.kind&&r[2]==s.revision&&sha(r[3].as_bytes())==s.hash){return Err("stale source".into())}
                let bytes:Vec<u8>=v.iter().flat_map(|v|v.to_le_bytes()).collect();
                let hex:String=bytes.iter().map(|b|format!("{b:02x}")).collect();
                db.rows("INSERT OR REPLACE INTO eval_vectors(room,kind,source,rev,digest,signature,packed) VALUES(?,?,?,?,?,?,?)",
                    &[room.id(),&s.kind,&s.id,&s.revision,&s.hash,SIGNATURE,&hex])?;
            }
            Ok(())
        })
    }
    pub fn semantic(&self,c:&Caller,l:&Lease,query:&[f32],revision:&str,cut:f32)->R<Vec<(String,f32)>>{
        vector(query)?;
        if revision!=E5 || !cut.is_finite()||!(-1.0..=1.0).contains(&cut){return Err("encoder identity".into())}
        self.room_tx(c,l,Purpose::Library,false,|db,room,_|{
            if db.scalar("SELECT count(*) FROM sqlite_schema WHERE name='eval_vectors'",&[])?=="0"{return Ok(vec![])}
            let start=Instant::now();
            let rows=db.interruptible(||start.elapsed()>Duration::from_secs(2)||self.auth.room(c,l).is_err(),||{
                db.rows(&format!("WITH eligible(kind,id,rev,body) AS ({VISIBLE}) SELECT v.source,v.digest,e.body,v.packed FROM eligible e
                 JOIN eval_vectors v ON v.kind=e.kind AND v.source=e.id AND v.rev=e.rev WHERE NOT EXISTS(SELECT 1 FROM eligible x WHERE x.id=e.id AND x.kind<>e.kind) AND (v.kind='memory' OR v.room=?1) AND v.signature=?2 LIMIT 513"),&[room.id(),SIGNATURE])
            })?;
            if rows.len()>512{return Err("exact pilot corpus limit".into())}
            let mut hits=vec![];
            for row in rows{
                if sha(row[2].as_bytes())!=row[1] {continue}
                if row[3].len()!=384*8 || !row[3].is_ascii(){return Err("invalid stored vector".into())}
                let mut v=Vec::with_capacity(384);
                for code in row[3].as_bytes().chunks_exact(8){
                    let mut bytes=[0;4];
                    for (out,pair) in bytes.iter_mut().zip(code.chunks_exact(2)){*out=u8::from_str_radix(std::str::from_utf8(pair).unwrap(),16).map_err(|_|"invalid stored vector")?;}
                    v.push(f32::from_le_bytes(bytes));
                }
                vector(&v)?;
                let score:f32=query.iter().zip(v).map(|(a,b)|a*b).sum();
                if score>=cut{hits.push((row[0].clone(),score));}
            }
            hits.sort_by(|a,b|b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));hits.truncate(10);Ok(hits)
        })
    }
    /// The caller supplies a vector from the pinned local query encoder. No IPC accepts a renderer vector.
    pub fn hybrid_context(&self,c:&Caller,l:&Lease,query:&str,embedding:&[f32],encoder:&str,budget:usize)->R<serde_json::Value>{
        self.require_capability(crate::capability::Capability::AutomaticContextInjection)?;
        use serde_json::json;
        use crate::library::Bounds;
        if !(128..=4096).contains(&budget){return Err("context budget".into())}
        let head=||self.room_tx(c,l,Purpose::Library,false,|db,_,_|db.scalar("SELECT head FROM partition",&[]));
        for _ in 0..2 {
            let before=head()?;
            let graph=self.library_preview(c,l,query,Bounds{budget,..Default::default()},true)?;
            let key=|e:&serde_json::Value| [("m",&e["memory"]),("d",&e["chunk"]),("g",&e["id"])].into_iter().find_map(|(kind,v)|v.as_str().map(|id|format!("{kind}:{id}")));
            let lexical:Vec<String>=graph["untrusted_evidence"].as_array().ok_or("invalid projection")?.iter()
                .filter_map(key).collect();
            let scores=self.semantic(c,l,embedding,encoder,0.72)?;
            let semantic:Vec<_>=scores.iter().map(|v|v.0.clone()).collect();
            let typed=self.room_tx(c,l,Purpose::Library,false,|db,room,_|{
                let mut out=vec![];
                for id in &semantic {
                    let r=db.rows(&format!("SELECT * FROM ({VISIBLE}) v WHERE v.id=?2"),&[room.id(),id])?;
                    if r.len()==1 {out.push(format!("{}:{id}",if r[0][0]=="memory"{"m"}else{"d"}));}
                }Ok(out)
            })?;
            let mut accents:Vec<_>=self.embedding_inputs(c,l)?.inputs.into_iter().filter_map(|(stamp,body)|{
                let score=eligibility::accent_score(query,&body);
                (score>0).then(||(score,format!("{}:{}",if stamp.kind=="memory"{"m"}else{"d"},stamp.id)))
            }).collect();
            accents.sort_by(|a,b|b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            let ranked=fuse(&[lexical,typed,accents.into_iter().take(10).map(|v|v.1).collect()]);
            let out=self.room_tx(c,l,Purpose::Library,true,|db,room,_|{
                if db.scalar("SELECT head FROM partition",&[])?!=before{return Ok(None)}
                let mut items=vec![];let mut bytes=2;
                let candidates_exist=!ranked.is_empty();
                for token in ranked{
                    let (_,id)=token.split_once(':').ok_or("invalid fusion key")?;
                    let mut evidence=graph["untrusted_evidence"].as_array().and_then(|a|a.iter().find(|e|key(e).as_ref()==Some(&token))).cloned();
                    if evidence.is_none(){
                        let rows=db.rows(&format!("SELECT * FROM ({VISIBLE}) v WHERE v.id=?2"),&[room.id(),&id])?;
                        if let Some(r)=rows.first(){
                            evidence=Some(if r[0]=="chunk"{crate::library::citation(db,room,&id)?}
                              else{json!({"memory":id,"revision":r[2],"verification":"verified","digest":sha(r[3].as_bytes()),"text":r[3]})});
                        }
                    }
                    if let Some(v)=evidence{
                        let body=v["text"].as_str().unwrap_or("");
                        let sim=scores.iter().find(|v|v.0==id).map(|v|v.1).unwrap_or(0.);
                        let other=scores.iter().filter(|v|v.0!=id).map(|v|v.1).fold(0.0,f32::max);
                        if !eligibility::eligible(query,body,sim,other){continue}
                        let cost=v.to_string().len()+usize::from(!items.is_empty());
                        if bytes+cost<=budget{items.push(v);bytes+=cost;}
                    }
                }
                if !items.is_empty(){db.rows("UPDATE chat_rooms SET protected=1 WHERE id=? AND protected=0",&[room.id()])?;}
                let decision=if !items.is_empty(){"relevant-evidence"}else if eligibility::ambiguous(query){"ambiguous-query"}else if candidates_exist{"needs-review"}else{"insufficient-evidence"};
                Ok(Some(json!({"eligibility":decision,"destination":"isolated-local","untrusted_evidence":items,"bytes":bytes,"budget":budget,"encoder":encoder})))
            })?;
            if let Some(result)=out{return Ok(result)}
        }
        Err("source changed during fusion".into())
    }
    pub fn extract_with(&self,c:&Caller,l:&Lease,id:&str,rev:u64,run:impl FnOnce(&[Source],&dyn Fn()->R<()>)->R<String>)->R<Option<crate::cross_chat::Candidate>>{
        self.require_capability(crate::capability::Capability::AutomaticExtraction)?;
        self.extract_from(c,l,id,rev,"local-model-extractor",run)
    }
    fn extract_from(&self,c:&Caller,l:&Lease,id:&str,rev:u64,origin:&'static str,run:impl FnOnce(&[Source],&dyn Fn()->R<()>)->R<String>)->R<Option<crate::cross_chat::Candidate>>{
        let read=|db:&Db,room:crate::cross_chat::Room|->R<Source>{
            let rows=db.rows("SELECT role,body,hash FROM chat_messages WHERE room=?1 AND msg=?2 AND rev=?3 AND deleted=0
                AND NOT EXISTS(SELECT 1 FROM chat_forgotten_sources WHERE room=?1 AND msg=?2)
                AND EXISTS(SELECT 1 FROM chat_rooms WHERE id=?1 AND learning_mode IN('review','manual','passive'))",&[room.id(),id,&rev.to_string()])?;
            let r=rows.first().ok_or("unavailable source or learning disabled")?;text(&r[1],3000)?;
            if !matches!(r[0].as_str(),"user"|"assistant") || sha(r[1].as_bytes())!=r[2]{return Err("source integrity".into())}
            Ok(Source{id:id.into(),revision:rev,role:r[0].clone(),text:r[1].clone()})
        };
        let source=self.room_tx(c,l,Purpose::Learn,false,|db,r,_|read(db,r))?;
        let deadline=Instant::now();
        let epoch=self.dreaming.work_epoch();
        let check=||{if self.dreaming.interrupted(epoch){return Err("foreground-activity".into())}
            if deadline.elapsed()>Duration::from_secs(60){return Err("inference deadline".into())}
            self.auth.guard(c,l,Purpose::Learn,|_|Ok(()))};
        check()?;let raw=run(std::slice::from_ref(&source),&check)?;check()?;
        let mut items=grounded(&raw,std::slice::from_ref(&source))?;
        self.room_tx(c,l,Purpose::Learn,true,|db,r,b|{
            check()?;if read(db,r)?!=source{return Err("source changed".into())}
            let Some(item)=items.pop() else{return Ok(None)};
            let class=match item.kind.as_str(){"preference"=>Class::Preference,"fact"=>Class::Fact,"goal"=>Class::Goal,"decision"=>Class::Decision,"error"=>Class::Error,"solution"=>Class::Solution,"experience"=>Class::Summary,"hypothesis"=>Class::Hypothesis,"correction"=>Class::Correction,_=>return Err("not an extraction class".into())};
            let candidate=crate::chat_history::persist_claim_from(db,r,b,id,rev,crate::chat_history::WriteKind::Automatic,class,
                format!("source-{id}"),item.quote,&sha(source.text.as_bytes()),&source.role,origin)?;
            if let Some(v)=&candidate{
                db.rows("INSERT OR IGNORE INTO sources SELECT id,revision,?,?,updated FROM memories WHERE id=?",&[&format!("{origin}/{}/{}",if origin=="local-model-extractor"{QWEN}else{"manual"},sha(source.text.as_bytes())),origin,&v.id])?;
            }
            Ok(candidate)
        })
    }
}

pub fn fuse(lists:&[Vec<String>])->Vec<String>{
    let mut scores=BTreeMap::new();
    for list in lists {
        let mut seen=HashSet::new();
        for (rank,id) in list.iter().enumerate(){
            if seen.insert(id){*scores.entry(id.clone()).or_insert(0.0f64)+=1.0/(61+rank) as f64;}
        }
    }
    let mut ranked:Vec<_>=scores.into_iter().collect();
    ranked.sort_by(|a,b|b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));ranked.into_iter().take(10).map(|r|r.0).collect()
}
#[cfg(test)] mod tests;
