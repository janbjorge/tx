use crate::store::{FileStore, resolve_user_path};
use crate::workspace::{Workspace, reloaded_buffer};
use regex::Regex;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tx_domain::buffer::{Buffer, sha256_hex};
use tx_domain::protocol::{Event, Response};

pub(crate) const FIND_TEXT_CAP: usize = 200;
pub(crate) const FIND_LEAD_CONTEXT: usize = 40;
pub(crate) const FIND_CUT_MARK: &str = "...";
const MAX_FIND_FILE_BYTES: usize = 8 * 1024 * 1024;
const FIND_BINARY_SNIFF_BYTES: usize = 8 * 1024;

impl<S: FileStore> Workspace<S> {
    // A failed refresh keeps the stale buffer: a later load then reloads it
    // past its old version, so no read version held by an actor comes back.
    fn refresh_clean_buffer_for_find(&mut self, rel: &Path) -> bool {
        let Ok(Some(bytes)) =
            self.store
                .read_bytes_capped(rel, MAX_FIND_FILE_BYTES, FIND_BINARY_SNIFF_BYTES)
        else {
            return false;
        };
        if bytes.contains(&0) {
            return false;
        }
        if sha256_hex(&bytes) == self.buffers[rel].disk_hash {
            return true;
        }
        let Ok(reloaded) = reloaded_buffer(rel, &bytes, self.buffers.get(rel)) else {
            return false;
        };
        self.buffers.insert(rel.to_path_buf(), reloaded);
        true
    }

    /// Scan the staged new files under `roots`: the disk walk cannot see
    /// them before their commit. Return `true` when the hit limit cut the scan.
    fn find_in_staged_new_files(
        &mut self,
        re: &Regex,
        roots: &[PathBuf],
        remaining: &mut usize,
        out: &mut String,
        actor: &str,
    ) -> bool {
        let mut staged = Vec::new();
        for (rel, buf) in &self.buffers {
            let wanted = roots.is_empty() || roots.iter().any(|root| rel.starts_with(root));
            if buf.is_new() && buf.is_dirty() && wanted {
                staged.push(rel.clone());
            }
        }
        staged.sort();
        for rel in staged {
            let buf = &self.buffers[&rel];
            let header = format!("{}@v{}", rel.display(), buf.version);
            let version = buf.version;
            let (cut, hits) = scan_lines(&header, &buf.lines, re, remaining, out);
            self.note_hit(actor, &rel, version, &hits);
            if cut {
                return true;
            }
        }
        false
    }

    /// A file with a hit counts as read: its header gave the version.
    fn note_hit(&mut self, actor: &str, rel: &Path, version: u64, hits: &[(usize, usize)]) {
        if !hits.is_empty() {
            self.note_read(actor, rel, version, hits);
        }
    }

    pub(crate) fn find(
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
                    Response::err(2, format!("invalid regex '{pattern}': {err}\n")),
                    vec![],
                );
            }
        };

        let mut roots = Vec::new();
        for path in paths {
            let rel = match resolve_user_path(&self.store, path) {
                Ok(rel) => rel,
                Err(resp) => return (resp, vec![]),
            };
            roots.push(rel);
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
                let (cut, hits) = scan_lines(&header, &buf.lines, &re, &mut remaining, &mut out);
                self.note_hit(actor, &rel, version, &hits);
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
            // Buffer::from_bytes drops a leading BOM, so line 1 must match without it.
            let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
            let header = format!("{}@v1", rel.display());
            let (cut, hits) = scan_lines(&header, text.lines(), &re, &mut remaining, &mut out);
            // A file that is not loaded yet loads as version 1.
            self.note_hit(actor, &rel, 1, &hits);
            if cut {
                truncated = true;
                break;
            }
        }

        if !truncated {
            truncated = self.find_in_staged_new_files(&re, &roots, &mut remaining, &mut out, actor);
        }
        let matched = !out.is_empty();
        if truncated && max > 0 {
            out.push_str("... (more matches truncated; pass --max to see more)\n");
        } else if out.is_empty() {
            out.push_str("0 matches\n");
        }
        let events = self.record_find(actor, pattern, paths, max.saturating_sub(remaining));
        let mut response = Response::ok(out);
        response.exit_code = i32::from(!matched);
        (response, events)
    }

    /// Record the event that lets a watcher see the search.
    fn record_find(
        &mut self,
        actor: &str,
        pattern: &str,
        paths: &[String],
        hits: usize,
    ) -> Vec<Event> {
        let events = vec![Event::Find {
            actor: actor.to_string(),
            pattern: pattern.to_string(),
            paths: paths.to_vec(),
            hits,
        }];
        self.record_events(&events);
        events
    }
}

/// Append the hits of one file to `out` below a single `header` line.
/// Return `true` when a hit exists beyond the `remaining` budget, and the
/// line ranges of the hits.
fn scan_lines<Lines>(
    header: &str,
    lines: Lines,
    regex: &Regex,
    remaining: &mut usize,
    out: &mut String,
) -> (bool, Vec<(usize, usize)>)
where
    Lines: IntoIterator,
    Lines::Item: AsRef<str>,
{
    let mut hits = Vec::new();
    for (idx, line) in lines.into_iter().enumerate() {
        let line = line.as_ref();
        let Some(found) = regex.find(line) else {
            continue;
        };
        if *remaining == 0 {
            return (true, hits);
        }
        *remaining -= 1;
        if hits.is_empty() {
            let _ = writeln!(out, "{header}");
        }
        let indent = line.len() - line.trim_start().len();
        let match_start = found.start().saturating_sub(indent);
        let text = clip_hit_text(line.trim(), match_start);
        let _ = writeln!(out, "{}:{text}", idx + 1);
        match hits.last_mut() {
            Some((_, end)) if *end == idx => *end = idx + 1,
            _ => hits.push((idx + 1, idx + 1)),
        }
    }
    (false, hits)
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
