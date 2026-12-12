use crate::{repository::{erase, insert}, sql::{Db, R}, Caller, Entry, Host, Lease, Purpose};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Turn {
    pub id: String, pub sequence: u64, pub question: String, pub answer: String, pub sources: Vec<Value>,
}

/// Bound serialized context, including escape expansion. Preserve a prefix of
/// the most recent long answer when the whole turn would exceed the budget.
pub(crate) fn history_context(turns: &[Turn]) -> Vec<Value> {
    let mut history = Vec::new();
    for turn in turns.iter().rev().take(4) {
        let mut answer = turn.answer.as_str();
        let mut question = turn.question.as_str();
        loop {
            history.push(serde_json::json!({"question": question, "answer": answer}));
            if serde_json::to_vec(&history).is_ok_and(|bytes| bytes.len() <= 4096) { break }
            history.pop();
            if !history.is_empty() { history.reverse(); return history }
            let field = if answer.len() > question.len() { &mut answer } else { &mut question };
            let end = field.char_indices().nth(field.chars().count()/2).map_or(0, |(i,_)|i);
            *field = &field[..end];
        }
    }
    history.reverse();
    history
}

/// Check the whole evidence record, including citation metadata from older
/// projects. Reject unexpected nested values instead of silently forwarding them.
pub(crate) fn check_sources(sources: &[Value]) -> R<()> {
    if sources.len() > 6 || serde_json::to_vec(sources).map_err(|_| "invalid citations")?.len() > 4096 {
        return Err("context budget".into())
    }
    for source in sources {
        let fields = source.as_object().ok_or("invalid citation")?;
        for (name,value) in fields {
            match name.as_str() {
                "revision" | "document_revision" | "start" if value.is_u64() => (),
                "excerpt" | "kind" | "source" | "document" | "chunk" | "hash" =>
                    crate::text(value.as_str().ok_or("invalid citation field")?,1024)?,
                _ => return Err("invalid citation field".into()),
            }
        }
        crate::text(source["excerpt"].as_str().ok_or("missing citation excerpt")?,1024)?;
    }
    Ok(())
}

fn uuid(value: &str) -> R<()> {
    if Uuid::parse_str(value).is_ok_and(|id| id.get_version_num()==4 && id.to_string()==value) { Ok(()) }
    else { Err("invalid conversation identifier".into()) }
}

// Each continuation can depend on all earlier turns. Withdraw the affected
// suffix and any derived memories in the same transaction as source mutation.
// Further dependent conversations are found on the next iteration.
fn remove_suffix(db: &Db, conversation: &str, seq: &str) -> R<()> {
    for row in db.rows("SELECT p.memory FROM protected_suggestions p JOIN protected_turns t ON t.id=p.turn
        JOIN memories m ON m.id=p.memory WHERE t.conversation=? AND t.seq>=?", &[conversation,seq])? {
        erase(db,&row[0])?;
    }
    db.rows("DELETE FROM protected_turns WHERE conversation=? AND seq>=?", &[conversation,seq])?;
    Ok(())
}
pub(crate) fn remove_stale(db: &Db) -> R<()> {
    loop {
        let rows=db.rows("SELECT t.conversation,min(t.seq) FROM protected_turns t JOIN protected_invalid i ON i.turn=t.id GROUP BY t.conversation LIMIT 1",&[])?;
        let Some(row)=rows.first() else {return Ok(())};
        remove_suffix(db,&row[0],&row[1])?;
    }
}

impl Host {
    fn chat_storage(&self) -> R<()> {
        if self.is_encrypted_storage() { Ok(()) } else { Err("encrypted transcript storage required".into()) }
    }
    pub(crate) fn conversations(&self,c:&Caller,l:&Lease)->R<Vec<Vec<String>>> {
        self.chat_storage()?;
        match self.transaction(c,l,Purpose::Read,false,|db,_| {
            if db.scalar("PRAGMA user_version",&[])?!="6" { return Ok(vec![]) }
            db.rows("SELECT conversation,count(*),max(stamp) FROM protected_turns GROUP BY conversation ORDER BY max(stamp) DESC,conversation",&[])
        }) { Err(e) if e==crate::repository::EMPTY_PARTITION=>Ok(vec![]), r=>r }
    }
    pub(crate) fn transcript(&self,c:&Caller,l:&Lease,id:&str)->R<Vec<Turn>> {
        self.chat_storage()?; uuid(id)?;
        self.transaction(c,l,Purpose::Read,false,|db,_|{
            let rows=db.rows("SELECT id,seq,question,answer,citations FROM protected_turns WHERE conversation=? ORDER BY seq",&[id])?;
            if rows.is_empty(){return Err("conversation unavailable".into())}
            rows.into_iter().map(|r| {
                crate::text(&r[2],2048)?;
                crate::text(&r[3],8192)?;
                let sources:Vec<Value>=serde_json::from_str(&r[4]).map_err(|_|"invalid citations")?;
                check_sources(&sources)?;
                Ok(Turn{id:r[0].clone(),sequence:r[1].parse().map_err(|_|"invalid turn order")?,
                    question:r[2].clone(),answer:r[3].clone(),sources})
            }).collect()
        })
    }
    pub(crate) fn store_turn<G>(&self,c:&Caller,l:&Lease,conversation:&str,parent:Option<&str>,question:&str,
        answer:&str,sources:&[Value],authorized:impl Fn()->R<G>) -> R<String> {
        self.chat_storage()?; uuid(conversation)?;
        crate::text(question,2048)?; crate::text(answer,8192)?;
        check_sources(sources)?;
        let citations=serde_json::to_string(sources).map_err(|_|"invalid citations")?;
        self.transaction_checked(c,l,Purpose::Write,true,&authorized,|db,_|{
            authorized()?;
            let previous=db.rows("SELECT id,seq FROM protected_turns WHERE conversation=? ORDER BY seq DESC LIMIT 1",&[conversation])?;
            if previous.first().map(|r|r[0].as_str())!=parent {return Err("conversation changed".into())}
            let seq=match previous.first(){Some(r)=>r[1].parse::<u64>().map_err(|_|"invalid turn order")?+1,None=>1};
            if seq>64 || (seq==1 && db.scalar("SELECT count(DISTINCT conversation) FROM protected_turns",&[])?.parse::<usize>().map_err(|_|"invalid count")?>=128){
                return Err("protected transcript capacity reached".into());
            }
            let id=Uuid::new_v4().to_string();
            db.rows("INSERT INTO protected_turns VALUES(?,?,?,?,?,?,?)",&[&id,conversation,&seq.to_string(),question,answer,&citations,&crate::now().to_string()])?;
            for source in sources {
                let kind=source["kind"].as_str().ok_or("source type")?;
                let key=source["source"].as_str().ok_or("source id")?;
                let rev=source["revision"].as_u64().ok_or("source revision")?.to_string();
                let (doc,doc_rev)=if kind=="relation" {(source["document"].as_str().ok_or("document id")?,source["document_revision"].as_u64().ok_or("document revision")?.to_string())}
                    else {(key,rev.clone())};
                db.rows("INSERT INTO protected_inputs VALUES(?,?,?,?,?,?,?,?)",&[&id,kind,key,&rev,doc,&doc_rev,
                    source["chunk"].as_str().unwrap_or(""),source["hash"].as_str().unwrap_or("")])?;
            }
            if !db.rows("SELECT 1 FROM protected_invalid WHERE turn=?",&[&id])?.is_empty(){return Err("source changed before save".into())}
            authorized()?; Ok(id)
        })
    }
    pub(crate) fn forget_conversation(&self,c:&Caller,l:&Lease,conversation:&str)->R<()> {
        self.chat_storage()?; uuid(conversation)?;
        self.transaction(c,l,Purpose::Delete,true,|db,_|remove_suffix(db,conversation,"1"))
    }
    pub(crate) fn propose_turn(&self,c:&Caller,l:&Lease,turn:&str)->R<String>{
        self.chat_storage()?; uuid(turn)?;
        self.transaction(c,l,Purpose::Write,true,|db,_|{
            let rows=db.rows("SELECT question,answer,citations FROM protected_turns WHERE id=?",&[turn])?;
            let row=rows.first().ok_or("turn unavailable")?;
            crate::text(&row[0],2048)?;
            crate::text(&row[1],8192)?;
            let sources:Vec<Value>=serde_json::from_str(&row[2]).map_err(|_|"invalid citations")?;
            check_sources(&sources)?;
            if let Some(prior)=db.rows("SELECT memory FROM protected_suggestions WHERE turn=?",&[turn])?.first(){return Ok(prior[0].clone())}
            let entry=Entry{id:Uuid::new_v4().to_string(),title:row[0].chars().take(96).collect(),content:row[1].clone(),
                kind:"hypothesis".into(),evidence:format!("protected-model-turn/{turn}"),tags:vec![],keywords:vec![],confidence:0.,sensitive:false,pinned:false};
            insert(db,&entry,"pending","local-model",crate::now(),crate::now())?;
            db.rows("INSERT INTO protected_suggestions VALUES(?,?)",&[turn,&entry.id])?; Ok(entry.id)
        })
    }
    pub(crate) fn consolidation_sources(&self,c:&Caller,l:&Lease)->R<Vec<Value>>{
        self.chat_storage()?;
        self.transaction(c,l,Purpose::Read,false,|db,_|{
            let rows=db.rows("SELECT m.id,m.revision,substr(m.content,1,240) FROM memories m WHERE m.status='verified' AND m.sensitive=0 AND EXISTS
                (SELECT 1 FROM sources s WHERE s.id=m.id AND s.revision=m.revision AND s.actor='user') ORDER BY m.updated DESC,m.id LIMIT 6",&[])?;
            let mut out=vec![];
            for r in rows {
                out.push(serde_json::json!({"kind":"memory","source":r[0],"revision":r[1].parse::<u64>().map_err(|_|"revision unavailable")?,"excerpt":r[2]}));
                if serde_json::to_vec(&out).map_err(|_|"context unavailable")?.len()>4096 {out.pop();break}
            }
            Ok(out)
        })
    }
}
