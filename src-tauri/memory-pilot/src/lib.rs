#![cfg(windows)]
mod sql;
pub mod diagnostics;
pub mod keys;
pub mod runtime_isolation;
pub mod production_runtime;
pub mod native_approval;
#[cfg(feature="pilot-ipc")]
pub mod native_candidate;
#[cfg(all(test,feature="encrypted-storage"))]
mod encryption_tests;
#[cfg(all(test,feature="encrypted-storage"))]
mod encryption_matrix;
pub mod context;
mod authority;
mod repository;
mod protected_chat;
mod migration;
pub mod capability;
pub mod local_identity;
#[cfg(feature="pilot-ipc")]
pub mod ipc;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod legacy_import;
pub use authority::{APP, WINDOW, Caller, Lease, Purpose, Scope};
pub use repository::{Host, Entry, Record};
use std::sync::OnceLock;
use regex::Regex;
use sha2::{Digest, Sha256};
use sql::R;
fn sha(bytes: &[u8]) -> String { format!("{:x}",Sha256::digest(bytes)) }
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()
        as u64
}
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 120 && s.as_bytes()[0].is_ascii_alphanumeric()
            &&
            s.bytes().all(|b|
                    b.is_ascii_alphanumeric() || b"_.:/-".contains(&b)) &&
        !s.contains("..")
}
fn text(s: &str, max: usize) -> R<()> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re =
        RE.get_or_init(||
                Regex::new(r#"(?i)-----BEGIN [^-\n]*PRIVATE KEY-----|\b(?:authorization|proxy-authorization|cookie|set-cookie)\s*:|\b(?:bearer|basic)\s+[\w+/.=-]{8,}|\b(?:aws_(?:access_key_id|secret_access_key|session_token)|(?:github|gitlab|openai|anthropic|huggingface|hf)[_-](?:access[_-])?(?:token|api[_-]key)|client[_-]secret|api[ _-]?key|access[ _-]?token|refresh[ _-]?token|session[ _-]?(?:cookie|id)|password|token|secret)\b["']?\s*[:=]\s*\S|\b(?:https?|postgres(?:ql)?|mysql|mongodb(?:\+srv)?|rediss?)://[^\s/:@]+:[^\s/@]+@|\b(?:sk-|pk-|rk-|github_pat_|ghp_|xoxb-|hf_)[\w-]{12,}|\bAKIA[A-Z0-9]{16}|\bAIza[\w-]{30}|\beyJ[\w-]{8,}\.[\w-]+\.[\w-]+"#).expect("constant pattern"));
    if s.trim().is_empty() || s.len() > max || s.contains('\0') ||
            re.is_match(&nfkc(s)?) {
        Err("invalid or protected text".into())
    } else { Ok(()) }
}
// Windows NFKC provides the same normalization form without an external Unicode data crate.
#[link(name="Normaliz")]
extern "system" {
    fn NormalizeString(form: i32, src: *const u16, len: i32, dst: *mut u16,
    cap: i32)
    -> i32;
}
fn nfkc(s: &str) -> R<String> {
    if s.is_ascii() { return Ok(s.to_owned()) }
    let input: Vec<u16> = s.encode_utf16().collect();
    let n =
        unsafe {
            NormalizeString(5, input.as_ptr(), input.len() as i32,
                std::ptr::null_mut(), 0)
        };
    if n <= 0 { return Err("invalid Unicode".into()) }
    let mut buf = vec![0u16;n as usize];
    let n =
        unsafe {
            NormalizeString(5, input.as_ptr(), input.len() as i32,
                buf.as_mut_ptr(), n)
        };
    if n <= 0 { return Err("normalization failed".into()) }
    String::from_utf16(&buf[..n as
                            usize]).map_err(|_| "invalid Unicode".into())
}
fn normalized(s: &str) -> R<String> {
    Ok(nfkc(&s.to_lowercase())?.split(|c: char|
                            !c.is_alphanumeric()).filter(|s|
                        !s.is_empty()).collect::<Vec<_>>().join(" "))
}
fn fnv(s: &str) -> R<String> {
    let norm = normalized(s)?;
    if norm.is_empty() { return Ok(String::new()) }
    Ok(format!("{:016x}",norm.bytes().fold(0xcbf29ce484222325u64,|n,b|(n^u64::from(b)).wrapping_mul(0x100000001b3))))
}

#[cfg(feature="desktop-pilot")]
mod desktop_host;
#[cfg(feature="desktop-pilot")]
pub use desktop_host::run_desktop;

#[cfg(all(test,feature="benchmark-fixture"))]
mod bench;

pub mod cross_chat;
mod chat_history;
mod chat_retrieval;
#[cfg(test)] mod cross_chat_tests;

#[cfg(all(test,feature="benchmark-fixture"))] mod chat_bench;

pub mod learning;
pub mod dreaming;
pub mod library;
#[cfg(test)] mod learning_tests;
#[cfg(all(test,feature="benchmark-fixture"))] mod learning_bench;

pub mod dashboard;

#[cfg(any(test,feature="model-evaluation"))]
pub mod model_validation;
