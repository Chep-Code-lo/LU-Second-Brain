use super::*;
use std::collections::{HashSet,VecDeque};
#[derive(Clone,Copy,Deserialize,Serialize)]
#[serde(default,deny_unknown_fields)]
pub struct Bounds{pub depth:usize,pub nodes:usize,pub edges:usize,pub items:usize,pub budget:usize}
impl Default for Bounds{fn default()->Self{Self{depth:2,nodes:64,edges:128,items:12,budget:4096}}}
impl Bounds{
    fn validate(&self)->R<()>{
        if self.depth>2||!(1..=64).contains(&self.nodes)||!(1..=128).contains(&self.edges)||!(1..=12).contains(&self.items)||!(128..=4096).contains(&self.budget){return Err("traversal resource limit".into())}Ok(())
    }
}
pub(super) fn matching_nodes(db:&Db,room:&LibraryContext,q:&str,kind:&str,limit:u8)->R<Vec<Vec<String>>>{
    let n=normalized(q)?;
    if n.is_empty(){return Ok(vec![])}
    db.rows("WITH candidates(id) AS MATERIALIZED (
      SELECT id FROM kg_nodes WHERE room=? AND norm=?
      UNION SELECT r.node FROM kg_refs r INDEXED BY kg_alias CROSS JOIN kg_nodes t ON t.id=r.node
      WHERE r.alias_norm=? AND r.state='reviewed' AND t.room=?)
      SELECT v.id,v.label,v.kind,v.sense,v.revision FROM candidates c CROSS JOIN kg_active v ON v.id=c.id
      WHERE v.room=? AND (?='' OR v.kind=?) AND (v.norm=? OR EXISTS(SELECT 1 FROM kg_sources r WHERE r.node=v.id AND r.state='reviewed' AND r.alias_norm=?))
      ORDER BY v.norm,v.id LIMIT ?",&[room.id(),&n,&n,room.id(),room.id(),kind,kind,&n,&n,&limit.to_string()])
}
fn doc_hits(db:&Db,room:&LibraryContext,q:&str,rev:Option<u64>)->R<Vec<Vec<String>>>{
    let expr=q.split(|c:char|!c.is_alphanumeric()).filter(|v|!v.is_empty()).take(8).map(|s|format!("\"{s}\"")).collect::<Vec<_>>().join(" AND ");
    if expr.is_empty(){return Ok(vec![])}
    let revision=rev.map(|n|n.to_string()).unwrap_or_default();
    db.rows("SELECT c.id FROM lib_fts f JOIN lib_chunks c ON c.rowid=f.rowid JOIN lib_docs d ON d.id=c.doc
        WHERE lib_fts MATCH ? AND d.room=? AND d.archived=0 AND c.rev=d.revision AND (?='' OR c.rev=?) ORDER BY bm25(lib_fts,1,2,2,1),d.id,c.seq LIMIT 12",
        &[&expr,room.id(),&revision,&revision])
}
struct Walk{nodes:Vec<Value>,links:Vec<Value>}
fn walk(db:&Db,room:&LibraryContext,seeds:Vec<String>,limits:Bounds,relation:Option<Relation>,check:&impl Fn()->R<()>)->R<Walk>{
    let mut queue=VecDeque::new();let mut seen=HashSet::new();let mut visited_edges=HashSet::new();
    let mut nodes=vec![];let mut links=vec![];
    for id in seeds.into_iter().take(limits.nodes){if seen.insert(id.clone()){queue.push_back((id,0,Vec::<Value>::new()));}}
    let filter=relation.map(|k|serde_json::to_value(k).unwrap().as_str().unwrap().to_owned()).unwrap_or_default();
    while let Some((id,depth,path))=queue.pop_front(){
        check()?;let mut node=graph::evidence(db,room,&id)?;node["path"]=json!(path);node["depth"]=json!(depth);nodes.push(node);
        if depth>=limits.depth || visited_edges.len()>=limits.edges {continue}
        let rem=(limits.edges-visited_edges.len()).to_string();
        let mut adjacent=Vec::new();
        for endpoint in ["src","dst"] {
            let sql=format!("SELECT id,src,dst,kind,revision,chunk,proposal FROM kg_visible_edges WHERE room=? AND state='reviewed' AND {endpoint}=? AND (?='' OR kind=?) ORDER BY id LIMIT ?");
            adjacent.extend(db.rows(&sql,&[room.id(),&id,&filter,&filter,&rem])?);
        }
        adjacent.sort_by(|a,b|a[0].cmp(&b[0]));adjacent.truncate(limits.edges-visited_edges.len());
        for e in adjacent{
            check()?;if !visited_edges.insert(e[0].clone()){continue}
            let next=if e[1]==id{&e[2]}else{&e[1]};
            if !seen.contains(next)&&seen.len()>=limits.nodes{continue}
            let proof=if !e[5].is_empty(){let mut v=citation(db,room,&e[5])?;v.as_object_mut().unwrap().remove("text");v}else{json!({"reviewed_dream":e[6]})};
            let step=json!({"id":e[0],"src":e[1],"dst":e[2],"relation":e[3],"revision":e[4],"proof":proof,"verification":"reviewed-relation"});
            links.push(step.clone());
            if seen.insert(next.clone()){let mut trail=path.clone();trail.push(step);queue.push_back((next.clone(),depth+1,trail));}
        }
    }Ok(Walk{nodes,links})
}
fn push(items:&mut Vec<Value>,item:Value,used:&mut usize,limits:Bounds){
    let cost=item.to_string().len()+usize::from(!items.is_empty());
    if items.len()<limits.items && *used+cost<=limits.budget{*used+=cost;items.push(item)}
}
impl Host{
    pub(crate) fn protected_preview(&self,c:&Caller,l:&Lease,query:&str)->R<Vec<Value>> {
        text(query,256)?;
        if !self.is_encrypted_storage() { return Err("encrypted project required".into()); }
        self.auth.guard(c,l,Purpose::Read, |_| Ok(()))?;
        self.library_tx(c,l,Purpose::Library,false,|db,room,_| {
            let start = Instant::now();
            let stop = || self.library_cancelled(c,l) || start.elapsed()>Duration::from_millis(500);
            db.interruptible(stop, || {
                let expr = query.split(|ch:char| !ch.is_alphanumeric()).filter(|s| !s.is_empty())
                    .take(8).map(|s| format!(r#""{s}""#)).collect::<Vec<_>>().join(" AND ");
                let mut items = Vec::new();
                if expr.is_empty() { return Ok(items); }
                let mut used = 2;
                let mut seen = HashSet::new();
                let limits = Bounds {items:6,budget:4096,..Bounds::default()};
                let rows = db.rows("SELECT m.id,m.revision,substr(m.content,1,240) FROM lexical
                    JOIN memories m ON m.rowid=lexical.rowid WHERE lexical MATCH ?
                    AND m.status='verified' AND m.sensitive=0 AND EXISTS
                    (SELECT 1 FROM sources s WHERE s.id=m.id AND s.revision=m.revision AND s.actor='user')
                    ORDER BY bm25(lexical),m.id LIMIT 3",&[&expr])?;
                for row in rows {
                    if seen.insert(row[2].clone()) {
                        push(&mut items,json!({"kind":"memory","source":row[0],"revision":num(&row[1])?,"excerpt":row[2]}),&mut used,limits);
                    }
                }
                let mut edges = HashSet::new();
                for node in matching_nodes(db, room, query, "", 2)? {
                    let rows = db.rows("SELECT e.id,e.revision,a.label,e.kind,b.label,e.chunk
                        FROM kg_visible_edges e JOIN kg_nodes a ON a.id=e.src JOIN kg_nodes b ON b.id=e.dst
                        WHERE e.room=? AND e.state='reviewed' AND e.chunk IS NOT NULL AND (e.src=? OR e.dst=?)
                        ORDER BY e.id LIMIT 2", &[room.id(), &node[0], &node[0]])?;
                    for row in rows {
                        if stop() { return Err("preview cancelled".into()); }
                        if !edges.insert(row[0].clone()) { continue; }
                        let doc = citation(db, room, &row[5])?;
                        let body = doc["text"].as_str().ok_or("missing citation")?;
                        if sha(body.as_bytes()) != doc["hash"].as_str().ok_or("missing digest")? {
                            return Err("citation mismatch".into());
                        }
                        let excerpt: String = format!("{} {} {}", row[2], row[3], row[4]).chars().take(240).collect();
                        push(&mut items, json!({"kind":"relation","source":row[0],"revision":num(&row[1])?,
                            "document":doc["document"],"document_revision":doc["revision"],"chunk":doc["chunk"],
                            "hash":doc["hash"],"start":doc["start"],"excerpt":excerpt}), &mut used, limits);
                    }
                }
                for hit in doc_hits(db,room,query,None)? {
                    if stop() { return Err("preview cancelled".into()); }
                    let doc = citation(db,room,&hit[0])?;
                    let body = doc["text"].as_str().ok_or("missing citation")?;
                    if sha(body.as_bytes()) != doc["hash"].as_str().ok_or("missing digest")? { return Err("citation mismatch".into()); }
                    let excerpt:String = body.chars().take(240).collect();
                    if seen.insert(excerpt.clone()) {
                        push(&mut items,json!({"kind":"document","source":doc["document"],"revision":doc["revision"],
                            "chunk":doc["chunk"],"hash":doc["hash"],"start":doc["start"],"excerpt":excerpt}),&mut used,limits);
                    }
                }
                Ok(items)
            })
        })
    }
    pub fn library_search(&self,c:&Caller,l:&Lease,query:&str,revision:Option<u64>)->R<Vec<Value>>{
        let _priority=self.dreaming.foreground();text(query,256)?;self.library_tx(c,l,Purpose::Library,false,|db,room,_|{
            let t=Instant::now();db.interruptible(||t.elapsed()>Duration::from_millis(500)||self.library_cancelled(c,l),||
                doc_hits(db,room,query,revision)?.iter().map(|x|citation(db,room,&x[0])).collect())
        })
    }
    pub fn graph_walk(&self,c:&Caller,l:&Lease,id:&str,limits:Bounds,relation:Option<Relation>)->R<Value>{
        let _priority=self.dreaming.foreground();limits.validate()?;self.library_tx(c,l,Purpose::Library,false,|db,room,_|{
            let progress = std::cell::Cell::new(false);
            let terminal = std::cell::Cell::new(false);
            let t=Instant::now();let stop=||{
                #[cfg(all(test,feature="encrypted-storage"))]
                crate::authority::graph_runtime_tests::checkpoint(&self.auth,c,l);
                if t.elapsed()>Duration::from_millis(500) {
                    if !terminal.replace(true) { crate::diagnostics::current_event(crate::diagnostics::Event::GraphDeadline); }
                    #[cfg(test)] eprintln!("GRAPH_STOP reason=deadline elapsed_ms={}",t.elapsed().as_millis());
                    return true
                }
                let denied=self.library_cancelled(c,l);
                if denied && !terminal.replace(true) { crate::diagnostics::current_event(crate::diagnostics::Event::GraphAuthorityCancelled); }
                #[cfg(test)] if denied {eprintln!("GRAPH_STOP reason=authority elapsed_ms={}",t.elapsed().as_millis());}
                denied
            };
            let result = db.interruptible(stop,||{
                let v=walk(db,room,vec![id.into()],limits,relation,&|| {
                    if !progress.replace(true) { crate::diagnostics::current_event(crate::diagnostics::Event::GraphProgress); }
                    if stop() { Err("traversal cancelled".into()) } else { Ok(()) }
                })?;
                Ok(json!({"nodes":v.nodes,"edges":v.links,"scope":room.scope()}))
            });
            crate::diagnostics::current_event(if result.is_ok() { crate::diagnostics::Event::GraphCompleted }
                else { crate::diagnostics::Event::GraphFailed });
            result
        })
    }
    pub fn library_preview(&self,c:&Caller,l:&Lease,q:&str,limits:Bounds,expand:bool)->R<Value>{
        let _priority=self.dreaming.foreground();limits.validate()?;text(q,256)?;
        self.auth.room(c,l)?; // Research context preview is not a native-profile context injection adapter.
        self.library_tx(c,l,Purpose::Library,false,|_,_,_|Ok(()))?;
        let e=Retriever::default();let memories=e.search(self,c,l,q,limits.budget,e.ticket())?;
        self.library_tx(c,l,Purpose::Library,true,|db,room,_|{
            if db.scalar("SELECT head FROM partition",&[])?!=memories.head{return Err("source changed; retry".into())}
            let start=Instant::now();let stop=||self.library_cancelled(c,l)||start.elapsed()>Duration::from_millis(500);
            db.interruptible(stop,||{
                let mut items=vec![];let mut used=2;let mut emitted=HashSet::new();
                let mut channels=[VecDeque::new(),VecDeque::new(),VecDeque::new()];
                let docs=doc_hits(db,room,q,None)?;
                for row in &docs{let mut v=citation(db,room,&row[0])?;let body=v["text"].as_str().unwrap_or("").chars().take(220).collect::<String>();v["excerpt_end"]=json!(v["start"].as_u64().unwrap()+body.len() as u64);v["text"]=json!(body);v["channel"]=json!("document");channels[0].push_back((row[0].clone(),v));}
                if expand{
                    let seeds=matching_nodes(db,room,q,"",8)?.into_iter().map(|r|r[0].clone()).collect();
                    let w=walk(db,room,seeds,limits,None,&||if stop(){Err("query cancelled".into())}else{Ok(())})?;
                    for mut v in w.nodes{v["channel"]=json!("graph");channels[1].push_back((v["id"].as_str().unwrap().to_owned(),v));}
                }
                for m in &memories.evidence{channels[2].push_back((m.id.clone(),json!({"channel":"memory","memory":m.id,"revision":m.revision,"text":m.content,"source":m.source,"verification":m.status})));}
                // Interleave ranked channels so a page of lexical hits cannot starve corroborating evidence.
                while items.len()<limits.items && channels.iter().any(|ch|!ch.is_empty()) {
                    for ch in &mut channels {if let Some((id,v))=ch.pop_front(){if emitted.insert((v["channel"].as_str().unwrap().to_owned(),id)){push(&mut items,v,&mut used,limits)}}}
                }
                if !items.is_empty(){db.rows("UPDATE chat_rooms SET protected=1 WHERE id=? AND protected=0",&[room.id()])?;}
                Ok(json!({"destination":"local-mock","user":q,"untrusted_evidence":items,"estimated_tokens":used,"budget":limits.budget,"semantic":"disabled"}))
            })
        })
    }
}
