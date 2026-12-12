use super::*;
#[derive(Debug,Clone,Copy,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="kebab-case")]
pub enum NodeKind{Concept,Topic,Project,Document,KnowledgeFact,Preference,Technology,LearningGoal,Problem,Solution,Error,Experience,Procedure,Hypothesis}
#[derive(Debug,Clone,Copy,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="SCREAMING_SNAKE_CASE")]
pub enum Relation{RelatedTo,PartOf,PrerequisiteOf,Explains,DependsOn,DerivedFrom,Corrects,Supersedes,Contradicts,SameTopic,Solves,ObservedIn,DocumentedBy}
fn tag<T:Serialize>(v:T)->String{serde_json::to_value(v).unwrap().as_str().unwrap().into()}
fn note_node(db:&Db,room:&LibraryContext,id:&str,label:&str,kind:&str,sense:&str)->R<bool>{
    if denied(db,room,"node",id)?{return Ok(false)}
    let at=now().to_string();
    db.rows("INSERT OR IGNORE INTO kg_nodes VALUES(?,?,?,?,?,?,(SELECT coalesce(max(revision),0)+1 FROM kg_history WHERE room=? AND id=?),?,?)",&[id,room.id(),label,&normalized(label)?,kind,sense,room.id(),id,&at,&at])?;
    Ok(true)
}
pub(super) fn extract(db:&Db,room:&LibraryContext,chunk:&str,digest:&str,rev:u64,ch:&parse::Chunk)->R<()>{
    let doc=db.scalar("SELECT doc FROM lib_chunks WHERE id=?",&[chunk])?;
    let mut offset=ch.start;
    for part in ch.text.split_inclusive('\n'){
        let line=part.trim_end_matches(['\n','\r']);let fields:Vec<_>=line.split(" | ").collect();
        let decoded=match fields.as_slice(){
            ["entity",kind,label,sense,alias]=>{
                let k:NodeKind=serde_json::from_value(json!(kind)).map_err(|_|"unknown fixture entity kind")?;
                Some((tag(k),*label,*sense,*alias))
            }
            ["fact",label]=>Some((tag(NodeKind::KnowledgeFact),*label,"document claim","")),
            _=>None
        };
        if let Some((kind,label,sense,alias))=decoded{
            text(label,360)?;text(sense,120)?;if !alias.is_empty(){text(alias,120)?}
            let norm=normalized(label)?;
            // A verbatim fact can have multiple independent source occurrences. Named entities remain source-specific.
            let id=if kind=="knowledge-fact"{identity(json!([room,"fact",label]))}else{identity(json!([room,"entity",doc,kind,norm,sense]))};
            let prefix=if fields[0]=="fact" { "fact | ".len() }else{"entity | ".len()+fields[1].len()+" | ".len()};
            let begin=offset+prefix;let end=begin+label.len();
            let reference=identity(json!([doc,begin,end,kind,label]));
            if !denied(db,room,"source",&reference)? && note_node(db,room,&id,label,&kind,sense)?{
                db.rows("INSERT OR IGNORE INTO kg_refs(id,node,chunk,src_rev,digest,start,end,alias,alias_norm) VALUES(?,?,?,?,?,?,?,?,?)",
                     &[&reference,&id,chunk,&rev.to_string(),digest,&begin.to_string(),&end.to_string(),alias,&normalized(alias)?])?;
            }
        }
        offset+=part.len();
    }Ok(())
}
fn verify_node(db:&Db,room:&LibraryContext,id:&str,rev:u64)->R<Vec<String>>{
    first(db.rows("SELECT id,label,kind,sense,revision FROM kg_active WHERE room=? AND id=? AND revision=?",&[room.id(),id,&rev.to_string()])?)
}
pub(super) fn evidence(db:&Db,room:&LibraryContext,id:&str)->R<Value>{
    let n=first(db.rows("SELECT label,kind,sense,revision,created,updated FROM kg_active WHERE room=? AND id=?",&[room.id(),id])?)?;
    let refs=db.rows("SELECT r.chunk,r.event,r.memory,r.src_rev,r.digest,r.start,r.end,r.alias,r.mrev FROM kg_sources r WHERE r.node=? AND r.state='reviewed' ORDER BY r.id LIMIT 8",&[id])?;
    let mut sources=vec![];for r in refs{
        let mut v=if !r[0].is_empty(){let mut cite=citation(db,room,&r[0])?;cite.as_object_mut().unwrap().remove("text");cite}else{json!({"event":r[1],"memory":r[2],"event_revision":num(&r[3])?,"memory_revision":num(&r[8])?,"hash":r[4]})};
        v["occurrence"]=json!([num(&r[5])?,num(&r[6])?]);v["alias"]=json!(r[7]);sources.push(v)
    }
    Ok(json!({"id":id,"label":n[0],"kind":n[1],"sense":n[2],"revision":num(&n[3])?,"created":n[4],"updated":n[5],"scope":room.scope(),"sources":sources,"confidence":{"basis":"reviewed-source","score":null},"verification":if n[1]=="hypothesis"{"unverified-hypothesis"}else{"reviewed-evidence"}}))
}
fn edge(db:&Db,room:&LibraryContext,src:&str,dst:&str,kind:Relation,chunk:&str,proposal:&str)->R<String>{
    if src==dst{return Err("distinct endpoints required".into())}
    let name=tag(kind);
    let origin=if chunk.is_empty(){proposal.to_owned()}else{db.scalar("SELECT doc FROM lib_chunks WHERE id=?",&[chunk])?};
    let id=identity(json!([room,src,dst,name,origin]));
    if denied(db,room,"edge",&id)?{return Err("relationship previously withdrawn".into())}
    let t=now().to_string();db.rows("INSERT OR IGNORE INTO kg_edges VALUES(?,?,?,?,?,(SELECT coalesce(max(revision),0)+1 FROM kg_history WHERE room=? AND id=?),'pending',NULLIF(?,''),NULLIF(?,''),?,?)",&[&id,room.id(),src,dst,&name,room.id(),&id,chunk,proposal,&t,&t])?;
    Ok(id)
}
#[derive(Deserialize)]
#[serde(tag="op",rename_all="kebab-case",deny_unknown_fields)]
pub enum GraphAction{
    ReviewSource{id:String,revision:u64,accept:bool},ReviewEdge{id:String,revision:u64,accept:bool},
    Relabel{id:String,revision:u64,label:String},DeleteNode{id:String,revision:u64},DeleteEdge{id:String,revision:u64},
    Propose{src:String,src_rev:u64,dst:String,dst_rev:u64,kind:Relation,chunk:String},
    FromDocument{id:String,revision:u64},
    Merge{keep:String,revision:u64,other:String,other_revision:u64},Dream{proposal:String}
}
impl Host{
    pub fn graph_change(&self,c:&Caller,l:&Lease,action:GraphAction)->R<String>{
        self.library_tx(c,l,Purpose::Library,true,|db,room,_|{
            match action{
                GraphAction::ReviewSource{id,revision,accept}=>{
                    let row=first(db.rows("SELECT n.id FROM kg_sources r JOIN kg_nodes n ON n.id=r.node WHERE r.id=? AND n.room=? AND n.revision=? AND r.state='pending'",&[&id,room.id(),&revision.to_string()])?)?;
                    let node=&row[0];
                    if accept {
                        db.rows("UPDATE kg_refs SET state='reviewed' WHERE id=?",&[&id])?;
                        db.rows("UPDATE kg_nodes SET revision=revision+1,updated=? WHERE id=?",&[&now().to_string(),node])?;
                    }else{
                        db.rows("INSERT OR IGNORE INTO kg_denied VALUES(?,'source',?)",&[room.id(),&id])?;
                        // The removal trigger advances the remaining node or records its withdrawal.
                        db.rows("DELETE FROM kg_refs WHERE id=?",&[&id])?;
                    }
                    history(db,room,node,revision+1,if accept{"review-source"}else{"reject-source"})?;
                    Ok(node.clone())
                }
                GraphAction::FromDocument{id,revision}=>{
                    first(db.rows("SELECT id FROM lib_docs WHERE id=? AND room=? AND revision=? AND archived=0",&[&id,room.id(),&revision.to_string()])?)?;
                    let chunks=db.rows("SELECT id,body FROM lib_chunks WHERE doc=? AND rev=? ORDER BY seq LIMIT 128",&[&id,&revision.to_string()])?;
                    for chunk in chunks{
                        for line in chunk[1].lines(){
                            let f:Vec<_>=line.split(" | ").collect();
                            if let ["edge",left,kind,right]=f.as_slice(){
                                let relation:Relation=serde_json::from_value(json!(kind)).map_err(|_|"unsupported relationship")?;
                                let resolve=|label:&str|db.rows("SELECT DISTINCT n.id FROM kg_active n JOIN kg_sources r ON r.node=n.id JOIN lib_chunks c ON c.id=r.chunk WHERE c.doc=? AND n.room=? AND n.norm=? AND r.state='reviewed' LIMIT 2",&[&id,room.id(),&normalized(label)?]);
                                let a=resolve(left)?;let b=resolve(right)?;
                                if a.len()==1 && b.len()==1 && a[0]!=b[0]{
                                    let result=edge(db,room,&a[0][0],&b[0][0],relation,&chunk[0],"");
                                    if let Err(reason)=result{if reason!="relationship previously withdrawn"{return Err(reason)}}
                                }
                            }
                        }
                    }Ok(id)
                }
                GraphAction::Propose{src,src_rev,dst,dst_rev,kind,chunk}=>{
                    let a=verify_node(db,room,&src,src_rev)?;let b=verify_node(db,room,&dst,dst_rev)?;let cite=citation(db,room,&chunk)?;
                    let doc=cite["document"].as_str().ok_or("missing document")?;
                    for (id,label) in [(&src,&a[1]),(&dst,&b[1])] {
                        let matches=db.rows("SELECT DISTINCT n.id FROM kg_active n JOIN kg_sources r ON r.node=n.id JOIN lib_chunks c ON c.id=r.chunk WHERE n.room=? AND n.norm=? AND c.doc=? AND r.state='reviewed' LIMIT 2",&[room.id(),&normalized(label)?,doc])?;
                        if matches.len()!=1 || &matches[0][0]!=id {return Err("ambiguous or unrelated source endpoint".into())}
                    }
                    let needed=format!("edge | {} | {} | {}",a[1],tag(kind),b[1]);
                    if !cite["text"].as_str().unwrap_or("").lines().any(|line|line.trim()==needed){return Err("source does not support directed relation".into())}
                    edge(db,room,&src,&dst,kind,&chunk,"")
                }
                GraphAction::ReviewEdge{id,revision,accept}=>{
                    first(db.rows("SELECT id FROM kg_visible_edges WHERE room=? AND id=? AND state='pending' AND revision=?",&[room.id(),&id,&revision.to_string()])?)?;
                    if accept{db.rows("UPDATE kg_edges SET state='reviewed',revision=revision+1,updated=? WHERE id=?",&[&now().to_string(),&id])?;}
                    else{db.rows("INSERT OR IGNORE INTO kg_denied VALUES(?,'edge',?)",&[room.id(),&id])?;db.rows("DELETE FROM kg_edges WHERE id=?",&[&id])?;}
                    history(db,room,&id,revision+1,if accept{"review-edge"}else{"reject-edge"})?;Ok(id)
                }
                GraphAction::Relabel{id,revision,label}=>{
                    text(&label,360)?;verify_node(db,room,&id,revision)?;
                    // Every active source must independently support the new display label.
                    let sources=db.rows("SELECT r.alias,c.body,c.start,r.start,r.end FROM kg_sources r LEFT JOIN lib_chunks c ON c.id=r.chunk WHERE r.node=? AND state='reviewed' LIMIT 65",&[&id])?;
                    if sources.is_empty() || sources.len()>64 {return Err("unsupported label evidence".into())}
                    for r in sources {
                        let chunk_start=num(&r[2])? as usize;
                        let begin=(num(&r[3])? as usize).checked_sub(chunk_start).ok_or("source span")?;
                        let end=(num(&r[4])? as usize).checked_sub(chunk_start).ok_or("source span")?;
                        if r[0]!=label && r[1].get(begin..end)!=Some(label.as_str()){return Err("label is not supported by every current source".into())}
                    }
                    db.rows("UPDATE kg_nodes SET label=?,norm=?,revision=revision+1,updated=? WHERE id=?",&[&label,&normalized(&label)?,&now().to_string(),&id])?;
                    history(db,room,&id,revision+1,"source-backed-relabel")?;Ok(id)
                }
                GraphAction::DeleteNode{id,revision}=>{
                    verify_node(db,room,&id,revision)?;db.rows("INSERT OR IGNORE INTO kg_denied VALUES(?,'node',?)",&[room.id(),&id])?;
                    db.rows("DELETE FROM kg_nodes WHERE id=?",&[&id])?;history(db,room,&id,revision+1,"delete-node")?;Ok(id)
                }
                GraphAction::DeleteEdge{id,revision}=>{
                    first(db.rows("SELECT id FROM kg_visible_edges WHERE id=? AND room=? AND revision=?",&[&id,room.id(),&revision.to_string()])?)?;
                    db.rows("INSERT OR IGNORE INTO kg_denied VALUES(?,'edge',?)",&[room.id(),&id])?;
                    db.rows("DELETE FROM kg_edges WHERE id=?",&[&id])?;history(db,room,&id,revision+1,"delete-edge")?;Ok(id)
                }
                GraphAction::Merge{keep,revision,other,other_revision}=>{
                    let a=verify_node(db,room,&keep,revision)?;let b=verify_node(db,room,&other,other_revision)?;
                    if keep==other||normalized(&a[1])?!=normalized(&b[1])? || a[2..4]!=b[2..4]{return Err("conflicting or ambiguous identities".into())}
                    if db.scalar("SELECT EXISTS(SELECT 1 FROM kg_edges WHERE src=? OR dst=?)",&[&other,&other])?=="1"{return Err("review dependent edges before merging".into())}
                    db.rows("UPDATE kg_refs SET node=? WHERE node=?",&[&keep,&other])?;
                    db.rows("INSERT OR IGNORE INTO kg_denied VALUES(?,'node',?)",&[room.id(),&other])?;db.rows("DELETE FROM kg_nodes WHERE id=?",&[&other])?;
                    db.rows("UPDATE kg_nodes SET revision=revision+1,updated=? WHERE id=?",&[&now().to_string(),&keep])?;
                    history(db,room,&keep,revision+1,&format!("merge/{other}"))?;history(db,room,&other,other_revision+1,&format!("merged-into/{keep}"))?;Ok(keep)
                }
                GraphAction::Dream{proposal}=>{
                    self.auth.guard(c,l,Purpose::Dream,|_|Ok(()))?;
                    let(reason,pair)=crate::dreaming::reviewed_pair(db,room.research.ok_or("research room required")?,&proposal)?;
                    let mut ids=vec![];
                    for v in pair{
                        let string=|key:&str|v[key].as_str().ok_or("missing source");
                        let event=string("event")?;let memory=string("memory")?;let label=string("statement")?;let id=identity(json!([room,"memory",memory]));
                        let kind=match string("class")?{"preference"=>NodeKind::Preference,"solution"=>NodeKind::Solution,"experience"=>NodeKind::Experience,"error"=>NodeKind::Error,"procedure"=>NodeKind::Procedure,"progress"=>NodeKind::LearningGoal,_=>NodeKind::KnowledgeFact};
                        if !note_node(db,room,&id,label,&tag(kind),"reviewed learning")?{return Err("withdrawn endpoint".into())}
                        let reference=identity(json!([id,event,v["revision"]]));
                        db.rows("INSERT OR IGNORE INTO kg_refs(id,node,event,memory,mrev,src_rev,digest,start,end,alias,alias_norm,state) VALUES(?,?,?,?,?,?,?,0,?,'','','reviewed')",
                            &[&reference,&id,event,memory,&v["memory_revision"].to_string(),&v["revision"].to_string(),string("digest")?,&label.len().to_string()])?;
                        evidence(db,room,&id)?;ids.push(id);
                    }
                    // Some Phase 5 labels have no direction witness. Keep those relationships non-causal.
                    let relation=if reason=="same-topic"{Relation::SameTopic}else{Relation::RelatedTo};
                    edge(db,room,&ids[0],&ids[1],relation,"",&proposal)
                }
            }
        })
    }
    pub fn graph_search(&self,c:&Caller,l:&Lease,query:&str,kind:Option<NodeKind>)->R<Value>{
        let _foreground=self.dreaming.foreground();
        if query.len()>256{return Err("query length".into())}
        self.library_tx(c,l,Purpose::Library,false,|db,room,_|{
            let started=Instant::now();
            db.interruptible(||started.elapsed()>Duration::from_millis(500)||self.library_cancelled(c,l),||{
            let q=normalized(query)?;let k=kind.map(tag).unwrap_or_default();
            let rows=if q.is_empty(){
                db.rows("SELECT id,label,kind,sense,revision FROM kg_active WHERE room=? AND (?='' OR kind=?) ORDER BY norm,id LIMIT 64",&[room.id(),&k,&k])?
            }else{
                retrieve::matching_nodes(db,room,&q,&k,64)?
            };
            Ok(json!(rows))
            })
        })
    }
    pub fn graph_node(&self,c:&Caller,l:&Lease,id:&str)->R<Value>{
        self.library_tx(c,l,Purpose::Library,false,|db,room,_|{let mut v=evidence(db,room,id)?;
            v["history"]=json!(db.rows("SELECT revision,action,at FROM kg_history WHERE room=? AND id=? ORDER BY revision DESC LIMIT 32",&[room.id(),id])?);
            let mut links=Vec::new();
            for endpoint in ["src","dst"] {
                let sql=format!("SELECT id,src,dst,kind,state,revision,chunk,proposal FROM kg_visible_edges WHERE room=? AND {endpoint}=? ORDER BY state,id LIMIT 64");
                links.extend(db.rows(&sql,&[room.id(),id])?);
            }
            links.sort_by(|a,b|(&a[4],&a[0]).cmp(&(&b[4],&b[0])));
            links.truncate(64);v["edges"]=json!(links);Ok(v)})
    }
}
