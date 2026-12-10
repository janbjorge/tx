use crate::metrics::StatsSummary;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum EditOp {
    Replace {
        path: String,
        version: u64,
        #[serde(default)]
        start: Option<usize>,
        #[serde(default)]
        end: Option<usize>,
        #[serde(default)]
        start_match: Option<String>,
        #[serde(default)]
        end_match: Option<String>,
        #[serde(default)]
        block: Option<String>,
        #[serde(default)]
        r#match: Option<String>,
        text: String,
    },
    Insert {
        path: String,
        version: u64,
        pos: String,
        #[serde(default)]
        r#match: Option<String>,
        #[serde(default)]
        raw: bool,
        text: String,
    },
    Delete {
        path: String,
        version: u64,
        #[serde(default)]
        start: Option<usize>,
        #[serde(default)]
        end: Option<usize>,
        #[serde(default)]
        start_match: Option<String>,
        #[serde(default)]
        end_match: Option<String>,
        #[serde(default)]
        block: Option<String>,
        #[serde(default)]
        r#match: Option<String>,
    },
    Move {
        path: String,
        version: u64,
        #[serde(default)]
        start: Option<usize>,
        #[serde(default)]
        end: Option<usize>,
        #[serde(default)]
        start_match: Option<String>,
        #[serde(default)]
        end_match: Option<String>,
        #[serde(default)]
        block: Option<String>,
        #[serde(default)]
        r#match: Option<String>,
        to_path: String,
        to_version: u64,
        to_pos: String,
        #[serde(default)]
        to_match: Option<String>,
    },
    /// Regex substitution on every matching line in scope. Line counts
    /// never change. Without `start`, the scope is the whole buffer and
    /// `version` is not used.
    Sub {
        path: String,
        version: u64,
        pattern: String,
        replacement: String,
        #[serde(default)]
        start: Option<usize>,
        #[serde(default)]
        end: Option<usize>,
        #[serde(default)]
        expect: Option<usize>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Find {
        pattern: String,
        paths: Vec<String>,
        max: usize,
        actor: String,
    },
    Peek {
        path: String,
        start: Option<usize>,
        end: Option<usize>,
        block: Option<String>,
        actor: String,
    },
    Batch {
        ops: Vec<EditOp>,
        actor: String,
        intent: String,
        #[serde(default)]
        diff: bool,
        /// Required total of `sub` substitutions across the whole batch.
        #[serde(default)]
        expect_subs: Option<usize>,
    },
    /// Stage a notation program as one transaction. The text travels
    /// unparsed because `tx-domain` does not depend on `tx-lang`.
    Exec {
        program: String,
        actor: String,
        intent: String,
        #[serde(default)]
        diff: bool,
    },
    Status {
        json: bool,
    },
    Log {
        limit: usize,
        json: bool,
        by: Option<String>,
    },
    Agents {
        json: bool,
    },
    Diff {
        path: Option<String>,
        tx_id: Option<u64>,
        by: Option<String>,
    },
    Undo {
        tx_id: Option<u64>,
        actor: String,
    },
    Commit {
        paths: Vec<String>,
        actor: String,
        #[serde(default)]
        json: bool,
        /// Also write other actors' staged edits in the files.
        #[serde(default)]
        all: bool,
    },
    ExportPatch {
        by: Option<String>,
    },
    ExportTar {
        out_path: String,
        by: Option<String>,
    },
    Reload {
        paths: Vec<String>,
    },
    Stats {
        json: bool,
        by: Option<String>,
        reset: bool,
    },
    NetDiff {
        #[serde(default)]
        by: Option<String>,
        #[serde(default)]
        path: Option<String>,
    },
    GetStagedFile {
        path: String,
    },
    GetTxFileDiff {
        tx_id: u64,
        path: String,
    },
    Snapshot {
        #[serde(default)]
        session: Option<String>,
        #[serde(default)]
        limit: usize,
        #[serde(default)]
        by: Option<String>,
    },
    PutClientState {
        session: String,
        state: serde_json::Value,
    },
    /// Sent first by a client with its version. A daemon of another version
    /// replies with an error and stops, so the client can start a new one.
    Hello {
        version: String,
    },
    Subscribe,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub exit_code: i32,
    pub output: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl Response {
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            exit_code: 0,
            output: output.into(),
            data: None,
        }
    }

    pub fn ok_with_data(output: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            exit_code: 0,
            output: output.into(),
            data: Some(data),
        }
    }

    pub fn err(exit_code: i32, output: impl Into<String>) -> Self {
        Self {
            exit_code,
            output: output.into(),
            data: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TxSummary {
    pub id: u64,
    pub actor: String,
    pub intent: String,
    /// Source of the program that made the transaction: the `tx exec`
    /// text, or the ops of a `tx batch` as JSON.
    #[serde(default)]
    pub script: String,
    pub status: String,
    pub files: Vec<String>,
    pub added: usize,
    pub removed: usize,
    pub diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSummary {
    pub path: String,
    pub version: u64,
    pub added: u64,
    pub removed: u64,
    pub tx_count: usize,
    pub actors: Vec<String>,
    pub churn: usize,
    pub diff: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedFile {
    pub path: String,
    pub version: u64,
    pub lines: Vec<String>,
    pub changed_lines: Vec<usize>,
    #[serde(default)]
    pub trailing_newline: bool,
    #[serde(default)]
    pub crlf: bool,
    #[serde(default)]
    pub bom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxFileDiff {
    pub tx_id: u64,
    pub path: String,
    pub before_lines: Vec<String>,
    pub after_lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Focus {
        actor: String,
        path: String,
        start: usize,
        end: usize,
        action: String,
    },
    TxApplied {
        tx: TxSummary,
    },
    TxReverted {
        tx_id: u64,
        actor: String,
    },
    Committed {
        files: Vec<String>,
        #[serde(default)]
        tx_ids: Vec<u64>,
        actor: String,
    },
    Conflict {
        actor: String,
        path: String,
        reason: String,
    },
    StatsUpdated {
        stats: StatsSummary,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusInfo {
    pub actor: String,
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictInfo {
    pub actor: String,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceView {
    pub state_seq: u64,
    pub txs: Vec<TxSummary>,
    pub files: Vec<FileSummary>,
    pub stats: StatsSummary,
    #[serde(default)]
    pub last_focus: Option<FocusInfo>,
    #[serde(default)]
    pub recent_conflicts: Vec<ConflictInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_state: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum StreamFrame {
    SubscriptionStarted { seq: u64 },
    Event { seq: u64, event: Event },
    EventsLost { missed: u64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_diff_and_get_staged_file_requests_roundtrip() {
        let net_diff = Request::NetDiff {
            by: Some("alice".into()),
            path: Some("src/lib.rs".into()),
        };
        let encoded = serde_json::to_string(&net_diff).expect("encode net_diff");
        assert!(encoded.contains("\"type\":\"net_diff\""));
        let decoded: Request = serde_json::from_str(&encoded).expect("decode net_diff");
        assert!(matches!(
            decoded,
            Request::NetDiff {
                by: Some(ref actor),
                path: Some(ref path),
            } if actor == "alice" && path == "src/lib.rs"
        ));

        let default_net: Request =
            serde_json::from_str(r#"{"type":"net_diff"}"#).expect("decode default net_diff");
        assert!(matches!(
            default_net,
            Request::NetDiff {
                by: None,
                path: None,
            }
        ));

        let staged = Request::GetStagedFile {
            path: "src/lib.rs".into(),
        };
        let encoded_staged = serde_json::to_string(&staged).expect("encode staged");
        assert!(encoded_staged.contains("\"type\":\"get_staged_file\""));
        let decoded_staged: Request = serde_json::from_str(&encoded_staged).expect("decode staged");
        assert!(
            matches!(decoded_staged, Request::GetStagedFile { ref path } if path == "src/lib.rs")
        );
    }

    #[test]
    fn request_rejects_unknown_fields_in_every_nested_shape() {
        let commit = r#"{"type":"commit","paths":[],"actor":"a","dry_run":true}"#;
        assert!(serde_json::from_str::<Request>(commit).is_err());
        let op = r#"{"type":"batch","ops":[{"op":"sub","path":"a","version":1,"pattern":"x","replacement":"y","dry":1}],"actor":"a","intent":""}"#;
        assert!(serde_json::from_str::<Request>(op).is_err());
        let known = r#"{"type":"commit","paths":[],"actor":"a"}"#;
        assert!(serde_json::from_str::<Request>(known).is_ok());
        assert!(serde_json::from_str::<Request>(r#"{"type":"shutdown"}"#).is_ok());
    }

    #[test]
    fn commit_without_all_writes_only_the_callers_files() {
        let decoded: Request = serde_json::from_str(r#"{"type":"commit","paths":[],"actor":"a"}"#)
            .expect("decode commit");
        assert!(matches!(decoded, Request::Commit { all: false, .. }));
    }

    #[test]
    fn file_summary_and_staged_file_roundtrip() {
        let summary = FileSummary {
            path: "src/main.rs".into(),
            version: 3,
            added: 4,
            removed: 2,
            tx_count: 2,
            actors: vec!["alice".into(), "bob".into()],
            churn: 3,
            diff: "--- a/src/main.rs\n+++ b/src/main.rs\n".into(),
        };
        let summary_json = serde_json::to_string(&summary).expect("encode summary");
        let summary_back: FileSummary =
            serde_json::from_str(&summary_json).expect("decode summary");
        assert_eq!(summary_back, summary);

        let staged = StagedFile {
            path: "src/main.rs".into(),
            version: 3,
            lines: vec!["fn main() {".into(), "}".into()],
            changed_lines: vec![1],
            trailing_newline: true,
            crlf: false,
            bom: false,
        };
        let staged_json = serde_json::to_string(&staged).expect("encode staged");
        let staged_back: StagedFile = serde_json::from_str(&staged_json).expect("decode staged");
        assert_eq!(staged_back, staged);
    }

    #[test]
    fn get_tx_file_diff_request_and_payload_roundtrip() {
        let req = Request::GetTxFileDiff {
            tx_id: 7,
            path: "src/lib.rs".into(),
        };
        let encoded = serde_json::to_string(&req).expect("encode get_tx_file_diff");
        assert!(encoded.contains("\"type\":\"get_tx_file_diff\""));
        let decoded: Request = serde_json::from_str(&encoded).expect("decode get_tx_file_diff");
        assert!(matches!(
            decoded,
            Request::GetTxFileDiff { tx_id: 7, ref path } if path == "src/lib.rs"
        ));

        let diff = TxFileDiff {
            tx_id: 7,
            path: "src/lib.rs".into(),
            before_lines: vec!["fn old() {}".into()],
            after_lines: vec!["fn new() {}".into(), "fn extra() {}".into()],
        };
        let diff_json = serde_json::to_string(&diff).expect("encode tx_file_diff");
        let diff_back: TxFileDiff = serde_json::from_str(&diff_json).expect("decode tx_file_diff");
        assert_eq!(diff_back, diff);
    }

    #[test]
    fn snapshot_and_put_client_state_requests_roundtrip() {
        let snap = Request::Snapshot {
            session: Some("main".into()),
            limit: 50,
            by: Some("alice".into()),
        };
        let encoded = serde_json::to_string(&snap).expect("encode snapshot");
        assert!(encoded.contains("\"type\":\"snapshot\""));
        let decoded: Request = serde_json::from_str(&encoded).expect("decode snapshot");
        assert!(matches!(
            decoded,
            Request::Snapshot {
                session: Some(ref name),
                limit: 50,
                by: Some(ref actor),
            } if name == "main" && actor == "alice"
        ));

        let default_snap: Request =
            serde_json::from_str(r#"{"type":"snapshot"}"#).expect("decode default snapshot");
        assert!(matches!(
            default_snap,
            Request::Snapshot {
                session: None,
                limit: 0,
                by: None,
            }
        ));

        let put = Request::PutClientState {
            session: "main".into(),
            state: serde_json::json!({"view": "files", "scroll": 12}),
        };
        let encoded_put = serde_json::to_string(&put).expect("encode put_client_state");
        assert!(encoded_put.contains("\"type\":\"put_client_state\""));
        let decoded_put: Request =
            serde_json::from_str(&encoded_put).expect("decode put_client_state");
        assert!(matches!(
            decoded_put,
            Request::PutClientState { ref session, ref state }
                if session == "main" && state["scroll"] == 12
        ));
    }

    #[test]
    fn workspace_view_and_stream_frames_roundtrip() {
        let view = WorkspaceView {
            state_seq: 42,
            txs: vec![],
            files: vec![],
            stats: StatsSummary::default(),
            last_focus: Some(FocusInfo {
                actor: "alice".into(),
                path: "src/lib.rs".into(),
                start: 10,
                end: 20,
                action: "peek".into(),
            }),
            recent_conflicts: vec![ConflictInfo {
                actor: "bob".into(),
                path: "src/lib.rs".into(),
                reason: "overlap".into(),
            }],
            client_state: Some(serde_json::json!({"follow": false})),
        };
        let view_json = serde_json::to_string(&view).expect("encode view");
        let view_back: WorkspaceView = serde_json::from_str(&view_json).expect("decode view");
        assert_eq!(view_back.state_seq, 42);
        assert_eq!(view_back.last_focus, view.last_focus);
        assert_eq!(view_back.recent_conflicts, view.recent_conflicts);
        assert_eq!(view_back.client_state, view.client_state);

        let frames = [
            StreamFrame::SubscriptionStarted { seq: 42 },
            StreamFrame::Event {
                seq: 43,
                event: Event::TxReverted {
                    tx_id: 7,
                    actor: "human".into(),
                },
            },
            StreamFrame::EventsLost { missed: 9 },
        ];
        for frame in frames {
            let encoded = serde_json::to_string(&frame).expect("encode frame");
            let decoded: StreamFrame = serde_json::from_str(&encoded).expect("decode frame");
            match (&frame, &decoded) {
                (
                    StreamFrame::SubscriptionStarted { seq: left },
                    StreamFrame::SubscriptionStarted { seq: right },
                )
                | (StreamFrame::Event { seq: left, .. }, StreamFrame::Event { seq: right, .. })
                | (
                    StreamFrame::EventsLost { missed: left },
                    StreamFrame::EventsLost { missed: right },
                ) => assert_eq!(left, right),
                _ => panic!("stream frame variant changed across roundtrip"),
            }
        }
    }
}
