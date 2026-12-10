use crate::store::FileStore;
use crate::workspace::Workspace;
use regex::Regex;
use std::fmt::Write as _;
use std::path::Path;
use tx_domain::buffer::{Buffer, sha256_hex};
use tx_domain::protocol::{Event, Response};

pub(crate) const FIND_TEXT_CAP: usize = 200;
pub(crate) const FIND_LEAD_CONTEXT: usize = 40;
pub(crate) const FIND_CUT_MARK: &str = "...";
const MAX_FIND_FILE_BYTES: usize = 8 * 1024 * 1024;
const FIND_BINARY_SNIFF_BYTES: usize = 8 * 1024;

impl<S: FileStore> Workspace<S> {
    fn refresh_clean_buffer_for_find(&mut self, rel: &Path) -> bool {
        let Ok(Some(bytes)) =
            self.store
                .read_bytes_capped(rel, MAX_FIND_FILE_BYTES, FIND_BINARY_SNIFF_BYTES)
        else {
            self.buffers.remove(rel);
            return false;
        };
        if bytes.contains(&0) {
            self.buffers.remove(rel);
            return false;
        }
        if sha256_hex(&bytes) == self.buffers[rel].disk_hash {
            return true;
        }
        let Ok(reloaded) = Buffer::from_bytes(rel.to_path_buf(), &bytes) else {
            self.buffers.remove(rel);
            return false;
        };
        self.buffers.insert(rel.to_path_buf(), reloaded);
        true
    }

    /// A file with a hit counts as read: its header gave the version.
    fn note_hit(&mut self, actor: &str, rel: &Path, version: u64, hit: bool) {
        if hit {
            self.note_read(actor, rel, version);
        }
    }

    pub fn find(
        &mut self,
        pattern: &str,
        paths: &[String],
        max: usize,
        actor: &str,
    ) -> (Response, Vec<Event>) {
        let re = match Regex::new(pattern) {
            Ok(compiled) => compiled,
            Err(err) => {
                return (
                    Response::err(3, format!("invalid regex '{pattern}': {err}\n")),
                    vec![],
                );
            }
        };

        let mut roots = Vec::new();
        for path in paths {
            match self.store.resolve_rel_path(path) {
                Ok(rel) => roots.push(rel),
                Err(err) => return (Response::err(3, format!("{err}\n")), vec![]),
            }
        }

        let mut out = String::new();
        let mut remaining = max;
        let mut truncated = false;
        for rel in self.store.list_files(&roots) {
            if let Some(is_dirty) = self.buffers.get(&rel).map(Buffer::is_dirty) {
                if !is_dirty && !self.refresh_clean_buffer_for_find(&rel) {
                    continue;
                }
                let buf = &self.buffers[&rel];
                let header = format!("{}@v{}", rel.display(), buf.version);
                let version = buf.version;
                let before = out.len();
                let cut = scan_lines(&header, &buf.lines, &re, &mut remaining, &mut out);
                self.note_hit(actor, &rel, version, out.len() > before);
                if cut {
                    truncated = true;
                    break;
                }
                continue;
            }
            let Ok(Some(bytes)) =
                self.store
                    .read_bytes_capped(&rel, MAX_FIND_FILE_BYTES, FIND_BINARY_SNIFF_BYTES)
            else {
                continue;
            };
            if bytes.contains(&0) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let header = format!("{}@v1", rel.display());
            let before = out.len();
            let cut = scan_lines(&header, text.lines(), &re, &mut remaining, &mut out);
            // A file that is not loaded yet loads as version 1.
            self.note_hit(actor, &rel, 1, out.len() > before);
            if cut {
                truncated = true;
                break;
            }
        }

        if truncated {
            out.push_str("... (more matches truncated; pass --max to see more)\n");
        } else if out.is_empty() {
            out.push_str("0 matches\n");
        }
        self.metrics.record_find(actor, out.len());
        let events = vec![Event::StatsUpdated {
            stats: self.metrics.summary(None),
        }];
        self.record_events(&events);
        (Response::ok(out), events)
    }
}

/// Append the hits of one file to `out` below a single `header` line.
/// Return `true` when a hit exists beyond the `remaining` budget.
fn scan_lines<Lines>(
    header: &str,
    lines: Lines,
    regex: &Regex,
    remaining: &mut usize,
    out: &mut String,
) -> bool
where
    Lines: IntoIterator,
    Lines::Item: AsRef<str>,
{
    let mut header_written = false;
    for (idx, line) in lines.into_iter().enumerate() {
        let line = line.as_ref();
        let Some(found) = regex.find(line) else {
            continue;
        };
        if *remaining == 0 {
            return true;
        }
        *remaining -= 1;
        if !header_written {
            let _ = writeln!(out, "{header}");
            header_written = true;
        }
        let indent = line.len() - line.trim_start().len();
        let match_start = found.start().saturating_sub(indent);
        let text = clip_hit_text(line.trim(), match_start);
        let _ = writeln!(out, "{}:{text}", idx + 1);
    }
    false
}

/// Cap `text` at `FIND_TEXT_CAP` chars and keep the byte offset
/// `match_start` inside the kept window.
fn clip_hit_text(text: &str, match_start: usize) -> String {
    if text.len() <= FIND_TEXT_CAP {
        return text.to_string();
    }
    let match_start = match_start.min(text.len());
    let match_char = text[..match_start].chars().count();
    let window_start = if match_char < FIND_TEXT_CAP {
        0
    } else {
        match_char - FIND_LEAD_CONTEXT
    };
    let mut clipped = String::new();
    if window_start > 0 {
        clipped.push_str(FIND_CUT_MARK);
    }
    let mut window = text.chars().skip(window_start);
    for _ in 0..FIND_TEXT_CAP {
        let Some(character) = window.next() else {
            return clipped;
        };
        clipped.push(character);
    }
    if window.next().is_some() {
        clipped.push_str(FIND_CUT_MARK);
    }
    clipped
}
