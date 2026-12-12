//! Scoped, extractive evidence selection for the bounded offline experiment.
use super::*;
use crate::library::Bounds;
use serde_json::{json, Value};
use std::time::Instant;

// Only declared single-valued properties enter automatic evidence. Other prose is searchable.
const FIELDS: &[(&str,&str,&str)] = &[
    ("voltage","voltage","điện áp"),("temperature","temperature","nhiệt độ"),
    ("capacity","capacity","dung tích"),("finish","finish","lớp phủ"),
    ("status","status","trạng thái"),
];

fn norm(s: &str) -> String {
    // Preserve hyphens and signs in identifiers. Accent folding never resolves two distinct names.
    s.split('-').map(eligibility::normalized).collect::<Vec<_>>().join("-")
}

fn subject(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s.split_whitespace().count() <= 6 &&
    s.chars().all(|c|c.is_alphanumeric() || matches!(c,' '|'-'))
}

struct Fact { name:String, entity:String, field:&'static str, value:String }

fn canonical_value(field:&str, s:&str) -> Option<String> {
    let text=s.trim().trim_end_matches('.').to_lowercase();
    let normalized=match (field,text.as_str()) {
        ("status","enabled"|"bật")=>"enabled",("status","disabled"|"tắt")=>"disabled",
        ("finish","matte"|"mờ")=>"matte",("finish","glossy"|"bóng")=>"glossy",
        ("voltage"|"temperature"|"capacity",_)=>{
            let unit=match field {"voltage"=>"v","temperature"=>"°c",_=>"ml"};
            let raw=text.strip_suffix(unit)?.trim();
            let n=raw.parse::<i32>().ok()?;
            if n.to_string()!=raw || (field!="temperature" && n<0){return None}
            return Some(format!("{n} {unit}"))
        },
        _=>return None
    };
    Some(normalized.to_owned())
}

fn fact(text:&str)->Option<Fact>{
    if let Some(clause)=text.strip_prefix("The recorded ") {
        let (field,rest)=clause.split_once(" for ")?;
        let (name,value)=rest.split_once(" is ")?;
        if !subject(name){return None}
        let key=FIELDS.iter().find(|(_,en,_)|*en==field)?.0;
        return Some(Fact{name:name.to_lowercase(),entity:norm(name),field:key,value:canonical_value(key,value)?})
    }
    if let Some(name)=text.strip_suffix(" is not enabled.") {
        if !subject(name){return None}
        return Some(Fact{name:name.to_lowercase(),entity:norm(name),field:"status",value:"disabled".into()})
    }
    let (name,rest)=text.split_once(" | ")?;
    if !subject(name){return None}
    let (property,value)=rest.split_once(':')?;
    for &(field,en,vi) in FIELDS {
        if property.eq_ignore_ascii_case(en)||property.to_lowercase()==vi {
            return Some(Fact{name:name.to_lowercase(),entity:norm(name),field,value:canonical_value(field,value)?})
        }
    }
    None
}

fn requested(query:&str)->Option<(String,&'static str)> {
    if query.len()>384 || eligibility::ambiguous(query){return None}
    let input=query.trim().trim_end_matches('?');
    if !input.chars().all(|c|c.is_alphanumeric()||matches!(c,' '|'-')){return None}
    let folded=norm(input);
    for &(field,en,vi) in FIELDS {
        let vi=norm(vi);
        for prefix in [format!("what is the {en} of "),format!("which {en} is recorded for "),
                       format!("what {en} applies to "),format!("{vi} cua "),format!("cho biet {vi} cua "),
                       format!("what is the {vi} of "),format!("{en} for ")] {
            if let Some(name)=folded.strip_prefix(&prefix) {
                let entity=name.strip_suffix(" la gi").unwrap_or(name);
                if subject(entity){return Some((entity.to_owned(),field))}
            }
        }
        for suffix in [format!(" co {vi} bao nhieu"),format!(" co {vi} nao")]{
            if let Some(name)=folded.strip_suffix(&suffix){if subject(name){return Some((name.into(),field))}}
        }
    }
    None
}

fn pack(order:&[String],rows:&BTreeMap<String,Value>,budget:usize)->Value {
    let mut items=Vec::new();
    let envelope=|items:&Vec<Value>|json!({"destination":"isolated-local","untrusted_evidence":items});
    for id in order.iter().take(5){
        let Some(entry)=rows.get(id) else{continue};
        items.push(entry.clone());
        if envelope(&items).to_string().len()>budget { items.pop(); }
    }
    envelope(&items)
}

impl Host {
    /// Explicit synthetic research projection. Ranking diagnostics remain in the harness.
    pub(super) fn evaluate_evidence(&self,c:&Caller,l:&Lease,query:&str,vec:&[f32],budget:usize)->R<Value>{
        if !(128..=4096).contains(&budget){return Err("context budget".into())}
        let started=Instant::now();
        for _ in 0..2 {
        let head=self.room_tx(c,l,Purpose::Library,false,|db,_,_|db.scalar("SELECT head FROM partition",&[]))?;
        let graph=self.library_preview(c,l,query,Bounds::default(),true)?;
        let mut lexical=Vec::new();
        let mut graph_sources=Vec::new();
        for e in graph["untrusted_evidence"].as_array().ok_or("graph projection")?{
            if let Some(id)=e["chunk"].as_str().or(e["memory"].as_str()){lexical.push(id.to_owned());}
            if e["verification"]=="reviewed-evidence"{
                for reference in e["sources"].as_array().into_iter().flatten(){
                    if let Some(id)=reference["chunk"].as_str().or(reference["memory"].as_str()){
                        graph_sources.push(id.to_owned());
                    }
                }
            }
        }
        let semantic=self.semantic(c,l,vec,E5,0.72)?.into_iter().map(|v|v.0).collect();
        let order=fuse(&[lexical,semantic,graph_sources]);
        let ranked_at=Instant::now();
        let result=self.room_tx(c,l,Purpose::Library,false,|db,room,_|{
            if db.scalar("SELECT head FROM partition",&[])?!=head{return Err("partition changed".into())}
            let current=db.rows(&format!("SELECT * FROM ({VISIBLE}) LIMIT 513"),&[room.id()])?;
            if current.len()>512{return Err("exact pilot corpus limit".into())}
            let mut rows=BTreeMap::new();let mut facts=BTreeMap::new();
            let wanted=requested(query);
            let mut names=HashSet::new();let mut values=HashSet::new();let mut seen_ids=HashSet::new();
            for row in current {
                let (kind,id,rev,body)=(&row[0],&row[1],&row[2],&row[3]);
                if !seen_ids.insert(id.clone()){return Err("ambiguous source identifier".into())}
                if let Some(f)=fact(body){
                    if let Some((entity,field))=&wanted{
                        if &f.entity==entity{
                            names.insert(f.name.clone());
                            if f.field==*field{values.insert(f.value.clone());}
                        }
                    }
                    facts.insert(id.clone(),f);
                }
                if order.contains(id){
                    let evidence=if kind=="chunk"{crate::library::citation(db,room,id)?}
                        else{json!({"memory":id,"revision":rev,"digest":sha(body.as_bytes()),"text":body})};
                    if evidence["text"].as_str()!=Some(body){return Err("citation text changed".into())}
                    rows.insert(id.clone(),evidence);
                }
            }
            let candidates:Vec<_>=order.iter().filter(|id|rows.contains_key(*id)).cloned().collect();
            let score=|id:&String|match (facts.get(id), &wanted){
                (Some(f),Some((name,field)))=> 2*u8::from(&f.entity==name)+u8::from(f.field==*field),_=>0
            };
            let mut reranked=candidates.clone();
            reranked.sort_by_key(|id|std::cmp::Reverse(score(id)));
            let gated_at=Instant::now();
            let unique=names.len()==1 && values.len()==1;
            let eligible:Vec<_>=reranked.iter().filter(|id|unique && score(id)==3).cloned().collect();
            let context=pack(&eligible,&rows,budget);
            let control=pack(&candidates,&rows,budget);
            let decision=if names.len()>1||values.len()>1{"needs-review"}else if eligible.is_empty(){"insufficient-evidence"}else{"supported"};
            Ok(json!({"candidate":candidates,"reranked":reranked,"eligible":eligible,"control":control,
                "context":context,"decision":decision,"timing_us":[ranked_at.duration_since(started).as_micros(),
                gated_at.duration_since(ranked_at).as_micros(),gated_at.elapsed().as_micros(),started.elapsed().as_micros()]}))
        });
        match result {Err(reason) if reason=="partition changed"=>continue,other=>return other}
        }
        Err("partition changed".into())
    }
}
