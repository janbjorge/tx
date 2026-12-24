use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub enum Request {
    Find {
        pattern: String,
        paths: Vec<String>,
        /// Keep only files that match a glob; `!GLOB` drops the files that match.
        globs: Vec<String>,
        max: usize,
        /// Lines to show after each hit.
        after: usize,
        actor: String,
    },
    Peek {
        path: String,
        start: Option<usize>,
        end: Option<usize>,
        block: Option<String>,
        actor: String,
    },
    /// Show a file as closed indent folds, or open the fold at `line`.
    Outline {
        path: String,
        line: Option<usize>,
        actor: String,
    },
    /// List files as `path@vN`, sorted, one per line. Exit 1 when none.
    Ls {
        paths: Vec<String>,
        pattern: Option<String>,
        max: usize,
    },
    /// Stage a notation program as one transaction. The text travels
    /// unparsed because `tx-domain` does not depend on `tx-lang`.
    Exec {
        program: String,
        actor: String,
        intent: String,
        diff: bool,
    },
    Status {
        json: bool,
    },
    Log {
        limit: usize,
        json: bool,
        by: Option<String>,
        path: Option<String>,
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
        json: bool,
        /// Also write other actors' staged edits in the files.
        all: bool,
    },
    Reload {
        paths: Vec<String>,
    },
    NetDiff {
        by: Option<String>,
        path: Option<String>,
    },
    Snapshot {
        session: Option<String>,
        limit: usize,
        by: Option<String>,
    },
    PutClientState {
        session: String,
        state: serde_json::Value,
    },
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
    /// Source text of the `tx exec` program that made the transaction.
    pub script: String,
    pub status: String,
    pub files: Vec<String>,
    pub added: usize,
    pub removed: usize,
    /// Unix ms when the store saved the tx as staged; 0 when unknown.
    pub staged_at_ms: u64,
    /// Unix ms when the tx was committed or reverted; 0 while staged or unknown.
    pub done_at_ms: u64,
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
    /// A `tx find` and the number of hits it printed.
    Find {
        actor: String,
        pattern: String,
        paths: Vec<String>,
        hits: usize,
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
        tx_ids: Vec<u64>,
        actor: String,
    },
    Conflict {
        actor: String,
        path: String,
        reason: String,
    },
    /// A request that failed with no other event, or a `tx run`.
    /// `target` is what it named and `detail` the first line of its reply.
    Action {
        actor: String,
        verb: String,
        target: String,
        exit_code: i32,
        detail: String,
    },
}

/// A stored event with its sequence number and the Unix time in
/// milliseconds when the store saved it.
#[derive(Debug, Clone)]
pub struct StampedEvent {
    pub seq: u64,
    pub at_ms: u64,
    pub event: Event,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceView {
    pub state_seq: u64,
    pub txs: Vec<TxSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_state: Option<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_summary_roundtrip() {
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
    }

    #[test]
    fn workspace_view_and_stream_frames_roundtrip() {
        let view = WorkspaceView {
            state_seq: 42,
            txs: vec![],
            client_state: Some(serde_json::json!({"follow": false})),
        };
        let view_json = serde_json::to_string(&view).expect("encode view");
        let view_back: WorkspaceView = serde_json::from_str(&view_json).expect("decode view");
        assert_eq!(view_back.state_seq, 42);
        assert_eq!(view_back.client_state, view.client_state);
    }
}
