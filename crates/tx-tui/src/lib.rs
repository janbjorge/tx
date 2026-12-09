use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event as CEvent, KeyCode, MouseButton,
    MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use regex::{Regex, RegexBuilder};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tx_daemon::{connect_or_spawn, send_request};
use tx_domain::protocol::{Event, Request, TxSummary};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusPane {
    Transactions,
    Diff,
}

struct WatchState {
    txs: Vec<TxSummary>,
    selected: usize,
    focus: FocusPane,
    follow: bool,
    filter: Option<String>,
    focus_banner: String,
    viewport_title: String,
    viewport_text: String,
    status_msg: String,
    scroll: u16,
    diff_height: u16,
    search_mode: bool,
    search_query: String,
    search_match_idx: usize,
    tx_area: Rect,
    diff_area: Rect,
}

impl WatchState {
    fn select_tx(&mut self, idx: usize) {
        if let Some(tx) = self.txs.get(idx) {
            self.selected = idx;
            let detail = if tx.intent.is_empty() {
                tx.files.join(", ")
            } else {
                tx.intent.clone()
            };
            self.viewport_title = format!("tx#{} [{}] {} - {detail}", tx.id, tx.status, tx.actor);
            self.viewport_text.clone_from(&tx.diff);
            self.scroll = 0;
        }
    }

    fn diff_line_count(&self) -> u16 {
        u16::try_from(self.viewport_text.lines().count()).unwrap_or(u16::MAX)
    }

    fn max_diff_scroll(&self) -> u16 {
        let total = self.diff_line_count();
        let visible = self.diff_height.max(1);
        total.saturating_sub(visible)
    }

    fn scroll_diff_down(&mut self, amount: u16) {
        let max_scroll = self.max_diff_scroll();
        if self.scroll >= max_scroll {
            if self.selected + 1 < self.txs.len() {
                self.follow = false;
                self.select_tx(self.selected + 1);
            }
            return;
        }
        self.scroll = self.scroll.saturating_add(amount).min(max_scroll);
    }

    fn scroll_diff_up(&mut self, amount: u16) {
        if self.scroll == 0 {
            if self.selected > 0 {
                self.follow = false;
                self.select_tx(self.selected - 1);
                self.scroll = self.max_diff_scroll();
            }
            return;
        }
        self.scroll = self.scroll.saturating_sub(amount);
    }

    fn diff_match_lines(&self) -> Vec<u16> {
        let Some(matcher) = compile_search(&self.search_query) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for (idx, line) in self.viewport_text.lines().enumerate() {
            if matcher.is_match(line) {
                hits.push(u16::try_from(idx).unwrap_or(u16::MAX));
            }
        }
        hits
    }

    fn tx_match_indices(&self) -> Vec<usize> {
        let Some(matcher) = compile_search(&self.search_query) else {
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
                self.search_query.clear();
                self.status_msg.clear();
            }
            KeyCode::Enter => {
                self.search_mode = false;
                self.search_match_idx = 0;
                self.jump_to_match(0);
            }
            KeyCode::Backspace => {
                self.search_query.pop();
            }
            KeyCode::Char(ch) => {
                self.search_query.push(ch);
            }
            _ => {}
        }
    }

    fn handle_nav_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('/') => {
                self.search_mode = true;
                self.search_query.clear();
                self.search_match_idx = 0;
            }
            KeyCode::Esc => {
                self.search_query.clear();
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
            KeyCode::Char('g') | KeyCode::Home => match self.focus {
                FocusPane::Transactions => {
                    self.follow = false;
                    self.select_tx(0);
                }
                FocusPane::Diff => self.scroll = 0,
            },
            KeyCode::Char('G') | KeyCode::End => match self.focus {
                FocusPane::Transactions => {
                    self.follow = false;
                    if !self.txs.is_empty() {
                        self.select_tx(self.txs.len() - 1);
                    }
                }
                FocusPane::Diff => self.scroll = self.max_diff_scroll(),
            },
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

    let mut state = WatchState {
        txs: initial_txs,
        selected: 0,
        focus: FocusPane::Transactions,
        follow: true,
        filter,
        focus_banner: "waiting for agent activity...".into(),
        viewport_title: "Live Viewport".into(),
        viewport_text: "No edits yet. Run `tx peek` or `tx replace` in another terminal.\n".into(),
        status_msg: String::new(),
        scroll: 0,
        diff_height: 20,
        search_mode: false,
        search_query: String::new(),
        search_match_idx: 0,
        tx_area: Rect::default(),
        diff_area: Rect::default(),
    };
    if !state.txs.is_empty() {
        state.select_tx(0);
    }

    let mut ev_rx = spawn_event_subscriber(root.clone());

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = watch_loop(&mut terminal, &root, &mut state, &mut ev_rx).await;

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    res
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

async fn watch_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    root: &Path,
    state: &mut WatchState,
    ev_rx: &mut mpsc::Receiver<Event>,
) -> Result<()> {
    loop {
        while let Ok(ev) = ev_rx.try_recv() {
            apply_event(state, ev);
        }

        terminal.draw(|frame| render_ui(frame, state))?;

        while event::poll(Duration::from_millis(0))? {
            match event::read()? {
                CEvent::Key(key) if handle_key(key.code, root, state).await => return Ok(()),
                CEvent::Mouse(mouse) => state.handle_mouse(mouse),
                _ => {}
            }
        }

        tokio::select! {
            Some(ev) = ev_rx.recv() => apply_event(state, ev),
            () = tokio::time::sleep(Duration::from_millis(30)) => {}
        }
    }
}

fn rect_contains(area: Rect, col: u16, row: u16) -> bool {
    col >= area.x
        && col < area.x.saturating_add(area.width)
        && row >= area.y
        && row < area.y.saturating_add(area.height)
}

impl WatchState {
    fn handle_mouse(&mut self, mouse: MouseEvent) {
        let in_tx = rect_contains(self.tx_area, mouse.column, mouse.row);
        let in_diff = rect_contains(self.diff_area, mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if in_tx {
                    self.focus = FocusPane::Transactions;
                    let inner_top = self.tx_area.y.saturating_add(1);
                    let inner_bottom = self
                        .tx_area
                        .y
                        .saturating_add(self.tx_area.height.saturating_sub(1));
                    if mouse.row >= inner_top && mouse.row < inner_bottom {
                        let row_idx = usize::from(mouse.row - inner_top);
                        if row_idx < self.txs.len() {
                            self.follow = false;
                            self.select_tx(row_idx);
                        }
                    }
                } else if in_diff {
                    self.focus = FocusPane::Diff;
                }
            }
            MouseEventKind::ScrollDown => {
                if in_diff {
                    self.scroll_diff_down(3);
                } else if in_tx && self.selected + 1 < self.txs.len() {
                    self.follow = false;
                    self.select_tx(self.selected + 1);
                }
            }
            MouseEventKind::ScrollUp => {
                if in_diff {
                    self.scroll_diff_up(3);
                } else if in_tx && self.selected > 0 {
                    self.follow = false;
                    self.select_tx(self.selected - 1);
                }
            }
            _ => {}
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

async fn handle_key(code: KeyCode, root: &Path, state: &mut WatchState) -> bool {
    if state.search_mode {
        state.handle_search_key(code);
        return false;
    }
    if state.handle_nav_key(code) {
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
            state.txs.insert(0, tx);
            if state.follow {
                state.select_tx(0);
            } else {
                state.selected += 1;
            }
        }
        Event::TxReverted { tx_id, actor } => {
            for item in &mut state.txs {
                if item.id == tx_id {
                    item.status = "reverted".into();
                }
            }
            state.status_msg = format!("tx#{tx_id} reverted by {actor}");
        }
        Event::Committed { files, actor } => {
            for item in &mut state.txs {
                if item.status == "staged" {
                    item.status = "committed".into();
                }
            }
            state.status_msg = format!("committed {} files ({actor})", files.len());
        }
        Event::Conflict {
            actor,
            path,
            reason,
        } => {
            state.status_msg = format!("CONFLICT [{actor}] {path}: {reason}");
        }
    }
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

    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " tx watch ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(&state.focus_banner, Style::default().fg(Color::Yellow)),
    ]));
    frame.render_widget(header, outer[0]);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(outer[1]);

    state.tx_area = body[0];
    state.diff_area = body[1];
    state.diff_height = body[1].height.saturating_sub(2).max(1);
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
                "  [Tab/h/l] pane  [j/k/g/G] scroll  [/] search  [n/N] match  [f] follow  [u] undo  [c] commit  [q] quit   ",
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

fn render_tx_list(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let items: Vec<ListItem> = state
        .txs
        .iter()
        .map(|tx| {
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
            ListItem::new(Line::from(vec![
                Span::styled(format!("#{} ", tx.id), Style::default().fg(Color::Cyan)),
                Span::styled(
                    format!("[{}] ", tx.status),
                    Style::default().fg(status_color),
                ),
                Span::raw(format!("{}: {label}", tx.actor)),
            ]))
        })
        .collect();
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
    let mut list_state = ListState::default();
    if !state.txs.is_empty() {
        list_state.select(Some(state.selected));
    }
    frame.render_stateful_widget(list, area, &mut list_state);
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
}

fn compile_search(query: &str) -> Option<SearchMatcher> {
    if query.is_empty() {
        return None;
    }
    match RegexBuilder::new(query).case_insensitive(true).build() {
        Ok(re) => Some(SearchMatcher::Regex(re)),
        Err(_) => Some(SearchMatcher::Literal(query.to_lowercase())),
    }
}

fn render_diff_pane(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let matcher = compile_search(&state.search_query);
    let diff_lines: Vec<Line> = state
        .viewport_text
        .lines()
        .map(|line| {
            let base_style = if line.starts_with('+') && !line.starts_with("+++") {
                Style::default().fg(Color::Green)
            } else if line.starts_with('-') && !line.starts_with("---") {
                Style::default().fg(Color::Red)
            } else if line.starts_with("@@") {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default()
            };
            let style = if matcher.as_ref().is_some_and(|pat| pat.is_match(line)) {
                base_style.bg(Color::DarkGray).add_modifier(Modifier::BOLD)
            } else {
                base_style
            };
            Line::from(Span::styled(line, style))
        })
        .collect();
    let total_lines = state.diff_line_count();
    let title = if total_lines > state.diff_height {
        format!(
            " {} (L{}/{}) ",
            state.viewport_title,
            state.scroll.saturating_add(1),
            total_lines
        )
    } else {
        format!(" {} ", state.viewport_title)
    };
    let diff_view = Paragraph::new(diff_lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(pane_border_style(state.focus == FocusPane::Diff))
                .title(title),
        )
        .wrap(Wrap { trim: false })
        .scroll((state.scroll, 0));
    frame.render_widget(diff_view, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tx_daemon::{run_daemon, socket_path_for_root};

    static TUI_TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn sample_state(filter: Option<String>, follow: bool) -> WatchState {
        WatchState {
            txs: vec![],
            selected: 0,
            focus: FocusPane::Transactions,
            follow,
            filter,
            focus_banner: String::new(),
            viewport_title: String::new(),
            viewport_text: String::new(),
            status_msg: String::new(),
            scroll: 0,
            diff_height: 10,
            search_mode: false,
            search_query: String::new(),
            search_match_idx: 0,
            tx_area: Rect::new(0, 1, 30, 12),
            diff_area: Rect::new(30, 1, 70, 12),
        }
    }

    #[test]
    fn mouse_click_and_wheel_navigate_panes_and_scroll() {
        let mut state = sample_state(None, true);
        let big_diff = (1..=30)
            .map(|num| format!("+line {num}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut tx_one = sample_tx(1, "alice", "a.rs");
        tx_one.diff = big_diff;
        let tx_two = sample_tx(2, "bob", "b.rs");
        state.txs = vec![tx_one, tx_two];
        state.select_tx(0);

        let click_second_tx = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 5,
            row: 3,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        state.handle_mouse(click_second_tx);
        assert_eq!(state.focus, FocusPane::Transactions);
        assert_eq!(state.selected, 1);
        assert!(!state.follow);

        let click_diff = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 40,
            row: 4,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        state.handle_mouse(click_diff);
        assert_eq!(state.focus, FocusPane::Diff);

        state.select_tx(0);
        let wheel_down = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 40,
            row: 4,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        state.handle_mouse(wheel_down);
        assert_eq!(state.scroll, 3);
    }

    #[test]
    fn search_finds_matches_in_diff_and_transactions() {
        let mut state = sample_state(None, true);
        let mut tx_one = sample_tx(1, "alice", "a.rs");
        tx_one.diff = "line 0\n+fn target_one()\nline 2\nline 3\n+fn target_two()\n".into();
        let mut tx_two = sample_tx(2, "bob", "b.rs");
        tx_two.intent = "fix timeout".into();
        state.txs = vec![tx_one, tx_two];
        state.select_tx(0);
        state.diff_height = 2;

        state.handle_nav_key(KeyCode::Char('l'));
        state.handle_nav_key(KeyCode::Char('/'));
        assert!(state.search_mode);
        for ch in "target".chars() {
            state.handle_search_key(KeyCode::Char(ch));
        }
        state.handle_search_key(KeyCode::Enter);
        assert!(!state.search_mode);
        assert_eq!(state.scroll, 1);
        assert!(state.status_msg.contains("[1/2]"));

        state.handle_nav_key(KeyCode::Char('n'));
        assert_eq!(state.scroll, 3);
        assert!(state.status_msg.contains("[2/2]"));

        state.handle_nav_key(KeyCode::Char('h'));
        state.handle_nav_key(KeyCode::Char('/'));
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
        state.select_tx(0);
        state.diff_height = 2;
        state.focus = FocusPane::Diff;

        state.search_query = "target_(one|two)".into();
        assert_eq!(state.diff_match_lines(), vec![1, 3]);

        state.search_query = "target_one(".into();
        assert_eq!(state.diff_match_lines(), vec![1]);
    }

    #[test]
    fn column_navigation_and_diff_scrolling_clamp_cleanly() {
        let mut state = sample_state(None, true);
        let big_diff = (1..=40)
            .map(|num| format!("+line {num}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut tx_one = sample_tx(1, "alice", "a.rs");
        tx_one.diff = big_diff;
        let tx_two = sample_tx(2, "bob", "b.rs");
        state.txs = vec![tx_one, tx_two];
        state.select_tx(0);

        assert_eq!(state.focus, FocusPane::Transactions);
        assert!(state.handle_nav_key(KeyCode::Char('l')));
        assert_eq!(state.focus, FocusPane::Diff);

        assert!(state.handle_nav_key(KeyCode::Char('j')));
        assert_eq!(state.scroll, 1);
        assert!(state.handle_nav_key(KeyCode::PageDown));
        assert_eq!(state.scroll, 16);
        assert!(state.handle_nav_key(KeyCode::Char('G')));
        assert_eq!(state.scroll, 30);
        assert!(state.handle_nav_key(KeyCode::PageDown));
        assert_eq!(state.selected, 1);
        assert_eq!(state.scroll, 0);
        assert!(!state.follow);

        assert!(state.handle_nav_key(KeyCode::Char('k')));
        assert_eq!(state.selected, 0);
        assert_eq!(state.scroll, 30);
        assert!(state.handle_nav_key(KeyCode::Char('g')));
        assert_eq!(state.scroll, 0);

        assert!(state.handle_nav_key(KeyCode::Tab));
        assert_eq!(state.focus, FocusPane::Transactions);
        assert!(state.handle_nav_key(KeyCode::Char('j')));
        assert_eq!(state.selected, 1);
        assert_eq!(state.scroll, 0);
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
        assert!(state.viewport_title.contains("tx#2"));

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
}
