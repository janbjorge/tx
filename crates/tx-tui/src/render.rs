//! Draws the watch screen from the state of the watcher.

use super::{
    ACTIVE_MS, Block, Borders, Color, Constraint, DiffBufferLine, Direction, FocusPane, GAP_MS,
    Layout, Line, List, ListItem, MAX_WATCH_TXS, Modifier, Paragraph, Rect, Row, RowKind,
    STRIP_AGENTS, Span, Style, TxSummary, WatchState, Wrap, long_age, now_ms, short_age,
};
use crate::search::highlight_spans;
use regex::Regex;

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
        .filter(|row| row.kind.is_refusal())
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
            .filter(|row| row.actor == actor && row.kind.is_refusal())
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

pub(super) fn render_ui(frame: &mut ratatui::Frame, state: &mut WatchState) {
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
                "  [Tab/h/l] pane  [j/k/C-d/C-u] scroll  [/] search  [n/N] match  [f] follow  [e] edits  [1-5/0] agent  [s] program  [U] undo  [c] commit  [q] quit",
            ),
        ])
    };
    // The status has a line of its own, so the key list never clips it.
    let status = Line::from(Span::styled(
        state.status_msg.as_str(),
        Style::default().fg(Color::Magenta),
    ));
    frame.render_widget(Paragraph::new(vec![status, keys]), outer[3]);
    scrub_control_characters(frame);
}

/// File content, intents, and paths reach the cells as written. An escape byte
/// there would drive the terminal of the person who watches.
fn scrub_control_characters(frame: &mut ratatui::Frame) {
    for cell in &mut frame.buffer_mut().content {
        if cell.symbol().contains(char::is_control) {
            cell.set_symbol(" ");
        }
    }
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

fn row_line(state: &WatchState, row: &Row, matcher: Option<&Regex>) -> Line<'static> {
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
fn row_body(state: &WatchState, row: &Row, matcher: Option<&Regex>) -> Vec<Span<'static>> {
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
            ..
        } => spans.push(Span::styled(format!("{action} {path}:{start}..{end}"), dim)),
        RowKind::Find { pattern, hits, .. } => {
            spans.push(Span::styled(format!("find '{pattern}' ({hits} hits)"), dim));
        }
        RowKind::Refused { path, reason } => spans.push(Span::styled(
            refusal_label(path, reason),
            Style::default().fg(Color::Red),
        )),
        RowKind::Action {
            verb,
            target,
            exit_code,
            detail,
        } => {
            let (mark, color) = if *exit_code == 0 {
                ("▸", Color::Gray)
            } else {
                ("✗", Color::Red)
            };
            let text = if verb == "run" {
                format!("{mark} run {target} (exit {exit_code})")
            } else {
                let detail = detail.strip_prefix("error: ").unwrap_or(detail);
                format!("{mark} {verb} {target}: {detail}")
            };
            spans.push(Span::styled(text, Style::default().fg(color)));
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

/// The first line of a refusal, for its timeline row.
fn refusal_label(path: &str, reason: &str) -> String {
    let first = reason.lines().next().unwrap_or_default();
    let first = first.strip_prefix("error: ").unwrap_or(first);
    if path.is_empty() {
        format!("✗ {first}")
    } else {
        format!("✗ {path} {first}")
    }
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

fn style_diff_header(
    tx: &TxSummary,
    text: &str,
    active: bool,
    matcher: Option<&Regex>,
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

fn style_diff_line(line: &str, matcher: Option<&Regex>) -> Line<'static> {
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

// shortcut: only the text of a read scrolls here, so a refusal longer than
// the pane is cut at its bottom; scroll it too if that shows up in use.
#[allow(clippy::too_many_lines)] // one arm for each kind of row
fn render_detail_pane(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let Some(row) = state.rows.get(state.row_sel) else {
        return;
    };
    let mut lines: Vec<Line<'_>> = Vec::new();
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
            ..
        } => {
            if let Some(read) = state.shown_read() {
                let page = read.lines.iter().skip(read.scroll).take(state.diff_height);
                lines.extend(page.map(|line| Line::from(line.as_str())));
            } else {
                lines.push(Line::from(format!("{action} {path} lines {start}..{end}")));
            }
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
        RowKind::Action {
            verb,
            target,
            exit_code,
            detail,
        } => {
            lines.push(Line::from(format!("{verb} {target}")));
            lines.push(Line::from(format!("exit {exit_code}")));
            lines.extend(detail.lines().map(|line| Line::from(line.to_string())));
            "action"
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
    let mut detail = Paragraph::new(lines).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(pane_border_style(state.focus == FocusPane::Diff))
            .title(format!(" {kind} · {}{when} ", row.actor)),
    );
    // Code does not wrap, as in the diff pane: one line is one scroll step.
    if state.shown_read().is_none() {
        detail = detail.wrap(Wrap { trim: false });
    }
    frame.render_widget(detail, area);
}
