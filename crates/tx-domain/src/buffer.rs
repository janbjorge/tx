use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineDelta {
    pub version: u64,
    /// 1-based start line of the replaced, inserted, or deleted region.
    pub start: usize,
    pub old_len: usize,
    pub new_len: usize,
    pub actor: String,
    pub tx_id: u64,
    /// The splice that undid tx `tx_id`. That edit and its undo change
    /// nothing together, so a rebase from a version before both skips them.
    #[serde(default)]
    pub undo: bool,
}

#[derive(Debug, Clone)]
pub struct ConflictError {
    pub reason: String,
    pub touched_by: Option<(u64, String)>,
    pub current_version: u64,
    pub viewport: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Buffer {
    pub rel_path: PathBuf,
    /// Shared, because an edit never changes it: staging and persistence
    /// copy the buffer without a copy of these lines.
    pub base_lines: Arc<Vec<String>>,
    pub lines: Vec<String>,
    pub trailing_newline: bool,
    pub crlf: bool,
    /// The file starts with U+FEFF. The lines never hold it, so an edit
    /// cannot move it from byte 0 and a `^` pattern matches line 1.
    #[serde(default)]
    pub bom: bool,
    pub disk_hash: String,
    #[serde(default = "default_base_version")]
    pub base_version: u64,
    pub version: u64,
    pub history: Vec<LineDelta>,
}

const fn default_base_version() -> u64 {
    1
}

/// A conflict span longer than this prints only its head and tail.
const CONFLICT_SPAN_CAP: usize = 12;
/// Longest echoed line of a conflict reply, in characters. A minified
/// file can hold one line of 100000 characters.
const CONFLICT_LINE_CAP: usize = 200;
const CONFLICT_CONTEXT: usize = 4;
const CONFLICT_INNER_CONTEXT: usize = 2;

/// Longest time one request may spend on line diffs. A timed-out diff is
/// still valid, only less minimal, and it keeps the command responsive.
const DIFF_TIMEOUT: Duration = Duration::from_millis(200);

/// Map a range one version back across an edit of the checking actor. An
/// edit that overlaps the range widens it to the lines that the edit
/// replaced. `None` means that the range holds only lines the edit wrote.
fn span_before_own_edit(
    (cur_start, cur_end): (isize, isize),
    start: isize,
    old_len: isize,
    new_len: isize,
) -> Option<(isize, isize)> {
    let new_end = start.saturating_add(new_len).saturating_sub(1);
    if new_end < cur_start {
        let shift = old_len.saturating_sub(new_len);
        return Some((
            cur_start.saturating_add(shift),
            cur_end.saturating_add(shift),
        ));
    }
    if start > cur_end {
        return Some((cur_start, cur_end));
    }
    if old_len == 0 && start <= cur_start && new_end >= cur_end {
        return None;
    }
    let before_start = cur_start.min(start);
    let before_end = cur_end
        .saturating_add(old_len)
        .saturating_sub(new_len)
        .max(start.saturating_add(old_len).saturating_sub(1))
        .max(before_start);
    Some((before_start, before_end))
}

/// The deadline for one request. Build it once and pass it to every diff
/// call of that request, so many files share one time limit.
pub fn diff_deadline() -> Option<Instant> {
    Instant::now().checked_add(DIFF_TIMEOUT)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

const BOM: char = '\u{FEFF}';

fn bom_first_line(lines: &[String]) -> Vec<String> {
    let mut out = lines.to_vec();
    if let Some(first) = out.first_mut() {
        first.insert(0, BOM);
    }
    out
}

pub fn split_lines(content: &str) -> (Vec<String>, bool, bool) {
    if content.is_empty() {
        return (Vec::new(), false, false);
    }
    let crlf = content.contains("\r\n");
    let trailing_newline = content.ends_with('\n');
    // Only a "\r\n" pair ends a CRLF line: a lone final "\r" is content.
    let mut lines = Vec::new();
    for segment in content.split_inclusive('\n') {
        let line = segment
            .strip_suffix("\r\n")
            .or_else(|| segment.strip_suffix('\n'))
            .unwrap_or(segment);
        lines.push(line.to_string());
    }
    (lines, trailing_newline, crlf)
}

pub fn join_lines(lines: &[String], trailing_newline: bool, crlf: bool) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let sep = if crlf { "\r\n" } else { "\n" };
    let mut out = lines.join(sep);
    if trailing_newline {
        out.push_str(sep);
    }
    out
}

impl Buffer {
    pub fn from_bytes(rel_path: PathBuf, bytes: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| format!("{} is not valid UTF-8", rel_path.display()))?;
        let crlf_count = text.matches("\r\n").count();
        if crlf_count > 0 && crlf_count < text.matches('\n').count() {
            return Err(format!(
                "{} has mixed line endings (CRLF and LF); convert it to one style, then run tx reload {}",
                rel_path.display(),
                rel_path.display()
            ));
        }
        let (text, bom) = match text.strip_prefix(BOM) {
            Some(rest) => (rest, true),
            None => (text, false),
        };
        let (lines, trailing_newline, crlf) = split_lines(text);
        Ok(Self {
            rel_path,
            base_lines: Arc::new(lines.clone()),
            lines,
            trailing_newline,
            crlf,
            bom,
            disk_hash: sha256_hex(bytes),
            base_version: 1,
            version: 1,
            history: Vec::new(),
        })
    }

    /// A buffer for the file of a `create`. The file is not on disk yet:
    /// an empty `disk_hash` marks that, because no SHA-256 digest is empty.
    pub fn new_file(rel_path: PathBuf) -> Self {
        Self {
            rel_path,
            base_lines: Arc::new(Vec::new()),
            lines: Vec::new(),
            trailing_newline: true,
            crlf: false,
            bom: false,
            disk_hash: String::new(),
            base_version: 1,
            version: 1,
            history: Vec::new(),
        }
    }

    /// True for a buffer of `new_file` that no commit wrote yet.
    pub fn is_new(&self) -> bool {
        self.disk_hash.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        self.lines != *self.base_lines
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = String::new();
        if self.bom && !self.lines.is_empty() {
            out.push(BOM);
        }
        out.push_str(&join_lines(&self.lines, self.trailing_newline, self.crlf));
        out.into_bytes()
    }

    /// Refuse a version that the buffer has not reached. `(start, end)` is
    /// the span that the conflict shows.
    pub fn check_reached(
        &self,
        version: u64,
        start: usize,
        end: usize,
    ) -> Result<(), ConflictError> {
        if version > self.version {
            return Err(self.conflict(
                format!(
                    "requested version v{version} is newer than current v{}",
                    self.version
                ),
                None,
                start,
                end,
            ));
        }
        Ok(())
    }

    /// Rebase a 1-based inclusive `(start, end)` span from `base_version` to `self.version`.
    pub fn rebase_span(
        &self,
        base_version: u64,
        start: usize,
        end: usize,
    ) -> Result<(usize, usize, isize), ConflictError> {
        self.rebase_span_over(&self.history, base_version, start, end)
    }

    /// `rebase_span` for an op of a transaction that stages its ops from the
    /// bottom of the file up. `own_from` is the history length before the
    /// transaction and `floor` the first line that its deltas touched. A delta
    /// that starts below the rebased span cannot move or hit it, so when the span
    /// ends above `floor`, the deltas of the transaction need no walk.
    pub fn rebase_span_in_tx(
        &self,
        base_version: u64,
        (start, end): (usize, usize),
        (own_from, floor): (usize, usize),
    ) -> Result<(usize, usize, isize), ConflictError> {
        let older = &self.history[..own_from.min(self.history.len())];
        match self.rebase_span_over(older, base_version, start, end) {
            Ok(span) if span.1 < floor => Ok(span),
            _ => self.rebase_span(base_version, start, end),
        }
    }

    fn rebase_span_over(
        &self,
        history: &[LineDelta],
        base_version: u64,
        start: usize,
        end: usize,
    ) -> Result<(usize, usize, isize), ConflictError> {
        self.check_reached(base_version, start, end)?;
        if start == 0 || end < start {
            return Err(self.conflict(
                format!("invalid line range {start}..{end}"),
                None,
                start.max(1),
                end.max(1),
            ));
        }

        self.check_history_reaches(base_version, start, end)?;
        let (cur_start, cur_end, total_shift) =
            self.walk_deltas(history, base_version, start, end)?;

        if cur_start == 0 || cur_end > self.lines.len() {
            return Err(self.conflict(
                format!(
                    "rebased range {cur_start}..{cur_end} out of bounds (file has {} lines)",
                    self.lines.len()
                ),
                None,
                cur_start.min(self.lines.len().max(1)),
                cur_end.min(self.lines.len().max(1)),
            ));
        }

        Ok((cur_start, cur_end, total_shift))
    }

    /// The current span of lines `start..=end` when no version needs naming.
    /// Every version from the first load to now must rebase the span to the
    /// same current lines, without a conflict. An edit that moved or changed
    /// the lines breaks that, and so does history that does not reach the
    /// load version (a prune or a reload).
    #[must_use]
    pub fn version_free_span(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        let (cur_start, cur_end, _) = self.rebase_span(self.version, start, end).ok()?;
        let span = (cur_start, cur_end);
        // A rebase from a version at or above `settled` meets only deltas that
        // leave the span alone, so it gives the span itself.
        let mut settled = self.version;
        for delta in self.history.iter().rev() {
            let walked = self.walk_deltas(std::slice::from_ref(delta), 0, cur_start, cur_end);
            if walked.ok().map(|(first, last, _)| (first, last)) != Some(span) {
                break;
            }
            settled = delta.version.saturating_sub(1);
        }
        for version in (1..settled).rev() {
            let (first, last, _) = self.rebase_span(version, start, end).ok()?;
            if (first, last) != span {
                return None;
            }
        }
        Some(span)
    }

    /// Committed deltas that history keeps after a prune.
    pub const HISTORY_KEEP: usize = 256;

    /// Drop the oldest committed deltas, but keep the newest 256 so a client a
    /// few commits behind still rebases. Staged deltas always stay.
    pub fn prune_history(&mut self) {
        let committed = self
            .history
            .partition_point(|delta| delta.version <= self.base_version);
        self.history
            .drain(..committed.saturating_sub(Self::HISTORY_KEEP));
    }

    /// Pruned deltas cannot rebase an old `base_version`; fail instead of guessing.
    fn check_history_reaches(
        &self,
        base_version: u64,
        start: usize,
        end: usize,
    ) -> Result<(), ConflictError> {
        let oldest = self
            .history
            .first()
            .map_or(self.version, |delta| delta.version);
        if base_version.saturating_add(1) < oldest {
            return Err(self.conflict(
                format!(
                    "version v{base_version} is older than the buffer history \
                     (pruned after commit or reloaded from disk); read the file again"
                ),
                None,
                start,
                end,
            ));
        }
        Ok(())
    }

    fn checked_isize_span(
        &self,
        start: usize,
        end: usize,
    ) -> Result<(isize, isize), ConflictError> {
        let (Ok(cur_start), Ok(cur_end)) = (isize::try_from(start), isize::try_from(end)) else {
            return Err(self.conflict(
                format!(
                    "line range {start}..{end} out of bounds (file has {} lines)",
                    self.lines.len()
                ),
                None,
                start.min(self.lines.len().max(1)),
                end.min(self.lines.len().max(1)),
            ));
        };
        Ok((cur_start, cur_end))
    }

    /// Txs whose edit and undo both came after `base_version`. Together they
    /// change nothing, so a rebase from that version skips their deltas. Undo
    /// takes the newest staged tx first, so such pairs nest and never wrap a
    /// delta that counts. A tx with no edit delta left (pruned) is not skipped.
    fn undone_since(history: &[LineDelta], base_version: u64) -> HashSet<u64> {
        let undone: HashSet<u64> = history
            .iter()
            .filter(|delta| delta.undo && delta.version > base_version)
            .map(|delta| delta.tx_id)
            .collect();
        undone
            .into_iter()
            .filter(|tx_id| {
                let mut deltas = history.iter().filter(|delta| delta.tx_id == *tx_id);
                deltas.clone().any(|delta| !delta.undo)
                    && deltas.all(|delta| delta.version > base_version)
            })
            .collect()
    }

    fn walk_deltas(
        &self,
        history: &[LineDelta],
        base_version: u64,
        start: usize,
        end: usize,
    ) -> Result<(usize, usize, isize), ConflictError> {
        let (mut cur_start, mut cur_end) = self.checked_isize_span(start, end)?;
        let mut total_shift: isize = 0;

        let undone = Self::undone_since(history, base_version);
        for delta in history {
            if delta.version <= base_version || undone.contains(&delta.tx_id) {
                continue;
            }
            let d_start = isize::try_from(delta.start).unwrap_or(isize::MAX);
            let old_len = isize::try_from(delta.old_len).unwrap_or(isize::MAX);
            let new_len = isize::try_from(delta.new_len).unwrap_or(isize::MAX);
            let shift = new_len.saturating_sub(old_len);
            let owner = Some((delta.tx_id, delta.actor.clone()));

            if delta.old_len == 0 {
                if d_start <= cur_start {
                    cur_start = cur_start.saturating_add(shift);
                    cur_end = cur_end.saturating_add(shift);
                    total_shift = total_shift.saturating_add(shift);
                } else if d_start <= cur_end {
                    let view_start = usize::try_from(cur_start.max(1)).unwrap_or(1);
                    let view_end = usize::try_from(cur_end.max(1)).unwrap_or(1);
                    return Err(self.conflict(
                        format!(
                            "concurrent insertion at line {d_start} overlaps {cur_start}..{cur_end}"
                        ),
                        owner,
                        view_start,
                        view_end,
                    ));
                }
            } else {
                let d_old_end = d_start.saturating_add(old_len).saturating_sub(1);
                if d_old_end < cur_start {
                    cur_start = cur_start.saturating_add(shift);
                    cur_end = cur_end.saturating_add(shift);
                    total_shift = total_shift.saturating_add(shift);
                } else if d_start <= cur_end {
                    let view_start = usize::try_from(cur_start.max(1)).unwrap_or(1);
                    let view_end = usize::try_from(cur_end.max(1)).unwrap_or(1);
                    return Err(self.conflict(
                        format!(
                            "overlapping edit at {d_start}..{d_old_end} conflicts with {cur_start}..{cur_end}"
                        ),
                        owner,
                        view_start,
                        view_end,
                    ));
                }
            }
        }

        let final_start = usize::try_from(cur_start.max(0)).unwrap_or(0);
        let final_end = usize::try_from(cur_end.max(0)).unwrap_or(0);
        Ok((final_start, final_end, total_shift))
    }

    /// Check whether an edit since `base_version` touched the 1-based
    /// inclusive `(start, end)` range given in `self.version` coordinates.
    /// An edit of `own` never conflicts: the actor knows its own edits.
    /// Such an edit only maps the range.
    pub fn check_others_since(
        &self,
        base_version: u64,
        start: usize,
        end: usize,
        own: &str,
    ) -> Result<(), ConflictError> {
        self.check_range_since(base_version, (start, end), own, false)
    }

    /// Like `check_others_since`, for a range that tx found in the current
    /// text, such as a block. When another actor deleted the last lines of
    /// that block, the range now ends above them, so a deletion right below
    /// the range counts as inside it.
    pub fn check_block_others_since(
        &self,
        base_version: u64,
        start: usize,
        end: usize,
        own: &str,
    ) -> Result<(), ConflictError> {
        self.check_range_since(base_version, (start, end), own, true)
    }

    fn check_range_since(
        &self,
        base_version: u64,
        (start, end): (usize, usize),
        own: &str,
        deleted_below_counts: bool,
    ) -> Result<(), ConflictError> {
        self.check_reached(base_version, start, end)?;
        let (mut cur_start, mut cur_end) = self.checked_isize_span(start, end)?;

        self.check_history_reaches(base_version, start, end)?;
        let undone = Self::undone_since(&self.history, base_version);
        for delta in self.history.iter().rev() {
            if delta.version <= base_version || undone.contains(&delta.tx_id) {
                continue;
            }
            let delta_start = isize::try_from(delta.start).unwrap_or(isize::MAX);
            let old_len = isize::try_from(delta.old_len).unwrap_or(isize::MAX);
            let new_len = isize::try_from(delta.new_len).unwrap_or(isize::MAX);
            let owner = Some((delta.tx_id, delta.actor.clone()));
            if delta.actor == own {
                let Some(before) =
                    span_before_own_edit((cur_start, cur_end), delta_start, old_len, new_len)
                else {
                    // The range holds only lines that the actor wrote.
                    return Ok(());
                };
                (cur_start, cur_end) = before;
                continue;
            }

            if delta.new_len == 0 {
                if delta_start <= cur_start {
                    cur_start = cur_start.saturating_add(old_len);
                    cur_end = cur_end.saturating_add(old_len);
                } else if delta_start <= cur_end.saturating_add(isize::from(deleted_below_counts)) {
                    return Err(self.conflict(
                        format!(
                            "concurrent deletion at line {delta_start} overlaps {cur_start}..{cur_end}"
                        ),
                        owner,
                        start,
                        end,
                    ));
                }
            } else {
                let delta_new_end = delta_start.saturating_add(new_len).saturating_sub(1);
                if delta_new_end < cur_start {
                    let back_shift = old_len.saturating_sub(new_len);
                    cur_start = cur_start.saturating_add(back_shift);
                    cur_end = cur_end.saturating_add(back_shift);
                } else if delta_start <= cur_end {
                    return Err(self.conflict(
                        format!(
                            "overlapping edit at {delta_start}..{delta_new_end} conflicts with {cur_start}..{cur_end}"
                        ),
                        owner,
                        start,
                        end,
                    ));
                }
            }
        }

        Ok(())
    }

    fn conflict(
        &self,
        reason: String,
        touched_by: Option<(u64, String)>,
        start: usize,
        end: usize,
    ) -> ConflictError {
        ConflictError {
            reason,
            touched_by,
            current_version: self.version,
            viewport: clip_long_lines(&self.conflict_viewport(start, end)),
        }
    }

    /// Format the viewport of a conflict on the 1-based inclusive span
    /// `(start, end)`. A span longer than `CONFLICT_SPAN_CAP` lines shows
    /// only its two boundaries with one elision line between them.
    fn conflict_viewport(&self, start: usize, end: usize) -> String {
        let line_count = self.lines.len();
        let span_start = start.clamp(1, line_count.max(1));
        let span_end = end.clamp(span_start, line_count.max(1));
        if line_count == 0 || span_end - span_start < CONFLICT_SPAN_CAP {
            return self.viewport(start, end, CONFLICT_CONTEXT);
        }
        let view_start = span_start.saturating_sub(CONFLICT_CONTEXT).max(1);
        let view_end = span_end.saturating_add(CONFLICT_CONTEXT).min(line_count);
        let head_end = span_start + CONFLICT_INNER_CONTEXT;
        let tail_start = span_end - CONFLICT_INNER_CONTEXT;
        let elided = tail_start - head_end - 1;
        let mut out = format!(
            "{}@v{}  {view_start}..{view_end} ({}/{line_count} lines)\n",
            self.rel_path.display(),
            self.version,
            view_end - view_start + 1 - elided,
        );
        for line_number in view_start..=head_end {
            out.push_str(&self.numbered_line(line_number).unwrap_or_default());
        }
        let _ = writeln!(out, "  ... ({elided} lines)");
        for line_number in tail_start..=view_end {
            out.push_str(&self.numbered_line(line_number).unwrap_or_default());
        }
        out
    }

    /// Format a compact 1-based line viewport with `pad` lines of context.
    pub fn viewport(&self, start: usize, end: usize, pad: usize) -> String {
        if self.lines.is_empty() {
            return format!(
                "{}@v{} (empty file)\n",
                self.rel_path.display(),
                self.version
            );
        }
        let view_start = start.saturating_sub(pad).clamp(1, self.lines.len());
        let view_end = end.saturating_add(pad).clamp(view_start, self.lines.len());
        let mut out = format!(
            "{}@v{}  {view_start}..{view_end} ({}/{} lines)\n",
            self.rel_path.display(),
            self.version,
            view_end - view_start + 1,
            self.lines.len()
        );
        for ln in view_start..=view_end {
            if let Some(numbered) = self.numbered_line(ln) {
                out.push_str(&numbered);
            }
        }
        out
    }

    /// Format one 1-based line with the viewport gutter, or `None` when the
    /// line does not exist.
    #[must_use]
    pub fn numbered_line(&self, line_1based: usize) -> Option<String> {
        let line = self.lines.get(line_1based.checked_sub(1)?)?;
        Some(format!("{line_1based}|{line}\n"))
    }

    /// Format the seam of a region of `new_len` lines that starts at
    /// `start_1based`: one context line on each side plus the first and last
    /// region lines. A longer region collapses to one elision line.
    #[must_use]
    pub fn boundary_view(&self, start_1based: usize, new_len: usize) -> String {
        let mut shown = Vec::new();
        if start_1based > 1 {
            shown.push(start_1based - 1);
        }
        if new_len > 0 {
            shown.push(start_1based);
        }
        if new_len > 1 {
            shown.push(start_1based + new_len - 1);
        }
        shown.push(start_1based + new_len);

        let mut out = String::new();
        for line_number in shown {
            if new_len > 2 && line_number == start_1based + new_len - 1 {
                let _ = writeln!(out, "  ... ({} lines)", new_len - 2);
            }
            if let Some(numbered) = self.numbered_line(line_number) {
                out.push_str(&numbered);
            }
        }
        out
    }

    /// Apply a splice replacing `old_len` lines from `start_1based` with `new_lines`,
    /// returning the removed lines without computing a diff.
    pub fn splice_lines(
        &mut self,
        start_1based: usize,
        old_len: usize,
        new_lines: Vec<String>,
        actor: &str,
        tx_id: u64,
    ) -> Vec<String> {
        let idx = start_1based.saturating_sub(1).min(self.lines.len());
        let end_idx = idx.saturating_add(old_len).min(self.lines.len());
        let actual_old_len = end_idx - idx;
        let old_slice = self.lines[idx..end_idx].to_vec();
        let new_len = new_lines.len();

        self.lines.splice(idx..end_idx, new_lines);
        self.version += 1;
        self.history.push(LineDelta {
            version: self.version,
            start: idx + 1,
            old_len: actual_old_len,
            new_len,
            actor: actor.to_string(),
            tx_id,
            undo: false,
        });

        old_slice
    }

    /// Undo tx `tx_id` by the splice of its inverse. Its delta is marked, so a
    /// rebase from a version before the edit passes through the pair unchanged.
    pub fn undo_splice(
        &mut self,
        start_1based: usize,
        old_len: usize,
        new_lines: Vec<String>,
        actor: &str,
        tx_id: u64,
    ) {
        self.splice_lines(start_1based, old_len, new_lines, actor, tx_id);
        if let Some(delta) = self.history.last_mut() {
            delta.undo = true;
        }
    }

    /// Apply a splice replacing `old_len` lines from `start_1based` with `new_lines`.
    pub fn apply_splice(
        &mut self,
        start_1based: usize,
        old_len: usize,
        new_lines: Vec<String>,
        actor: &str,
        tx_id: u64,
    ) -> Vec<String> {
        self.splice_lines(start_1based, old_len, new_lines, actor, tx_id)
    }

    pub fn diff_line_counts(&self, deadline: Option<Instant>) -> (u64, u64) {
        if *self.base_lines == self.lines {
            return (0, 0);
        }
        let old_refs = as_str_slices(&self.base_lines);
        let new_refs = as_str_slices(&self.lines);
        let mut added = 0u64;
        let mut removed = 0u64;
        for op in line_diff_ops(&old_refs, &new_refs, deadline) {
            for change in op.iter_changes(&old_refs, &new_refs) {
                match change.tag() {
                    similar::ChangeTag::Insert => added = added.saturating_add(1),
                    similar::ChangeTag::Delete => removed = removed.saturating_add(1),
                    similar::ChangeTag::Equal => {}
                }
            }
        }
        (added, removed)
    }

    pub fn full_unified_diff(&self, deadline: Option<Instant>) -> String {
        self.unified_diff_from(&self.base_lines, deadline)
    }

    /// Unified diff from `before` to the current lines of this buffer.
    pub fn unified_diff_from(&self, before: &[String], deadline: Option<Instant>) -> String {
        // git apply compares disk bytes, so line 1 carries the BOM on both sides.
        let (before, after) = if self.bom {
            (bom_first_line(before), bom_first_line(&self.lines))
        } else {
            (before.to_vec(), self.lines.clone())
        };
        unified_line_diff(
            &self.rel_path,
            &before,
            &after,
            self.trailing_newline,
            self.crlf,
            deadline,
        )
    }

    /// Return sorted 1-based line numbers in `self.lines` that were added or
    /// modified relative to `self.base_lines`.
    pub fn changed_line_numbers(&self, deadline: Option<Instant>) -> Vec<usize> {
        if *self.base_lines == self.lines {
            return Vec::new();
        }
        let old_refs = as_str_slices(&self.base_lines);
        let new_refs = as_str_slices(&self.lines);
        let mut changed = Vec::new();
        for op in line_diff_ops(&old_refs, &new_refs, deadline) {
            for change in op.iter_changes(&old_refs, &new_refs) {
                if change.tag() == similar::ChangeTag::Insert
                    && let Some(new_idx) = change.new_index()
                {
                    changed.push(new_idx + 1);
                }
            }
        }
        changed
    }
}

fn as_str_slices(lines: &[String]) -> Vec<&str> {
    let mut slices = Vec::with_capacity(lines.len());
    for line in lines {
        slices.push(line.as_str());
    }
    slices
}

/// Equal lines that a diff keeps on each side of a change.
const DIFF_CONTEXT: usize = 3;

/// Myers diff ops of two line lists, bounded by `DIFF_TIMEOUT`. `TextDiff`
/// gives the same ops, but it first hashes every line. Myers alone skips
/// the equal head and tail with direct compares, so a small edit in a
/// large file stays cheap.
fn line_diff_ops(
    before: &[&str],
    after: &[&str],
    deadline: Option<Instant>,
) -> Vec<similar::DiffOp> {
    similar::capture_diff_slices_deadline(similar::Algorithm::Myers, before, after, deadline)
}

/// Hunk range in unified diff form: `START,LEN`, or `START` when LEN is 1.
/// An empty range starts at the line before it.
fn hunk_range(start: usize, end: usize) -> String {
    match end - start {
        0 => format!("{start},0"),
        1 => format!("{}", start + 1),
        len => format!("{},{len}", start + 1),
    }
}

/// Unified diff of two line lists with three lines of context. Equal
/// lists give an empty string. The diff keeps the line endings and marks
/// a missing final newline, so git apply accepts it.
pub fn unified_line_diff(
    rel: &Path,
    before: &[String],
    after: &[String],
    trailing_newline: bool,
    crlf: bool,
    deadline: Option<Instant>,
) -> String {
    if before == after {
        return String::new();
    }
    let old_lines = lines_with_endings(before, trailing_newline, crlf);
    let new_lines = lines_with_endings(after, trailing_newline, crlf);
    let old_refs = as_str_slices(&old_lines);
    let new_refs = as_str_slices(&new_lines);
    let rel = rel.display();
    let mut out = format!("--- a/{rel}\n+++ b/{rel}\n");
    let ops = line_diff_ops(&old_refs, &new_refs, deadline);
    for group in similar::group_diff_ops(ops, DIFF_CONTEXT) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let old_range = hunk_range(first.old_range().start, last.old_range().end);
        let new_range = hunk_range(first.new_range().start, last.new_range().end);
        let _ = writeln!(out, "@@ -{old_range} +{new_range} @@");
        for op in &group {
            for change in op.iter_changes(&old_refs, &new_refs) {
                let _ = write!(out, "{}{}", change.tag(), change.value());
                if change.missing_newline() {
                    out.push_str("\n\\ No newline at end of file\n");
                }
            }
        }
    }
    out
}

/// Each line with its own ending, so the diff can show CRLF and a missing
/// final newline as git apply expects.
fn lines_with_endings(lines: &[String], trailing_newline: bool, crlf: bool) -> Vec<String> {
    let sep = if crlf { "\r\n" } else { "\n" };
    let mut out = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        if idx + 1 == lines.len() && !trailing_newline {
            out.push(line.clone());
        } else {
            out.push(format!("{line}{sep}"));
        }
    }
    out
}

/// Cut each line longer than `CONFLICT_LINE_CAP` characters and mark the
/// cut with "...". The cut falls on a character boundary.
fn clip_long_lines(text: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let Some((cut, _)) = body.char_indices().nth(CONFLICT_LINE_CAP) else {
            out.push_str(line);
            continue;
        };
        out.push_str(&body[..cut]);
        out.push_str("...");
        out.push_str(&line[body.len()..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_overlapping_rebase_shifts_cleanly() {
        let content = (1..=20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();

        buf.apply_splice(3, 0, vec!["x".into(), "y".into(), "z".into()], "a", 1);
        assert_eq!(buf.version, 2);

        let (new_start, new_end, shift) = buf.rebase_span(1, 10, 12).unwrap();
        assert_eq!((new_start, new_end, shift), (13, 15, 3));
        assert_eq!(buf.lines[new_start - 1], "line 10");
    }

    #[test]
    fn overlapping_edit_triggers_conflict() {
        let content = (1..=10)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();

        buf.apply_splice(4, 3, vec!["changed".into()], "agent-a", 1);

        let err = buf.rebase_span(1, 5, 8).unwrap_err();
        assert_eq!(err.touched_by, Some((1, "agent-a".into())));
    }

    /// Lines `item-001;` to `item-{count};`. No line contains another line.
    fn distinct_buffer(count: usize) -> Buffer {
        let mut content = String::new();
        for line_num in 1..=count {
            let _ = writeln!(content, "  item-{line_num:03};");
        }
        Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap()
    }

    #[test]
    fn conflict_viewport_caps_large_span_to_head_and_tail() {
        let buf = distinct_buffer(300);
        let err = buf.rebase_span(9, 51, 250).unwrap_err();
        let mut expected = String::from("a.txt@v1  47..254 (14/300 lines)\n");
        for line_num in 47..=53 {
            let _ = writeln!(expected, "{line_num}|  item-{line_num:03};");
        }
        expected.push_str("  ... (194 lines)\n");
        for line_num in 248..=254 {
            let _ = writeln!(expected, "{line_num}|  item-{line_num:03};");
        }
        assert_eq!(err.viewport, expected);
        assert_eq!(err.viewport.lines().count(), 16);
    }

    #[test]
    fn conflict_viewport_cap_respects_file_edges() {
        let buf = distinct_buffer(30);
        let err = buf.rebase_span(9, 1, 30).unwrap_err();
        assert_eq!(
            err.viewport,
            "a.txt@v1  1..30 (6/30 lines)\n1|  item-001;\n2|  item-002;\n3|  item-003;\n  \
             ... (24 lines)\n28|  item-028;\n29|  item-029;\n30|  item-030;\n"
        );
        let past_end = buf.rebase_span(9, 10, 500).unwrap_err();
        assert!(past_end.viewport.contains("  ... (15 lines)\n"));
        assert!(past_end.viewport.ends_with("30|  item-030;\n"));
    }

    #[test]
    fn conflict_viewport_keeps_small_span_whole() {
        let buf = distinct_buffer(300);
        for end in [60, 62] {
            let err = buf.rebase_span(9, 51, end).unwrap_err();
            assert_eq!(err.viewport, buf.viewport(51, end, 4));
            assert!(!err.viewport.contains("..."));
        }
        let capped = buf.rebase_span(9, 51, 63).unwrap_err();
        assert!(capped.viewport.contains("  ... (7 lines)\n"));
    }

    #[test]
    fn conflict_viewport_clips_very_long_lines() {
        for unit in ["x", "日"] {
            let long_line = unit.repeat(5000);
            let content = format!("short\n{long_line}\nend\n");
            let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();
            buf.apply_splice(3, 1, vec!["new".into()], "agent-a", 1);
            let err = buf.rebase_span(1, 2, 3).unwrap_err();
            for line in err.viewport.lines() {
                assert!(line.chars().count() <= 250, "line too long: {}", line.len());
            }
            assert!(err.viewport.contains("1|short\n"));
        }
    }

    #[test]
    fn prune_history_keeps_newest_committed_deltas_and_rejects_stale_versions() {
        let mut buf = distinct_buffer(10);
        for round in 0..300 {
            buf.apply_splice(1, 1, vec![format!("r{round}")], "agent-a", 1);
        }
        buf.base_version = buf.version;
        buf.apply_splice(2, 1, vec!["staged".into()], "agent-a", 2);
        buf.prune_history();
        assert_eq!(buf.history.len(), 257);
        assert_eq!(buf.history.last().map(|delta| delta.tx_id), Some(2));
        let err = buf.rebase_span(1, 3, 3).unwrap_err();
        assert!(err.reason.contains("pruned"), "{}", err.reason);
        assert!(buf.check_others_since(1, 3, 3, "observer").is_err());
        assert!(buf.rebase_span(buf.version - 257, 3, 3).is_ok());
    }

    #[test]
    fn version_free_span_accepts_lines_that_no_edit_moved() {
        let mut buf = distinct_buffer(10);
        assert_eq!(buf.version_free_span(3, 4), Some((3, 4)));
        buf.apply_splice(8, 1, vec!["below".into()], "agent-a", 1);
        buf.apply_splice(10, 0, vec!["tail".into()], "agent-b", 2);
        assert_eq!(buf.version_free_span(3, 4), Some((3, 4)));
    }

    #[test]
    fn version_free_span_refuses_lines_that_an_edit_moved_or_changed() {
        for (start, old_len, actor) in [(1, 0, "agent-a"), (1, 1, "agent-a"), (1, 0, "agent-b")] {
            let mut buf = distinct_buffer(10);
            buf.apply_splice(start, old_len, vec!["x".into(), "y".into()], actor, 1);
            assert_eq!(buf.version_free_span(3, 4), None, "edit at {start}");
        }
        let mut buf = distinct_buffer(10);
        buf.apply_splice(4, 1, vec!["inside".into()], "agent-a", 1);
        assert_eq!(buf.version_free_span(3, 4), None);
    }

    #[test]
    fn version_free_span_refuses_when_only_the_ends_agree() {
        let mut buf = distinct_buffer(10);
        buf.apply_splice(1, 0, vec!["x".into()], "agent-a", 1);
        buf.apply_splice(1, 1, Vec::new(), "agent-a", 2);
        assert_eq!(buf.rebase_span(1, 5, 6).unwrap().0, 5);
        assert_eq!(buf.rebase_span(buf.version, 5, 6).unwrap().0, 5);
        assert_eq!(buf.version_free_span(5, 6), None);
    }

    #[test]
    fn version_free_span_refuses_a_reloaded_or_pruned_buffer() {
        let mut reloaded = distinct_buffer(10);
        reloaded.version = 3;
        reloaded.base_version = 3;
        reloaded.history.clear();
        assert_eq!(reloaded.version_free_span(3, 4), None);

        let mut pruned = distinct_buffer(10);
        for round in 0..300 {
            pruned.apply_splice(1, 1, vec![format!("r{round}")], "agent-a", 1);
        }
        pruned.base_version = pruned.version;
        pruned.prune_history();
        assert_eq!(pruned.version_free_span(3, 3), None);
    }

    /// The body that `version_free_span` had before it took one pass.
    fn version_free_span_each_version(
        buf: &Buffer,
        start: usize,
        end: usize,
    ) -> Option<(usize, usize)> {
        let mut agreed = None;
        for version in 1..=buf.version {
            let (cur_start, cur_end, _) = buf.rebase_span(version, start, end).ok()?;
            if *agreed.get_or_insert((cur_start, cur_end)) != (cur_start, cur_end) {
                return None;
            }
        }
        agreed
    }

    fn random_below(seed: &mut u64, bound: usize) -> usize {
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(*seed >> 33).unwrap() % bound
    }

    #[test]
    fn version_free_span_matches_a_rebase_from_each_version() {
        let mut seed = 7;
        let (mut accepted, mut refused) = (0, 0);
        for round in 0..400 {
            let mut buf = distinct_buffer(12);
            let mut undoable = Vec::new();
            for tx_id in 1..=u64::try_from(random_below(&mut seed, 7) + 1).unwrap() {
                let start = random_below(&mut seed, buf.lines.len() + 1) + 1;
                let old_len = random_below(&mut seed, 3);
                let new_lines = vec!["new".to_string(); random_below(&mut seed, 3)];
                let actor = if random_below(&mut seed, 2) == 0 {
                    "agent-a"
                } else {
                    "agent-b"
                };
                let new_len = new_lines.len();
                let removed = buf.apply_splice(start, old_len, new_lines, actor, tx_id);
                undoable.push((tx_id, start, new_len, removed, actor));
                if random_below(&mut seed, 3) == 0 {
                    let (tx_id, start, new_len, removed, actor) = undoable.pop().unwrap();
                    buf.undo_splice(start, new_len, removed, actor, tx_id);
                }
            }
            if round % 5 == 0 {
                let dropped = random_below(&mut seed, buf.history.len() + 1);
                buf.history.drain(..dropped);
            }
            for start in 1..=buf.lines.len() {
                for end in start..=buf.lines.len().min(start + 3) {
                    let expected = version_free_span_each_version(&buf, start, end);
                    assert_eq!(
                        buf.version_free_span(start, end),
                        expected,
                        "round {round} span {start}..{end}"
                    );
                    if expected.is_some() {
                        accepted += 1;
                    } else {
                        refused += 1;
                    }
                }
            }
        }
        assert!(
            accepted > 0 && refused > 0,
            "{accepted} accepted, {refused} refused"
        );
    }

    #[test]
    fn crlf_line_endings_preserved_after_edit() {
        let mut buf =
            Buffer::from_bytes(PathBuf::from("win.txt"), b"one\r\ntwo\r\nthree\r\n").unwrap();
        assert!(buf.crlf);
        buf.apply_splice(2, 1, vec!["TWO".into()], "agent-domain", 1);
        assert_eq!(buf.to_bytes(), b"one\r\nTWO\r\nthree\r\n");
    }

    #[test]
    fn from_bytes_rejects_mixed_line_endings() {
        for bytes in [&b"a\r\nb\nc\n"[..], b"a\nb\r\nc\n"] {
            let err = Buffer::from_bytes(PathBuf::from("m.txt"), bytes).unwrap_err();
            assert!(err.contains("mixed line endings"), "{err}");
        }
        for bytes in [&b"a\nb\n"[..], b"a\r\nb\r\n", b"a\r\nb", b""] {
            assert!(Buffer::from_bytes(PathBuf::from("m.txt"), bytes).is_ok());
        }
    }

    #[test]
    fn apply_splice_clamps_out_of_bounds() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"one\ntwo\n").unwrap();
        let old_zero = buf.apply_splice(0, 1, vec!["zero".into()], "agent", 1);
        assert_eq!(old_zero, vec!["one".to_string()]);

        let old_past = buf.apply_splice(99, 50, vec!["tail".into()], "agent", 2);
        assert_eq!(old_past, Vec::<String>::new());
        assert_eq!(buf.lines, vec!["zero", "two", "tail"]);

        let old_over = buf.apply_splice(2, 100, vec!["end".into()], "agent", 3);
        assert_eq!(old_over, vec!["two", "tail"]);
        assert_eq!(buf.lines, vec!["zero", "end"]);
    }

    #[test]
    fn splice_lines_matches_apply_splice() {
        let cases: &[(&[u8], usize, usize, &[&str])] = &[
            (b"one\ntwo\nthree\n", 2, 1, &["TWO", "TWO_B"]),
            (b"one\ntwo\n", 0, 1, &["zero"]),
            (b"one\ntwo\n", 99, 50, &["tail"]),
            (b"one\ntwo\ntail\n", 2, 100, &["end"]),
            (b"", 1, 0, &["first"]),
            (b"one\ntwo\n", 1, 0, &[]),
            (b"one\ntwo\n", 1, 2, &[]),
        ];

        for (case_idx, (bytes, start, old_len, replacement)) in cases.iter().enumerate() {
            let mut spliced = Buffer::from_bytes(PathBuf::from("a.txt"), bytes).unwrap();
            let mut applied = Buffer::from_bytes(PathBuf::from("a.txt"), bytes).unwrap();
            let new_lines: Vec<String> =
                replacement.iter().map(|line| (*line).to_string()).collect();
            let tx_id = u64::try_from(case_idx + 1).unwrap();

            let removed_spliced =
                spliced.splice_lines(*start, *old_len, new_lines.clone(), "agent", tx_id);
            let removed_applied = applied.apply_splice(*start, *old_len, new_lines, "agent", tx_id);

            assert_eq!(removed_spliced, removed_applied);
            assert_eq!(spliced.lines, applied.lines);
            assert_eq!(spliced.version, applied.version);
            assert_eq!(spliced.history.len(), applied.history.len());
            for (left, right) in spliced.history.iter().zip(&applied.history) {
                assert_eq!(left.version, right.version);
                assert_eq!(left.start, right.start);
                assert_eq!(left.old_len, right.old_len);
                assert_eq!(left.new_len, right.new_len);
                assert_eq!(left.actor, right.actor);
                assert_eq!(left.tx_id, right.tx_id);
            }
        }
    }

    #[test]
    fn viewport_clamps_out_of_bounds_and_inverted_ranges() {
        let content = "line 1\nline 2\nline 3\nline 4\nline 5\n";
        let buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();

        let past_end = buf.viewport(50, 60, 2);
        assert!(past_end.starts_with("a.txt@v1  5..5 (1/5 lines)\n"));
        assert!(past_end.contains("line 5"));

        let inverted = buf.viewport(4, 2, 0);
        assert!(inverted.starts_with("a.txt@v1  4..4 (1/5 lines)\n"));
        assert!(inverted.contains("line 4"));

        let saturating = buf.viewport(10, usize::MAX, 4);
        assert!(saturating.starts_with("a.txt@v1  5..5 (1/5 lines)\n"));
    }

    #[test]
    fn viewport_gutter_has_no_padding_and_keeps_indentation() {
        let mut content = String::new();
        for line_num in 1..=120 {
            let _ = writeln!(content, "    item {line_num}");
        }
        let buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();

        assert_eq!(
            buf.viewport(9, 10, 0),
            "a.txt@v1  9..10 (2/120 lines)\n9|    item 9\n10|    item 10\n"
        );
        assert_eq!(
            buf.viewport(99, 100, 0),
            "a.txt@v1  99..100 (2/120 lines)\n99|    item 99\n100|    item 100\n"
        );
    }

    #[test]
    fn viewport_gutter_drops_old_padded_format() {
        let buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"one\n\ttwo\n").unwrap();
        let view = buf.viewport(1, 2, 0);
        assert!(!view.contains("| "));
        assert!(!view.contains(" 1|"));
        assert_eq!(view, "a.txt@v1  1..2 (2/2 lines)\n1|one\n2|\ttwo\n");
    }
    #[test]
    fn numbered_line_rejects_lines_outside_the_buffer() {
        let buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"one\ntwo\n").unwrap();
        assert_eq!(buf.numbered_line(2).as_deref(), Some("2|two\n"));
        assert_eq!(buf.numbered_line(0), None);
        assert_eq!(buf.numbered_line(3), None);
    }

    #[test]
    fn boundary_view_shows_seam_and_elides_long_regions() {
        let content = "l1\nl2\nl3\nl4\nl5\nl6\nl7\n";
        let buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();

        assert_eq!(
            buf.boundary_view(2, 5),
            "1|l1\n2|l2\n  ... (3 lines)\n6|l6\n7|l7\n"
        );
        assert_eq!(buf.boundary_view(3, 2), "2|l2\n3|l3\n4|l4\n5|l5\n");
        assert_eq!(buf.boundary_view(3, 1), "2|l2\n3|l3\n4|l4\n");
        assert_eq!(buf.boundary_view(4, 0), "3|l3\n4|l4\n");
    }

    #[test]
    fn boundary_view_omits_context_past_file_edges() {
        let buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"l1\nl2\nl3\n").unwrap();

        assert_eq!(buf.boundary_view(1, 1), "1|l1\n2|l2\n");
        assert_eq!(buf.boundary_view(3, 1), "2|l2\n3|l3\n");
        assert_eq!(buf.boundary_view(1, 3), "1|l1\n  ... (1 lines)\n3|l3\n");
        assert_eq!(buf.boundary_view(1, 0), "1|l1\n");
        assert_eq!(buf.boundary_view(4, 0), "3|l3\n");

        let empty = Buffer::from_bytes(PathBuf::from("e.txt"), b"").unwrap();
        assert_eq!(empty.boundary_view(1, 0), "");
    }

    #[test]
    fn check_others_since_refuses_a_version_that_the_buffer_has_not_reached() {
        let mut buf = ten_lines();
        buf.apply_splice(2, 1, vec!["x".into()], "bob", 1);
        let err = buf.check_others_since(9, 5, 5, "alice").unwrap_err();
        let want = format!(
            "requested version v9 is newer than current v{}",
            buf.version
        );
        assert_eq!(err.reason, want);
    }

    #[test]
    fn check_others_since_allows_non_overlapping_edits() {
        let content = (1..=20)
            .map(|line_num| format!("line {line_num}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();

        // Insert 3 lines before block 10..=14 (shifts block to 13..=17).
        buf.apply_splice(2, 0, vec!["x".into(), "y".into(), "z".into()], "agent-a", 1);
        // Delete 1 line before block (shifts block to 12..=16).
        buf.apply_splice(1, 1, Vec::new(), "agent-a", 2);
        // Replace lines after block.
        buf.apply_splice(19, 2, vec!["tail".into()], "agent-b", 3);

        assert!(buf.check_others_since(1, 12, 16, "observer").is_ok());
    }

    #[test]
    fn check_others_since_detects_edit_and_deletion_inside_block() {
        let content = (1..=10)
            .map(|line_num| format!("line {line_num}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";

        let mut buf_edit = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();
        buf_edit.apply_splice(5, 1, vec!["edited".into()], "agent-a", 10);
        let err = buf_edit
            .check_others_since(1, 4, 8, "observer")
            .unwrap_err();
        assert_eq!(err.touched_by, Some((10, "agent-a".into())));

        let mut buf_del = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();
        buf_del.apply_splice(6, 2, Vec::new(), "agent-b", 11);
        let err = buf_del.check_others_since(1, 4, 7, "observer").unwrap_err();
        assert_eq!(err.touched_by, Some((11, "agent-b".into())));
    }

    fn ten_lines() -> Buffer {
        let lines: Vec<String> = (1..=10).map(|n| format!("line {n}")).collect();
        let content = lines.join("\n") + "\n";
        Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap()
    }

    #[test]
    fn check_others_since_skips_own_edits_and_maps_across_them() {
        let mut buf = ten_lines();
        buf.apply_splice(2, 0, vec!["a".into(), "b".into()], "alice", 1);
        buf.apply_splice(7, 1, vec!["A".into()], "alice", 2);
        assert!(buf.check_others_since(1, 6, 9, "alice").is_ok());
        // An edit of bob below the range does not conflict; one inside does.
        buf.apply_splice(12, 1, vec!["far".into()], "bob", 3);
        assert!(buf.check_others_since(1, 6, 9, "alice").is_ok());
        buf.apply_splice(8, 1, vec!["B".into()], "bob", 4);
        let err = buf.check_others_since(1, 6, 9, "alice").unwrap_err();
        assert_eq!(err.touched_by, Some((4, "bob".into())));
        // A range of only lines that alice inserted has no older edit.
        assert!(buf.check_others_since(1, 2, 3, "alice").is_ok());
    }

    #[test]
    fn check_others_since_finds_an_older_edit_under_an_own_edit() {
        let mut buf = ten_lines();
        buf.apply_splice(5, 1, vec!["B".into()], "bob", 1);
        buf.apply_splice(2, 0, vec!["a".into()], "alice", 2);
        let err = buf.check_others_since(1, 6, 6, "alice").unwrap_err();
        assert_eq!(err.touched_by, Some((1, "bob".into())));
        // A replace by alice over the line of bob still names bob.
        buf.apply_splice(6, 1, vec!["X".into(), "Y".into()], "alice", 3);
        let err = buf.check_others_since(1, 6, 7, "alice").unwrap_err();
        assert_eq!(err.touched_by, Some((1, "bob".into())));
        // Read after bob: nothing to report.
        assert!(buf.check_others_since(2, 6, 7, "alice").is_ok());
    }

    #[test]
    fn check_others_since_detects_overlap_after_multiple_prior_edits() {
        let content = (1..=20)
            .map(|line_num| format!("line {line_num}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();

        // Edit inside block 10..=15 -> block becomes 10..=16.
        buf.apply_splice(12, 1, vec!["new1".into(), "new2".into()], "agent-inner", 20);
        // Insert 3 lines before block -> block shifts to 13..=19.
        buf.apply_splice(
            2,
            0,
            vec!["a".into(), "b".into(), "c".into()],
            "agent-before",
            21,
        );
        // Delete 1 line before block -> block shifts to 12..=18.
        buf.apply_splice(1, 1, Vec::new(), "agent-before", 22);

        let err = buf.check_others_since(1, 12, 18, "observer").unwrap_err();
        assert_eq!(err.touched_by, Some((20, "agent-inner".into())));
    }

    #[test]
    fn rebase_span_extreme_coordinates_do_not_overflow() {
        let mut buf = distinct_buffer(10);
        buf.apply_splice(1, 0, vec!["inserted".into()], "agent-a", 1);

        let err = buf.rebase_span(1, usize::MAX, usize::MAX).unwrap_err();
        assert_eq!(err.current_version, 2);

        let max_isize = usize::try_from(isize::MAX).unwrap();
        let err_max = buf.rebase_span(1, max_isize, max_isize).unwrap_err();
        assert_eq!(err_max.current_version, 2);
    }

    #[test]
    fn an_undone_edit_does_not_conflict_with_a_span_from_before_it() {
        let mut buf = distinct_buffer(10);
        let removed = buf.splice_lines(4, 2, vec!["changed".into()], "agent-a", 1);
        buf.undo_splice(4, 1, removed, "agent-a", 1);
        assert_eq!(buf.version, 3);

        // Both checks pass the edit and its undo by: the lines are as they were at v1.
        assert_eq!(buf.rebase_span(1, 4, 5).unwrap(), (4, 5, 0));
        buf.check_others_since(1, 4, 5, "agent-b").unwrap();
        // A version between the edit and the undo still sees the undo.
        assert!(buf.rebase_span(2, 4, 4).is_err());
    }

    #[test]
    fn check_others_since_extreme_coordinates_do_not_overflow() {
        let mut buf = distinct_buffer(10);
        buf.apply_splice(1, 1, Vec::new(), "agent-a", 1);

        let err = buf
            .check_others_since(1, usize::MAX, usize::MAX, "observer")
            .unwrap_err();
        assert_eq!(err.current_version, 2);

        let max_isize = usize::try_from(isize::MAX).unwrap();
        assert!(
            buf.check_others_since(1, max_isize, max_isize, "observer")
                .is_ok()
        );
    }

    #[test]
    fn direct_myers_diffs_match_text_diff() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % u64::try_from(bound).unwrap()).unwrap()
        };
        for case in 0..500 {
            let (trailing_newline, crlf) = (case % 3 != 0, case % 5 == 0);
            let mut before = Vec::new();
            for _ in 0..next(240) {
                before.push(format!("l{}", next(6)));
            }
            let mut after = before.clone();
            for _ in 0..=next(4) {
                let at = next(after.len() + 1);
                match next(3) {
                    0 => after.insert(at, format!("new{}", next(6))),
                    1 if at < after.len() => drop(after.remove(at)),
                    _ if at < after.len() => after[at] = format!("l{}", next(6)),
                    _ => after.push("tail".into()),
                }
            }
            let old_ended = lines_with_endings(&before, trailing_newline, crlf);
            let new_ended = lines_with_endings(&after, trailing_newline, crlf);
            let expected = similar::TextDiff::configure()
                .newline_terminated(true)
                .diff_slices(&as_str_slices(&old_ended), &as_str_slices(&new_ended))
                .unified_diff()
                .context_radius(3)
                .header("a/f", "b/f")
                .to_string();
            let path = Path::new("f");
            let actual = unified_line_diff(path, &before, &after, trailing_newline, crlf, None);
            assert_eq!(
                actual,
                if before == after {
                    String::new()
                } else {
                    expected
                }
            );

            let (counts, changed) = reference_changes(&before, &after);
            let mut buf = Buffer::from_bytes(PathBuf::from("f"), b"").unwrap();
            buf.base_lines = Arc::new(before.clone());
            buf.lines = after.clone();
            assert_eq!(buf.diff_line_counts(diff_deadline()), counts);
            assert_eq!(buf.changed_line_numbers(diff_deadline()), changed);
        }
    }

    /// Added and removed line counts, and the 1-based new-side numbers of the
    /// added lines, from the plain `similar` text diff.
    fn reference_changes(before: &[String], after: &[String]) -> ((u64, u64), Vec<usize>) {
        let old_refs = as_str_slices(before);
        let new_refs = as_str_slices(after);
        let mut counts = (0, 0);
        let mut changed = Vec::new();
        for change in similar::TextDiff::configure()
            .diff_slices(&old_refs, &new_refs)
            .iter_all_changes()
        {
            match change.tag() {
                similar::ChangeTag::Insert => counts.0 += 1,
                similar::ChangeTag::Delete => counts.1 += 1,
                similar::ChangeTag::Equal => {}
            }
            if change.tag() == similar::ChangeTag::Insert {
                changed.push(change.new_index().unwrap() + 1);
            }
        }
        (counts, changed)
    }

    #[test]
    fn changed_line_numbers_reports_inserted_and_modified_lines() {
        let content = "one\ntwo\nthree\nfour\n";
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();
        assert_eq!(
            buf.changed_line_numbers(diff_deadline()),
            Vec::<usize>::new()
        );

        buf.apply_splice(2, 1, vec!["TWO".into(), "two_b".into()], "alice", 1);
        assert_eq!(buf.changed_line_numbers(diff_deadline()), vec![2, 3]);

        buf.apply_splice(5, 1, Vec::new(), "alice", 2);
        assert_eq!(buf.changed_line_numbers(diff_deadline()), vec![2, 3]);
    }

    #[test]
    fn full_unified_diff_terminates_each_logical_line_once() {
        let expected = concat!(
            "--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n",
            " first\n \n-last\n+LAST\n"
        );
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"first\n\nlast\n").unwrap();
        assert_eq!(buf.full_unified_diff(diff_deadline()), "");
        buf.apply_splice(3, 1, vec!["LAST".into()], "alice", 1);
        assert_eq!(buf.full_unified_diff(diff_deadline()), expected);
    }

    #[test]
    fn full_unified_diff_keeps_crlf_endings() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"x\r\ny\r\n").unwrap();
        buf.apply_splice(2, 1, vec!["Y".into()], "alice", 1);
        let expected = "--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n x\r\n-y\r\n+Y\r\n";
        assert_eq!(buf.full_unified_diff(diff_deadline()), expected);
    }

    #[test]
    fn full_unified_diff_marks_missing_final_newline_on_both_sides() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"a\nb").unwrap();
        buf.apply_splice(2, 1, vec!["B".into()], "alice", 1);
        let expected = concat!(
            "--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n a\n",
            "-b\n\\ No newline at end of file\n",
            "+B\n\\ No newline at end of file\n"
        );
        assert_eq!(buf.full_unified_diff(diff_deadline()), expected);
    }

    #[test]
    fn diff_no_trailing_newline_append_rewrites_previous_line_with_newline() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"a\nb").unwrap();
        assert!(!buf.trailing_newline);
        buf.apply_splice(3, 0, vec!["c".into()], "alice", 1);

        assert_eq!(buf.changed_line_numbers(diff_deadline()), vec![3]);
        assert_eq!(buf.diff_line_counts(diff_deadline()), (1, 0));
        let diff = buf.full_unified_diff(diff_deadline());
        assert!(diff.contains("+c\n"), "diff was:\n{diff}");
        assert!(
            diff.contains("-b\n\\ No newline at end of file\n+b\n+c\n"),
            "diff was:\n{diff}"
        );
    }

    #[test]
    fn diff_no_trailing_newline_delete_last_line_rewrites_previous_line() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"a\nb").unwrap();
        buf.apply_splice(2, 1, Vec::new(), "alice", 1);

        assert_eq!(
            buf.changed_line_numbers(diff_deadline()),
            Vec::<usize>::new()
        );
        assert_eq!(buf.diff_line_counts(diff_deadline()), (0, 1));
        let diff = buf.full_unified_diff(diff_deadline());
        assert!(diff.contains("-b\n"), "diff was:\n{diff}");
        assert!(diff.contains("-a\n"), "diff was:\n{diff}");
    }

    #[test]
    fn diff_no_trailing_newline_replace_last_line_with_empty_does_not_collapse() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"a\nb").unwrap();
        buf.apply_splice(2, 1, vec![String::new()], "alice", 1);

        assert_eq!(buf.changed_line_numbers(diff_deadline()), vec![2]);
        assert_eq!(buf.diff_line_counts(diff_deadline()), (1, 1));
        let diff = buf.full_unified_diff(diff_deadline());
        assert!(diff.contains("-b\n"), "diff was:\n{diff}");
        assert!(diff.contains("+\n"), "diff was:\n{diff}");
    }

    #[test]
    fn diff_empty_file_edited_to_blank_line_is_non_empty() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"").unwrap();
        buf.apply_splice(1, 0, vec!["a".into()], "alice", 1);
        buf.apply_splice(1, 1, vec![String::new()], "alice", 2);

        assert!(buf.is_dirty());
        assert_eq!(buf.changed_line_numbers(diff_deadline()), vec![1]);
        assert_eq!(buf.diff_line_counts(diff_deadline()), (1, 0));
        let diff = buf.full_unified_diff(diff_deadline());
        assert_ne!(diff, "");
        assert!(diff.contains("+\n"), "diff was:\n{diff}");
    }

    #[test]
    fn diff_bare_carriage_return_inside_line_stays_single_line() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"alpha\nbeta\n").unwrap();
        buf.apply_splice(2, 1, vec!["be\rta".into()], "alice", 1);

        assert_eq!(buf.changed_line_numbers(diff_deadline()), vec![2]);
        assert_eq!(buf.diff_line_counts(diff_deadline()), (1, 1));
        let diff = buf.full_unified_diff(diff_deadline());
        assert!(diff.contains("-beta\n+be\rta\n"), "diff was:\n{diff}");
        assert!(!diff.contains("-beta\n\n"), "diff was:\n{diff}");
    }

    #[test]
    fn lone_trailing_carriage_return_round_trips() {
        let lf_file = Buffer::from_bytes(PathBuf::from("a.txt"), b"a\nb\r").unwrap();
        assert_eq!(lf_file.lines, vec!["a", "b\r"]);
        assert_eq!(lf_file.to_bytes(), b"a\nb\r");
        let single = Buffer::from_bytes(PathBuf::from("a.txt"), b"x\r").unwrap();
        assert_eq!(single.to_bytes(), b"x\r");
        let crlf_file = Buffer::from_bytes(PathBuf::from("a.txt"), b"a\r\nb\r").unwrap();
        assert_eq!(crlf_file.to_bytes(), b"a\r\nb\r");
    }

    const BOM_FILE: &[u8] = b"\xEF\xBB\xBF# header\none\n";

    #[test]
    fn bom_stays_at_byte_zero_after_insert_before_line_one() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.py"), BOM_FILE).unwrap();
        buf.apply_splice(1, 0, vec!["new".into()], "alice", 1);
        assert_eq!(buf.to_bytes(), b"\xEF\xBB\xBFnew\n# header\none\n");
    }

    #[test]
    fn bom_stays_at_byte_zero_after_replacing_line_one() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.py"), BOM_FILE).unwrap();
        buf.apply_splice(1, 1, vec!["# top".into()], "alice", 1);
        assert_eq!(buf.to_bytes(), b"\xEF\xBB\xBF# top\none\n");
    }

    #[test]
    fn bom_is_not_part_of_line_one_text() {
        let buf = Buffer::from_bytes(PathBuf::from("a.py"), BOM_FILE).unwrap();
        assert_eq!(buf.lines, vec!["# header", "one"]);
    }

    #[test]
    fn bom_round_trips_unchanged_and_bom_only() {
        let buf = Buffer::from_bytes(PathBuf::from("a.py"), BOM_FILE).unwrap();
        assert_eq!(buf.to_bytes(), BOM_FILE);
        let bare = Buffer::from_bytes(PathBuf::from("a.py"), b"\xEF\xBB\xBF").unwrap();
        assert_eq!(bare.to_bytes(), b"");
    }

    #[test]
    fn deleting_every_line_of_a_bom_file_writes_an_empty_file() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.py"), BOM_FILE).unwrap();
        buf.apply_splice(1, 2, vec![], "alice", 1);
        assert_eq!(buf.to_bytes(), b"");
    }

    #[test]
    fn full_unified_diff_keeps_bom_on_line_one_for_git_apply() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.py"), BOM_FILE).unwrap();
        buf.apply_splice(2, 1, vec!["ONE".into()], "alice", 1);
        let expected = "--- a/a.py\n+++ b/a.py\n@@ -1,2 +1,2 @@\n \u{FEFF}# header\n-one\n+ONE\n";
        assert_eq!(buf.full_unified_diff(diff_deadline()), expected);
        buf.apply_splice(1, 1, vec!["# top".into()], "alice", 2);
        let diff = buf.full_unified_diff(diff_deadline());
        assert!(diff.contains("-\u{FEFF}# header\n"), "diff was:\n{diff}");
        assert!(diff.contains("+\u{FEFF}# top\n"), "diff was:\n{diff}");
    }

    #[test]
    fn unified_diff_of_unrelated_large_files_is_bounded_and_still_applies() {
        let before: Vec<String> = (0..20_000).map(|n| format!("old {n}")).collect();
        let after: Vec<String> = (0..20_000).map(|n| format!("new {n}")).collect();
        let started = std::time::Instant::now();
        let diff = unified_line_diff(
            Path::new("a.txt"),
            &before,
            &after,
            true,
            false,
            diff_deadline(),
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "diff took {elapsed:?}"
        );

        let mut old_side = Vec::new();
        let mut new_side = Vec::new();
        for line in diff.lines().skip(2) {
            if line.starts_with("@@") {
                continue;
            }
            let (sign, text) = line.split_at(1);
            if sign != "+" {
                old_side.push(text);
            }
            if sign != "-" {
                new_side.push(text);
            }
        }
        assert_eq!(old_side, before);
        assert_eq!(new_side, after);
    }

    fn unrelated_lines() -> (Vec<String>, Vec<String>) {
        let before = (0..20_000).map(|n| format!("old {n}")).collect();
        let after = (0..20_000).map(|n| format!("new {n}")).collect();
        (before, after)
    }

    #[test]
    fn expired_deadline_makes_a_diff_return_the_fallback_at_once() {
        let (before, after) = unrelated_lines();
        let started = Instant::now();
        let diff = unified_line_diff(
            Path::new("a.txt"),
            &before,
            &after,
            true,
            false,
            Some(Instant::now()),
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(100),
            "diff took {elapsed:?}"
        );
        assert!(diff.contains("-old 0\n"), "diff was:\n{diff}");
        assert!(diff.contains("+new 19999\n"), "diff was:\n{diff}");
    }

    #[test]
    fn many_files_share_one_diff_deadline() {
        let (before, after) = unrelated_lines();
        let deadline = diff_deadline();
        let started = Instant::now();
        for _ in 0..8 {
            unified_line_diff(Path::new("a.txt"), &before, &after, true, false, deadline);
        }
        let elapsed = started.elapsed();
        // Eight separate limits of 200 ms would take at least 1.6 s.
        assert!(
            elapsed < Duration::from_millis(800),
            "diffs took {elapsed:?}"
        );
    }

    #[test]
    fn base_version_defaults_to_one_on_new_and_legacy_deserialization() {
        let buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"hello\n").unwrap();
        assert_eq!(buf.base_version, 1);

        let mut value = serde_json::to_value(&buf).unwrap();
        value.as_object_mut().unwrap().remove("base_version");
        let deserialized: Buffer = serde_json::from_value(value).unwrap();
        assert_eq!(deserialized.base_version, 1);
    }
}
