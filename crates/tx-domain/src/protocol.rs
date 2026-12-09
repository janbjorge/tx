use crate::metrics::StatsSummary;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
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
#[serde(tag = "type", rename_all = "snake_case")]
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
    pub status: String,
    pub files: Vec<String>,
    pub added: usize,
    pub removed: usize,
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
