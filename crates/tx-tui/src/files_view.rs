use crate::{
    FocusPane, SearchMatcher, WatchState, advance_index, highlight_spans, pane_border_style,
    style_diff_line,
};
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Paragraph};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tx_daemon::send_request;
use tx_domain::protocol::{FileSummary, Request};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ViewMode {
    Stream,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FileRightMode {
    NetDiff,
    StagedFile,
}

fn format_file_item(file: &FileSummary, matcher: Option<&SearchMatcher>) -> ListItem<'static> {
    let mut spans = highlight_spans(&file.path, Style::default().fg(Color::Cyan), matcher);
    spans.push(Span::styled(
        format!(" +{}", file.added),
        Style::default().fg(Color::Green),
    ));
    spans.push(Span::styled(
        format!(" -{}", file.removed),
        Style::default().fg(Color::Red),
    ));
    spans.push(Span::styled(
        format!(" {}tx", file.tx_count),
        Style::default().fg(Color::Yellow),
    ));
    if file.churn > 0 {
        spans.push(Span::styled(
            format!(" ~{}ch", file.churn),
            Style::default().fg(Color::Magenta),
        ));
    }
    if !file.actors.is_empty() {
        let actors = format!(" [{}]", file.actors.join(","));
        spans.extend(highlight_spans(
            &actors,
            Style::default().fg(Color::DarkGray),
            matcher,
        ));
    }
    ListItem::new(Line::from(spans))
}

pub(crate) fn render_file_list(frame: &mut ratatui::Frame, area: Rect, state: &mut WatchState) {
    let matcher = state.search_matcher.as_ref();
    let mut items = Vec::with_capacity(state.files.len());
    for file in &state.files {
        items.push(format_file_item(file, matcher));
    }
    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(pane_border_style(state.focus == FocusPane::Transactions))
                .title(format!(" Modified Files ({}) ", state.files.len())),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
    if state.files.is_empty() {
        state.file_list_state.select(None);
    } else {
        state.file_list_state.select(Some(state.selected_file));
    }
    frame.render_stateful_widget(list, area, &mut state.file_list_state);
}

fn style_staged_line(
    line_num: usize,
    width: usize,
    text: &str,
    changed: bool,
    matcher: Option<&SearchMatcher>,
) -> Line<'static> {
    let (marker, gutter_style, text_style) = if changed {
        (
            "+",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
            Style::default().fg(Color::Green),
        )
    } else {
        (" ", Style::default().fg(Color::DarkGray), Style::default())
    };
    let mut spans = vec![Span::styled(
        format!("{marker}{line_num:>width$} | "),
        gutter_style,
    )];
    spans.extend(highlight_spans(text, text_style, matcher));
    Line::from(spans)
}

fn render_net_diff_lines(state: &WatchState) -> (String, Vec<Line<'static>>, usize) {
    let Some(file) = state.files.get(state.selected_file) else {
        return (
            "Net Diff".into(),
            vec![Line::from("No modified files staged.")],
            0,
        );
    };
    let title = format!(
        "{}@v{} Net Diff (+{} -{})",
        file.path, file.version, file.added, file.removed
    );
    let all_lines: Vec<&str> = file.diff.lines().collect();
    let total = all_lines.len();
    if total == 0 {
        return (title, vec![Line::from("No diff hunks for this file.")], 0);
    }
    let start = state.file_scroll.min(total);
    let end = start.saturating_add(state.diff_height).min(total);
    let matcher = state.search_matcher.as_ref();
    let mut out = Vec::with_capacity(end.saturating_sub(start));
    for diff_line in &all_lines[start..end] {
        out.push(style_diff_line(diff_line, matcher));
    }
    (title, out, total)
}

fn render_staged_file_lines(state: &WatchState) -> (String, Vec<Line<'static>>, usize) {
    let Some(staged) = state.staged_file.as_ref() else {
        return (
            "Staged File".into(),
            vec![Line::from("No staged file loaded.")],
            0,
        );
    };
    let total = staged.lines.len();
    let title = format!(
        "{}@v{} Staged File ({}/{} changed)",
        staged.path,
        staged.version,
        staged.changed_lines.len(),
        total
    );
    if total == 0 {
        return (title, vec![Line::from("(empty file)")], 0);
    }
    let width = total.to_string().len();
    let start = state.file_scroll.min(total);
    let end = start.saturating_add(state.diff_height).min(total);
    let matcher = state.search_matcher.as_ref();
    let mut out = Vec::with_capacity(end.saturating_sub(start));
    for idx in start..end {
        let line_num = idx + 1;
        let changed = staged.changed_lines.binary_search(&line_num).is_ok();
        out.push(style_staged_line(
            line_num,
            width,
            &staged.lines[idx],
            changed,
            matcher,
        ));
    }
    (title, out, total)
}

pub(crate) fn render_file_right_pane(frame: &mut ratatui::Frame, area: Rect, state: &WatchState) {
    let (pane_title, visible_lines, total_lines) = match state.file_right_mode {
        FileRightMode::NetDiff => render_net_diff_lines(state),
        FileRightMode::StagedFile => render_staged_file_lines(state),
    };
    let title = if total_lines > state.diff_height {
        format!(
            " {pane_title} (L{}/{total_lines}) ",
            state.file_scroll.saturating_add(1),
        )
    } else {
        format!(" {pane_title} ")
    };
    let view = Paragraph::new(visible_lines).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(pane_border_style(state.focus == FocusPane::Diff))
            .title(title),
    );
    frame.render_widget(view, area);
}

impl WatchState {
    pub(crate) fn selected_file_path(&self) -> Option<&str> {
        self.files
            .get(self.selected_file)
            .map(|item| item.path.as_str())
    }

    pub(crate) fn staged_file_matches_selected(&self) -> bool {
        let Some(file) = self.files.get(self.selected_file) else {
            return false;
        };
        self.staged_file
            .as_ref()
            .is_some_and(|staged| staged.path == file.path && staged.version == file.version)
    }

    pub(crate) fn set_files(&mut self, files: Vec<FileSummary>) {
        let prev_path = self.selected_file_path().map(str::to_string);
        self.files = files;
        self.files_stale = false;
        if self.files.is_empty() {
            self.selected_file = 0;
            self.file_scroll = 0;
            self.staged_file = None;
            self.staged_fetch_failed = None;
            return;
        }
        if let Some(prev) = prev_path.as_deref() {
            let mut found = None;
            for (idx, item) in self.files.iter().enumerate() {
                if item.path == prev {
                    found = Some(idx);
                    break;
                }
            }
            self.selected_file =
                found.unwrap_or_else(|| self.selected_file.min(self.files.len() - 1));
        } else {
            self.selected_file = self.selected_file.min(self.files.len() - 1);
        }
        if !self.staged_file_matches_selected() {
            self.staged_file = None;
        }
        if prev_path.is_some() && prev_path.as_deref() != self.selected_file_path() {
            self.file_scroll = 0;
            self.staged_fetch_failed = None;
        } else {
            self.clamp_file_scroll_if_ready();
        }
    }

    pub(crate) fn mark_files_stale(&mut self) {
        self.files_stale = true;
        self.staged_fetch_failed = None;
    }

    pub(crate) fn clamp_file_scroll_if_ready(&mut self) {
        if !(self.file_right_mode == FileRightMode::StagedFile && self.staged_file.is_none()) {
            self.file_scroll = self.file_scroll.min(self.max_file_scroll());
        }
    }

    pub(crate) fn select_file(&mut self, idx: usize) {
        if idx < self.files.len() {
            self.selected_file = idx;
            self.file_scroll = 0;
            self.staged_fetch_failed = None;
            if !self.staged_file_matches_selected() {
                self.staged_file = None;
            }
        }
    }

    pub(crate) fn file_right_line_count(&self) -> usize {
        match self.file_right_mode {
            FileRightMode::NetDiff => self
                .files
                .get(self.selected_file)
                .map_or(0, |file| file.diff.lines().count()),
            FileRightMode::StagedFile => self
                .staged_file
                .as_ref()
                .map_or(0, |staged| staged.lines.len()),
        }
    }

    pub(crate) fn max_file_scroll(&self) -> usize {
        let total = self.file_right_line_count();
        let visible = self.diff_height.max(1);
        total.saturating_sub(visible)
    }

    pub(crate) fn scroll_file_down(&mut self, amount: usize) {
        let max_scroll = self.max_file_scroll();
        self.file_scroll = self.file_scroll.saturating_add(amount).min(max_scroll);
    }

    pub(crate) fn scroll_file_up(&mut self, amount: usize) {
        self.file_scroll = self.file_scroll.saturating_sub(amount);
    }

    pub(crate) fn needs_staged_file_fetch(&self) -> Option<String> {
        if self.view_mode != ViewMode::Files || self.file_right_mode != FileRightMode::StagedFile {
            return None;
        }
        let file = self.files.get(self.selected_file)?;
        if self.staged_file_matches_selected() {
            return None;
        }
        if self
            .staged_fetch_failed
            .as_ref()
            .is_some_and(|(path, version)| path == &file.path && *version == file.version)
        {
            return None;
        }
        Some(file.path.clone())
    }

    pub(crate) fn file_list_match_indices(&self) -> Vec<usize> {
        let Some(matcher) = self.search_matcher.as_ref() else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for (idx, file) in self.files.iter().enumerate() {
            let found = matcher.is_match(&file.path)
                || file.actors.iter().any(|actor| matcher.is_match(actor))
                || matcher.is_match(&file.diff);
            if found {
                hits.push(idx);
            }
        }
        hits
    }

    pub(crate) fn file_right_match_lines(&self) -> Vec<usize> {
        let Some(matcher) = self.search_matcher.as_ref() else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        match self.file_right_mode {
            FileRightMode::NetDiff => {
                let Some(file) = self.files.get(self.selected_file) else {
                    return hits;
                };
                for (idx, line) in file.diff.lines().enumerate() {
                    if matcher.is_match(line) {
                        hits.push(idx);
                    }
                }
            }
            FileRightMode::StagedFile => {
                let Some(staged) = self.staged_file.as_ref() else {
                    return hits;
                };
                for (idx, line) in staged.lines.iter().enumerate() {
                    if matcher.is_match(line) {
                        hits.push(idx);
                    }
                }
            }
        }
        hits
    }

    pub(crate) fn jump_to_file_match(&mut self, step: isize) {
        match self.focus {
            FocusPane::Diff => {
                let matches = self.file_right_match_lines();
                if matches.is_empty() {
                    self.status_msg = format!("no match for '{}'", self.search_query);
                    return;
                }
                let next = advance_index(self.search_match_idx, matches.len(), step);
                self.search_match_idx = next;
                self.file_scroll = matches[next].min(self.max_file_scroll());
                self.status_msg =
                    format!("/{} [{}/{}]", self.search_query, next + 1, matches.len());
            }
            FocusPane::Transactions => {
                let matches = self.file_list_match_indices();
                if matches.is_empty() {
                    self.status_msg = format!("no file match for '{}'", self.search_query);
                    return;
                }
                let next = advance_index(self.search_match_idx, matches.len(), step);
                self.search_match_idx = next;
                self.select_file(matches[next]);
                self.status_msg =
                    format!("/{} [{}/{}]", self.search_query, next + 1, matches.len());
            }
        }
    }

    pub(crate) fn jump_files_top(&mut self) {
        match self.focus {
            FocusPane::Transactions => self.select_file(0),
            FocusPane::Diff => self.file_scroll = 0,
        }
    }

    pub(crate) fn jump_files_bottom(&mut self) {
        match self.focus {
            FocusPane::Transactions => {
                if !self.files.is_empty() {
                    self.select_file(self.files.len() - 1);
                }
            }
            FocusPane::Diff => self.file_scroll = self.max_file_scroll(),
        }
    }

    pub(crate) fn handle_files_nav_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> bool {
        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('d') => {
                    self.scroll_file_down(15);
                    return true;
                }
                KeyCode::Char('u') => {
                    self.scroll_file_up(15);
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
            KeyCode::PageDown | KeyCode::Char('d' | ' ') => self.scroll_file_down(15),
            KeyCode::PageUp | KeyCode::Char('b' | 'u') => self.scroll_file_up(15),
            KeyCode::Char('j') | KeyCode::Down => match self.focus {
                FocusPane::Transactions => {
                    if self.selected_file + 1 < self.files.len() {
                        self.select_file(self.selected_file + 1);
                    }
                }
                FocusPane::Diff => self.scroll_file_down(1),
            },
            KeyCode::Char('k') | KeyCode::Up => match self.focus {
                FocusPane::Transactions => {
                    if self.selected_file > 0 {
                        self.select_file(self.selected_file - 1);
                    }
                }
                FocusPane::Diff => self.scroll_file_up(1),
            },
            KeyCode::Char('g') | KeyCode::Home => self.jump_top(),
            KeyCode::Char('G') | KeyCode::End => self.jump_bottom(),
            _ => return false,
        }
        true
    }
}

pub(crate) async fn refresh_files(root: &Path, state: &mut WatchState) -> bool {
    let resp = match send_request(
        root,
        &Request::NetDiff {
            by: state.filter.clone(),
            path: None,
        },
    )
    .await
    {
        Ok(resp) => resp,
        Err(err) => {
            state.files_stale = false;
            state.status_msg = format!("files refresh failed: {err}");
            return false;
        }
    };
    if resp.exit_code != 0 {
        state.files_stale = false;
        state.status_msg = resp.output.trim().to_string();
        return false;
    }
    let files: Vec<FileSummary> = resp
        .data
        .and_then(|val| serde_json::from_value(val).ok())
        .unwrap_or_default();
    state.set_files(files);
    if state.file_right_mode == FileRightMode::StagedFile {
        return refresh_staged_file(root, state).await;
    }
    true
}

pub(crate) async fn refresh_staged_file(root: &Path, state: &mut WatchState) -> bool {
    let Some((path, expected_version)) = state
        .files
        .get(state.selected_file)
        .map(|file| (file.path.clone(), file.version))
    else {
        state.staged_file = None;
        state.staged_fetch_failed = None;
        return true;
    };
    let resp = match send_request(root, &Request::GetStagedFile { path: path.clone() }).await {
        Ok(resp) => resp,
        Err(err) => {
            if !state.staged_file_matches_selected() {
                state.staged_file = None;
            }
            state.staged_fetch_failed = Some((path, expected_version));
            state.status_msg = format!("staged file failed: {err}");
            return false;
        }
    };
    if resp.exit_code != 0 {
        state.staged_file = None;
        state.staged_fetch_failed = Some((path, expected_version));
        state.status_msg = resp.output.trim().to_string();
        return false;
    }
    let Some(staged): Option<tx_domain::protocol::StagedFile> =
        resp.data.and_then(|val| serde_json::from_value(val).ok())
    else {
        state.staged_file = None;
        state.staged_fetch_failed = Some((path, expected_version));
        state.status_msg = "staged file failed: invalid response".into();
        return false;
    };
    state.staged_fetch_failed = None;
    if staged.version != expected_version {
        if let Some(file) = state.files.get_mut(state.selected_file)
            && file.path == staged.path
        {
            file.version = staged.version;
        }
        state.files_stale = true;
    }
    state.staged_file = Some(staged);
    state.file_scroll = state.file_scroll.min(state.max_file_scroll());
    true
}

pub(crate) async fn toggle_view_mode(root: &Path, state: &mut WatchState) {
    state.view_mode = match state.view_mode {
        ViewMode::Stream => ViewMode::Files,
        ViewMode::Files => ViewMode::Stream,
    };
    if state.view_mode == ViewMode::Files {
        if refresh_files(root, state).await {
            state.status_msg = "view: files".into();
        }
    } else {
        state.status_msg = "view: stream".into();
    }
}

pub(crate) async fn toggle_file_right_mode(root: &Path, state: &mut WatchState) {
    state.file_right_mode = match state.file_right_mode {
        FileRightMode::NetDiff => FileRightMode::StagedFile,
        FileRightMode::StagedFile => FileRightMode::NetDiff,
    };
    state.file_scroll = 0;
    state.staged_fetch_failed = None;
    if state.file_right_mode == FileRightMode::StagedFile {
        if refresh_staged_file(root, state).await {
            state.status_msg = "pane: staged file".into();
        }
    } else {
        state.status_msg = "pane: net diff".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::sample_state_for_tests;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tx_daemon::{run_daemon, socket_path_for_root};
    use tx_domain::protocol::{EditOp, StagedFile};

    static FILES_TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn sample_file(path: &str, actors: &[&str], diff: &str) -> FileSummary {
        FileSummary {
            path: path.into(),
            version: 2,
            added: 2,
            removed: 1,
            tx_count: actors.len(),
            actors: actors.iter().map(|name| (*name).to_string()).collect(),
            churn: 1,
            diff: diff.into(),
        }
    }

    #[test]
    fn files_view_navigation_and_search_work_for_net_diff_and_staged_file() {
        let mut state = sample_state_for_tests();
        state.view_mode = ViewMode::Files;
        state.diff_height = 2;
        state.set_files(vec![
            sample_file(
                "a.rs",
                &["alice"],
                "--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+target_one\n+target_two\n",
            ),
            sample_file("b.rs", &["bob"], "--- a/b.rs\n+++ b/b.rs\n+bob_change\n"),
        ]);

        assert_eq!(state.selected_file, 0);
        assert!(state.handle_nav_key(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(state.selected_file, 1);
        assert!(state.handle_nav_key(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(state.selected_file, 0);

        // Search in left pane finds b.rs by actor name.
        state.handle_nav_key(KeyCode::Char('/'), KeyModifiers::NONE);
        for ch in "bob".chars() {
            state.handle_search_key(KeyCode::Char(ch));
        }
        state.handle_search_key(KeyCode::Enter);
        assert_eq!(state.selected_file, 1);

        // Switch back to a.rs, focus right pane, search NetDiff lines.
        state.select_file(0);
        state.handle_nav_key(KeyCode::Char('l'), KeyModifiers::NONE);
        assert_eq!(state.focus, FocusPane::Diff);
        state.handle_nav_key(KeyCode::Char('/'), KeyModifiers::NONE);
        for ch in "target".chars() {
            state.handle_search_key(KeyCode::Char(ch));
        }
        state.handle_search_key(KeyCode::Enter);
        assert_eq!(state.file_scroll, 4);
        assert!(state.status_msg.contains("[1/2]"));

        // Switch to StagedFile mode and verify line count and search.
        state.file_right_mode = FileRightMode::StagedFile;
        assert_eq!(state.needs_staged_file_fetch(), Some("a.rs".into()));
        state.staged_file = Some(StagedFile {
            path: "a.rs".into(),
            version: 2,
            lines: vec![
                "fn first() {}".into(),
                "fn target_staged() {}".into(),
                "fn last() {}".into(),
            ],
            changed_lines: vec![2],
            trailing_newline: true,
            crlf: false,
            bom: false,
        });
        assert_eq!(state.needs_staged_file_fetch(), None);
        assert_eq!(state.file_right_line_count(), 3);
        assert_eq!(state.file_right_match_lines(), vec![1]);

        state.handle_nav_key(KeyCode::Char('G'), KeyModifiers::NONE);
        assert_eq!(state.file_scroll, 1);
        state.handle_nav_key(KeyCode::Char('g'), KeyModifiers::NONE);
        assert_eq!(state.file_scroll, 0);
    }

    #[test]
    fn set_files_preserves_selected_path_and_handles_empty_list() {
        let mut state = sample_state_for_tests();
        state.view_mode = ViewMode::Files;
        state.set_files(vec![
            sample_file("a.rs", &["alice"], "+a\n"),
            sample_file("b.rs", &["bob"], "+b\n"),
        ]);
        state.select_file(1);
        assert_eq!(state.selected_file_path(), Some("b.rs"));

        // Re-order with a new file inserted before b.rs: selection stays on b.rs.
        state.set_files(vec![
            sample_file("0.rs", &["carol"], "+0\n"),
            sample_file("a.rs", &["alice"], "+a\n"),
            sample_file("b.rs", &["bob"], "+b\n"),
        ]);
        assert_eq!(state.selected_file, 2);
        assert_eq!(state.selected_file_path(), Some("b.rs"));

        // Clearing files resets selection and drops staged file.
        state.staged_file = Some(StagedFile {
            path: "b.rs".into(),
            version: 2,
            lines: vec!["b".into()],
            changed_lines: vec![1],
            trailing_newline: true,
            crlf: false,
            bom: false,
        });
        state.set_files(Vec::new());
        assert_eq!(state.selected_file, 0);
        assert_eq!(state.staged_file, None);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn watch_mode_toggle_fetches_net_diff_and_staged_file_from_daemon() {
        let seq = FILES_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tx-tui-files-{}-{seq}", std::process::id()));
        fs::create_dir_all(&root).expect("create temp root");
        fs::write(root.join("demo.rs"), "line1\nline2\nline3\n").expect("write demo.rs");

        let daemon_root = root.clone();
        let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
        let sock_path = socket_path_for_root(&root).expect("socket path");
        for _ in 0..40 {
            if sock_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        let batch = Request::Batch {
            ops: vec![EditOp::Replace {
                path: "demo.rs".into(),
                version: 1,
                start: Some(2),
                end: Some(2),
                start_match: Some("line2".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "LINE_TWO\n".into(),
            }],
            actor: "alice".into(),
            intent: "update line 2".into(),
            diff: false,
            expect_subs: None,
        };
        let resp = send_request(&root, &batch).await.expect("send batch");
        assert_eq!(resp.exit_code, 0);

        let mut state = sample_state_for_tests();
        assert_eq!(state.view_mode, ViewMode::Stream);

        // Press 'v' to switch to Files view and fetch NetDiff.
        assert_eq!(
            crate::handle_key(KeyCode::Char('v'), KeyModifiers::NONE, &root, &mut state).await,
            crate::InputOutcome::Redraw
        );
        assert_eq!(state.view_mode, ViewMode::Files);
        assert_eq!(state.files.len(), 1);
        assert_eq!(state.files[0].path, "demo.rs");
        assert_eq!(state.files[0].added, 1);
        assert_eq!(state.files[0].removed, 1);
        assert_eq!(state.files[0].actors, vec!["alice"]);

        // Press 'e' to switch right pane to StagedFile and fetch full file + changed lines.
        assert_eq!(
            crate::handle_key(KeyCode::Char('e'), KeyModifiers::NONE, &root, &mut state).await,
            crate::InputOutcome::Redraw
        );
        assert_eq!(state.file_right_mode, FileRightMode::StagedFile);
        let staged = state.staged_file.as_ref().expect("staged file loaded");
        assert_eq!(staged.lines, vec!["line1", "LINE_TWO", "line3"]);
        assert_eq!(staged.changed_lines, vec![2]);

        // Press 'v' again to toggle back to Stream view.
        assert_eq!(
            crate::handle_key(KeyCode::Char('v'), KeyModifiers::NONE, &root, &mut state).await,
            crate::InputOutcome::Redraw
        );
        assert_eq!(state.view_mode, ViewMode::Stream);

        let _ = send_request(&root, &Request::Shutdown).await;
        let _ = daemon_task.await;
        let _ = fs::remove_file(sock_path);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn apply_snapshot_invalidates_staged_file_cache_when_version_changes() {
        let mut state = sample_state_for_tests();
        state.view_mode = ViewMode::Files;
        state.file_right_mode = FileRightMode::StagedFile;
        state.set_files(vec![sample_file("a.rs", &["alice"], "+v2\n")]);
        state.staged_file = Some(StagedFile {
            path: "a.rs".into(),
            version: 2,
            lines: vec!["v2".into()],
            changed_lines: vec![1],
            trailing_newline: true,
            crlf: false,
            bom: false,
        });
        assert_eq!(state.needs_staged_file_fetch(), None);

        let mut updated = sample_file("a.rs", &["alice"], "+v3\n");
        updated.version = 3;
        let snapshot = tx_domain::protocol::WorkspaceView {
            state_seq: 5,
            txs: Vec::new(),
            files: vec![updated],
            stats: tx_domain::metrics::StatsSummary::default(),
            last_focus: None,
            recent_conflicts: Vec::new(),
            client_state: None,
        };
        state.apply_snapshot(snapshot, Vec::new(), false);
        assert_eq!(state.staged_file, None);
        assert_eq!(state.needs_staged_file_fetch(), Some("a.rs".into()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn toggle_file_right_mode_error_preserves_error_and_clears_mismatched_staged_file() {
        let mut state = sample_state_for_tests();
        state.view_mode = ViewMode::Files;
        state.file_right_mode = FileRightMode::NetDiff;
        state.set_files(vec![
            sample_file("a.rs", &["alice"], "+a\n"),
            sample_file("b.rs", &["bob"], "+b\n"),
        ]);
        state.staged_file = Some(StagedFile {
            path: "a.rs".into(),
            version: 2,
            lines: vec!["a".into()],
            changed_lines: vec![1],
            trailing_newline: true,
            crlf: false,
            bom: false,
        });
        state.select_file(1);
        assert_eq!(state.selected_file_path(), Some("b.rs"));

        let missing_root = Path::new("/nonexistent/tx-tui-missing-workspace");
        toggle_file_right_mode(missing_root, &mut state).await;
        assert_eq!(state.file_right_mode, FileRightMode::StagedFile);
        assert_eq!(
            state.staged_file, None,
            "mismatched staged_file must not remain displayed after switching file"
        );
        assert_ne!(
            state.status_msg, "pane: staged file",
            "refresh error must not be overwritten with success status"
        );
        assert!(
            !state.status_msg.is_empty(),
            "transport failure must surface an error message"
        );

        state.files_stale = true;
        refresh_files(missing_root, &mut state).await;
        assert!(
            !state.files_stale,
            "failed refresh_files must clear files_stale to avoid tight retry loops"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn refresh_staged_file_suppresses_retry_on_error_and_handles_version_skew() {
        // 1. Failure suppresses needs_staged_file_fetch for the same (path, version).
        let mut failed_state = sample_state_for_tests();
        failed_state.view_mode = ViewMode::Files;
        failed_state.file_right_mode = FileRightMode::StagedFile;
        failed_state.set_files(vec![sample_file("a.rs", &["alice"], "+a\n")]);
        let missing_root = Path::new("/nonexistent/tx-tui-missing-workspace");
        assert!(!refresh_staged_file(missing_root, &mut failed_state).await);
        assert_eq!(
            failed_state.needs_staged_file_fetch(),
            None,
            "failed staged file fetch must suppress immediate refetch for same file version"
        );

        // 2. Version skew: daemon returns newer staged.version than state.files[0].version.
        let seq = FILES_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("tx-tui-skew-{}-{seq}", std::process::id()));
        fs::create_dir_all(&root).expect("create temp root");
        fs::write(root.join("skew.rs"), "one\ntwo\n").expect("write skew.rs");

        let daemon_root = root.clone();
        let daemon_task = tokio::spawn(async move { run_daemon(daemon_root).await });
        let sock_path = socket_path_for_root(&root).expect("socket path");
        for _ in 0..40 {
            if sock_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        let batch = Request::Batch {
            ops: vec![EditOp::Replace {
                path: "skew.rs".into(),
                version: 1,
                start: Some(2),
                end: Some(2),
                start_match: Some("two".into()),
                end_match: None,
                block: None,
                r#match: None,
                text: "TWO\n".into(),
            }],
            actor: "alice".into(),
            intent: "bump version".into(),
            diff: false,
            expect_subs: None,
        };
        let resp = send_request(&root, &batch).await.expect("send batch");
        assert_eq!(resp.exit_code, 0);

        let mut skew_state = sample_state_for_tests();
        skew_state.view_mode = ViewMode::Files;
        skew_state.file_right_mode = FileRightMode::StagedFile;
        let mut stale_summary = sample_file("skew.rs", &["alice"], "+TWO\n");
        stale_summary.version = 1;
        skew_state.set_files(vec![stale_summary]);

        assert!(refresh_staged_file(&root, &mut skew_state).await);
        assert_eq!(
            skew_state.needs_staged_file_fetch(),
            None,
            "version skew must not leave needs_staged_file_fetch spinning"
        );

        let _ = send_request(&root, &Request::Shutdown).await;
        let _ = daemon_task.await;
        let _ = fs::remove_file(sock_path);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn set_files_preserves_deferred_scroll_and_resets_scroll_on_file_fallback() {
        let mut state = sample_state_for_tests();
        state.view_mode = ViewMode::Files;
        state.file_right_mode = FileRightMode::StagedFile;
        state.set_files(vec![
            sample_file("a.rs", &["alice"], "+a\n"),
            sample_file("b.rs", &["bob"], "+b\n"),
        ]);
        state.select_file(1);
        state.staged_file = None;
        state.file_scroll = 15;

        // Same selected path with staged_file still unloaded must preserve deferred file_scroll.
        state.set_files(vec![
            sample_file("a.rs", &["alice"], "+a\n"),
            sample_file("b.rs", &["bob"], "+b\n"),
        ]);
        assert_eq!(
            state.file_scroll, 15,
            "deferred file_scroll must not be wiped to 0 before staged_file loads"
        );

        // Selected file disappears and selection falls back to a.rs: scroll must reset to 0.
        state.set_files(vec![sample_file("a.rs", &["alice"], "+a\n")]);
        assert_eq!(state.selected_file_path(), Some("a.rs"));
        assert_eq!(
            state.file_scroll, 0,
            "scroll from removed file must not leak onto fallback file"
        );
    }
}
