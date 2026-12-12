//! Cross-chat operations accept a room capability issued by the native fixture host.
use crate::{
    authority::Binding, repository::{check, erase, version},
    sql::{Db, R},
    *,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum Room {
    AlphaA,
    AlphaB,
    Beta,
    GlobalA,
    GlobalB,
    WriterA,
    WriterB,
    Editor,
    PersonalA,
    PersonalB,
    OtherOwner,
    Private,
}
impl Room {
    pub fn id(self) -> &'static str {
        match self {
            Self::AlphaA => "alpha-a",
            Self::AlphaB => "alpha-b",
            Self::Beta => "beta",
            Self::GlobalA => "global-a",
            Self::GlobalB => "global-b",
            Self::WriterA => "writer-a",
            Self::WriterB => "writer-b",
            Self::Editor => "editor",
            Self::PersonalA => "personal-a",
            Self::PersonalB => "personal-b",
            Self::OtherOwner => "other-owner",
            Self::Private => "private",
        }
    }
    pub fn scope(self) -> Scope {
        let mut scope =
            Scope {
                kind: "project".into(),
                project: Some("pilot".into()),
                persona: None,
                room: None,
            };
        match self {
            Self::Beta => scope.project = Some("beta".into()),
            Self::GlobalA | Self::GlobalB => {
                scope.kind = "global".into();
                scope.project = None;
            }
            Self::WriterA | Self::WriterB | Self::Editor => {
                scope.kind = "persona".into();
                scope.persona =
                    Some(if self == Self::Editor {
                                "editor"
                            } else { "writer" }.into());
            }
            Self::PersonalA | Self::PersonalB => {
                scope.kind = "conversation".into();
                scope.room = Some(self.id().into());
            }
            Self::Private => scope.kind = "private".into(),
            _ => (),
        }
        scope
    }
    pub(crate) fn owner(self) -> &'static str {
        if self == Self::OtherOwner {
            "account/fixture-other"
        } else { "device/pilot-three" }
    }
}
impl Host {
    #[cfg(test)]
    pub(crate) fn approve_room(&self,c:Caller,room:Room,index:bool,prompt:impl FnOnce()->R<bool>,current:impl FnOnce()->R<Caller>)->R<Lease>{
        let ticket=self.begin_room(&c,room)?;
        self.finish_room(ticket,c,room,index,prompt,current)
    }

    pub(crate) fn begin_room(&self, c: &Caller, room: Room) -> R<u64> {
        if c.app != APP || c.webview != WINDOW { return Err("untrusted window".into()) }
        let ticket = self.auth.begin_room_transition()?;
        if room == Room::Private { return Err("private chat has no persistent memory".into()) }
        Ok(ticket)
    }

    #[cfg(test)]
    pub(crate) fn finish_room(&self,ticket:u64,c:Caller,room:Room,index_opt_in:bool,
        native_prompt:impl FnOnce()->R<bool>,current:impl FnOnce()->R<Caller>)->R<Lease>{
        self.finish_room_access(ticket,c,room,index_opt_in,false,native_prompt,current)
    }
    #[cfg(test)]
    pub(crate) fn finish_room_access(&self,ticket:u64,c:Caller,room:Room,index_opt_in:bool,learning:bool,
        native_prompt:impl FnOnce()->R<bool>,current:impl FnOnce()->R<Caller>)->R<Lease>{
        self.finish_room_options(ticket,c,room,index_opt_in,learning,false,native_prompt,current)
    }
    #[cfg(test)]
    pub(crate) fn finish_room_options(&self,ticket:u64,c:Caller,room:Room,index_opt_in:bool,learning:bool,dream:bool,
        native_prompt:impl FnOnce()->R<bool>,current:impl FnOnce()->R<Caller>)->R<Lease>{
        self.finish_room_library(ticket,c,room,index_opt_in,learning,dream,false,native_prompt,current)
    }
    pub(crate) fn finish_room_library(&self,ticket:u64,c:Caller,room:Room,index_opt_in:bool,learning:bool,dream:bool,library:bool,
        native_prompt:impl FnOnce()->R<bool>,current:impl FnOnce()->R<Caller>)->R<Lease>{
        if library && !index_opt_in{return Err("library requires source indexing consent".into())}
        if dream && !index_opt_in {return Err("dreaming requires explicit room source access".into())}
        if learning && !index_opt_in{return Err("learning requires explicit source access".into())}
        if room==Room::Private || self.auth.ticket()? !=ticket {return Err("approval expired".into())}
        if !native_prompt()? || current()? != c {
            return Err("chat approval declined".into())
        }
        let mut purposes = vec![Purpose::ChatRecall,Purpose::ChatManage];
        if index_opt_in { purposes.push(Purpose::ChatIndex); }
        if library {purposes.push(Purpose::Library);}
        if dream {purposes.push(Purpose::Dream);}
        if learning {purposes.push(Purpose::Learn); }
        let binding =
            Binding {
                owner: room.owner().into(),
                scope: room.scope(),
                private: false,
                purposes,
            };
        let l =
            self.auth.issue(ticket, c.clone(), binding,
                    Duration::from_secs(900), Some(room))?;
        self.transaction(&c, &l, Purpose::ChatManage, true,
                    |db, _|
                        {
                            db.rows("INSERT OR IGNORE INTO chat_rooms(id) VALUES(?)",
                                    &[room.id()])?;
                            if db.scalar("SELECT deleted FROM chat_rooms WHERE id=?",
                                            &[room.id()])? == "1" {
                                return Err("conversation removed".into())
                            }
                            Ok(())
                        }).map_err(|e| { self.auth.revoke_lease(&l); e })?;
        Ok(l)
    }
    pub(crate) fn room_tx<T>(&self, c: &Caller, l: &Lease, p: Purpose,
        mutate: bool, f: impl FnOnce(&Db, Room, &Binding) -> R<T>) -> R<T> {
        let room = self.auth.room(c, l)?;
        self.transaction(c, l, p, mutate,
            |db, b|
                {
                    if b.owner != room.owner() || b.scope != room.scope() ||
                            b.private {
                        return Err("invalid room binding".into())
                    }
                    if db.scalar("SELECT enabled FROM chat_rooms WHERE id=? AND deleted=0",
                                    &[room.id()])? != "1" {
                        return Err("memory disabled for this conversation".into())
                    }
                    f(db, room, b)
                })
    }
    pub fn enable_room(&self, c: &Caller, l: &Lease, enabled: bool) -> R<()> {
        let room = self.auth.room(c, l)?;
        self.transaction(c, l, Purpose::ChatManage, true,
            |db, _|
                {
                    db.rows("UPDATE chat_rooms SET enabled=? WHERE id=? AND deleted=0 AND enabled<>?",
                            &[if enabled { "1" } else { "0" }, room.id(),
                                        if enabled { "1" } else { "0" }])?;
                    Ok(())
                })?;
        if !enabled && (self.auth.guard(c,l,Purpose::Dream,|_| Ok(())).is_ok() || self.auth.guard(c,l,Purpose::Library,|_|Ok(())).is_ok()){
            self.auth.revoke_lease(l);
        }
        Ok(())
    }
    pub fn remove_source_room(&self, c: &Caller, l: &Lease) -> R<()> {
        let room = self.auth.room(c, l)?;
        self.transaction(c, l, Purpose::ChatManage, true,
            |db, _|
                {
                    crate::chat_history::detach(db, room.id(), None)?;
                    db.rows("DELETE FROM chat_messages WHERE room=?",
                            &[room.id()])?;
                    db.rows("UPDATE chat_rooms SET enabled=0,deleted=1 WHERE id=?",
                            &[room.id()])?;
                    Ok(())
                })
    }
    pub fn forget_chat_memory(&self, c: &Caller, l: &Lease, id: &str,
        rev: u64) -> R<()> {
        self.room_tx(c, l, Purpose::ChatManage, true,
            |db, _, _|
                {
                    let r = check(db, id, rev)?;
                    if r.sensitive { return Err("unavailable".into()) }
                    erase(db, id)
                })
    }
    pub fn pin_chat_memory(&self, c: &Caller, l: &Lease, id: &str, rev: u64,
        pinned: bool) -> R<()> {
        self.room_tx(c, l, Purpose::ChatManage, true,
            |db, room, _|
                {
                    let r = check(db, id, rev)?;
                    if r.sensitive ||
                            !matches!(r.status.as_str(),"active"|"verified") {
                        return Err("unavailable".into())
                    }
                    if r.pinned != pinned {
                        db.rows("UPDATE memories SET pinned=?, revision=revision+1,updated=? WHERE id=?",
                                &[if pinned { "1" } else { "0" }, &now().to_string(), id])?;
                        version(db, id, "user", &format!("room/{}/pin",room.id()))?;
                    }
                    Ok(())
                })
    }
}

pub use crate::chat_history::{Message, Role, Candidate, Class, WriteKind};
pub use crate::chat_retrieval::{
    Retriever, SearchReport, Model, EncoderSignature, VectorStamp,
};
