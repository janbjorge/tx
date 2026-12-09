use serde_json::{Value, json};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const EDIT_TOOLS: &[&str] = &[
    "Edit",
    "Write",
    "StrReplace",
    "MultiEdit",
    "NotebookEdit",
    "edit",
    "write",
    "edit_file",
    "write_file",
    "replace",
    "replace_file_content",
];

const PATH_KEYS: &[&str] = &["file_path", "path", "target_file", "filePath"];

const BLOCK_REASON: &str = "Blocked by TX_ENFORCE=1: use tx (tx peek, tx replace, tx insert, tx commit) to edit existing files.";

#[derive(Debug, PartialEq, Eq)]
enum HookDecision {
    Allow,
    BlockStderr(&'static str),
    BlockCopilotJson(String),
}

pub fn run_hook(enforce_flag: bool) -> i32 {
    let enforced = enforce_flag || std::env::var("TX_ENFORCE").as_deref() == Ok("1");
    if !enforced {
        return 0;
    }

    let mut raw_input = String::new();
    if io::stdin().read_to_string(&mut raw_input).is_err() {
        return 0;
    }

    let fallback_cwd = std::env::current_dir().unwrap_or_default();
    match evaluate_payload(&raw_input, &fallback_cwd, Path::exists) {
        HookDecision::Allow => 0,
        HookDecision::BlockStderr(message) => {
            eprintln!("{message}");
            2
        }
        HookDecision::BlockCopilotJson(body) => {
            println!("{body}");
            0
        }
    }
}

fn extract_str_field<'src>(object: &'src Value, keys: &[&str]) -> Option<&'src str> {
    for key in keys {
        if let Some(value) = object.get(*key).and_then(Value::as_str)
            && !value.is_empty()
        {
            return Some(value);
        }
    }
    None
}

fn extract_file_path(payload: &Value) -> Option<String> {
    if let Some(tool_input) = payload.get("tool_input")
        && let Some(found) = extract_str_field(tool_input, PATH_KEYS)
    {
        return Some(found.to_string());
    }
    if let Some(raw_args) = payload.get("toolArgs").and_then(Value::as_str)
        && let Ok(parsed_args) = serde_json::from_str::<Value>(raw_args)
        && let Some(found) = extract_str_field(&parsed_args, PATH_KEYS)
    {
        return Some(found.to_string());
    }
    None
}

fn resolve_target_path(raw_path: &str, payload: &Value, fallback_cwd: &Path) -> PathBuf {
    let candidate = Path::new(raw_path);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    if let Some(hook_cwd) = payload.get("cwd").and_then(Value::as_str)
        && !hook_cwd.is_empty()
    {
        return Path::new(hook_cwd).join(candidate);
    }
    fallback_cwd.join(candidate)
}

fn evaluate_payload<F>(raw_input: &str, fallback_cwd: &Path, path_exists: F) -> HookDecision
where
    F: Fn(&Path) -> bool,
{
    let Ok(payload) = serde_json::from_str::<Value>(raw_input) else {
        return HookDecision::Allow;
    };

    let Some(tool_name) = extract_str_field(&payload, &["tool_name", "toolName"]) else {
        return HookDecision::Allow;
    };
    if !EDIT_TOOLS.contains(&tool_name) {
        return HookDecision::Allow;
    }

    // Allow new-file creation because tx edits existing files only.
    if let Some(raw_path) = extract_file_path(&payload) {
        let target = resolve_target_path(&raw_path, &payload, fallback_cwd);
        if !path_exists(&target) {
            return HookDecision::Allow;
        }
    }

    if payload.get("toolArgs").is_some() {
        let response = json!({
            "permissionDecision": "deny",
            "permissionDecisionReason": BLOCK_REASON,
        });
        return HookDecision::BlockCopilotJson(response.to_string());
    }

    HookDecision::BlockStderr(BLOCK_REASON)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_existing_file_edit_tools() {
        let raw = r#"{"tool_name":"Edit","tool_input":{"file_path":"src/lib.rs"}}"#;
        let decision = evaluate_payload(raw, Path::new("/repo"), |_| true);
        assert_eq!(decision, HookDecision::BlockStderr(BLOCK_REASON));
    }

    #[test]
    fn allows_new_file_creation() {
        let raw = r#"{"tool_name":"Write","tool_input":{"file_path":"src/new.rs"}}"#;
        let decision = evaluate_payload(raw, Path::new("/repo"), |_| false);
        assert_eq!(decision, HookDecision::Allow);
    }

    #[test]
    fn allows_non_edit_tools() {
        let raw = r#"{"tool_name":"Read","tool_input":{"file_path":"src/lib.rs"}}"#;
        let decision = evaluate_payload(raw, Path::new("/repo"), |_| true);
        assert_eq!(decision, HookDecision::Allow);
    }

    #[test]
    fn copilot_payload_returns_deny_json() {
        let raw = r#"{"toolName":"edit_file","toolArgs":"{\"path\":\"AGENTS.md\"}"}"#;
        let decision = evaluate_payload(raw, Path::new("/repo"), |_| true);
        match decision {
            HookDecision::BlockCopilotJson(body) => {
                assert!(body.contains(r#""permissionDecision":"deny""#));
            }
            other => panic!("expected copilot deny json, got {other:?}"),
        }
    }

    #[test]
    fn invalid_json_fails_open() {
        let decision = evaluate_payload("not-json", Path::new("/repo"), |_| true);
        assert_eq!(decision, HookDecision::Allow);
    }
}
