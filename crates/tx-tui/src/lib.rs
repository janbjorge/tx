pub mod editor;
mod session;

use anyhow::Result;
use crossterm::event::{self, Event as CEvent, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use crossterm::{execute, queue};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use session::{SessionSaver, SyncMessage, load_view, request, spawn_sync_worker};
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tx_domain::protocol::{Event, Request, StampedEvent, TxFileDiff, TxSummary};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FocusPane {
    Transactions,
    Diff,
}

#[derive(Debug, Clone)]
enum DiffBufferLine {
    TxHeader { tx_idx: usize, text: String },
    DiffText(String),
    ScriptText(String),
    Separator,
}

impl DiffBufferLine {
    fn as_search_text(&self) -> &str {
        match self {
            Self::TxHeader { text, .. } | Self::DiffText(text) | Self::ScriptText(text) => {
                text.as_str()
            }
            Self::Separator => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DiffSection {
    tx_idx: usize,
    start_line: usize,
}

#[derive(Debug, Default)]
struct DiffBuffer {
    lines: Vec<DiffBufferLine>,
    sections: Vec<DiffSection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScriptView {
    Hidden,
    Shown,
}

impl DiffBuffer {
    fn from_txs(txs: &[TxSummary], script_view: ScriptView) -> Self {
        let mut lines = Vec::new();
        let mut sections = Vec::with_capacity(txs.len());
        for (tx_idx, tx) in txs.iter().enumerate() {
            let start_line = lines.len();
            let detail = if tx.intent.is_empty() {
                tx.files.join(", ")
            } else {
                tx.intent.clone()
            };
            let header_text = format!(
                "tx#{} {} (+{} -{}) - {detail}",
                tx.id, tx.actor, tx.added, tx.removed
            );
            lines.push(DiffBufferLine::TxHeader {
                tx_idx,
                text: header_text,
            });
            if script_view == ScriptView::Shown {
                for script_line in tx.script.lines() {
                    lines.push(DiffBufferLine::ScriptText(format!("| {script_line}")));
                }
            }
            for diff_line in tx.diff.lines() {
                lines.push(DiffBufferLine::DiffText(diff_line.to_string()));
            }
            sections.push(DiffSection { tx_idx, start_line });
            if tx_idx + 1 < txs.len() {
                lines.push(DiffBufferLine::Separator);
            }
        }
        Self { lines, sections }
    }

    fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn section_start(&self, tx_idx: usize) -> Option<usize> {
        self.sections.get(tx_idx).map(|sec| sec.start_line)
    }

    fn tx_index_at_line(&self, line: usize) -> Option<usize> {
        if self.sections.is_empty() {
            return None;
        }
        let pos = self.sections.partition_point(|sec| sec.start_line <= line);
        let idx = pos.saturating_sub(1);
        self.sections.get(idx).map(|sec| sec.tx_idx)
    }
}

const MAX_WATCH_TXS: usize = 100;

/// Rows the timeline keeps, newest first.
const MAX_ROWS: usize = 500;
/// Events that watch reads from before its snapshot, for the timeline.
pub(crate) const BACKLOG_EVENTS: usize = MAX_ROWS;
/// A pause of at least this long between two rows shows as a gap line.
const GAP_MS: u64 = 60_000;
/// An actor with an event this recent shows as active in the header.
const ACTIVE_MS: u64 = 10_000;
/// Agents that the strip lists, each with a digit key.
const STRIP_AGENTS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
enum RowKind {
    Tx(u64),
    Focus {
        action: String,
        path: String,
        start: usize,
        end: usize,
    },
    Find {
        pattern: String,
        paths: Vec<String>,
        hits: usize,
    },
    Refused {
        path: String,
        reason: String,
    },
    Committed {
        files: Vec<String>,
    },
    Reverted {
        tx_id: u64,
    },
}

/// One timeline line: an event, its actor, and the Unix time in ms when
/// the store saved it, 0 when unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    at_ms: u64,
    actor: String,
    kind: RowKind,
}

impl Row {
    /// The row for `ev`, or `None` when the filter hides its actor.
    fn of(ev: &Event, at_ms: u64, filter: Option<&str>) -> Option<Self> {
        let (actor, kind) = match ev {
            Event::Focus {
                actor,
                path,
                start,
                end,
                action,
            } => (
                actor,
                RowKind::Focus {
                    action: action.clone(),
                    path: path.clone(),
                    start: *start,
                    end: *end,
                },
            ),
            Event::Find {
                actor,
                pattern,
                paths,
                hits,
            } => (
                actor,
                RowKind::Find {
                    pattern: pattern.clone(),
                    paths: paths.clone(),
                    hits: *hits,
                },
            ),
            Event::TxApplied { tx } => (&tx.actor, RowKind::Tx(tx.id)),
            Event::Conflict {
                actor,
                path,
                reason,
            } => (
                actor,
                RowKind::Refused {
                    path: path.clone(),
                    reason: reason.clone(),
                },
            ),
            // A commit or an undo changes the status of filtered txs, so the
            // filter keeps them.
            Event::Committed { files, actor, .. } => {
                return Some(Self {
                    at_ms,
                    actor: actor.clone(),
                    kind: RowKind::Committed {
                        files: files.clone(),
                    },
                });
            }
            Event::TxReverted { tx_id, actor } => {
                return Some(Self {
                    at_ms,
                    actor: actor.clone(),
                    kind: RowKind::Reverted { tx_id: *tx_id },
                });
            }
        };
        matches_filter(filter, actor).then(|| Self {
            at_ms,
            actor: actor.clone(),
            kind,
        })
    }
}

/// The timeline of a snapshot, newest first: a row for each event of
/// `backlog` (oldest first), then a row without a time for each tx of
/// `txs` whose event the store no longer keeps.
fn timeline(txs: &[TxSummary], backlog: &[StampedEvent], filter: Option<&str>) -> Vec<Row> {
    let held = |id: u64| txs.iter().any(|tx| tx.id == id);
    let mut rows: Vec<Row> = backlog
        .iter()
        .rev()
        .filter_map(|stamped| Row::of(&stamped.event, stamped.at_ms, filter))
        .filter(|row| match row.kind {
            RowKind::Tx(id) => held(id),
            _ => true,
        })
        .collect();
    for tx in txs {
        if !rows.iter().any(|row| row.kind == RowKind::Tx(tx.id)) {
            rows.push(Row {
                at_ms: 0,
                actor: tx.actor.clone(),
                kind: RowKind::Tx(tx.id),
            });
        }
    }
    rows
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// A short age for a timeline row: `45s`, `3m`, `2h`, or `4d`.
fn short_age(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// A duration with its second unit: `45s`, `3m12s`, or `2h05m`.
fn long_age(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m{:02}s", secs / 60, secs % 60),
        _ => format!("{}h{:02}m", secs / 3600, secs % 3600 / 60),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConnectionState {
    Connected,
    Disconnected,
}

struct WatchState {
    txs: Vec<TxSummary>,
    selected: usize,
    tx_list_state: ListState,
    focus: FocusPane,
    follow: bool,
    filter: Option<String>,
    rows: Vec<Row>,
    row_sel: usize,
    edits_only: bool,
    /// The agent whose rows the timeline shows; `None` shows every agent.
    view_actor: Option<String>,
    now_ms: u64,
    diff_buffer: DiffBuffer,
    status_msg: String,
    scroll: usize,
    diff_height: usize,
    search_mode: bool,
    search_query: String,
    search_matcher: Option<SearchMatcher>,
    search_match_idx: usize,
    script_view: ScriptView,
    connection: ConnectionState,
    pending: Option<Request>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenTarget {
    tx_id: u64,
    path: String,
}

impl WatchState {
    fn sync_search_matcher(&mut self) {
        self.search_matcher = compile_search(&self.search_query);
    }

    fn ask_undo(&mut self) {
        // A filter can hide the newest staged tx, which is the only one undo takes.
        if self.filter.is_some() {
            self.status_msg = "undo needs the newest staged tx; clear the filter".into();
            return;
        }
        // Undo takes only the newest staged tx, so skip committed and reverted rows.
        let Some(tx) = self.txs.iter().find(|tx| tx.status == "staged") else {
            self.status_msg = "no staged tx to undo".into();
            return;
        };
        self.status_msg = format!("undo tx#{} by {}? y to confirm", tx.id, tx.actor);
        self.pending = Some(Request::Undo {
            tx_id: Some(tx.id),
            actor: "human".into(),
        });
    }

    fn ask_commit(&mut self) {
        self.status_msg = "commit all staged files? y to confirm".into();
        self.pending = Some(Request::Commit {
            paths: vec![],
            actor: "human".into(),
            json: false,
            // The human commits what the prompt names: every staged file.
            all: true,
        });
    }

    fn selected_open_target(&self) -> Option<OpenTarget> {
        if !self.row_is_tx() {
            return None;
        }
        let tx = self.txs.get(self.selected)?;
        tx.files.first().map(|path| OpenTarget {
            tx_id: tx.id,
            path: path.clone(),
        })
    }

    fn clear_search(&mut self) {
        self.search_query.clear();
        self.sync_search_matcher();
    }

    fn rebuild_diff_buffer(&mut self) {
        self.diff_buffer = DiffBuffer::from_txs(&self.txs, self.script_view);
        self.scroll = self.scroll.min(self.max_diff_scroll());
    }

    fn toggle_script(&mut self) {
        self.script_view = match self.script_view {
            ScriptView::Hidden => ScriptView::Shown,
            ScriptView::Shown => ScriptView::Hidden,
        };
        self.rebuild_diff_buffer();
        self.status_msg = format!("script {:?}", self.script_view);
    }

    fn prepend_tx(&mut self, tx: TxSummary) {
        let was_empty = self.txs.is_empty();
        self.txs.insert(0, tx);
        self.txs.truncate(MAX_WATCH_TXS);
        self.diff_buffer = DiffBuffer::from_txs(&self.txs, self.script_view);
        if self.follow || was_empty {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self
                .selected
                .saturating_add(1)
                .min(self.txs.len().saturating_sub(1));
            // Keep the current diff lines pinned in view when new edits prepend above.
            let inserted_lines = self.diff_buffer.section_start(1).unwrap_or(0);
            self.scroll = self
                .scroll
                .saturating_add(inserted_lines)
                .min(self.max_diff_scroll());
        }
    }

    fn row_visible(&self, idx: usize) -> bool {
        self.rows.get(idx).is_some_and(|row| {
            (!self.edits_only || matches!(row.kind, RowKind::Tx(_)))
                && self
                    .view_actor
                    .as_deref()
                    .is_none_or(|actor| row.actor == actor)
        })
    }

    fn first_visible_row(&self) -> usize {
        (0..self.rows.len())
            .find(|&idx| self.row_visible(idx))
            .unwrap_or(0)
    }

    /// Whether the right pane shows the diff stream: the selected row is a
    /// tx that watch holds, or there is no row.
    fn row_is_tx(&self) -> bool {
        self.rows.get(self.row_sel).is_none_or(
            |row| matches!(row.kind, RowKind::Tx(id) if self.txs.iter().any(|tx| tx.id == id)),
        )
    }

    fn select_row(&mut self, idx: usize) {
        let Some(row) = self.rows.get(idx) else {
            return;
        };
        let tx_id = match row.kind {
            RowKind::Tx(id) => Some(id),
            _ => None,
        };
        self.row_sel = idx;
        if let Some(id) = tx_id
            && let Some(tx_idx) = self.txs.iter().position(|tx| tx.id == id)
        {
            self.selected = tx_idx;
            if let Some(start) = self.diff_buffer.section_start(tx_idx) {
                self.scroll = start.min(self.max_diff_scroll());
            }
        }
    }

    /// Move to the next visible row, the older one when `older`.
    fn step_row(&mut self, older: bool) {
        let next = if older {
            (self.row_sel + 1..self.rows.len()).find(|&idx| self.row_visible(idx))
        } else {
            (0..self.row_sel.min(self.rows.len()))
                .rev()
                .find(|&idx| self.row_visible(idx))
        };
        if let Some(idx) = next {
            self.select_row(idx);
        }
    }

    /// Point the timeline at the row of the selected tx.
    fn sync_row_to_tx(&mut self) {
        let Some(id) = self.txs.get(self.selected).map(|tx| tx.id) else {
            return;
        };
        if let Some(idx) = self.rows.iter().position(|row| row.kind == RowKind::Tx(id)) {
            self.row_sel = idx;
        }
    }

    fn push_row(&mut self, row: Row) {
        self.rows.insert(0, row);
        self.rows.truncate(MAX_ROWS);
        self.row_sel = if self.follow {
            self.first_visible_row()
        } else {
            (self.row_sel + 1).min(self.rows.len() - 1)
        };
    }

    fn toggle_edits_only(&mut self) {
        self.edits_only = !self.edits_only;
        self.reselect_visible();
        self.status_msg = if self.edits_only {
            "edits only".into()
        } else {
            "all events".into()
        };
    }

    /// Move off a row that the view hides: to the next older visible row,
    /// else to the newest visible one.
    fn reselect_visible(&mut self) {
        if self.row_visible(self.row_sel) {
            return;
        }
        let older = (self.row_sel..self.rows.len()).find(|&idx| self.row_visible(idx));
        let idx = older.unwrap_or_else(|| self.first_visible_row());
        self.select_row(idx);
    }

    /// Each actor with the index of its newest row, the most recent first.
    fn agents(&self) -> Vec<(&str, usize)> {
        let mut agents: Vec<(&str, usize)> = Vec::new();
        for (idx, row) in self.rows.iter().enumerate() {
            if !agents.iter().any(|(actor, _)| *actor == row.actor) {
                agents.push((row.actor.as_str(), idx));
            }
        }
        agents
    }

    /// Show only the rows of strip agent `slot`, counted from 1; 0 shows
    /// every agent.
    fn pick_agent(&mut self, slot: usize) {
        if slot == 0 {
            self.view_actor = None;
            self.status_msg = "all agents".into();
        } else {
            let picked = self
                .agents()
                .get(slot - 1)
                .map(|(actor, _)| (*actor).to_string());
            let Some(actor) = picked.filter(|_| slot <= STRIP_AGENTS) else {
                return;
            };
            self.status_msg = format!("only {actor}");
            self.view_actor = Some(actor);
        }
        self.reselect_visible();
    }

    /// The refusals of the actor of row `idx`, from that row back to the
    /// actor's last tx.
    fn refusal_streak(&self, idx: usize) -> usize {
        let Some(actor) = self.rows.get(idx).map(|row| row.actor.as_str()) else {
            return 0;
        };
        let mut count = 0;
        for row in self.rows[idx..].iter().filter(|row| row.actor == actor) {
            match row.kind {
                RowKind::Refused { .. } => count += 1,
                RowKind::Tx(_) => break,
                _ => {}
            }
        }
        count
    }

    fn viewport_title(&self) -> String {
        let Some(tx) = self.txs.get(self.selected) else {
            return "Live Viewport".into();
        };
        let detail = if tx.intent.is_empty() {
            tx.files.join(", ")
        } else {
            tx.intent.clone()
        };
        format!("tx#{} {} - {detail}", tx.id, tx.actor)
    }

    fn select_tx(&mut self, idx: usize) {
        if idx < self.txs.len() {
            self.selected = idx;
            if let Some(start) = self.diff_buffer.section_start(idx) {
                self.scroll = start.min(self.max_diff_scroll());
            }
            self.sync_row_to_tx();
        }
    }

    fn sync_selected_from_scroll(&mut self) {
        if let Some(tx_idx) = self.diff_buffer.tx_index_at_line(self.scroll) {
            self.selected = tx_idx;
            self.sync_row_to_tx();
        }
    }

    fn diff_line_count(&self) -> usize {
        self.diff_buffer.line_count()
    }

    fn max_diff_scroll(&self) -> usize {
        let total = self.diff_line_count();
        let visible = self.diff_height.max(1);
        total.saturating_sub(visible)
    }

    fn scroll_diff_down(&mut self, amount: usize) {
        if !self.row_is_tx() {
            return;
        }
        let max_scroll = self.max_diff_scroll();
        let next = self.scroll.saturating_add(amount).min(max_scroll);
        if next != self.scroll {
            self.scroll = next;
            if self.scroll > 0 {
                self.follow = false;
            }
            self.sync_selected_from_scroll();
        }
    }

    fn scroll_diff_up(&mut self, amount: usize) {
        if !self.row_is_tx() {
            return;
        }
        let next = self.scroll.saturating_sub(amount);
        if next != self.scroll {
            self.scroll = next;
            self.sync_selected_from_scroll();
        }
    }

    fn diff_match_lines(&self) -> Vec<usize> {
        let Some(matcher) = self.search_matcher.as_ref() else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for (idx, line) in self.diff_buffer.lines.iter().enumerate() {
            if matcher.is_match(line.as_search_text()) {
                hits.push(idx);
            }
        }
        hits
    }

    fn tx_match_indices(&self) -> Vec<usize> {
        let Some(matcher) = self.search_matcher.as_ref() else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for (idx, tx) in self.txs.iter().enumerate() {
            let found = matcher.is_match(&tx.actor)
                || matcher.is_match(&tx.intent)
                || tx.files.iter().any(|file| matcher.is_match(file))
                || matcher.is_match(&tx.diff);
            if found {
                hits.push(idx);
            }
        }
        hits
    }

    fn jump_to_match(&mut self, step: isize) {
        if self.search_query.is_empty() {
            return;
        }
        match self.focus {
            FocusPane::Diff => {
                let matches = self.diff_match_lines();
                if matches.is_empty() {
                    self.status_msg = format!("no match for '{}'", self.search_query);
                    return;
                }
                let next = advance_index(self.search_match_idx, matches.len(), step);
                self.search_match_idx = next;
                self.scroll = matches[next].min(self.max_diff_scroll());
                if self.scroll > 0 {
                    self.follow = false;
                }
                self.sync_selected_from_scroll();
                self.status_msg =
                    format!("/{} [{}/{}]", self.search_query, next + 1, matches.len());
            }
            FocusPane::Transactions => {
                let matches = self.tx_match_indices();
                if matches.is_empty() {
                    self.status_msg = format!("no tx match for '{}'", self.search_query);
                    return;
                }
                let next = advance_index(self.search_match_idx, matches.len(), step);
                self.search_match_idx = next;
                self.follow = false;
                self.select_tx(matches[next]);
                self.status_msg =
                    format!("/{} [{}/{}]", self.search_query, next + 1, matches.len());
            }
        }
    }

    fn handle_search_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                self.search_mode = false;
                self.clear_search();
                self.status_msg.clear();
            }
            KeyCode::Enter => {
                self.search_mode = false;
                self.search_match_idx = 0;
                self.sync_search_matcher();
                self.jump_to_match(0);
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.sync_search_matcher();
            }
            KeyCode::Char(ch) => {
                self.search_query.push(ch);
                self.sync_search_matcher();
            }
            _ => {}
        }
    }

    fn jump_top(&mut self) {
        match self.focus {
            FocusPane::Transactions => {
                self.follow = false;
                let first = self.first_visible_row();
                self.select_row(first);
            }
            FocusPane::Diff => {
                self.scroll = 0;
                self.sync_selected_from_scroll();
            }
        }
    }

    fn jump_bottom(&mut self) {
        match self.focus {
            FocusPane::Transactions => {
                self.follow = false;
                if let Some(last) = (0..self.rows.len())
                    .rev()
                    .find(|&idx| self.row_visible(idx))
                {
                    self.select_row(last);
                }
            }
            FocusPane::Diff => {
                self.scroll = self.max_diff_scroll();
                if self.scroll > 0 {
                    self.follow = false;
                }
                self.sync_selected_from_scroll();
            }
        }
    }

    fn handle_nav_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> bool {
        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('d') => {
                    self.scroll_diff_down(15);
                    return true;
                }
                KeyCode::Char('u') => {
                    self.scroll_diff_up(15);
                    return true;
                }
                _ => return false,
            }
        }
        match code {
            KeyCode::Char('/') => {
                self.search_mode = true;
                self.clear_search();
                self.search_match_idx = 0;
            }
            KeyCode::Esc => {
                self.clear_search();
                self.status_msg.clear();
            }
            KeyCode::Char('n') => self.jump_to_match(1),
            KeyCode::Char('N') => self.jump_to_match(-1),
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    FocusPane::Transactions => FocusPane::Diff,
                    FocusPane::Diff => FocusPane::Transactions,
                };
            }
            KeyCode::Char('h') | KeyCode::Left => self.focus = FocusPane::Transactions,
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => self.focus = FocusPane::Diff,
            KeyCode::PageDown | KeyCode::Char('d' | ' ') => self.scroll_diff_down(15),
            KeyCode::PageUp | KeyCode::Char('b' | 'u') => self.scroll_diff_up(15),
            KeyCode::Char('j') | KeyCode::Down => match self.focus {
                FocusPane::Transactions => {
                    self.follow = false;
                    self.step_row(true);
                }
                FocusPane::Diff => self.scroll_diff_down(1),
            },
            KeyCode::Char('k') | KeyCode::Up => match self.focus {
                FocusPane::Transactions => {
                    self.follow = false;
                    self.step_row(false);
                }
                FocusPane::Diff => self.scroll_diff_up(1),
            },
            KeyCode::Char('g') | KeyCode::Home => self.jump_top(),
            KeyCode::Char('G') | KeyCode::End => self.jump_bottom(),
            _ => return false,
        }
        true
    }
}

impl WatchState {
    fn new(initial_txs: Vec<TxSummary>, filter: Option<String>) -> Self {
        let mut state = Self {
            diff_buffer: DiffBuffer::from_txs(&initial_txs, ScriptView::Hidden),
            txs: initial_txs,
            selected: 0,
            tx_list_state: ListState::default(),
            focus: FocusPane::Transactions,
            follow: true,
            filter,
            rows: Vec::new(),
            row_sel: 0,
            edits_only: false,
            view_actor: None,
            now_ms: 0,
            status_msg: String::new(),
            scroll: 0,
            diff_height: 20,
            search_mode: false,
            search_query: String::new(),
            search_matcher: None,
            search_match_idx: 0,
            script_view: ScriptView::Hidden,
            connection: ConnectionState::Connected,
            pending: None,
        };
        if !state.txs.is_empty() {
            state.select_tx(0);
        }
        state
    }
}

struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err.into());
        }
        Ok(Self { active: true })
    }

    fn restore(
        &mut self,
        terminal: &mut Terminal<CrosstermBackend<BufWriter<io::Stdout>>>,
    ) -> Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let raw_res = disable_raw_mode();
        let screen_res = execute!(terminal.backend_mut(), LeaveAlternateScreen);
        let cursor_res = terminal.show_cursor();
        raw_res?;
        screen_res?;
        cursor_res?;
        Ok(())
    }
}

fn restore_terminal_to(out: &mut impl io::Write) -> io::Result<()> {
    execute!(out, LeaveAlternateScreen, crossterm::cursor::Show)
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = disable_raw_mode();
            let _ = restore_terminal_to(&mut io::stdout());
        }
    }
}

pub async fn run_watch(root: PathBuf, filter: Option<String>, session: String) -> Result<()> {
    let (snapshot, backlog) = load_view(&root, &session, filter.as_deref(), &mut None).await?;
    let cursor = snapshot.state_seq;
    let mut state = WatchState::new(Vec::new(), filter.clone());
    state.apply_snapshot(snapshot, &backlog, true);

    let mut saver = SessionSaver::new(session.clone(), state.to_session_state());
    let mut sync_rx = spawn_sync_worker(root.clone(), session, filter, cursor);

    let mut guard = TerminalGuard::enter()?;
    let stdout = BufWriter::with_capacity(64 * 1024, io::stdout());
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut input = InputReader::start();
    let res = watch_loop(
        &mut terminal,
        &root,
        &mut state,
        &mut sync_rx,
        &mut input,
        &mut saver,
    )
    .await;
    input.stop();
    let restore_res = guard.restore(&mut terminal);

    saver.flush_now(&root, &state.to_session_state()).await;

    restore_res?;
    res
}

struct InputReader {
    stop: Arc<AtomicBool>,
    rx: mpsc::UnboundedReceiver<CEvent>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl InputReader {
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (rx, handle) = spawn_input_reader(Arc::clone(&stop));
        Self {
            stop,
            rx,
            handle: Some(handle),
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    fn restart(&mut self) {
        self.stop();
        *self = Self::start();
    }
}

impl Drop for InputReader {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_input_reader(
    stop: Arc<AtomicBool>,
) -> (mpsc::UnboundedReceiver<CEvent>, std::thread::JoinHandle<()>) {
    let (input_tx, input_rx) = mpsc::unbounded_channel();
    let handle = std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match event::poll(Duration::from_millis(50)) {
                Ok(true) => match event::read() {
                    Ok(ev) => {
                        if input_tx.send(ev).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                Ok(false) => {}
                Err(_) => break,
            }
        }
    });
    (input_rx, handle)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputOutcome {
    Ignored,
    Redraw,
    OpenEditor,
    Quit,
}

async fn handle_input_event(ev: CEvent, root: &Path, state: &mut WatchState) -> InputOutcome {
    match ev {
        CEvent::Key(key) if key.kind != KeyEventKind::Release => {
            handle_key(key.code, key.modifiers, root, state).await
        }
        CEvent::Resize(_, _) => InputOutcome::Redraw,
        _ => InputOutcome::Ignored,
    }
}

fn apply_sync_message(state: &mut WatchState, saver: &mut SessionSaver, msg: SyncMessage) {
    match msg {
        SyncMessage::Resynced { snapshot, backlog } => {
            state.connection = ConnectionState::Connected;
            state.apply_snapshot(*snapshot, &backlog, false);
            saver.resume_after_reconnect(&state.to_session_state());
        }
        SyncMessage::LiveEvent(ev, at_ms) => {
            state.connection = ConnectionState::Connected;
            apply_event(state, ev, at_ms);
        }
        SyncMessage::Disconnected { reason } => {
            state.connection = ConnectionState::Disconnected;
            state.status_msg = reason;
        }
    }
}

async fn wait_for_save_deadline(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(target) => tokio::time::sleep_until(target).await,
        None => std::future::pending::<()>().await,
    }
}

async fn drain_pending_events(
    terminal: &mut Terminal<CrosstermBackend<BufWriter<io::Stdout>>>,
    root: &Path,
    state: &mut WatchState,
    sync_rx: &mut mpsc::Receiver<SyncMessage>,
    input: &mut InputReader,
    saver: &mut SessionSaver,
    dirty: &mut bool,
) -> Result<bool> {
    // Drain coalesced events so rapid scroll ticks never build input backlog.
    while let Ok(ev) = input.rx.try_recv() {
        match handle_input_event(ev, root, state).await {
            InputOutcome::Quit => return Ok(true),
            InputOutcome::OpenEditor => {
                open_selected_in_editor(terminal, input, root, state).await?;
                *dirty = true;
                break;
            }
            InputOutcome::Redraw => *dirty = true,
            InputOutcome::Ignored => {}
        }
    }
    while let Ok(msg) = sync_rx.try_recv() {
        apply_sync_message(state, saver, msg);
        *dirty = true;
    }
    Ok(false)
}

async fn watch_loop(
    terminal: &mut Terminal<CrosstermBackend<BufWriter<io::Stdout>>>,
    root: &Path,
    state: &mut WatchState,
    sync_rx: &mut mpsc::Receiver<SyncMessage>,
    input: &mut InputReader,
    saver: &mut SessionSaver,
) -> Result<()> {
    let mut dirty = true;
    // Redraw each second so the ages and idle times stay current.
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        if dirty {
            // Synchronized updates batch the frame atomically in terminals that support DEC 2026.
            queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
            let draw_res = terminal.draw(|frame| render_ui(frame, state)).map(|_| ());
            let end_res = execute!(terminal.backend_mut(), EndSynchronizedUpdate);
            draw_res?;
            end_res?;
            dirty = false;
        }

        let mut open_editor = false;
        let save_deadline = saver.next_deadline();
        tokio::select! {
            biased;
            maybe_input = input.rx.recv() => {
                let Some(first) = maybe_input else {
                    return Ok(());
                };
                match handle_input_event(first, root, state).await {
                    InputOutcome::Quit => return Ok(()),
                    InputOutcome::OpenEditor => open_editor = true,
                    InputOutcome::Redraw => dirty = true,
                    InputOutcome::Ignored => {}
                }
            }
            Some(msg) = sync_rx.recv() => {
                apply_sync_message(state, saver, msg);
                dirty = true;
            }
            () = wait_for_save_deadline(save_deadline) => {
                let current = state.to_session_state();
                if state.connection == ConnectionState::Connected {
                    saver.flush_now(root, &current).await;
                } else {
                    saver.pause_until_reconnect(&current);
                }
            }
            _ = tick.tick() => dirty = true,
        }

        if open_editor {
            open_selected_in_editor(terminal, input, root, state).await?;
            dirty = true;
            continue;
        }

        if drain_pending_events(terminal, root, state, sync_rx, input, saver, &mut dirty).await? {
            return Ok(());
        }
        saver.mark_if_changed(&state.to_session_state());
    }
}

async fn fetch_tx_file_diff(
    root: &Path,
    tx_id: u64,
    path: String,
) -> std::result::Result<TxFileDiff, String> {
    let resp = request(root, Request::GetTxFileDiff { tx_id, path })
        .await
        .map_err(|err| format!("open failed: {err}"))?;
    if resp.exit_code != 0 {
        return Err(resp.output.trim().to_string());
    }
    resp.data
        .and_then(|val| serde_json::from_value::<TxFileDiff>(val).ok())
        .ok_or_else(|| "open failed: invalid tx diff response".into())
}

struct PreparedEditorOpen {
    left_path: PathBuf,
    right_path: PathBuf,
    temp_paths: Vec<PathBuf>,
    label: String,
}

async fn prepare_editor_open(
    root: &Path,
    target: OpenTarget,
) -> std::result::Result<PreparedEditorOpen, String> {
    let OpenTarget { tx_id, path } = target;
    let diff = fetch_tx_file_diff(root, tx_id, path).await?;
    let (before_path, after_path) =
        editor::write_tx_diff_files(&diff).map_err(|err| format!("open failed: {err}"))?;
    Ok(PreparedEditorOpen {
        left_path: before_path.clone(),
        right_path: after_path.clone(),
        temp_paths: vec![before_path, after_path],
        label: format!("tx#{tx_id} {}", diff.path),
    })
}

async fn open_selected_in_editor(
    terminal: &mut Terminal<CrosstermBackend<BufWriter<io::Stdout>>>,
    input: &mut InputReader,
    root: &Path,
    state: &mut WatchState,
) -> Result<()> {
    let Some(target) = state.selected_open_target() else {
        state.status_msg = "no file selected".into();
        return Ok(());
    };
    let spec = match editor::EditorSpec::resolve(None) {
        Ok(spec) => spec,
        Err(err) => {
            state.status_msg = err.to_string();
            return Ok(());
        }
    };
    let prepared = match prepare_editor_open(root, target).await {
        Ok(prepared) => prepared,
        Err(msg) => {
            state.status_msg = msg;
            return Ok(());
        }
    };
    let opts = editor::OpenOptions {
        diff: true,
        line: None,
    };
    let invocation = match editor::build_invocation(
        &spec,
        &prepared.left_path,
        &prepared.right_path,
        true,
        opts,
    ) {
        Ok(inv) => inv,
        Err(err) => {
            editor::cleanup_preview_files(&prepared.temp_paths);
            state.status_msg = err.to_string();
            return Ok(());
        }
    };
    if spec.needs_terminal() {
        run_terminal_editor(
            terminal,
            input,
            &spec,
            &invocation,
            &prepared.temp_paths,
            &prepared.label,
            state,
        )?;
    } else {
        let cleanup_paths = if spec.should_cleanup_temp() {
            prepared.temp_paths.clone()
        } else {
            Vec::new()
        };
        match editor::spawn_detached_with_cleanup(&invocation, cleanup_paths) {
            Ok(()) => {
                state.status_msg = format!("opened {} in {}", prepared.label, spec.display_name());
            }
            Err(err) => {
                editor::cleanup_preview_files(&prepared.temp_paths);
                state.status_msg = err.to_string();
            }
        }
    }
    Ok(())
}

struct PreviewCleanupGuard<'a> {
    paths: &'a [PathBuf],
    enabled: bool,
}

impl Drop for PreviewCleanupGuard<'_> {
    fn drop(&mut self) {
        if self.enabled {
            editor::cleanup_preview_files(self.paths);
        }
    }
}

fn run_terminal_editor(
    terminal: &mut Terminal<CrosstermBackend<BufWriter<io::Stdout>>>,
    input: &mut InputReader,
    spec: &editor::EditorSpec,
    invocation: &editor::EditorInvocation,
    temp_paths: &[PathBuf],
    label: &str,
    state: &mut WatchState,
) -> Result<()> {
    let _cleanup = PreviewCleanupGuard {
        paths: temp_paths,
        enabled: spec.should_cleanup_temp(),
    };
    input.stop();
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    let run_res = editor::run_blocking(invocation);

    enable_raw_mode()?;
    execute!(terminal.backend_mut(), EnterAlternateScreen)?;
    terminal.clear()?;
    input.restart();

    match run_res {
        Ok(()) => {
            state.status_msg = format!("opened {label} in {}", spec.display_name());
        }
        Err(err) => {
            state.status_msg = err.to_string();
        }
    }
    Ok(())
}

fn advance_index(current: usize, len: usize, step: isize) -> usize {
    if len == 0 {
        return 0;
    }
    if step == 0 {
        return if current >= len { 0 } else { current };
    }
    if step > 0 {
        if current >= len {
            0
        } else {
            (current + 1) % len
        }
    } else if current == 0 || current >= len {
        len - 1
    } else {
        current - 1
    }
}

async fn handle_key(
    code: KeyCode,
    modifiers: KeyModifiers,
    root: &Path,
    state: &mut WatchState,
) -> InputOutcome {
    if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
        return InputOutcome::Quit;
    }
    if let Some(request) = state.pending.take() {
        if code == KeyCode::Char('y') {
            run_request(root, state, &request).await;
            return InputOutcome::Redraw;
        }
        state.status_msg = "cancelled".into();
    }
    if state.search_mode {
        state.handle_search_key(code);
        return InputOutcome::Redraw;
    }
    if state.handle_nav_key(code, modifiers) {
        return InputOutcome::Redraw;
    }
    if modifiers.contains(KeyModifiers::CONTROL) {
        return InputOutcome::Redraw;
    }
    match code {
        KeyCode::Char('q') => return InputOutcome::Quit,
        KeyCode::Char('o') => return InputOutcome::OpenEditor,
        KeyCode::Char('s') => state.toggle_script(),
        KeyCode::Char('f') => {
            state.follow = !state.follow;
            if state.follow {
                state.selected = 0;
                state.scroll = 0;
                let first = state.first_visible_row();
                state.select_row(first);
            }
            state.status_msg = format!("follow {}", if state.follow { "ON" } else { "OFF" });
        }
        KeyCode::Char('e') => state.toggle_edits_only(),
        KeyCode::Char(digit @ '0'..='5') => {
            let slot = digit
                .to_digit(10)
                .and_then(|slot| usize::try_from(slot).ok());
            state.pick_agent(slot.unwrap_or(0));
        }
        KeyCode::Char('U') => state.ask_undo(),
        KeyCode::Char('c') => state.ask_commit(),
        _ => {}
    }
    InputOutcome::Redraw
}

async fn run_request(root: &Path, state: &mut WatchState, request: &Request) {
    match session::request(root, request.clone()).await {
        Ok(resp) => state.status_msg = resp.output.trim().to_string(),
        Err(err) => state.status_msg = format!("request failed: {err}"),
    }
}

fn matches_filter(filter: Option<&str>, actor: &str) -> bool {
    filter.is_none_or(|expected| actor == expected)
}

fn apply_event(state: &mut WatchState, ev: Event, at_ms: u64) {
    let row = Row::of(&ev, at_ms, state.filter.as_deref());
    match ev {
        Event::TxApplied { tx } => {
            if row.is_none() {
                return;
            }
            state.prepend_tx(tx);
        }
        Event::TxReverted { tx_id, .. } => {
            for item in &mut state.txs {
                if item.id == tx_id {
                    item.status = "reverted".into();
                }
            }
            state.rebuild_diff_buffer();
        }
        Event::Committed { tx_ids, .. } => {
            for item in &mut state.txs {
                if item.status == "staged" && tx_ids.contains(&item.id) {
                    item.status = "committed".into();
                }
            }
            state.rebuild_diff_buffer();
        }
        Event::Focus { .. } | Event::Find { .. } | Event::Conflict { .. } => {}
    }
    if let Some(row) = row {
        state.push_row(row);
    }
}

fn render_header(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let dim = Style::default().fg(Color::DarkGray);
    let mut spans = vec![
        Span::styled(
            " tx watch ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
    ];
    let agents = state.agents();
    match agents.as_slice() {
        [] => spans.push(Span::styled("waiting for agent activity...", dim)),
        // With one agent the strip is hidden, so the header shows its idle time.
        [(actor, newest)] => {
            let (text, color) = idle_text(state.now_ms, state.rows[*newest].at_ms);
            spans.push(Span::styled(
                format!("{actor} {text}"),
                Style::default().fg(color),
            ));
        }
        more => spans.push(Span::styled(format!("{} agents", more.len()), dim)),
    }
    let staged = state.txs.iter().filter(|tx| tx.status == "staged").count();
    let refused = state
        .rows
        .iter()
        .filter(|row| matches!(row.kind, RowKind::Refused { .. }))
        .count();
    spans.push(Span::styled(format!("   {staged} staged · "), dim));
    spans.push(Span::styled(
        format!("{refused} refused"),
        if refused > 0 {
            Style::default().fg(Color::Red)
        } else {
            dim
        },
    ));
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// How long ago `at_ms` was, as `active` or `idle 2m14s`, and its color.
fn idle_text(now_ms: u64, at_ms: u64) -> (String, Color) {
    if at_ms == 0 {
        return ("-".into(), Color::DarkGray);
    }
    let idle = now_ms.saturating_sub(at_ms);
    if idle < ACTIVE_MS {
        ("active".into(), Color::Green)
    } else if idle < GAP_MS {
        (format!("idle {}", long_age(idle)), Color::Gray)
    } else {
        (format!("idle {}", long_age(idle)), Color::Yellow)
    }
}

/// One line per agent: its digit key, idle time, staged and refused
/// counts, and its newest event. Refusals since its last edit show red.
fn render_agents(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let dim = Style::default().fg(Color::DarkGray);
    let mut lines = Vec::new();
    for (slot, (actor, newest)) in state.agents().into_iter().take(STRIP_AGENTS).enumerate() {
        let picked = state.view_actor.as_deref() == Some(actor);
        let (idle, idle_color) = idle_text(state.now_ms, state.rows[newest].at_ms);
        let staged = state
            .txs
            .iter()
            .filter(|tx| tx.actor == actor && tx.status == "staged")
            .count();
        let refused = state
            .rows
            .iter()
            .filter(|row| row.actor == actor && matches!(row.kind, RowKind::Refused { .. }))
            .count();
        let climbing = state.refusal_streak(newest) > 0;
        let mut spans = vec![
            Span::styled(
                format!(" {} ", slot + 1),
                if picked {
                    Style::default().fg(Color::Black).bg(Color::Cyan)
                } else {
                    dim
                },
            ),
            Span::styled(
                format!(" {actor:<12} "),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{idle:<12} "), Style::default().fg(idle_color)),
            Span::styled(format!("{staged} staged  "), dim),
            Span::styled(
                format!("{refused} refused  "),
                if climbing {
                    Style::default().fg(Color::Red)
                } else {
                    dim
                },
            ),
        ];
        spans.extend(row_body(state, &state.rows[newest], None));
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// The lines of the agent strip: one per agent, and none for a single agent.
fn strip_height(state: &WatchState) -> u16 {
    let agent_count = state.agents().len();
    if agent_count < 2 {
        return 0;
    }
    u16::try_from(agent_count.min(STRIP_AGENTS)).unwrap_or(0)
}

fn render_ui(frame: &mut ratatui::Frame, state: &mut WatchState) {
    state.now_ms = now_ms();
    let strip = strip_height(state);
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(strip),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .split(frame.area());

    render_header(frame, outer[0], state);
    if strip > 0 {
        render_agents(frame, outer[1], state);
    }

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(outer[2]);

    state.diff_height = usize::from(body[1].height.saturating_sub(2).max(1));
    state.scroll = state.scroll.min(state.max_diff_scroll());
    render_timeline(frame, body[0], state);
    if state.row_is_tx() {
        render_diff_pane(frame, body[1], state);
    } else {
        render_detail_pane(frame, body[1], state);
    }

    let follow_badge = if state.follow {
        "FOLLOW:ON"
    } else {
        "FOLLOW:OFF"
    };
    let keys = if state.search_mode {
        Line::from(vec![
            Span::styled(
                " SEARCH ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!(" /{}_", state.search_query)),
            Span::styled(
                "   [Enter] find  [Esc] cancel",
                Style::default().fg(Color::DarkGray),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled(
                format!(" {follow_badge} "),
                Style::default().fg(Color::Black).bg(if state.follow {
                    Color::Green
                } else {
                    Color::Yellow
                }),
            ),
            Span::raw(
                "  [Tab/h/l] pane  [j/k/C-d/C-u] scroll  [/] search  [n/N] match  [f] follow  [e] edits  [1-5/0] agent  [s] script  [o] open  [U] undo  [c] commit  [q] quit",
            ),
        ])
    };
    // The status has a line of its own, so the key list never clips it.
    let status = Line::from(Span::styled(
        state.status_msg.as_str(),
        Style::default().fg(Color::Magenta),
    ));
    frame.render_widget(Paragraph::new(vec![status, keys]), outer[3]);
}

fn pane_border_style(active: bool) -> Style {
    if active {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

/// Status is shown by color only, to leave width for the diff.
fn status_color(status: &str) -> Color {
    match status {
        "staged" => Color::Yellow,
        "committed" => Color::Green,
        _ => Color::DarkGray,
    }
}

fn row_line(state: &WatchState, row: &Row, matcher: Option<&SearchMatcher>) -> Line<'static> {
    let dim = Style::default().fg(Color::DarkGray);
    let age = if row.at_ms == 0 {
        "-".to_string()
    } else {
        short_age(state.now_ms.saturating_sub(row.at_ms))
    };
    let mut spans = vec![Span::styled(format!("{age:>3} "), dim)];
    spans.extend(row_body(state, row, matcher));
    spans.push(Span::styled(format!("  @{}", row.actor), dim));
    Line::from(spans)
}

/// What happened in `row`, without its age and actor.
fn row_body(state: &WatchState, row: &Row, matcher: Option<&SearchMatcher>) -> Vec<Span<'static>> {
    let dim = Style::default().fg(Color::DarkGray);
    let mut spans = Vec::new();
    match &row.kind {
        RowKind::Tx(id) => {
            if let Some(tx) = state.txs.iter().find(|tx| tx.id == *id) {
                let files = tx.files.join(",");
                let label = if tx.intent.is_empty() {
                    files
                } else {
                    format!("{files}  {}", tx.intent)
                };
                spans.push(Span::styled(
                    format!("#{} ", tx.id),
                    Style::default()
                        .fg(status_color(&tx.status))
                        .add_modifier(Modifier::BOLD),
                ));
                spans.extend(highlight_spans(&label, Style::default(), matcher));
            } else {
                spans.push(Span::styled(format!("#{id} (no longer held)"), dim));
            }
        }
        RowKind::Focus {
            action,
            path,
            start,
            end,
        } => spans.push(Span::styled(format!("{action} {path}:{start}..{end}"), dim)),
        RowKind::Find { pattern, hits, .. } => {
            spans.push(Span::styled(format!("find '{pattern}' ({hits} hits)"), dim));
        }
        RowKind::Refused { path, reason } => {
            let first = reason.lines().next().unwrap_or_default();
            let first = first.strip_prefix("error: ").unwrap_or(first);
            let text = if path.is_empty() {
                format!("✗ {first}")
            } else {
                format!("✗ {path} {first}")
            };
            spans.push(Span::styled(text, Style::default().fg(Color::Red)));
        }
        RowKind::Committed { files } => spans.push(Span::styled(
            format!("✓ commit {} files", files.len()),
            Style::default().fg(Color::Green),
        )),
        RowKind::Reverted { tx_id } => spans.push(Span::styled(
            format!("↶ undo #{tx_id}"),
            Style::default().fg(Color::Magenta),
        )),
    }
    spans
}

fn render_timeline(frame: &mut ratatui::Frame, area: Rect, state: &mut WatchState) {
    let matcher = state.search_matcher.as_ref();
    let mut items = Vec::new();
    let mut selected_item = None;
    let mut newer_at: u64 = 0;
    let mut shown = 0;
    for (idx, row) in state.rows.iter().enumerate() {
        if !state.row_visible(idx) {
            continue;
        }
        let pause = newer_at.saturating_sub(row.at_ms);
        if newer_at > 0 && row.at_ms > 0 && pause >= GAP_MS {
            items.push(ListItem::new(Line::styled(
                format!("    ·· {} gap ··", long_age(pause)),
                Style::default().fg(Color::DarkGray),
            )));
        }
        if row.at_ms > 0 {
            newer_at = row.at_ms;
        }
        if idx == state.row_sel {
            selected_item = Some(items.len());
        }
        items.push(ListItem::new(row_line(state, row, matcher)));
        shown += 1;
    }
    let title = if state.edits_only {
        format!(" Edits ({shown}) ")
    } else {
        format!(" Timeline ({shown}) ")
    };
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(pane_border_style(state.focus == FocusPane::Transactions))
                .title(title),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
    state.tx_list_state.select(selected_item);
    frame.render_stateful_widget(list, area, &mut state.tx_list_state);
}

enum SearchMatcher {
    Regex(Regex),
    Literal(String),
}

impl SearchMatcher {
    fn is_match(&self, text: &str) -> bool {
        match self {
            Self::Regex(re) => re.is_match(text),
            Self::Literal(needle) => text.to_lowercase().contains(needle),
        }
    }

    fn find_ranges(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        match self {
            Self::Regex(re) => {
                let mut ranges = Vec::new();
                for hit in re.find_iter(text) {
                    if hit.start() < hit.end() {
                        ranges.push(hit.start()..hit.end());
                    }
                }
                ranges
            }
            Self::Literal(_) => Vec::new(),
        }
    }
}

fn compile_search(query: &str) -> Option<SearchMatcher> {
    if query.is_empty() {
        return None;
    }
    if let Ok(re) = RegexBuilder::new(query).case_insensitive(true).build() {
        return Some(SearchMatcher::Regex(re));
    }
    if let Ok(re) = RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
    {
        return Some(SearchMatcher::Regex(re));
    }
    Some(SearchMatcher::Literal(query.to_lowercase()))
}

fn search_match_style() -> Style {
    Style::default()
        .fg(Color::Black)
        .bg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

fn highlight_spans(
    text: &str,
    base_style: Style,
    matcher: Option<&SearchMatcher>,
) -> Vec<Span<'static>> {
    let Some(pat) = matcher else {
        return vec![Span::styled(text.to_string(), base_style)];
    };
    let ranges = pat.find_ranges(text);
    if ranges.is_empty() {
        return vec![Span::styled(text.to_string(), base_style)];
    }
    let highlight = search_match_style();
    let mut spans = Vec::with_capacity(ranges.len() * 2 + 1);
    let mut cursor = 0;
    for range in ranges {
        if range.start > cursor {
            spans.push(Span::styled(
                text[cursor..range.start].to_string(),
                base_style,
            ));
        }
        spans.push(Span::styled(
            text[range.start..range.end].to_string(),
            highlight,
        ));
        cursor = range.end;
    }
    if cursor < text.len() {
        spans.push(Span::styled(text[cursor..].to_string(), base_style));
    }
    spans
}

fn style_diff_header(
    tx: &TxSummary,
    text: &str,
    active: bool,
    matcher: Option<&SearchMatcher>,
) -> Line<'static> {
    let status_color = status_color(&tx.status);
    let marker = if active { "▸ " } else { "  " };
    let mut header_style = Style::default()
        .fg(if active { Color::White } else { status_color })
        .add_modifier(Modifier::BOLD);
    let mut marker_style = Style::default().fg(status_color);
    if active {
        header_style = header_style.bg(Color::DarkGray);
        marker_style = marker_style.bg(Color::DarkGray);
    }
    let mut spans = vec![Span::styled(marker, marker_style)];
    spans.extend(highlight_spans(text, header_style, matcher));
    Line::from(spans)
}

fn style_diff_line(line: &str, matcher: Option<&SearchMatcher>) -> Line<'static> {
    let base_style = if line.starts_with("+++") || line.starts_with("---") {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else if line.starts_with('+') {
        Style::default().fg(Color::Green)
    } else if line.starts_with('-') {
        Style::default().fg(Color::Red)
    } else if line.starts_with("@@") {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };
    Line::from(highlight_spans(line, base_style, matcher))
}

fn render_diff_pane(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let matcher = state.search_matcher.as_ref();
    let total_lines = state.diff_line_count();
    let visible_lines: Vec<Line<'static>> = if total_lines == 0 {
        vec![Line::from(
            "No edits yet. Run `tx peek` or `tx exec` in another terminal.",
        )]
    } else {
        let start = state.scroll.min(total_lines);
        let end = start.saturating_add(state.diff_height).min(total_lines);
        let mut out = Vec::with_capacity(end.saturating_sub(start));
        for buf_line in &state.diff_buffer.lines[start..end] {
            let rendered = match buf_line {
                DiffBufferLine::TxHeader { tx_idx, text } => {
                    let active = *tx_idx == state.selected;
                    match state.txs.get(*tx_idx) {
                        Some(tx) => style_diff_header(tx, text, active, matcher),
                        None => Line::from(text.clone()),
                    }
                }
                DiffBufferLine::DiffText(text) => style_diff_line(text, matcher),
                DiffBufferLine::ScriptText(text) => Line::from(highlight_spans(
                    text,
                    Style::default().fg(Color::DarkGray),
                    matcher,
                )),
                DiffBufferLine::Separator => Line::default(),
            };
            out.push(rendered);
        }
        out
    };
    let viewport_title = state.viewport_title();
    let title = if total_lines > state.diff_height {
        format!(
            " {viewport_title} (L{}/{total_lines}) ",
            state.scroll.saturating_add(1),
        )
    } else {
        format!(" {viewport_title} ")
    };
    let diff_view = Paragraph::new(visible_lines).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(pane_border_style(state.focus == FocusPane::Diff))
            .title(title),
    );
    frame.render_widget(diff_view, area);
}

/// The detail of the selected refusal: how many came in a row, the file,
/// and the whole reply that the agent got.
fn refusal_lines(state: &WatchState, path: &str, reason: &str) -> Vec<Line<'static>> {
    let streak = state.refusal_streak(state.row_sel);
    let head = if streak > 1 {
        format!("exec refused, {streak} in a row since the last edit")
    } else {
        "exec refused".to_string()
    };
    let mut lines = vec![Line::styled(
        head,
        Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
    )];
    if !path.is_empty() {
        lines.push(Line::from(format!("file: {path}")));
    }
    lines.push(Line::default());
    lines.extend(reason.lines().map(|line| Line::from(line.to_string())));
    lines
}

// shortcut: the detail pane does not scroll, so a refusal longer than the
// pane is cut at its bottom; add a scroll offset if that shows up in use.
fn render_detail_pane(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let Some(row) = state.rows.get(state.row_sel) else {
        return;
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    let kind = match &row.kind {
        RowKind::Tx(id) => {
            lines.push(Line::from(format!(
                "tx#{id} is older than the {MAX_WATCH_TXS} txs that watch holds."
            )));
            "tx"
        }
        RowKind::Focus {
            action,
            path,
            start,
            end,
        } => {
            lines.push(Line::from(format!("{action} {path} lines {start}..{end}")));
            action.as_str()
        }
        RowKind::Find {
            pattern,
            paths,
            hits,
        } => {
            let scope = if paths.is_empty() {
                "the workspace".to_string()
            } else {
                paths.join(", ")
            };
            lines.push(Line::from(format!(
                "find '{pattern}' in {scope}: {hits} hits"
            )));
            "find"
        }
        RowKind::Refused { path, reason } => {
            lines = refusal_lines(state, path, reason);
            "refused"
        }
        RowKind::Committed { files } => {
            lines.push(Line::from(format!("wrote {} files to disk", files.len())));
            lines.extend(files.iter().map(|file| Line::from(format!("  {file}"))));
            "commit"
        }
        RowKind::Reverted { tx_id } => {
            lines.push(Line::from(format!("undid tx#{tx_id}")));
            "undo"
        }
    };
    let when = if row.at_ms == 0 {
        String::new()
    } else {
        format!(
            " · {} ago",
            long_age(state.now_ms.saturating_sub(row.at_ms))
        )
    };
    let detail = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(pane_border_style(state.focus == FocusPane::Diff))
            .title(format!(" {kind} · {}{when} ", row.actor)),
    );
    frame.render_widget(detail, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    static TUI_TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn sample_state(filter: Option<String>, follow: bool) -> WatchState {
        WatchState {
            txs: vec![],
            selected: 0,
            tx_list_state: ListState::default(),
            focus: FocusPane::Transactions,
            follow,
            filter,
            rows: Vec::new(),
            row_sel: 0,
            edits_only: false,
            view_actor: None,
            now_ms: 0,
            diff_buffer: DiffBuffer::default(),
            status_msg: String::new(),
            scroll: 0,
            diff_height: 10,
            search_mode: false,
            search_query: String::new(),
            search_matcher: None,
            search_match_idx: 0,
            script_view: ScriptView::Hidden,
            connection: ConnectionState::Connected,
            pending: None,
        }
    }

    pub(super) fn sample_state_for_tests() -> WatchState {
        sample_state(None, true)
    }

    fn apply(state: &mut WatchState, ev: Event) {
        apply_event(state, ev, 0);
    }

    fn peek_event(actor: &str) -> Event {
        Event::Focus {
            actor: actor.into(),
            path: "a.rs".into(),
            start: 1,
            end: 5,
            action: "peek".into(),
        }
    }

    fn refusal(reason: &str) -> Event {
        Event::Conflict {
            actor: "alice".into(),
            path: "a.rs".into(),
            reason: reason.into(),
        }
    }

    #[test]
    fn timeline_shows_reads_and_refusals_between_edits() {
        let mut state = sample_state(None, true);
        apply_event(&mut state, peek_event("alice"), 1_000);
        apply_event(&mut state, refusal("line 4: two lines match"), 2_000);
        apply_event(&mut state, refusal("line 4: still two"), 3_000);
        assert_eq!(state.rows.len(), 3);
        assert_eq!(state.row_sel, 0, "follow selects the newest row");
        assert!(!state.row_is_tx(), "a refusal shows its detail, not a diff");
        assert_eq!(state.refusal_streak(0), 2);

        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(1, "alice", "a.rs"),
            },
            4_000,
        );
        assert!(state.row_is_tx());
        assert_eq!(state.refusal_streak(1), 2);
        assert_eq!(state.rows[0].at_ms, 4_000);

        state.follow = false;
        state.step_row(true);
        assert_eq!(state.row_sel, 1);
        assert!(!state.row_is_tx());

        state.toggle_edits_only();
        assert_eq!(
            state.row_sel, 0,
            "edits only moves off a hidden row to a tx"
        );
        state.step_row(true);
        assert_eq!(state.row_sel, 0, "edits only skips reads and refusals");
    }

    #[test]
    fn timeline_from_backlog_is_newest_first_with_untimed_older_txs() {
        let txs = vec![sample_tx(5, "alice", "a.rs"), sample_tx(4, "alice", "a.rs")];
        let stamped = |seq, at_ms, event| StampedEvent { seq, at_ms, event };
        let backlog = vec![
            stamped(7, 10, peek_event("alice")),
            stamped(
                8,
                20,
                Event::TxApplied {
                    tx: sample_tx(5, "alice", "a.rs"),
                },
            ),
            stamped(9, 30, peek_event("bob")),
        ];
        let rows = timeline(&txs, &backlog, Some("alice"));
        let got: Vec<(u64, &RowKind)> = rows.iter().map(|row| (row.at_ms, &row.kind)).collect();
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0], (20, &RowKind::Tx(5)));
        assert!(matches!(got[1], (10, RowKind::Focus { .. })));
        assert_eq!(got[2], (0, &RowKind::Tx(4)));
    }

    #[test]
    fn agent_keys_narrow_the_timeline_to_one_agent() {
        let mut state = sample_state(None, true);
        apply_event(&mut state, peek_event("bob"), 1_000);
        apply_event(&mut state, peek_event("alice"), 2_000);
        apply_event(&mut state, refusal("two lines match"), 3_000);
        let agents: Vec<&str> = state.agents().iter().map(|(actor, _)| *actor).collect();
        assert_eq!(
            agents,
            ["alice", "bob"],
            "the most recent agent comes first"
        );

        state.pick_agent(2);
        assert_eq!(state.view_actor.as_deref(), Some("bob"));
        assert_eq!(state.row_sel, 2, "the selection moves to bob's row");
        assert_eq!(state.first_visible_row(), 2);

        state.pick_agent(9);
        assert_eq!(
            state.view_actor.as_deref(),
            Some("bob"),
            "no agent on line 9"
        );
        state.pick_agent(0);
        assert!(state.view_actor.is_none());
    }

    #[test]
    fn ages_read_at_a_glance() {
        assert_eq!(short_age(45_000), "45s");
        assert_eq!(short_age(200_000), "3m");
        assert_eq!(long_age(192_000), "3m12s");
        assert_eq!(long_age(7_500_000), "2h05m");
    }

    #[test]
    fn search_finds_matches_in_diff_and_transactions() {
        let mut state = sample_state(None, true);
        let mut tx_one = sample_tx(1, "alice", "a.rs");
        tx_one.diff = "line 0\n+fn target_one()\nline 2\nline 3\n+fn target_two()\n".into();
        let mut tx_two = sample_tx(2, "bob", "b.rs");
        tx_two.intent = "fix timeout".into();
        tx_two.diff = "+fn target_three()\n".into();
        state.txs = vec![tx_one, tx_two];
        state.rebuild_diff_buffer();
        state.select_tx(0);
        state.diff_height = 2;

        // tx_one: header(0), line 0(1), target_one(2), line 2(3), line 3(4), target_two(5), sep(6)
        // tx_two: header(7), target_three(8)
        state.handle_nav_key(KeyCode::Char('l'), KeyModifiers::NONE);
        state.handle_nav_key(KeyCode::Char('/'), KeyModifiers::NONE);
        assert!(state.search_mode);
        for ch in "target".chars() {
            state.handle_search_key(KeyCode::Char(ch));
        }
        state.handle_search_key(KeyCode::Enter);
        assert!(!state.search_mode);
        assert_eq!(state.scroll, 2);
        assert_eq!(state.selected, 0);
        assert!(state.status_msg.contains("[1/3]"));

        state.handle_nav_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(state.scroll, 5);
        assert_eq!(state.selected, 0);
        assert!(state.status_msg.contains("[2/3]"));

        state.handle_nav_key(KeyCode::Char('n'), KeyModifiers::NONE);
        assert_eq!(state.scroll, 7);
        assert_eq!(state.selected, 1);
        assert!(state.status_msg.contains("[3/3]"));

        state.handle_nav_key(KeyCode::Char('h'), KeyModifiers::NONE);
        state.handle_nav_key(KeyCode::Char('/'), KeyModifiers::NONE);
        for ch in "timeout".chars() {
            state.handle_search_key(KeyCode::Char(ch));
        }
        state.handle_search_key(KeyCode::Enter);
        assert_eq!(state.selected, 1);
        assert!(!state.follow);
    }

    #[test]
    fn search_supports_regex_with_literal_fallback() {
        let mut state = sample_state(None, true);
        let mut tx_one = sample_tx(1, "alice", "a.rs");
        tx_one.diff = "line 0\n+fn target_one(x)\nline 2\n+fn target_two()\n".into();
        state.txs = vec![tx_one];
        state.rebuild_diff_buffer();
        state.select_tx(0);
        state.diff_height = 2;
        state.focus = FocusPane::Diff;

        // header is line 0, diff lines start at line 1
        state.search_query = "target_(one|two)".into();
        state.sync_search_matcher();
        assert_eq!(state.diff_match_lines(), vec![2, 4]);

        state.search_query = "target_one(".into();
        state.sync_search_matcher();
        assert_eq!(state.diff_match_lines(), vec![2]);
    }

    #[test]
    fn highlight_spans_marks_regex_and_literal_matches() {
        let base = Style::default().fg(Color::Green);
        let matcher = compile_search("foo|bar").expect("regex compiles");
        let spans = highlight_spans("+fn foo_and_BAR()", base, Some(&matcher));
        let texts: Vec<&str> = spans.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(texts, vec!["+fn ", "foo", "_and_", "BAR", "()"]);
        assert_eq!(spans[0].style, base);
        assert_eq!(spans[1].style, search_match_style());
        assert_eq!(spans[2].style, base);
        assert_eq!(spans[3].style, search_match_style());
        assert_eq!(spans[4].style, base);

        let literal_matcher = compile_search("foo(").expect("escaped literal compiles");
        let literal_spans = highlight_spans("+fn FOO(x)", base, Some(&literal_matcher));
        let literal_texts: Vec<&str> = literal_spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(literal_texts, vec!["+fn ", "FOO(", "x)"]);
        assert_eq!(literal_spans[1].style, search_match_style());
    }

    #[test]
    fn highlight_spans_leaves_unmatched_text_unchanged() {
        let base = Style::default().fg(Color::Red);
        let matcher = compile_search("missing").expect("regex compiles");
        let no_hit = highlight_spans("-let value = 1;", base, Some(&matcher));
        assert_eq!(no_hit.len(), 1);
        assert_eq!(no_hit[0].content.as_ref(), "-let value = 1;");
        assert_eq!(no_hit[0].style, base);

        let no_matcher = highlight_spans("-let value = 1;", base, None);
        assert_eq!(no_matcher.len(), 1);
        assert_eq!(no_matcher[0].style, base);
    }

    #[test]
    fn continuous_buffer_scrolls_smoothly_across_transactions_and_syncs_selection() {
        let mut state = sample_state(None, true);
        let big_diff = (1..=20)
            .map(|num| format!("+line {num}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut tx_one = sample_tx(1, "alice", "a.rs");
        tx_one.diff = big_diff;
        let second_diff = (1..=15)
            .map(|num| format!("+second {num}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut tx_two = sample_tx(2, "bob", "b.rs");
        tx_two.diff = second_diff;
        state.txs = vec![tx_one, tx_two];
        state.rebuild_diff_buffer();
        state.rows = timeline(&state.txs, &[], None);
        state.select_tx(0);

        // tx_one: header(0) + 20 lines(1..=20) + separator(21) => tx_two starts at line 22.
        // tx_two: header(22) + 15 lines(23..=37) => total 38 lines, max_scroll = 28.
        assert_eq!(state.diff_buffer.section_start(0), Some(0));
        assert_eq!(state.diff_buffer.section_start(1), Some(22));
        assert_eq!(state.diff_line_count(), 38);
        assert_eq!(state.max_diff_scroll(), 28);

        assert_eq!(state.focus, FocusPane::Transactions);
        assert!(state.handle_nav_key(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(state.focus, FocusPane::Diff);

        assert!(state.handle_nav_key(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(state.scroll, 1);
        assert_eq!(state.selected, 0);
        assert!(!state.follow);

        assert!(state.handle_nav_key(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(state.scroll, 16);
        assert_eq!(state.selected, 0);

        // Scroll seamlessly across the boundary into tx_two without resetting scroll to 0.
        assert!(state.handle_nav_key(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(state.scroll, 28);
        assert_eq!(state.selected, 1);

        // Scroll back up across the boundary into tx_one.
        assert!(state.handle_nav_key(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(state.scroll, 13);
        assert_eq!(state.selected, 0);

        assert!(state.handle_nav_key(KeyCode::Char('G'), KeyModifiers::NONE));
        assert_eq!(state.scroll, 28);
        assert_eq!(state.selected, 1);

        assert!(state.handle_nav_key(KeyCode::Char('g'), KeyModifiers::NONE));
        assert_eq!(state.scroll, 0);
        assert_eq!(state.selected, 0);

        // Selecting tx_two from Transactions pane jumps directly to its section offset.
        assert!(state.handle_nav_key(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(state.focus, FocusPane::Transactions);
        assert!(state.handle_nav_key(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(state.selected, 1);
        assert_eq!(state.scroll, 22);
    }

    #[test]
    fn d_and_u_scroll_diff_without_blocking_undo() {
        let mut state = sample_state(None, true);
        let mut tx_one = sample_tx(1, "alice", "a.rs");
        tx_one.diff = (1..=40)
            .map(|num| format!("+line {num}"))
            .collect::<Vec<_>>()
            .join("\n");
        state.txs = vec![tx_one];
        state.rebuild_diff_buffer();
        state.select_tx(0);

        assert!(state.handle_nav_key(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(state.scroll, 15);
        assert!(!state.follow);

        assert!(state.handle_nav_key(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(state.scroll, 30);

        assert!(state.handle_nav_key(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(state.scroll, 15);

        assert!(state.handle_nav_key(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(state.scroll, 0);

        assert!(state.handle_nav_key(KeyCode::Char('d'), KeyModifiers::NONE));
        assert_eq!(state.scroll, 15);
        assert!(state.handle_nav_key(KeyCode::Char('u'), KeyModifiers::NONE));
        assert_eq!(state.scroll, 0);

        assert!(!state.handle_nav_key(KeyCode::Char('U'), KeyModifiers::SHIFT));
        assert!(!state.handle_nav_key(KeyCode::Char('j'), KeyModifiers::CONTROL));
        assert!(!state.handle_nav_key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_key_quits_on_ctrl_c_and_ignores_other_ctrl_shortcuts() {
        let mut state = sample_state(None, true);
        let root = Path::new(".");

        assert_eq!(
            handle_key(KeyCode::Char('f'), KeyModifiers::CONTROL, root, &mut state).await,
            InputOutcome::Redraw
        );
        assert!(state.follow);

        assert_eq!(
            handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL, root, &mut state).await,
            InputOutcome::Quit
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn open_key_requests_editor_for_selected_tx() {
        let mut state = sample_state(None, true);
        let root = Path::new(".");
        assert_eq!(state.selected_open_target(), None);

        state.txs = vec![sample_tx(1, "alice", "src/stream.rs")];
        state.rebuild_diff_buffer();
        assert_eq!(
            state.selected_open_target(),
            Some(OpenTarget {
                tx_id: 1,
                path: "src/stream.rs".into(),
            })
        );
        assert_eq!(
            handle_key(KeyCode::Char('o'), KeyModifiers::NONE, root, &mut state).await,
            InputOutcome::OpenEditor
        );
    }

    #[test]
    fn incoming_tx_while_unfollowed_keeps_viewport_pinned() {
        let mut state = sample_state(None, false);
        let mut tx_old = sample_tx(1, "alice", "a.rs");
        tx_old.diff = (1..=20)
            .map(|num| format!("+old {num}"))
            .collect::<Vec<_>>()
            .join("\n");
        state.txs = vec![tx_old];
        state.rebuild_diff_buffer();
        state.scroll = 5;

        let mut tx_new = sample_tx(2, "bob", "b.rs");
        tx_new.diff = "+new 1\n+new 2\n+new 3\n".into();
        apply(&mut state, Event::TxApplied { tx: tx_new });

        // Prepended section: 1 header + 3 diff lines + 1 separator = 5 lines.
        assert_eq!(state.selected, 1);
        assert_eq!(state.scroll, 10);
        assert_eq!(
            state.diff_buffer.lines[state.scroll].as_search_text(),
            "+old 5"
        );
    }

    #[test]
    fn empty_diff_buffer_handles_navigation_and_lookup_safely() {
        let mut state = sample_state(None, true);
        assert_eq!(state.diff_line_count(), 0);
        assert_eq!(state.max_diff_scroll(), 0);
        assert_eq!(state.diff_buffer.tx_index_at_line(0), None);
        assert_eq!(state.viewport_title(), "Live Viewport");

        state.scroll_diff_down(10);
        state.scroll_diff_up(10);
        state.select_tx(5);
        assert_eq!(state.scroll, 0);
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn script_lines_show_only_when_toggled_on() {
        let mut state = sample_state(None, true);
        let mut tx = sample_tx(1, "alice", "a.rs");
        tx.script = "sub\n  file\n    | a.rs".into();
        state.txs = vec![tx];
        state.rebuild_diff_buffer();
        let hidden = state.diff_buffer.line_count();
        assert!(
            !state
                .diff_buffer
                .lines
                .iter()
                .any(|line| matches!(line, DiffBufferLine::ScriptText(_)))
        );

        state.toggle_script();
        assert_eq!(state.diff_buffer.line_count(), hidden + 3);
        assert!(matches!(
            &state.diff_buffer.lines[1],
            DiffBufferLine::ScriptText(text) if text == "| sub"
        ));

        state.toggle_script();
        assert_eq!(state.diff_buffer.line_count(), hidden);
    }

    #[test]
    fn confirmed_undo_names_the_tx_shown_in_the_prompt() {
        let mut state = sample_state(None, true);
        state.txs.push(sample_tx(7, "alice", "a.rs"));

        state.ask_undo();
        assert!(matches!(
            state.pending,
            Some(Request::Undo { tx_id: Some(7), .. })
        ));
    }

    #[test]
    fn undo_prompt_skips_committed_and_reverted_txs() {
        let mut state = sample_state(None, true);
        let mut committed = sample_tx(6, "alice", "b.rs");
        committed.status = "committed".into();
        let mut reverted = sample_tx(5, "alice", "b.rs");
        reverted.status = "reverted".into();
        state.txs = vec![committed, reverted, sample_tx(4, "alice", "a.rs")];

        state.ask_undo();
        assert!(matches!(
            state.pending,
            Some(Request::Undo { tx_id: Some(4), .. })
        ));
    }

    #[test]
    fn undo_prompt_sends_nothing_without_a_staged_tx() {
        let mut state = sample_state(None, true);
        let mut committed = sample_tx(6, "alice", "b.rs");
        committed.status = "committed".into();
        state.txs = vec![committed];

        state.ask_undo();
        assert!(state.pending.is_none());
        assert_eq!(state.status_msg, "no staged tx to undo");
    }

    #[test]
    fn undo_prompt_refuses_while_a_filter_hides_the_newest_staged_tx() {
        let mut state = sample_state(Some("alice".into()), true);
        state.txs.push(sample_tx(4, "alice", "a.rs"));

        state.ask_undo();
        assert!(state.pending.is_none());
        assert!(
            state.status_msg.contains("newest staged tx"),
            "{}",
            state.status_msg
        );
    }

    fn unusable_root() -> PathBuf {
        let count = TUI_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        // A missing directory: `OsFileStore` fails before any store opens.
        std::env::temp_dir().join(format!("tx-tui-no-root-{}-{count}", std::process::id()))
    }

    async fn press(code: char, root: &Path, state: &mut WatchState) {
        handle_key(KeyCode::Char(code), KeyModifiers::NONE, root, state).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn u_and_c_keys_ask_for_confirmation_before_sending() {
        let root = unusable_root();
        let mut state = sample_state(None, true);
        state.txs.push(sample_tx(7, "alice", "a.rs"));

        press('U', &root, &mut state).await;
        assert!(state.status_msg.contains("tx#7"));
        assert!(state.status_msg.contains("alice"));
        assert!(state.status_msg.contains("y to confirm"));

        press('c', &root, &mut state).await;
        assert!(state.status_msg.contains("commit"));
        assert!(state.status_msg.contains("y to confirm"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn u_key_without_transactions_sends_nothing() {
        let root = unusable_root();
        let mut state = sample_state(None, true);

        press('U', &root, &mut state).await;
        press('y', &root, &mut state).await;
        assert_eq!(state.status_msg, "no staged tx to undo");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn other_key_cancels_pending_confirmation() {
        let root = unusable_root();
        let mut state = sample_state(None, true);
        state.txs.push(sample_tx(7, "alice", "a.rs"));

        press('U', &root, &mut state).await;
        press('j', &root, &mut state).await;
        assert_eq!(state.status_msg, "cancelled");
        press('y', &root, &mut state).await;
        assert_eq!(state.status_msg, "cancelled");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn confirmed_request_shows_the_error() {
        let root = unusable_root();
        let mut state = sample_state(None, true);
        state.txs.push(sample_tx(7, "alice", "a.rs"));

        press('c', &root, &mut state).await;
        press('y', &root, &mut state).await;
        assert!(state.status_msg.starts_with("request failed"));
    }

    fn sample_tx(id: u64, actor: &str, file: &str) -> TxSummary {
        TxSummary {
            id,
            actor: actor.into(),
            intent: format!("edit {id}"),
            script: String::new(),
            status: "staged".into(),
            files: vec![file.into()],
            added: 1,
            removed: 1,
            diff: format!("+{id}\n"),
        }
    }

    #[test]
    fn apply_event_tracks_follow_filter_revert_commit_and_conflict() {
        let mut state = sample_state(Some("alice".into()), true);

        apply(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(1, "bob", "other.rs"),
            },
        );
        assert!(state.txs.is_empty());

        apply(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(2, "alice", "src/lib.rs"),
            },
        );
        assert_eq!(state.txs.len(), 1);
        assert_eq!(state.selected, 0);
        assert!(state.viewport_title().contains("tx#2"));

        state.follow = false;
        apply(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(3, "alice", "src/lib.rs"),
            },
        );
        assert_eq!(state.txs.len(), 2);
        assert_eq!(state.selected, 1);

        apply(
            &mut state,
            Event::TxReverted {
                tx_id: 3,
                actor: "human".into(),
            },
        );
        assert_eq!(state.txs[0].status, "reverted");

        apply(
            &mut state,
            Event::Committed {
                files: vec!["src/lib.rs".into()],
                tx_ids: vec![2],
                actor: "human".into(),
            },
        );
        assert_eq!(state.txs[1].status, "committed");

        apply(
            &mut state,
            Event::Conflict {
                actor: "bob".into(),
                path: "src/lib.rs".into(),
                reason: "overlap".into(),
            },
        );
        assert!(
            !state
                .rows
                .iter()
                .any(|row| matches!(row.kind, RowKind::Refused { .. })),
            "the filter hides the refusals of other actors"
        );
        apply(&mut state, refusal("overlap"));
        assert!(matches!(state.rows[0].kind, RowKind::Refused { .. }));
    }

    #[test]
    fn partial_commit_leaves_other_staged_txs_staged() {
        let mut state = sample_state(None, true);
        apply(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(1, "alice", "a.rs"),
            },
        );
        apply(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(2, "bob", "b.rs"),
            },
        );

        apply(
            &mut state,
            Event::Committed {
                files: vec!["a.rs".into()],
                tx_ids: vec![1],
                actor: "human".into(),
            },
        );

        assert_eq!(state.txs[0].id, 2);
        assert_eq!(state.txs[0].status, "staged");
        assert_eq!(state.txs[1].id, 1);
        assert_eq!(state.txs[1].status, "committed");
    }

    #[test]
    fn prepend_tx_caps_retained_transactions_and_clamps_selection() {
        let mut state = sample_state(None, false);
        let total = u64::try_from(MAX_WATCH_TXS).expect("MAX_WATCH_TXS fits u64") + 25;
        for tx_id in 1..=total {
            state.prepend_tx(sample_tx(tx_id, "alice", "a.rs"));
        }

        assert_eq!(state.txs.len(), MAX_WATCH_TXS);
        assert_eq!(state.txs[0].id, total);
        assert_eq!(state.selected, MAX_WATCH_TXS - 1);
    }

    #[test]
    fn apply_event_follow_filter_requires_exact_actor_match() {
        let mut state = sample_state(Some("alice".into()), true);

        apply(
            &mut state,
            Event::Focus {
                actor: "alice-2".into(),
                path: "src/lib.rs".into(),
                start: 1,
                end: 5,
                action: "peek".into(),
            },
        );
        assert!(
            state.rows.is_empty(),
            "substring actor match leaked into the timeline"
        );

        apply(
            &mut state,
            Event::Focus {
                actor: "bob".into(),
                path: "src/alice.rs".into(),
                start: 1,
                end: 5,
                action: "peek".into(),
            },
        );
        assert!(
            state.rows.is_empty(),
            "path substring match leaked into the timeline"
        );

        apply(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(1, "alice-2", "src/lib.rs"),
            },
        );
        assert!(
            state.txs.is_empty(),
            "substring actor match leaked into txs"
        );

        apply(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(2, "bob", "src/alice.rs"),
            },
        );
        assert!(state.txs.is_empty(), "path substring match leaked into txs");

        apply(
            &mut state,
            Event::Focus {
                actor: "alice".into(),
                path: "src/lib.rs".into(),
                start: 1,
                end: 5,
                action: "peek".into(),
            },
        );
        assert!(matches!(&state.rows[0].kind, RowKind::Focus { path, .. } if path == "src/lib.rs"));

        apply(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(3, "alice", "src/lib.rs"),
            },
        );
        assert_eq!(state.txs.len(), 1);
        assert_eq!(state.txs[0].id, 3);
    }

    fn tx_with_diff_lines(tx_id: u64, line_count: usize) -> TxSummary {
        let mut tx = sample_tx(tx_id, "alice", "a.rs");
        let mut diff = String::new();
        for line_idx in 0..line_count {
            use std::fmt::Write;
            let _ = writeln!(diff, "+tx{tx_id}_line{line_idx}");
        }
        tx.diff = diff;
        tx
    }

    #[test]
    fn prepend_tx_keeps_scroll_pinned_when_truncated_tx_is_longer() {
        let mut state = sample_state(None, false);
        for idx in 0..MAX_WATCH_TXS {
            let tx_id = u64::try_from(MAX_WATCH_TXS - idx).expect("tx_id fits u64");
            let diff_lines = if idx + 1 == MAX_WATCH_TXS { 30 } else { 3 };
            state.txs.push(tx_with_diff_lines(tx_id, diff_lines));
        }
        state.rebuild_diff_buffer();
        state.scroll = 20;
        let pinned_text = state.diff_buffer.lines[state.scroll]
            .as_search_text()
            .to_string();

        let next_id = u64::try_from(MAX_WATCH_TXS + 1).expect("next_id fits u64");
        state.prepend_tx(tx_with_diff_lines(next_id, 3));

        assert_eq!(
            state.diff_buffer.lines[state.scroll].as_search_text(),
            pinned_text
        );
    }

    #[test]
    fn prepend_tx_keeps_scroll_pinned_when_truncated_tx_is_shorter() {
        let mut state = sample_state(None, false);
        for idx in 0..MAX_WATCH_TXS {
            let tx_id = u64::try_from(MAX_WATCH_TXS - idx).expect("tx_id fits u64");
            let diff_lines = if idx + 1 == MAX_WATCH_TXS { 2 } else { 3 };
            state.txs.push(tx_with_diff_lines(tx_id, diff_lines));
        }
        state.rebuild_diff_buffer();
        state.scroll = 20;
        let pinned_text = state.diff_buffer.lines[state.scroll]
            .as_search_text()
            .to_string();

        let next_id = u64::try_from(MAX_WATCH_TXS + 1).expect("next_id fits u64");
        state.prepend_tx(tx_with_diff_lines(next_id, 15));

        assert_eq!(
            state.diff_buffer.lines[state.scroll].as_search_text(),
            pinned_text
        );
    }

    #[test]
    fn reverse_search_handles_shrunk_match_list_without_panicking() {
        assert_eq!(advance_index(8, 2, -1), 1);
        assert_eq!(advance_index(8, 2, 1), 0);
        assert_eq!(advance_index(8, 2, 0), 0);

        let mut state = sample_state(None, true);
        let mut tx_one = sample_tx(1, "alice", "a.rs");
        tx_one.diff = (1..=10)
            .map(|num| format!("+hit {num}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut tx_two = sample_tx(2, "bob", "b.rs");
        tx_two.diff = "+hit 11\n".into();
        state.txs = vec![tx_one, tx_two];
        state.rebuild_diff_buffer();
        state.focus = FocusPane::Diff;
        state.search_query = "hit".into();
        state.sync_search_matcher();
        state.search_match_idx = 8;

        // Switch to Transactions pane (only 2 matches) and press 'N'.
        state.focus = FocusPane::Transactions;
        state.handle_nav_key(KeyCode::Char('N'), KeyModifiers::NONE);
        assert_eq!(state.search_match_idx, 1);
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn terminal_guard_restore_writes_cursor_show_sequence() {
        let mut buf = Vec::new();
        restore_terminal_to(&mut buf).expect("restore terminal");
        let output = String::from_utf8_lossy(&buf);
        assert!(
            output.contains("\x1b[?25h"),
            "terminal cleanup must restore cursor visibility, got {output:?}"
        );
    }
}
