//! Manual-first pilot entry points. Ordinary text does not start a worker or look up evidence.
use super::*;
use crate::library::Bounds;
use serde_json::{json,Value};

pub struct ManualFirst<'a>{pub host:&'a Host}

impl ManualFirst<'_>{
    pub fn text_turn(&self,text:&str)->R<Value>{
        crate::text(text,4096)?;
        Ok(json!({"role":"user","content":text}))
    }
    pub fn remember(&self,c:&Caller,l:&Lease,id:&str,rev:u64)->R<Option<crate::cross_chat::Candidate>>{
        self.host.remember_explicit(c,l,id,rev)
    }
    pub fn search(&self,c:&Caller,l:&Lease,query:&str)->R<Value>{
        self.host.library_preview(c,l,query,Bounds::default(),true)
    }
}
