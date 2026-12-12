use crate::{sql::R, Caller, Host, Lease, Purpose, text};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize,Deserialize,Clone,Copy,Debug,PartialEq)]
#[serde(rename_all="kebab-case")]
pub enum MockDestination { Local, Remote, }
#[derive(Default)]
pub struct Transcript {
    generation: Option<u64>,
    protected: bool,
}
impl Transcript {
    pub fn preview(&mut self, host: &Host, c: &Caller, l: &Lease,
        dest: MockDestination, message: &str, budget: usize) -> R<Value> {
        self.dispatch(host, c, l, dest, message, budget,
            |mut payload|
                {
                    payload["assistant"] =
                        json!({"role":"assistant","text":"Synthetic reply received.","verification":"unverified"});
                    Ok(payload)
                })
    }

    pub(crate) fn dispatch(&mut self, host: &Host, c: &Caller, l: &Lease,
        dest: MockDestination, message: &str, budget: usize,
        transport: impl FnOnce(Value) -> R<Value>) -> R<Value> {
        host.require_capability(crate::capability::Capability::AutomaticContextInjection)?;
        text(message, 1024)?;
        if budget > 2048 { return Err("preview budget".into()) }
        host.auth.guard(c, l, Purpose::Context, |_| Ok(()))?;
        // A rotated grant starts an empty synthetic conversation. History is never replayed.
        if self.generation != Some(l.generation) {
            self.generation = Some(l.generation);
            self.protected = false
        }
        if dest == MockDestination::Remote && self.protected {
            return Err("protected conversation: start a fresh synthetic chat".into())
        }
        let mut evidence = Vec::new();
        if dest == MockDestination::Local {
            let message = message.trim();
            let mut end = message.len().min(256);
            while !message.is_char_boundary(end) { end -= 1; }
            let rows = match host.query(c, l, Purpose::Context, message[..end].trim(), 8) {
                Ok(rows) => rows,
                Err(reason) if reason == crate::repository::EMPTY_PARTITION => Vec::new(),
                Err(reason) => return Err(reason),
            };
            for row in rows {
                evidence.push(json!({"id":row.id,"revision":row.revision,"text":row.content}));
                if json!(&evidence).to_string().len() > budget {
                    evidence.pop();
                }
            }
        }
        host.auth.guard(c, l, Purpose::Context,
            |_|
                {
                    self.protected |= !evidence.is_empty();
                    transport(json!({"transport":"mock","destination":dest,"instruction":{"role":"user","text":message},
                                "untrusted_evidence":evidence,"protected":self.protected}))
                })
    }
    pub fn clear(&mut self) { *self = Self::default() }
}
