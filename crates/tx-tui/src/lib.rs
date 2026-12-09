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
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph};
use regex::{Regex, RegexBuilder};
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tx_daemon::{connect_or_spawn, send_request};
use tx_domain::metrics::StatsSummary;
use tx_domain::protocol::{Event, Request, TxSummary};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusPane {
    Transactions,
    Diff,
}

#[derive(Debug, Clone)]
enum DiffBufferLine {
    TxHeader { tx_idx: usize, text: String },
    DiffText(String),
    Separator,
}

impl DiffBufferLine {
    fn as_search_text(&self) -> &str {
        match self {
            Self::TxHeader { text, .. } | Self::DiffText(text) => text.as_str(),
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

impl DiffBuffer {
    fn from_txs(txs: &[TxSummary]) -> Self {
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
}

impl WatchState {
    fn sync_search_matcher(&mut self) {
        self.search_matcher = compile_search(&self.search_query);
    }

    fn clear_search(&mut self) {
        self.search_query.clear();
        self.sync_search_matcher();
    }

    fn rebuild_diff_buffer(&mut self) {
        self.diff_buffer = DiffBuffer::from_txs(&self.txs);
        self.scroll = self.scroll.min(self.max_diff_scroll());
    }

    fn prepend_tx(&mut self, tx: TxSummary) {
        let was_empty = self.txs.is_empty();
        let old_len = self.diff_buffer.line_count();
        self.txs.insert(0, tx);
        self.txs.truncate(MAX_WATCH_TXS);
        self.diff_buffer = DiffBuffer::from_txs(&self.txs);
        let new_len = self.diff_buffer.line_count();
        if self.follow || was_empty {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self
                .selected
                .saturating_add(1)
                .min(self.txs.len().saturating_sub(1));
            // Keep the current diff lines pinned in view when new edits prepend above.
            let inserted_lines = new_len.saturating_sub(old_len);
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
                self.select_tx(0);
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
            KeyCode::PageUp | KeyCode::Char('b') => self.scroll_diff_up(15),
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

pub async fn run_watch(root: PathBuf, filter: Option<String>) -> Result<()> {
    let init_log = send_request(
        &root,
        &Request::Log {
            limit: 100,
            json: true,
            by: filter.clone(),
        },
    )
    .await?;
    let initial_txs: Vec<TxSummary> = init_log
        .data
        .and_then(|val| serde_json::from_value(val).ok())
        .unwrap_or_default();

    let initial_stats: StatsSummary = send_request(
        &root,
        &Request::Stats {
            json: true,
            by: None,
            reset: false,
        },
    )
    .await
    .ok()
    .and_then(|resp| resp.data)
    .and_then(|val| serde_json::from_value(val).ok())
    .unwrap_or_default();

    let mut state = WatchState {
        diff_buffer: DiffBuffer::from_txs(&initial_txs),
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
    };
    if !state.txs.is_empty() {
        state.select_tx(0);
    }

    let mut ev_rx = spawn_event_subscriber(root.clone());

    enable_raw_mode()?;
    let mut stdout = BufWriter::with_capacity(64 * 1024, io::stdout());
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let stop_input = Arc::new(AtomicBool::new(false));
    let (mut input_rx, input_thread) = spawn_input_reader(Arc::clone(&stop_input));
    let res = watch_loop(&mut terminal, &root, &mut state, &mut ev_rx, &mut input_rx).await;

    stop_input.store(true, Ordering::Relaxed);
    drop(input_rx);
    let _ = input_thread.join();

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    res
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

fn spawn_event_subscriber(root: PathBuf) -> mpsc::Receiver<Event> {
    let (ev_tx, ev_rx) = mpsc::channel::<Event>(256);
    tokio::spawn(async move {
        let Ok(mut subscribe_bytes) = serde_json::to_vec(&Request::Subscribe) else {
            return;
        };
        subscribe_bytes.push(b'\n');

        while !ev_tx.is_closed() {
            let Ok(stream) = connect_or_spawn(&root).await else {
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            };
            let (read_half, mut write_half) = stream.into_split();
            if write_half.write_all(&subscribe_bytes).await.is_err() {
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            while let Ok(read_len) = reader.read_line(&mut line).await {
                if read_len == 0 {
                    break;
                }
                if let Ok(ev) = serde_json::from_str::<Event>(&line)
                    && ev_tx.send(ev).await.is_err()
                {
                    return;
                }
                line.clear();
            }
            if !ev_tx.is_closed() {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    });
    ev_rx
}

enum InputOutcome {
    Ignored,
    Redraw,
    Quit,
}

async fn handle_input_event(ev: CEvent, root: &Path, state: &mut WatchState) -> InputOutcome {
    match ev {
        CEvent::Key(key) if key.kind != KeyEventKind::Release => {
            if handle_key(key.code, key.modifiers, root, state).await {
                InputOutcome::Quit
            } else {
                InputOutcome::Redraw
            }
        }
        CEvent::Resize(_, _) => InputOutcome::Redraw,
        _ => InputOutcome::Ignored,
    }
}

async fn watch_loop(
    terminal: &mut Terminal<CrosstermBackend<BufWriter<io::Stdout>>>,
    root: &Path,
    state: &mut WatchState,
    ev_rx: &mut mpsc::Receiver<Event>,
    input_rx: &mut mpsc::UnboundedReceiver<CEvent>,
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

        tokio::select! {
            biased;
            maybe_input = input_rx.recv() => {
                let Some(first) = maybe_input else {
                    return Ok(());
                };
                match handle_input_event(first, root, state).await {
                    InputOutcome::Quit => return Ok(()),
                    InputOutcome::Redraw => dirty = true,
                    InputOutcome::Ignored => {}
                }
            }
            Some(ev) = ev_rx.recv() => {
                apply_event(state, ev);
                dirty = true;
            }
        }

        // Drain coalesced events so rapid scroll ticks never build input backlog.
        while let Ok(ev) = input_rx.try_recv() {
            match handle_input_event(ev, root, state).await {
                InputOutcome::Quit => return Ok(()),
                InputOutcome::Redraw => dirty = true,
                InputOutcome::Ignored => {}
            }
        }
        while let Ok(ev) = ev_rx.try_recv() {
            apply_event(state, ev);
            dirty = true;
        }
    }
}

fn advance_index(current: usize, len: usize, step: isize) -> usize {
    if len == 0 {
        return 0;
    }
    if step == 0 {
        return current % len;
    }
    if step > 0 {
        (current + 1) % len
    } else if current == 0 {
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
) -> bool {
    if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
        return true;
    }
    if state.search_mode {
        state.handle_search_key(code);
        return false;
    }
    if state.handle_nav_key(code, modifiers) {
        return false;
    }
    if modifiers.contains(KeyModifiers::CONTROL) {
        return false;
    }
    match code {
        KeyCode::Char('q') => return true,
        KeyCode::Char('f') => {
            state.follow = !state.follow;
            state.status_msg = format!("follow {}", if state.follow { "ON" } else { "OFF" });
        }
        KeyCode::Char('u') => {
            if let Ok(resp) = send_request(
                root,
                &Request::Undo {
                    tx_id: None,
                    actor: "human".into(),
                },
            )
            .await
            {
                state.status_msg = resp.output.trim().to_string();
            }
        }
        KeyCode::Char('c') => {
            if let Ok(resp) = send_request(
                root,
                &Request::Commit {
                    paths: vec![],
                    actor: "human".into(),
                    json: false,
                },
            )
            .await
            {
                state.status_msg = resp.output.trim().to_string();
            }
        }
        _ => {}
    }
    false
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
            if let Some(ref flt) = state.filter
                && !actor.contains(flt)
                && !path.contains(flt)
            {
                return;
            }
            state.focus_banner = format!("[{actor}] {action} {path}:{start}..{end}");
        }
        Event::TxApplied { tx } => {
            if let Some(ref flt) = state.filter
                && !tx.actor.contains(flt)
                && !tx.files.iter().any(|file| file.contains(flt))
            {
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
        }
        Event::TxReverted { tx_id, actor } => {
            for item in &mut state.txs {
                if item.id == tx_id {
                    item.status = "reverted".into();
                }
            }
            state.rebuild_diff_buffer();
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
    state.scroll = state.scroll.min(state.max_diff_scroll());
    render_tx_list(frame, body[0], state);
    render_diff_pane(frame, body[1], state);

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
            Span::raw(
                "  [Tab/h/l] pane  [j/k/C-d/C-u] scroll  [/] search  [n/N] match  [f] follow  [u] undo  [c] commit  [q] quit   ",
            ),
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
        let label = if tx.intent.is_empty() {
            tx.files.join(",")
        } else {
            tx.intent.clone()
        };
        let mut spans = vec![
            Span::styled(format!("#{} ", tx.id), Style::default().fg(Color::Cyan)),
            Span::styled(
                format!("[{}] ", tx.status),
                Style::default().fg(status_color),
            ),
        ];
        let summary = format!("{}: {label}", tx.actor);
        spans.extend(highlight_spans(&summary, Style::default(), matcher));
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
            "No edits yet. Run `tx peek` or `tx replace` in another terminal.",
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
        }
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
    fn ctrl_d_and_ctrl_u_scroll_diff_without_blocking_bare_undo() {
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

        assert!(!state.handle_nav_key(KeyCode::Char('u'), KeyModifiers::NONE));
        assert!(!state.handle_nav_key(KeyCode::Char('j'), KeyModifiers::CONTROL));
        assert!(!state.handle_nav_key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_key_quits_on_ctrl_c_and_ignores_other_ctrl_shortcuts() {
        let mut state = sample_state(None, true);
        let root = Path::new(".");

        assert!(!handle_key(KeyCode::Char('f'), KeyModifiers::CONTROL, root, &mut state).await);
        assert!(state.follow);

        assert!(handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL, root, &mut state).await);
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

    fn sample_tx(id: u64, actor: &str, file: &str) -> TxSummary {
        TxSummary {
            id,
            actor: actor.into(),
            intent: format!("edit {id}"),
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

        let mut ev_rx = spawn_event_subscriber(root.clone());
        tokio::time::sleep(Duration::from_millis(20)).await;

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

        let received = tokio::time::timeout(Duration::from_secs(2), ev_rx.recv())
            .await
            .expect("timed out waiting for live event")
            .expect("event channel closed");
        assert!(matches!(received, Event::Focus { .. }));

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
}
