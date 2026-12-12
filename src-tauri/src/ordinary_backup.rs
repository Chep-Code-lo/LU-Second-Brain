//! The ordinary LU backup is a separate device-local format. It never opens
//! the protected repository, adopts a legacy mixed blob, or grants memory use.
use serde_json::Value;
const STORE_KEYS: &[&str] = &[
    "chat-conversations",
    "chat-settings",
    "chat-models",
    "lu-providers",
    "create-store",
    "locally-uncensored-codex",
    "locally-uncensored-permissions",
    "locally-uncensored-mcp-servers",
    "locally-uncensored-command-rules",
    "locally-uncensored-agent-mode",
    "locally-uncensored-agent-workflows",
    "locally-uncensored-agent",
    "locally-uncensored-voice",
    "lu-benchmark-store",
    "lu-update-checker-v2",
    "workflow-store",
    "lu-cloud-catalog",
    "lu-cloud-gate",
    "lu_cloud_notice",
    "lu_comfy_notice",
    "locally-uncensored-model-health",
    "lu-cloud-outage",
    "lu-neuron-tweaker",
    "lu-neuron-window",
    "lu-chat-look",
    "lu-watcher-settings",
    "locally-uncensored-agent-goal",
    "lu-skills",
    "locally-uncensored-computer",
    "LU-create-orders",
    "lu-settings-audit",
    "staged-changes",
    "locally-uncensored-todos",
    "locally-uncensored-ui",
    "lu_release_notes",
    "locally-uncensored-downloads",
    "locally-uncensored-model-sources",
    "lu-lora-notes",
    "lu-local-api",
    "lu-mobile-theme",
    "lu-mobile-settings-prefs",
    "lu-mobile-remote-desktops",
    "lu-mobile-resume-seen",
    "lu-mobile-download-wifi-only",
    "lu-mobile-unload-in-background",
    "lu-chats-deleted",
    "lu-chat-rescue-hint-dismissed",
    "lu-mobile-remote",
    "lu-mobile-create-presets",
    "lu-mobile-character-names",
    "lu-pending-cloud-jobs",
    "lu-cloud-submit-intents",
    "lu-mobile-thinking-default-v1",
    "lu-mobile-report-queue",
    "lu-mobile-switched-under-answer",
    "lu-gallery",
    "lu-mobile-settings-stamp",
];
fn secret_name(name:&str)->bool {
    let name=name.to_ascii_lowercase().replace(['-','_'], "");
    name=="password" || name=="passcode" || name=="authorization" || name.ends_with("apikey")
        || name=="token" || name.ends_with("token") || name=="secret" || name.ends_with("secret")
}
fn secrets_empty(value:&Value, mcp:bool)->bool {
    match value {
        Value::Array(values)=>values.iter().all(|value|secrets_empty(value,mcp)),
        Value::Object(values)=>values.iter().all(|(name,value)| {
            if secret_name(name) {return value.is_null() || value.as_str()==Some("")}
            if mcp && name=="env" {return value.as_object().is_some_and(|env|env.values().all(|value|value.as_str()==Some("")))}
            secrets_empty(value,mcp)
        }),
        _=>true,
    }
}
pub(super) fn validate(map:&serde_json::Map<String,Value>)->bool {
    map.iter().all(|(key,value)| {
        if key=="__pilot_backup" {return value.as_u64()==Some(1)}
        if key=="__ts" {return value.as_str().is_some_and(|s|s.len()<=64)}
        if !STORE_KEYS.contains(&key.as_str()) {return false}
        let Some(raw)=value.as_str() else{return false};
        if raw.len()>128*1024*1024{return false}
        if key=="chat-conversations" {
            let Ok(chat)=serde_json::from_str::<Value>(raw) else{return false};
            let Some(rooms)=chat.pointer("/state/conversations").and_then(Value::as_array) else{return false};
            if !rooms.iter().all(|room|room.get("id").and_then(Value::as_str).is_some_and(|id|!id.is_empty())
                && !room.get("protectedTranscript").is_some_and(|flag|flag!=&Value::Bool(false))
                && room.get("messages").and_then(Value::as_array).is_some_and(|messages|messages.iter().all(|message|message.get("content").and_then(Value::as_str).is_some()))) {return false}
        }
        if ["lu-providers","chat-settings","lu-local-api","locally-uncensored-mcp-servers"].contains(&key.as_str()) {
            let Ok(parsed)=serde_json::from_str::<Value>(raw) else{return false};
            return secrets_empty(&parsed,key=="locally-uncensored-mcp-servers")
        }
        true
    })
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn ordinary_backup_has_no_protected_or_unknown_store_and_no_provider_secret() {
        let value=serde_json::json!({"__pilot_backup":1,"chat-settings":"{\"state\":{\"temperature\":0.5,\"apiKey\":\"\"}}",
            "chat-conversations":"{\"state\":{\"conversations\":[{\"id\":\"synthetic\",\"messages\":[{\"content\":\"ordinary history\"}]}]}}"});
        let map=value.as_object().unwrap();assert!(validate(map));
        for (key,bad) in [("locally-uncensored-memory",serde_json::json!("{}")),("rag-store",serde_json::json!("{}")),("protected-repository",serde_json::json!("{}")),("chat-settings",serde_json::json!("{\"apiKey\":\"synthetic-secret\"}")),("chat-settings",serde_json::json!("{\"apiKey\":{\"value\":\"synthetic-secret\"}}")),("chat-settings",serde_json::json!("{\"token\":[\"synthetic-secret\"]}")),("chat-settings",serde_json::json!("{\"apiKey\":123}")),("chat-conversations",serde_json::json!("{\"state\":{\"conversations\":[{\"id\":\"synthetic\",\"messages\":[],\"protectedTranscript\":true}]}}"))] {
            let mut bad_map=map.clone();bad_map.insert(key.into(),bad);assert!(!validate(&bad_map),"{key}");
        }
    }
    #[test] fn backup_key_inventory_matches_the_existing_ordinary_frontend_keys() {
        let source=include_str!("../../src/lib/store-backup.ts");
        let keys=source.split("export const STORE_KEYS = [").nth(1).unwrap().split("\n]").next().unwrap();
        let mut expected=Vec::new();
        for line in keys.lines(){let line=line.split("//").next().unwrap();let parts=line.split('\'').collect::<Vec<_>>();for index in (1..parts.len()).step_by(2){if !["locally-uncensored-memory","rag-store"].contains(&parts[index]){expected.push(parts[index]);}}}
        assert_eq!(STORE_KEYS,expected.as_slice());
    }
}
