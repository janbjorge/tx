use serde_json::{Value, json};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use tx_app::{MAX_LOAD_BYTES, is_protected_path};
use tx_domain::buffer::Buffer;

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

const PATH_KEYS: &[&str] = &[
    "file_path",
    "path",
    "target_file",
    "filePath",
    "notebook_path",
];

const BLOCK_REASON: &str =
    "Blocked by TX_ENFORCE=1: use tx (tx peek, tx exec, tx commit) to edit existing files.";

const SESSION_START_CONTEXT: &str = "\
This workspace uses tx for reading, searching, and editing existing files.
Workflow: tx find '<regex>' [path...] -> tx peek <path> <start..end> -> tx exec --intent \"<why>\" <<'TX' -> tx run -- <cmd> -> tx commit [path...] once the checks pass.
Rules:
- Read and search workspace files with tx find and tx peek so the lines you quote match staged state in memory. Do not use cat, sed -n, head, rg, Read, or REPL file().text() to read workspace text files.
- Edit existing files only with tx exec. Never bypass tx with Edit, Write, MultiEdit, REPL file writes (fs.writeFileSync, file().write), sed -i, python, or shell redirects.
- New files may be created directly or with a create call; existing files must go through tx.
- Never use EnterWorktree, git worktree, or Agent with isolation: \"worktree\". Parallel agents share one workspace root, the directory with .tx/ (or TX_ROOT), and set TX_AGENT=<name>.
- Stage all planned edits across files in one tx exec program and keep them staged. Shared disk changes only at tx commit.
- Build or test your staged edits with: tx run -- <cmd>. It sees disk plus your staged edits only, and keeps no output. If it fails, fix the staged edits and run it again.
- Run tx commit [path...] only after your checks pass, or when a tool needs the real disk. Do not commit just to test: other agents build from disk.
- Run `tx exec --help` for the calls (replace, delete, insert, move, create, delete_file, rename_file). If tx rejects an edit, fix the program or report the error instead of bypassing tx.";

#[derive(Debug, PartialEq, Eq)]
enum HookDecision {
    Allow,
    BlockStderr(&'static str),
    BlockJson(String),
}

pub(crate) fn run_hook(enforce_flag: bool, root: Option<&Path>, actor: &str) -> i32 {
    let mut raw_input = String::new();
    if io::stdin().read_to_string(&mut raw_input).is_err() {
        return 0;
    }

    let fallback_cwd = std::env::current_dir().unwrap_or_default();
    let payload = serde_json::from_str::<Value>(&raw_input).unwrap_or(Value::Null);
    let root = hook_root(root, &payload, &fallback_cwd);
    if is_session_start_event(&payload) {
        // Outside a workspace tx cannot work, so the session gets no rules to follow.
        if root.is_none() {
            return 0;
        }
        return emit_decision(evaluate_session_start_event(&payload));
    }
    if is_stop_event(&payload) {
        let Some(root) = &root else {
            return 0;
        };
        return emit_decision(evaluate_stop_event(&payload, &dirty_files_of(root, actor)));
    }

    let enforced = enforce_flag || std::env::var("TX_ENFORCE").as_deref() == Ok("1");
    if !enforced {
        return 0;
    }

    emit_decision(evaluate_payload(&raw_input, &fallback_cwd, |target| {
        root.as_deref()
            .is_some_and(|root| tx_can_edit(root, target))
    }))
}

// tx refuses files outside the root and files it cannot load, so the hook must not block those.
// A path that does not resolve is also not editable: new files stay allowed.
fn tx_can_edit(root: &Path, target: &Path) -> bool {
    let (Ok(root), Ok(real)) = (root.canonicalize(), target.canonicalize()) else {
        return false;
    };
    let Ok(below) = real.strip_prefix(&root) else {
        return false;
    };
    // tx does not write these, so the host edits them behind its own prompt.
    if is_protected_path(below) {
        return false;
    }
    // tx refuses a file over its load limit, so the hook must not block it.
    let Ok(meta) = real.metadata() else {
        return false;
    };
    if u64::try_from(MAX_LOAD_BYTES).is_ok_and(|max| meta.len() > max) {
        return false;
    }
    let Ok(bytes) = std::fs::read(&real) else {
        return false;
    };
    Buffer::from_bytes(PathBuf::new(), &bytes).is_ok()
}

fn emit_decision(decision: HookDecision) -> i32 {
    match decision {
        HookDecision::Allow => 0,
        HookDecision::BlockStderr(message) => {
            eprintln!("{message}");
            2
        }
        HookDecision::BlockJson(body) => {
            crate::print_reply(&format!("{body}\n"), 0);
            0
        }
    }
}

fn is_stop_event(payload: &Value) -> bool {
    matches!(
        payload.get("hook_event_name").and_then(Value::as_str),
        Some("Stop" | "stop")
    )
}

fn is_session_start_event(payload: &Value) -> bool {
    matches!(
        payload.get("hook_event_name").and_then(Value::as_str),
        Some("SessionStart" | "sessionStart")
    )
}

fn evaluate_session_start_event(payload: &Value) -> HookDecision {
    let is_cursor = payload.get("hook_event_name").and_then(Value::as_str) == Some("sessionStart");
    let response = if is_cursor {
        json!({ "additional_context": SESSION_START_CONTEXT })
    } else {
        json!({
            "hookSpecificOutput": {
                "hookEventName": "SessionStart",
                "additionalContext": SESSION_START_CONTEXT,
            }
        })
    };
    HookDecision::BlockJson(response.to_string())
}

// The host runs the hook in the payload cwd, so the hook resolves the root from there as the CLI does.
// No root means no workspace: tx edits nothing there, so the hook stays silent and blocks nothing.
fn hook_root(explicit: Option<&Path>, payload: &Value, fallback_cwd: &Path) -> Option<PathBuf> {
    let cwd = match payload.get("cwd").and_then(Value::as_str) {
        Some(hook_cwd) if !hook_cwd.is_empty() => PathBuf::from(hook_cwd),
        _ => fallback_cwd.to_path_buf(),
    };
    tx_local::resolve_root(explicit, &cwd).ok()
}

/// The actor of a Claude Code session that sets no `TX_AGENT`: `session-` and
/// the first 8 characters of its id, enough to tell parallel sessions apart.
pub(crate) fn session_actor(session_id: &str) -> Option<String> {
    let key: String = session_id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        .take(8)
        .collect();
    (!key.is_empty()).then(|| format!("session-{key}"))
}

fn dirty_files_of(root: &Path, actor: &str) -> Vec<String> {
    let request = tx_domain::protocol::Request::NetDiff {
        by: Some(actor.to_string()),
        path: None,
    };
    let Ok(resp) = tx_local::send_local(root, request) else {
        return Vec::new();
    };
    parse_actor_dirty_files(resp.data.as_ref())
}

// NetDiff with `by` lists only the files where this actor has staged edits.
// Staged edits of other actors must not block this actor from stopping.
fn parse_actor_dirty_files(net_diff_data: Option<&Value>) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(items) = net_diff_data.and_then(Value::as_array) {
        for item in items {
            if let Some(path) = item.get("path").and_then(Value::as_str) {
                paths.push(path.to_string());
            }
        }
    }
    paths.sort();
    paths
}

/// Quotes a path for a POSIX shell. A path of only safe characters stays as it is.
fn shell_quote(path: &str) -> String {
    let is_safe = !path.is_empty()
        && path
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_./@%+=:,-".contains(character));
    if is_safe {
        return path.to_owned();
    }
    format!("'{}'", path.replace('\'', r"'\''"))
}

fn evaluate_stop_event(payload: &Value, dirty_files: &[String]) -> HookDecision {
    // A repeat stop after a block would loop forever when the commit keeps failing.
    if payload.get("stop_hook_active").and_then(Value::as_bool) == Some(true) {
        return HookDecision::Allow;
    }
    if dirty_files.is_empty() {
        return HookDecision::Allow;
    }
    // A bare commit would also write the staged edits of other actors.
    let mut commit = String::from("tx commit");
    // A path such as `--all` must not read as an option.
    if dirty_files.iter().any(|path| path.starts_with('-')) {
        commit.push_str(" --");
    }
    for path in dirty_files {
        commit.push(' ');
        commit.push_str(&shell_quote(path));
    }
    let message = format!(
        "Uncommitted tx edits remain in memory ({}). Run `{commit}` before finishing, once your checks pass. \
         If the commit fails as stale, run `tx reload` first. \
         If another actor has staged edits in one of these files, the commit refuses it. \
         Let that actor commit first, or run `tx commit --all <path>` to write their edits too.",
        dirty_files.join(", ")
    );
    let is_cursor = payload.get("hook_event_name").and_then(Value::as_str) == Some("stop");
    let response = if is_cursor {
        json!({ "followup_message": message })
    } else {
        json!({ "decision": "block", "reason": message })
    };
    HookDecision::BlockJson(response.to_string())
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
        return HookDecision::BlockJson(response.to_string());
    }

    if payload.get("hook_event_name").and_then(Value::as_str) == Some("preToolUse") {
        let response = json!({
            "permission": "deny",
            "user_message": BLOCK_REASON,
            "agent_message": BLOCK_REASON,
        });
        return HookDecision::BlockJson(response.to_string());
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
            HookDecision::BlockJson(body) => {
                assert!(body.contains(r#""permissionDecision":"deny""#));
            }
            other => panic!("expected copilot deny json, got {other:?}"),
        }
    }

    #[test]
    fn cursor_payload_returns_deny_json_with_agent_message() {
        let raw = r#"{"hook_event_name":"preToolUse","tool_name":"Write","tool_input":{"file_path":"pricing.py"}}"#;
        let decision = evaluate_payload(raw, Path::new("/repo"), |_| true);
        match decision {
            HookDecision::BlockJson(body) => {
                let parsed: Value = serde_json::from_str(&body).expect("valid json");
                assert_eq!(parsed["permission"], "deny");
                assert_eq!(parsed["user_message"], BLOCK_REASON);
                assert_eq!(parsed["agent_message"], BLOCK_REASON);
            }
            other => panic!("expected cursor deny json, got {other:?}"),
        }
    }

    #[test]
    fn cursor_payload_allows_new_file_creation() {
        let raw = r#"{"hook_event_name":"preToolUse","tool_name":"Write","tool_input":{"file_path":"new.py"}}"#;
        let decision = evaluate_payload(raw, Path::new("/repo"), |_| false);
        assert_eq!(decision, HookDecision::Allow);
    }

    #[test]
    fn stop_event_blocks_when_dirty_buffers_remain() {
        let claude_payload: Value = serde_json::from_str(r#"{"hook_event_name":"Stop"}"#).unwrap();
        let cursor_payload: Value = serde_json::from_str(r#"{"hook_event_name":"stop"}"#).unwrap();
        let dirty = ["src/lib.rs".to_string()];

        match evaluate_stop_event(&claude_payload, &dirty) {
            HookDecision::BlockJson(body) => {
                let parsed: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(parsed["decision"], "block");
                assert!(parsed["reason"].as_str().unwrap().contains("src/lib.rs"));
            }
            other => panic!("expected claude stop block, got {other:?}"),
        }

        match evaluate_stop_event(&cursor_payload, &dirty) {
            HookDecision::BlockJson(body) => {
                let parsed: Value = serde_json::from_str(&body).unwrap();
                assert!(
                    parsed["followup_message"]
                        .as_str()
                        .unwrap()
                        .contains("src/lib.rs")
                );
            }
            other => panic!("expected cursor stop followup, got {other:?}"),
        }
    }

    #[test]
    fn stop_event_allows_when_nothing_is_staged() {
        let payload: Value = serde_json::from_str(r#"{"hook_event_name":"Stop"}"#).unwrap();
        assert_eq!(evaluate_stop_event(&payload, &[]), HookDecision::Allow);
    }

    #[test]
    fn stop_event_allows_when_stop_hook_active() {
        let payload: Value =
            serde_json::from_str(r#"{"hook_event_name":"Stop","stop_hook_active":true}"#).unwrap();
        assert_eq!(
            evaluate_stop_event(&payload, &["src/lib.rs".to_string()]),
            HookDecision::Allow
        );
    }

    #[test]
    fn stop_block_reason_mentions_reload_for_stale_files() {
        let reason = stop_reason_for(&["src/lib.rs"]);
        assert!(reason.contains("tx reload"), "{reason}");
    }

    #[test]
    fn stop_block_reason_says_what_to_do_when_another_actor_shares_a_file() {
        let reason = stop_reason_for(&["src/lib.rs"]);
        assert!(reason.contains("tx commit --all <path>"), "{reason}");
    }

    fn stop_reason_for(dirty_files: &[&str]) -> String {
        let payload: Value = serde_json::from_str(r#"{"hook_event_name":"Stop"}"#).unwrap();
        let dirty: Vec<String> = dirty_files.iter().map(|path| (*path).to_owned()).collect();
        let HookDecision::BlockJson(body) = evaluate_stop_event(&payload, &dirty) else {
            panic!("expected block");
        };
        let parsed: Value = serde_json::from_str(&body).unwrap();
        parsed["reason"].as_str().unwrap().to_owned()
    }

    #[test]
    fn stop_block_reason_quotes_a_path_with_a_space() {
        let reason = stop_reason_for(&["src/lib.rs", "my file.txt"]);
        assert!(
            reason.contains("`tx commit src/lib.rs 'my file.txt'`"),
            "{reason}"
        );
        assert!(reason.contains("(src/lib.rs, my file.txt)"), "{reason}");
    }

    #[test]
    fn stop_block_reason_escapes_a_single_quote_in_a_path() {
        let reason = stop_reason_for(&["it's.rs"]);
        assert!(reason.contains(r"`tx commit 'it'\''s.rs'`"), "{reason}");
    }

    #[test]
    fn stop_block_reason_ends_the_options_before_a_dash_path() {
        let reason = stop_reason_for(&["--all"]);
        assert!(reason.contains("`tx commit -- --all`"), "{reason}");
    }

    #[test]
    fn stop_block_reason_keeps_a_plain_path_unquoted() {
        let reason = stop_reason_for(&["src/a-b_c.d/@x%y+z=w:v,u.rs"]);
        assert!(
            reason.contains("`tx commit src/a-b_c.d/@x%y+z=w:v,u.rs`"),
            "{reason}"
        );
    }

    #[test]
    fn session_actor_keeps_eight_safe_characters_of_the_id() {
        assert_eq!(
            session_actor("c017233c-8184-4a30").as_deref(),
            Some("session-c017233c")
        );
        assert_eq!(session_actor("ab/c").as_deref(), Some("session-abc"));
        assert_eq!(session_actor("../"), None);
    }

    #[test]
    fn parse_actor_dirty_files_lists_only_paths_from_the_actor_net_diff() {
        let net_diff = json!([
            { "path": "src/z.rs", "actors": ["alice"] },
            { "path": "src/a.rs", "actors": ["alice"] }
        ]);
        assert_eq!(
            parse_actor_dirty_files(Some(&net_diff)),
            vec!["src/a.rs", "src/z.rs"]
        );
    }

    #[test]
    fn parse_actor_dirty_files_is_empty_when_the_actor_staged_nothing() {
        assert_eq!(
            parse_actor_dirty_files(Some(&json!([]))),
            Vec::<String>::new()
        );
        assert_eq!(parse_actor_dirty_files(None), Vec::<String>::new());
    }

    #[test]
    fn notebook_path_new_file_is_allowed() {
        let raw = r#"{"tool_name":"NotebookEdit","tool_input":{"notebook_path":"new.ipynb"}}"#;
        let decision = evaluate_payload(raw, Path::new("/repo"), |_| false);
        assert_eq!(decision, HookDecision::Allow);
    }

    #[test]
    fn tx_can_edit_refuses_a_file_over_the_load_limit() {
        let root = std::env::temp_dir().join(format!("tx-hook-limit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create root");
        let small = root.join("small.txt");
        std::fs::write(&small, "line\n").expect("write small");
        let big = root.join("big.txt");
        std::fs::write(&big, vec![b'a'; MAX_LOAD_BYTES + 1]).expect("write big");
        assert!(tx_can_edit(&root, &small));
        assert!(!tx_can_edit(&root, &big));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tx_can_edit_leaves_protected_files_to_the_host() {
        let root = std::env::temp_dir().join(format!("tx-hook-protected-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".claude")).expect("create dir");
        let settings = root.join(".claude/settings.json");
        std::fs::write(&settings, "{}\n").expect("write settings");
        assert!(!tx_can_edit(&root, &settings));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_json_fails_open() {
        let decision = evaluate_payload("not-json", Path::new("/repo"), |_| true);
        assert_eq!(decision, HookDecision::Allow);
    }

    #[test]
    fn session_start_emits_claude_additional_context() {
        let payload: Value =
            serde_json::from_str(r#"{"hook_event_name":"SessionStart","source":"startup"}"#)
                .unwrap();
        assert!(is_session_start_event(&payload));
        match evaluate_session_start_event(&payload) {
            HookDecision::BlockJson(body) => {
                let parsed: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(
                    parsed["hookSpecificOutput"]["hookEventName"],
                    "SessionStart"
                );
                let context = parsed["hookSpecificOutput"]["additionalContext"]
                    .as_str()
                    .unwrap();
                assert!(context.contains("tx exec"));
                assert!(context.contains("worktree"));
                assert!(context.contains("tx peek"));
                assert!(context.contains("REPL"));
                assert!(context.contains("tx run -- <cmd>"));
            }
            other => panic!("expected claude session start json, got {other:?}"),
        }
    }

    #[test]
    fn session_start_emits_cursor_additional_context() {
        let payload: Value = serde_json::from_str(r#"{"hook_event_name":"sessionStart"}"#).unwrap();
        assert!(is_session_start_event(&payload));
        match evaluate_session_start_event(&payload) {
            HookDecision::BlockJson(body) => {
                let parsed: Value = serde_json::from_str(&body).unwrap();
                let context = parsed["additional_context"].as_str().unwrap();
                assert!(context.contains("tx exec"));
            }
            other => panic!("expected cursor session start json, got {other:?}"),
        }
    }

    #[test]
    fn session_start_does_not_match_other_events() {
        let payload: Value = serde_json::from_str(r#"{"hook_event_name":"Stop"}"#).unwrap();
        assert!(!is_session_start_event(&payload));
    }
}
