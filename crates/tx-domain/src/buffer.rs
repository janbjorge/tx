use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use similar::TextDiff;
use std::fmt::Write as _;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineDelta {
    pub version: u64,
    /// 1-based start line of the replaced, inserted, or deleted region.
    pub start: usize,
    pub old_len: usize,
    pub new_len: usize,
    pub actor: String,
    pub tx_id: u64,
}

#[derive(Debug, Clone)]
pub struct ConflictError {
    pub reason: String,
    pub touched_by: Option<(u64, String)>,
    pub current_version: u64,
    pub viewport: String,
}

#[derive(Debug, Clone)]
pub struct Buffer {
    pub rel_path: PathBuf,
    pub base_lines: Vec<String>,
    pub lines: Vec<String>,
    pub trailing_newline: bool,
    pub crlf: bool,
    pub disk_hash: String,
    pub version: u64,
    pub history: Vec<LineDelta>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub fn split_lines(content: &str) -> (Vec<String>, bool, bool) {
    if content.is_empty() {
        return (Vec::new(), false, false);
    }
    let crlf = content.contains("\r\n");
    let trailing_newline = content.ends_with('\n');
    let lines = content
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
        .collect();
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
        let (lines, trailing_newline, crlf) = split_lines(text);
        Ok(Self {
            rel_path,
            base_lines: lines.clone(),
            lines,
            trailing_newline,
            crlf,
            disk_hash: sha256_hex(bytes),
            version: 1,
            history: Vec::new(),
        })
    }

    pub fn is_dirty(&self) -> bool {
        self.lines != self.base_lines
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        join_lines(&self.lines, self.trailing_newline, self.crlf).into_bytes()
    }

    pub fn byte_len(&self) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let sep_len = if self.crlf { 2 } else { 1 };
        let content_len: usize = self.lines.iter().map(String::len).sum();
        let newline_count = self.lines.len().saturating_sub(1) + usize::from(self.trailing_newline);
        content_len + newline_count * sep_len
    }

    /// Rebase a 1-based inclusive `(start, end)` span from `base_version` to `self.version`.
    pub fn rebase_span(
        &self,
        base_version: u64,
        start: usize,
        end: usize,
    ) -> Result<(usize, usize, isize), ConflictError> {
        if base_version > self.version {
            return Err(self.conflict(
                format!(
                    "requested version v{base_version} is newer than current v{}",
                    self.version
                ),
                None,
                start,
                end,
            ));
        }
        if start == 0 || end < start {
            return Err(self.conflict(
                format!("invalid line range {start}..{end}"),
                None,
                start.max(1),
                end.max(1),
            ));
        }

        let (cur_start, cur_end, total_shift) = self.walk_deltas(base_version, start, end)?;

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

    fn walk_deltas(
        &self,
        base_version: u64,
        start: usize,
        end: usize,
    ) -> Result<(usize, usize, isize), ConflictError> {
        let mut cur_start = isize::try_from(start).unwrap_or(isize::MAX);
        let mut cur_end = isize::try_from(end).unwrap_or(isize::MAX);
        let mut total_shift: isize = 0;

        for delta in &self.history {
            if delta.version <= base_version {
                continue;
            }
            let d_start = isize::try_from(delta.start).unwrap_or(isize::MAX);
            let old_len = isize::try_from(delta.old_len).unwrap_or(isize::MAX);
            let new_len = isize::try_from(delta.new_len).unwrap_or(isize::MAX);
            let shift = new_len - old_len;
            let owner = Some((delta.tx_id, delta.actor.clone()));

            if delta.old_len == 0 {
                if d_start <= cur_start {
                    cur_start += shift;
                    cur_end += shift;
                    total_shift += shift;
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
                let d_old_end = d_start + old_len - 1;
                if d_old_end < cur_start {
                    cur_start += shift;
                    cur_end += shift;
                    total_shift += shift;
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

    /// Check whether any edit since `base_version` touched the 1-based inclusive
    /// `(start, end)` range given in `self.version` coordinates.
    pub fn check_overlap_since(
        &self,
        base_version: u64,
        start: usize,
        end: usize,
    ) -> Result<(), ConflictError> {
        let mut cur_start = isize::try_from(start).unwrap_or(isize::MAX);
        let mut cur_end = isize::try_from(end).unwrap_or(isize::MAX);

        for delta in self.history.iter().rev() {
            if delta.version <= base_version {
                continue;
            }
            let delta_start = isize::try_from(delta.start).unwrap_or(isize::MAX);
            let old_len = isize::try_from(delta.old_len).unwrap_or(isize::MAX);
            let new_len = isize::try_from(delta.new_len).unwrap_or(isize::MAX);
            let owner = Some((delta.tx_id, delta.actor.clone()));

            if delta.new_len == 0 {
                if delta_start <= cur_start {
                    cur_start += old_len;
                    cur_end += old_len;
                } else if delta_start <= cur_end {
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
                let delta_new_end = delta_start + new_len - 1;
                if delta_new_end < cur_start {
                    let back_shift = old_len - new_len;
                    cur_start += back_shift;
                    cur_end += back_shift;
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
            viewport: self.viewport(start, end, 4),
        }
    }

    /// Forgiving checksum check: compares trimmed expected text against the trimmed line.
    pub fn verify_line_match(
        &self,
        line_1based: usize,
        expected: &str,
    ) -> Result<(), ConflictError> {
        if line_1based == 0 || line_1based > self.lines.len() {
            let clamped = line_1based.min(self.lines.len().max(1));
            return Err(self.conflict(
                format!(
                    "line {line_1based} out of bounds (file has {} lines)",
                    self.lines.len()
                ),
                None,
                clamped,
                clamped,
            ));
        }
        let actual = self.lines[line_1based - 1].trim();
        let needle = expected.trim();
        if needle.is_empty() || actual.contains(needle) {
            Ok(())
        } else {
            Err(self.conflict(
                format!(
                    "checksum mismatch at line {line_1based}: expected {needle:?}, found {actual:?}"
                ),
                self.history
                    .last()
                    .map(|delta| (delta.tx_id, delta.actor.clone())),
                line_1based,
                line_1based,
            ))
        }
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
            let _ = writeln!(out, "{ln:>5}| {}", self.lines[ln - 1]);
        }
        out
    }

    /// Apply a splice replacing `old_len` lines from `start_1based` with `new_lines`.
    pub fn apply_splice(
        &mut self,
        start_1based: usize,
        old_len: usize,
        new_lines: Vec<String>,
        actor: &str,
        tx_id: u64,
    ) -> (Vec<String>, String) {
        let idx = start_1based.saturating_sub(1).min(self.lines.len());
        let end_idx = idx.saturating_add(old_len).min(self.lines.len());
        let actual_old_len = end_idx - idx;
        let old_slice = self.lines[idx..end_idx].to_vec();
        let new_len = new_lines.len();

        let ctx_start = idx.saturating_sub(2);
        let ctx_end_old = end_idx.saturating_add(2).min(self.lines.len());
        let before_ctx = if self.lines.is_empty() {
            String::new()
        } else {
            self.lines[ctx_start..ctx_end_old].join("\n") + "\n"
        };

        self.lines.splice(idx..end_idx, new_lines);
        self.version += 1;
        self.history.push(LineDelta {
            version: self.version,
            start: idx + 1,
            old_len: actual_old_len,
            new_len,
            actor: actor.to_string(),
            tx_id,
        });

        let ctx_end_new = idx
            .saturating_add(new_len)
            .saturating_add(2)
            .min(self.lines.len());
        let after_ctx = if self.lines.is_empty() {
            String::new()
        } else {
            self.lines[ctx_start..ctx_end_new].join("\n") + "\n"
        };

        let diff = render_compact_diff(&before_ctx, &after_ctx, ctx_start + 1);
        (old_slice, diff)
    }

    pub fn full_unified_diff(&self) -> String {
        let old = join_lines(&self.base_lines, self.trailing_newline, false);
        let new = join_lines(&self.lines, self.trailing_newline, false);
        if old == new {
            return String::new();
        }
        let rel = self.rel_path.display().to_string();
        TextDiff::from_lines(&old, &new)
            .unified_diff()
            .context_radius(3)
            .header(&format!("a/{rel}"), &format!("b/{rel}"))
            .to_string()
    }
}

fn render_compact_diff(before: &str, after: &str, base_line_1based: usize) -> String {
    let diff = TextDiff::from_lines(before, after);
    let mut out = String::new();
    for group in diff.grouped_ops(2) {
        if let (Some(first), Some(last)) = (group.first(), group.last()) {
            let old_s = first.old_range().start + base_line_1based;
            let old_l = last.old_range().end - first.old_range().start;
            let new_s = first.new_range().start + base_line_1based;
            let new_l = last.new_range().end - first.new_range().start;
            let _ = writeln!(out, "@@ -{old_s},{old_l} +{new_s},{new_l} @@");
        }
        for op in group {
            for change in diff.iter_changes(&op) {
                let sign = match change.tag() {
                    similar::ChangeTag::Delete => '-',
                    similar::ChangeTag::Insert => '+',
                    similar::ChangeTag::Equal => ' ',
                };
                out.push(sign);
                out.push_str(change.value());
                if !change.value().ends_with('\n') {
                    out.push('\n');
                }
            }
        }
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
        assert!(buf.verify_line_match(new_start, "line 10").is_ok());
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

    #[test]
    fn checksum_mismatch_returns_viewport() {
        let buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"def foo():\n    pass\n").unwrap();
        let err = buf.verify_line_match(1, "def bar").unwrap_err();
        assert!(err.viewport.contains("def foo():"));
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
    fn apply_splice_clamps_out_of_bounds() {
        let mut buf = Buffer::from_bytes(PathBuf::from("a.txt"), b"one\ntwo\n").unwrap();
        let (old_zero, _) = buf.apply_splice(0, 1, vec!["zero".into()], "agent", 1);
        assert_eq!(old_zero, vec!["one".to_string()]);

        let (old_past, _) = buf.apply_splice(99, 50, vec!["tail".into()], "agent", 2);
        assert_eq!(old_past, Vec::<String>::new());
        assert_eq!(buf.lines, vec!["zero", "two", "tail"]);

        let (old_over, _) = buf.apply_splice(2, 100, vec!["end".into()], "agent", 3);
        assert_eq!(old_over, vec!["two", "tail"]);
        assert_eq!(buf.lines, vec!["zero", "end"]);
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
    fn check_overlap_since_allows_non_overlapping_edits() {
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

        assert!(buf.check_overlap_since(1, 12, 16).is_ok());
    }

    #[test]
    fn check_overlap_since_detects_edit_and_deletion_inside_block() {
        let content = (1..=10)
            .map(|line_num| format!("line {line_num}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";

        let mut buf_edit = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();
        buf_edit.apply_splice(5, 1, vec!["edited".into()], "agent-a", 10);
        let err = buf_edit.check_overlap_since(1, 4, 8).unwrap_err();
        assert_eq!(err.touched_by, Some((10, "agent-a".into())));

        let mut buf_del = Buffer::from_bytes(PathBuf::from("a.txt"), content.as_bytes()).unwrap();
        buf_del.apply_splice(6, 2, Vec::new(), "agent-b", 11);
        let err = buf_del.check_overlap_since(1, 4, 7).unwrap_err();
        assert_eq!(err.touched_by, Some((11, "agent-b".into())));
    }

    #[test]
    fn check_overlap_since_detects_overlap_after_multiple_prior_edits() {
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

        let err = buf.check_overlap_since(1, 12, 18).unwrap_err();
        assert_eq!(err.touched_by, Some((20, "agent-inner".into())));
    }
}
