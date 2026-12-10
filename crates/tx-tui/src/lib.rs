pub mod editor;
mod files_view;
mod session;

use anyhow::Result;
use crossterm::event::{self, Event as CEvent, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use crossterm::{execute, queue};
use files_view::{
    FileRightMode, ViewMode, refresh_files, refresh_staged_file, render_file_list,
    render_file_right_pane, toggle_file_right_mode, toggle_view_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use session::{SessionSaver, SyncMessage, connect_and_sync, spawn_sync_worker};
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use tx_daemon::send_request;
use tx_domain::metrics::StatsSummary;
use tx_domain::protocol::{Event, FileSummary, Request, StagedFile, TxFileDiff, TxSummary};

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
                "tx#{} [{}] {} (+{} -{}) - {detail}",
                tx.id, tx.status, tx.actor, tx.added, tx.removed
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
    focus_banner: String,
    diff_buffer: DiffBuffer,
    status_msg: String,
    scroll: usize,
    diff_height: usize,
    search_mode: bool,
    search_query: String,
    search_matcher: Option<SearchMatcher>,
    search_match_idx: usize,
    stats: StatsSummary,
    view_mode: ViewMode,
    file_right_mode: FileRightMode,
    files: Vec<FileSummary>,
    selected_file: usize,
    file_list_state: ListState,
    file_scroll: usize,
    staged_file: Option<StagedFile>,
    staged_fetch_failed: Option<(String, u64)>,
    files_stale: bool,
    script_view: ScriptView,
    connection: ConnectionState,
    pending: Option<Request>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OpenTarget {
    StagedFile(String),
    TxDiff { tx_id: u64, path: String },
}

impl WatchState {
    fn sync_search_matcher(&mut self) {
        self.search_matcher = compile_search(&self.search_query);
    }

    fn ask_undo(&mut self) {
        // A filter can hide the newest staged tx, which is the only one the daemon undoes.
        if self.filter.is_some() {
            self.status_msg = "undo needs the newest staged tx; clear the filter".into();
            return;
        }
        // The daemon undoes only the newest staged tx, so skip committed and reverted rows.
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
        match self.view_mode {
            ViewMode::Files => self
                .selected_file_path()
                .map(|path| OpenTarget::StagedFile(path.to_string())),
            ViewMode::Stream => self.txs.get(self.selected).and_then(|tx| {
                tx.files.first().map(|path| OpenTarget::TxDiff {
                    tx_id: tx.id,
                    path: path.clone(),
                })
            }),
        }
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

    fn viewport_title(&self) -> String {
        let Some(tx) = self.txs.get(self.selected) else {
            return "Live Viewport".into();
        };
        let detail = if tx.intent.is_empty() {
            tx.files.join(", ")
        } else {
            tx.intent.clone()
        };
        format!("tx#{} [{}] {} - {detail}", tx.id, tx.status, tx.actor)
    }

    fn select_tx(&mut self, idx: usize) {
        if idx < self.txs.len() {
            self.selected = idx;
            if let Some(start) = self.diff_buffer.section_start(idx) {
                self.scroll = start.min(self.max_diff_scroll());
            }
        }
    }

    fn sync_selected_from_scroll(&mut self) {
        if let Some(tx_idx) = self.diff_buffer.tx_index_at_line(self.scroll) {
            self.selected = tx_idx;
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
        if self.view_mode == ViewMode::Files {
            self.jump_to_file_match(step);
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
        if self.view_mode == ViewMode::Files {
            self.jump_files_top();
            return;
        }
        match self.focus {
            FocusPane::Transactions => {
                self.follow = false;
                self.select_tx(0);
            }
            FocusPane::Diff => {
                self.scroll = 0;
                self.sync_selected_from_scroll();
            }
        }
    }

    fn jump_bottom(&mut self) {
        if self.view_mode == ViewMode::Files {
            self.jump_files_bottom();
            return;
        }
        match self.focus {
            FocusPane::Transactions => {
                self.follow = false;
                if !self.txs.is_empty() {
                    self.select_tx(self.txs.len() - 1);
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
        if self.view_mode == ViewMode::Files {
            return self.handle_files_nav_key(code, modifiers);
        }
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
                    if self.selected + 1 < self.txs.len() {
                        self.select_tx(self.selected + 1);
                    }
                }
                FocusPane::Diff => self.scroll_diff_down(1),
            },
            KeyCode::Char('k') | KeyCode::Up => match self.focus {
                FocusPane::Transactions => {
                    self.follow = false;
                    if self.selected > 0 {
                        self.select_tx(self.selected - 1);
                    }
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
    fn new(
        initial_txs: Vec<TxSummary>,
        filter: Option<String>,
        initial_stats: StatsSummary,
    ) -> Self {
        let mut state = Self {
            diff_buffer: DiffBuffer::from_txs(&initial_txs, ScriptView::Hidden),
            txs: initial_txs,
            selected: 0,
            tx_list_state: ListState::default(),
            focus: FocusPane::Transactions,
            follow: true,
            filter,
            focus_banner: "waiting for agent activity...".into(),
            status_msg: String::new(),
            scroll: 0,
            diff_height: 20,
            search_mode: false,
            search_query: String::new(),
            search_matcher: None,
            search_match_idx: 0,
            stats: initial_stats,
            view_mode: ViewMode::Stream,
            file_right_mode: FileRightMode::NetDiff,
            files: Vec::new(),
            selected_file: 0,
            file_list_state: ListState::default(),
            file_scroll: 0,
            staged_file: None,
            staged_fetch_failed: None,
            files_stale: true,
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
    let synced = connect_and_sync(&root, &session, filter.as_deref()).await?;
    let mut state = WatchState::new(Vec::new(), filter.clone(), StatsSummary::default());
    state.apply_snapshot(synced.snapshot, synced.buffered_events, true);
    if state.needs_staged_file_fetch().is_some() {
        refresh_staged_file(&root, &mut state).await;
    }

    let mut saver = SessionSaver::new(session.clone(), state.to_session_state());
    let mut sync_rx = spawn_sync_worker(
        root.clone(),
        session,
        filter,
        Some((synced.reader, synced.next_expected_seq)),
    );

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

    if tx_daemon::socket_path_for_root(&root).is_ok_and(|path| path.exists()) {
        saver.flush_now(&root, &state.to_session_state()).await;
    }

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
        SyncMessage::Resynced {
            snapshot,
            buffered_events,
        } => {
            state.connection = ConnectionState::Connected;
            state.apply_snapshot(*snapshot, buffered_events, false);
            saver.resume_after_reconnect(&state.to_session_state());
        }
        SyncMessage::LiveEvent(ev) => {
            state.connection = ConnectionState::Connected;
            apply_event(state, ev);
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
    if state.view_mode == ViewMode::Files && state.files_stale {
        refresh_files(root, state).await;
        *dirty = true;
    } else if state.needs_staged_file_fetch().is_some() {
        refresh_staged_file(root, state).await;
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
                if state.connection == ConnectionState::Connected
                    && tx_daemon::socket_path_for_root(root).is_ok_and(|path| path.exists())
                {
                    saver.flush_now(root, &current).await;
                } else {
                    saver.pause_until_reconnect(&current);
                }
            }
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

async fn fetch_staged_file(root: &Path, path: String) -> std::result::Result<StagedFile, String> {
    let resp = send_request(root, &Request::GetStagedFile { path })
        .await
        .map_err(|err| format!("open failed: {err}"))?;
    if resp.exit_code != 0 {
        return Err(resp.output.trim().to_string());
    }
    resp.data
        .and_then(|val| serde_json::from_value::<StagedFile>(val).ok())
        .ok_or_else(|| "open failed: invalid staged file response".into())
}

async fn fetch_tx_file_diff(
    root: &Path,
    tx_id: u64,
    path: String,
) -> std::result::Result<TxFileDiff, String> {
    let resp = send_request(root, &Request::GetTxFileDiff { tx_id, path })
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
    left_exists: bool,
    temp_paths: Vec<PathBuf>,
    label: String,
}

async fn prepare_editor_open(
    root: &Path,
    target: OpenTarget,
) -> std::result::Result<PreparedEditorOpen, String> {
    match target {
        OpenTarget::StagedFile(path) => {
            let staged = fetch_staged_file(root, path).await?;
            let preview_path =
                editor::write_preview_file(&staged).map_err(|err| format!("open failed: {err}"))?;
            let workspace_file = root.join(&staged.path);
            let left_exists = workspace_file.exists();
            Ok(PreparedEditorOpen {
                left_path: workspace_file,
                right_path: preview_path.clone(),
                left_exists,
                temp_paths: vec![preview_path],
                label: staged.path,
            })
        }
        OpenTarget::TxDiff { tx_id, path } => {
            let diff = fetch_tx_file_diff(root, tx_id, path).await?;
            let (before_path, after_path) =
                editor::write_tx_diff_files(&diff).map_err(|err| format!("open failed: {err}"))?;
            Ok(PreparedEditorOpen {
                left_path: before_path.clone(),
                right_path: after_path.clone(),
                left_exists: true,
                temp_paths: vec![before_path, after_path],
                label: format!("tx#{tx_id} {}", diff.path),
            })
        }
    }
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
        prepared.left_exists,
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
        KeyCode::Char('s') if state.view_mode == ViewMode::Stream => state.toggle_script(),
        KeyCode::Char('v') => toggle_view_mode(root, state).await,
        KeyCode::Char('e') if state.view_mode == ViewMode::Files => {
            toggle_file_right_mode(root, state).await;
        }
        KeyCode::Char('f') => {
            state.follow = !state.follow;
            if state.follow {
                state.selected = 0;
                state.scroll = 0;
            }
            state.status_msg = format!("follow {}", if state.follow { "ON" } else { "OFF" });
        }
        KeyCode::Char('U') => state.ask_undo(),
        KeyCode::Char('c') => state.ask_commit(),
        _ => {}
    }
    InputOutcome::Redraw
}

async fn run_request(root: &Path, state: &mut WatchState, request: &Request) {
    match send_request(root, request).await {
        Ok(resp) => {
            state.status_msg = resp.output.trim().to_string();
            if state.view_mode == ViewMode::Files {
                refresh_files(root, state).await;
            }
        }
        Err(err) => state.status_msg = format!("request failed: {err}"),
    }
}

fn matches_filter(filter: Option<&str>, actor: &str) -> bool {
    filter.is_none_or(|expected| actor == expected)
}

fn apply_event(state: &mut WatchState, ev: Event) {
    match ev {
        Event::Focus {
            actor,
            path,
            start,
            end,
            action,
        } => {
            if !matches_filter(state.filter.as_deref(), &actor) {
                return;
            }
            state.focus_banner = format!("[{actor}] {action} {path}:{start}..{end}");
        }
        Event::TxApplied { tx } => {
            if !matches_filter(state.filter.as_deref(), &tx.actor) {
                for file in &state.files {
                    if tx.files.contains(&file.path) {
                        state.mark_files_stale();
                        break;
                    }
                }
                return;
            }
            state.focus_banner = format!(
                "[{}] tx#{} (+{} -{}) {}",
                tx.actor,
                tx.id,
                tx.added,
                tx.removed,
                tx.files.join(",")
            );
            state.prepend_tx(tx);
            state.mark_files_stale();
        }
        Event::TxReverted { tx_id, actor } => {
            for item in &mut state.txs {
                if item.id == tx_id {
                    item.status = "reverted".into();
                }
            }
            state.rebuild_diff_buffer();
            state.mark_files_stale();
            state.status_msg = format!("tx#{tx_id} reverted by {actor}");
        }
        Event::Committed {
            files,
            tx_ids,
            actor,
        } => {
            for item in &mut state.txs {
                if item.status == "staged" && tx_ids.contains(&item.id) {
                    item.status = "committed".into();
                }
            }
            state.rebuild_diff_buffer();
            state.mark_files_stale();
            state.status_msg = format!("committed {} files ({actor})", files.len());
        }
        Event::Conflict {
            actor,
            path,
            reason,
        } => {
            state.status_msg = format!("CONFLICT [{actor}] {path}: {reason}");
        }
        Event::StatsUpdated { stats } => {
            state.stats = stats;
        }
    }
}

fn format_tok_count(count: u64) -> String {
    if count < 1_000 {
        format!("{count}")
    } else if count < 1_000_000 {
        let tenths = count / 100;
        format!("{}.{}k", tenths / 10, tenths % 10)
    } else {
        let tenths = count / 100_000;
        format!("{}.{}M", tenths / 10, tenths % 10)
    }
}

fn format_stats_badge(stats: &StatsSummary, filter: Option<&str>) -> String {
    let (total, input, output) = match filter {
        Some(actor) => stats.by_actor.get(actor).map_or((0, 0, 0), |metrics| {
            (
                metrics.est_total_tokens_saved(),
                metrics.est_input_tokens_saved(),
                metrics.est_output_tokens_saved(),
            )
        }),
        None => (
            stats.est_total_tokens_saved,
            stats.est_input_tokens_saved,
            stats.est_output_tokens_saved,
        ),
    };
    if total == 0 {
        "~0 tok saved".into()
    } else {
        format!(
            "~{} tok saved (in:{} out:{})",
            format_tok_count(total),
            format_tok_count(input),
            format_tok_count(output),
        )
    }
}

fn render_header(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let stats_badge = format_stats_badge(&state.stats, state.filter.as_deref());
    let (mode_label, mode_bg) = match state.view_mode {
        ViewMode::Stream => (" STREAM ", Color::Blue),
        ViewMode::Files => (" FILES ", Color::Magenta),
    };
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " tx watch ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            mode_label,
            Style::default()
                .fg(Color::White)
                .bg(mode_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" {stats_badge} "),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(&state.focus_banner, Style::default().fg(Color::Yellow)),
    ]));
    frame.render_widget(header, area);
}

fn render_ui(frame: &mut ratatui::Frame, state: &mut WatchState) {
    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(5),
            Constraint::Length(1),
        ])
        .split(frame.area());

    render_header(frame, outer[0], state);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(outer[1]);

    state.diff_height = usize::from(body[1].height.saturating_sub(2).max(1));
    match state.view_mode {
        ViewMode::Stream => {
            state.scroll = state.scroll.min(state.max_diff_scroll());
            render_tx_list(frame, body[0], state);
            render_diff_pane(frame, body[1], state);
        }
        ViewMode::Files => {
            state.clamp_file_scroll_if_ready();
            render_file_list(frame, body[0], state);
            render_file_right_pane(frame, body[1], state);
        }
    }

    let follow_badge = if state.follow {
        "FOLLOW:ON"
    } else {
        "FOLLOW:OFF"
    };
    let footer = if state.search_mode {
        Paragraph::new(Line::from(vec![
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
        ]))
    } else {
        Paragraph::new(Line::from(vec![
            Span::styled(
                format!(" {follow_badge} "),
                Style::default().fg(Color::Black).bg(if state.follow {
                    Color::Green
                } else {
                    Color::Yellow
                }),
            ),
            Span::raw(match state.view_mode {
                ViewMode::Stream => {
                    "  [v] files  [Tab/h/l] pane  [j/k/C-d/C-u] scroll  [/] search  [n/N] match  [f] follow  [s] script  [o] open  [U] undo  [c] commit  [q] quit   "
                }
                ViewMode::Files => {
                    "  [v] stream  [e] diff/file  [Tab/h/l] pane  [j/k/C-d/C-u] scroll  [/] search  [n/N] match  [o] open  [U] undo  [c] commit  [q] quit   "
                }
            }),
            Span::styled(&state.status_msg, Style::default().fg(Color::Magenta)),
        ]))
    };
    frame.render_widget(footer, outer[2]);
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

fn render_tx_list(frame: &mut ratatui::Frame, area: Rect, state: &mut WatchState) {
    let matcher = state.search_matcher.as_ref();
    let mut items = Vec::with_capacity(state.txs.len());
    for tx in &state.txs {
        let status_color = match tx.status.as_str() {
            "staged" => Color::Yellow,
            "committed" => Color::Green,
            _ => Color::DarkGray,
        };
        let files = tx.files.join(",");
        let label = if tx.intent.is_empty() {
            files
        } else {
            format!("{files}  {}", tx.intent)
        };
        let mut spans = vec![
            Span::styled(format!("#{} ", tx.id), Style::default().fg(Color::Cyan)),
            Span::styled(
                format!("[{}] ", tx.status),
                Style::default().fg(status_color),
            ),
        ];
        spans.extend(highlight_spans(&label, Style::default(), matcher));
        spans.push(Span::styled(
            format!("  @{}", tx.actor),
            Style::default().fg(Color::DarkGray),
        ));
        items.push(ListItem::new(Line::from(spans)));
    }
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(pane_border_style(state.focus == FocusPane::Transactions))
                .title(format!(" Transactions ({}) ", state.txs.len())),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
    if state.txs.is_empty() {
        state.tx_list_state.select(None);
    } else {
        state.tx_list_state.select(Some(state.selected));
    }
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
    let status_color = match tx.status.as_str() {
        "staged" => Color::Yellow,
        "committed" => Color::Green,
        _ => Color::DarkGray,
    };
    let marker = if active { "▸ " } else { "  " };
    let mut header_style = Style::default()
        .fg(if active { Color::White } else { Color::Cyan })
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::AtomicUsize;
    use tx_daemon::{run_daemon, socket_path_for_root};

    static TUI_TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn sample_state(filter: Option<String>, follow: bool) -> WatchState {
        WatchState {
            txs: vec![],
            selected: 0,
            tx_list_state: ListState::default(),
            focus: FocusPane::Transactions,
            follow,
            filter,
            focus_banner: String::new(),
            diff_buffer: DiffBuffer::default(),
            status_msg: String::new(),
            scroll: 0,
            diff_height: 10,
            search_mode: false,
            search_query: String::new(),
            search_matcher: None,
            search_match_idx: 0,
            stats: StatsSummary::default(),
            view_mode: ViewMode::Stream,
            file_right_mode: FileRightMode::NetDiff,
            files: Vec::new(),
            selected_file: 0,
            file_list_state: ListState::default(),
            file_scroll: 0,
            staged_file: None,
            staged_fetch_failed: None,
            files_stale: false,
            script_view: ScriptView::Hidden,
            connection: ConnectionState::Connected,
            pending: None,
        }
    }

    pub(super) fn sample_state_for_tests() -> WatchState {
        sample_state(None, true)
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
    async fn open_key_requests_editor_and_resolves_target_in_stream_and_files_views() {
        let mut state = sample_state(None, true);
        let root = Path::new(".");
        assert_eq!(state.selected_open_target(), None);

        state.txs = vec![sample_tx(1, "alice", "src/stream.rs")];
        state.rebuild_diff_buffer();
        assert_eq!(
            state.selected_open_target(),
            Some(OpenTarget::TxDiff {
                tx_id: 1,
                path: "src/stream.rs".into(),
            })
        );
        assert_eq!(
            handle_key(KeyCode::Char('o'), KeyModifiers::NONE, root, &mut state).await,
            InputOutcome::OpenEditor
        );

        state.view_mode = ViewMode::Files;
        state.set_files(vec![FileSummary {
            path: "src/files.rs".into(),
            version: 2,
            added: 1,
            removed: 0,
            tx_count: 1,
            actors: vec!["alice".into()],
            churn: 0,
            diff: "+line\n".into(),
        }]);
        assert_eq!(
            state.selected_open_target(),
            Some(OpenTarget::StagedFile("src/files.rs".into()))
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
        apply_event(&mut state, Event::TxApplied { tx: tx_new });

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
        tx.script = "sub {\n  file { a.rs }\n}".into();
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
            DiffBufferLine::ScriptText(text) if text == "| sub {"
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
        let path =
            std::env::temp_dir().join(format!("tx-tui-no-root-{}-{count}", std::process::id()));
        fs::write(&path, "x").expect("write file used as root");
        path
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
        fs::remove_file(&root).expect("remove root file");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn u_key_without_transactions_sends_nothing() {
        let root = unusable_root();
        let mut state = sample_state(None, true);

        press('U', &root, &mut state).await;
        press('y', &root, &mut state).await;
        assert_eq!(state.status_msg, "no staged tx to undo");
        fs::remove_file(&root).expect("remove root file");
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
        fs::remove_file(&root).expect("remove root file");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn confirmed_request_shows_the_error() {
        let root = unusable_root();
        let mut state = sample_state(None, true);
        state.txs.push(sample_tx(7, "alice", "a.rs"));

        press('c', &root, &mut state).await;
        press('y', &root, &mut state).await;
        assert!(state.status_msg.starts_with("request failed"));
        fs::remove_file(&root).expect("remove root file");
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

        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(1, "bob", "other.rs"),
            },
        );
        assert!(state.txs.is_empty());

        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(2, "alice", "src/lib.rs"),
            },
        );
        assert_eq!(state.txs.len(), 1);
        assert_eq!(state.selected, 0);
        assert!(state.viewport_title().contains("tx#2"));

        state.follow = false;
        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(3, "alice", "src/lib.rs"),
            },
        );
        assert_eq!(state.txs.len(), 2);
        assert_eq!(state.selected, 1);

        apply_event(
            &mut state,
            Event::TxReverted {
                tx_id: 3,
                actor: "human".into(),
            },
        );
        assert_eq!(state.txs[0].status, "reverted");

        apply_event(
            &mut state,
            Event::Committed {
                files: vec!["src/lib.rs".into()],
                tx_ids: vec![2],
                actor: "human".into(),
            },
        );
        assert_eq!(state.txs[1].status, "committed");

        apply_event(
            &mut state,
            Event::Conflict {
                actor: "bob".into(),
                path: "src/lib.rs".into(),
                reason: "overlap".into(),
            },
        );
        assert!(state.status_msg.contains("CONFLICT"));
    }

    #[test]
    fn partial_commit_leaves_other_staged_txs_staged() {
        let mut state = sample_state(None, true);
        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(1, "alice", "a.rs"),
            },
        );
        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(2, "bob", "b.rs"),
            },
        );

        apply_event(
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

    #[tokio::test(flavor = "current_thread")]
    async fn subscriber_receives_live_events_on_current_thread_runtime() {
        let seq = TUI_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tx-tui-test-{}-{seq}", std::process::id()));
        fs::create_dir_all(&root).expect("create temp root");
        fs::write(root.join("app.rs"), "fn main() {}\n").expect("write app.rs");

        let daemon_root = root.clone();
        let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });

        let sock_path = socket_path_for_root(&root).expect("socket path");
        for _ in 0..40 {
            if sock_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        let synced = connect_and_sync(&root, "default", None)
            .await
            .expect("initial sync");
        let mut sync_rx = spawn_sync_worker(
            root.clone(),
            "default".into(),
            None,
            Some((synced.reader, synced.next_expected_seq)),
        );

        let resp = send_request(
            &root,
            &Request::Peek {
                path: "app.rs".into(),
                start: Some(1),
                end: Some(1),
                block: None,
                actor: "watcher-test".into(),
            },
        )
        .await
        .expect("send peek");
        assert_eq!(resp.exit_code, 0);

        let received = tokio::time::timeout(Duration::from_secs(2), sync_rx.recv())
            .await
            .expect("timed out waiting for live event")
            .expect("event channel closed");
        assert!(matches!(
            received,
            SyncMessage::LiveEvent(Event::Focus { .. })
        ));

        let _ = send_request(&root, &Request::Shutdown).await;
        let _ = daemon_task.await;
        let _ = fs::remove_file(sock_path);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn format_tok_count_scales_units() {
        assert_eq!(format_tok_count(0), "0");
        assert_eq!(format_tok_count(420), "420");
        assert_eq!(format_tok_count(999), "999");
        assert_eq!(format_tok_count(1_000), "1.0k");
        assert_eq!(format_tok_count(1_200), "1.2k");
        assert_eq!(format_tok_count(999_999), "999.9k");
        assert_eq!(format_tok_count(1_000_000), "1.0M");
        assert_eq!(format_tok_count(1_250_000), "1.2M");
    }

    #[test]
    fn format_stats_badge_handles_zero_totals_and_actor_filter() {
        let empty = StatsSummary::default();
        assert_eq!(format_stats_badge(&empty, None), "~0 tok saved");
        assert_eq!(format_stats_badge(&empty, Some("alice")), "~0 tok saved");

        let mut tracker = tx_domain::metrics::MetricsTracker::default();
        // alice: input 3920 bytes (980 tok), output 960 bytes (240 tok) => total 1220 tok
        tracker.record_peek("alice", "file.rs", 4000, 80);
        tracker.record_edit("alice", 960, 0);
        // bob: input 400 bytes (100 tok), output 200 bytes (50 tok) => total 150 tok
        tracker.record_peek("bob", "file.rs", 500, 100);
        tracker.record_edit("bob", 200, 0);

        let summary = tracker.summary(None);
        assert_eq!(
            format_stats_badge(&summary, None),
            "~1.3k tok saved (in:1.0k out:290)"
        );
        assert_eq!(
            format_stats_badge(&summary, Some("alice")),
            "~1.2k tok saved (in:980 out:240)"
        );
        assert_eq!(
            format_stats_badge(&summary, Some("bob")),
            "~150 tok saved (in:100 out:50)"
        );
        assert_eq!(
            format_stats_badge(&summary, Some("unknown")),
            "~0 tok saved"
        );
    }

    #[test]
    fn apply_event_updates_stats_and_respects_filter_on_render() {
        let mut tracker = tx_domain::metrics::MetricsTracker::default();
        tracker.record_peek("alice", "file.rs", 4000, 80);
        tracker.record_edit("alice", 960, 0);
        tracker.record_peek("bob", "file.rs", 500, 100);
        let summary = tracker.summary(None);

        let mut state = sample_state(Some("alice".into()), true);
        assert_eq!(state.stats, StatsSummary::default());

        apply_event(
            &mut state,
            Event::StatsUpdated {
                stats: summary.clone(),
            },
        );
        assert_eq!(state.stats, summary);
        assert_eq!(
            format_stats_badge(&state.stats, state.filter.as_deref()),
            "~1.2k tok saved (in:980 out:240)"
        );
    }

    #[test]
    fn apply_event_follow_filter_requires_exact_actor_match() {
        let mut state = sample_state(Some("alice".into()), true);

        apply_event(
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
            state.focus_banner.is_empty(),
            "substring actor match leaked into focus_banner: {}",
            state.focus_banner
        );

        apply_event(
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
            state.focus_banner.is_empty(),
            "path substring match leaked into focus_banner: {}",
            state.focus_banner
        );

        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(1, "alice-2", "src/lib.rs"),
            },
        );
        assert!(
            state.txs.is_empty(),
            "substring actor match leaked into txs"
        );

        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(2, "bob", "src/alice.rs"),
            },
        );
        assert!(state.txs.is_empty(), "path substring match leaked into txs");

        apply_event(
            &mut state,
            Event::Focus {
                actor: "alice".into(),
                path: "src/lib.rs".into(),
                start: 1,
                end: 5,
                action: "peek".into(),
            },
        );
        assert_eq!(state.focus_banner, "[alice] peek src/lib.rs:1..5");

        apply_event(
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
    fn apply_event_marks_files_stale_when_other_actor_edits_tracked_file() {
        let mut state = sample_state(Some("alice".into()), true);
        state.set_files(vec![FileSummary {
            path: "a.rs".into(),
            version: 2,
            added: 1,
            removed: 0,
            tx_count: 1,
            actors: vec!["alice".into()],
            churn: 0,
            diff: "+alice\n".into(),
        }]);
        assert!(!state.files_stale);

        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(2, "bob", "unrelated.rs"),
            },
        );
        assert!(!state.files_stale);
        assert!(state.txs.is_empty());

        apply_event(
            &mut state,
            Event::TxApplied {
                tx: sample_tx(3, "bob", "a.rs"),
            },
        );
        assert!(
            state.files_stale,
            "cross-actor edit to a tracked file must invalidate files view"
        );
        assert!(state.txs.is_empty());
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
