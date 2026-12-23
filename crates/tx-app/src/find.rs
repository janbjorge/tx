use crate::store::{FileStore, resolve_user_path};
use crate::workspace::{Workspace, reloaded_buffer};
use ignore::overrides::{Override, OverrideBuilder};
use regex::Regex;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::thread;
use tx_domain::buffer::{Buffer, sha256_hex};
use tx_domain::protocol::{Event, Response};

pub(crate) const FIND_TEXT_CAP: usize = 200;
pub(crate) const FIND_LEAD_CONTEXT: usize = 40;
pub(crate) const FIND_CUT_MARK: &str = "...";
const MAX_FIND_FILE_BYTES: usize = 8 * 1024 * 1024;
const FIND_BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// Files scanned together. A wave ends early when the hit limit is reached.
const FIND_WAVE_FILES: usize = 1024;
/// A wave of fewer files scans on one thread: a thread costs more than it saves.
const FIND_SERIAL_BELOW: usize = 64;
const FIND_MAX_THREADS: usize = 8;

/// What to look for in each file, and how many lines to show after a hit.
struct Query {
    regex: Regex,
    after: usize,
}

fn parse_globs(globs: &[String]) -> Result<Override, String> {
    let mut builder = OverrideBuilder::new(".");
    for glob in globs {
        builder
            .add(glob)
            .map_err(|err| format!("invalid glob '{glob}': {err}\n"))?;
    }
    builder
        .build()
        .map_err(|err| format!("invalid glob: {err}\n"))
}

/// A `!GLOB` that names a directory drops every file below it.
fn passes_globs(globs: &Override, rel: &Path) -> bool {
    let in_dropped_dir = rel
        .ancestors()
        .skip(1)
        .filter(|dir| !dir.as_os_str().is_empty())
        .any(|dir| globs.matched(dir, true).is_ignore());
    !in_dropped_dir && !globs.matched(rel, false).is_ignore()
}

impl<S: FileStore> Workspace<S> {
    // A failed refresh keeps the stale buffer: a later load then reloads it
    // past its old version, so no read version held by an actor comes back.
    fn refresh_clean_buffer_for_find(&mut self, rel: &Path) -> bool {
        let Some(bytes) = read_for_find(&self.store, rel) else {
            return false;
        };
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
        query: &Query,
        (roots, globs): (&[PathBuf], &Override),
        remaining: &mut usize,
        out: &mut String,
        actor: &str,
    ) -> bool {
        let mut staged = Vec::new();
        for (rel, buf) in &self.buffers {
            let wanted = roots.is_empty() || roots.iter().any(|root| rel.starts_with(root));
            if buf.is_new() && buf.is_dirty() && wanted && passes_globs(globs, rel) {
                staged.push(rel.clone());
            }
        }
        staged.sort();
        for rel in staged {
            let buf = &self.buffers[&rel];
            let header = format!("{}@v{}", rel.display(), buf.version);
            let version = buf.version;
            let (cut, hits) = scan_lines(&header, &buf.lines, query, remaining, out);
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
        globs: &[String],
        after: usize,
    ) -> (Response, Vec<Event>) {
        let regex = match Regex::new(pattern) {
            Ok(compiled) => compiled,
            Err(err) => {
                return (
                    Response::err(2, format!("invalid regex '{pattern}': {err}\n")),
                    vec![],
                );
            }
        };

        let query = Query { regex, after };
        let globs = match parse_globs(globs) {
            Ok(globs) => globs,
            Err(message) => return (Response::err(2, message), vec![]),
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
        let mut files = self.store.list_files(&roots);
        files.retain(|rel| passes_globs(&globs, rel));
        let mut truncated = self.find_in_files(&files, &query, &mut remaining, &mut out, actor);
        if !truncated {
            let scope = (roots.as_slice(), &globs);
            truncated =
                self.find_in_staged_new_files(&query, scope, &mut remaining, &mut out, actor);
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

    /// Scan `files` in order, a wave at a time. The files that are not
    /// loaded as buffers scan in parallel, so a large tree finds fast. A wave
    /// stops the scan as soon as the hit limit is reached. Return `true`
    /// when the limit cut the scan.
    fn find_in_files(
        &mut self,
        files: &[PathBuf],
        query: &Query,
        remaining: &mut usize,
        out: &mut String,
        actor: &str,
    ) -> bool {
        for wave in files.chunks(FIND_WAVE_FILES) {
            let probed = scan_wave(&self.store, &self.buffers, wave, query, *remaining);
            for (rel, probed) in wave.iter().zip(probed) {
                if self.find_in_file(rel, probed, query, remaining, out, actor) {
                    return true;
                }
            }
        }
        false
    }

    /// Add the hits of one file. `probed` is what the parallel scan learned
    /// about it. Return `true` when the hit limit cut the scan.
    fn find_in_file(
        &mut self,
        rel: &Path,
        probed: Probed,
        query: &Query,
        remaining: &mut usize,
        out: &mut String,
        actor: &str,
    ) -> bool {
        let usable = match probed {
            Probed::Dirty | Probed::Clean(Some(true)) => true,
            Probed::Clean(Some(false)) => self.refresh_clean_buffer_for_find(rel),
            Probed::Clean(None) => false,
            Probed::Disk(scan) => {
                return self.find_on_disk(rel, scan, query, remaining, out, actor);
            }
        };
        usable && self.find_in_buffer(rel, query, remaining, out, actor)
    }

    /// Scan the lines of the buffer of `rel`. Return `true` when the hit
    /// limit cut the scan.
    fn find_in_buffer(
        &mut self,
        rel: &Path,
        query: &Query,
        remaining: &mut usize,
        out: &mut String,
        actor: &str,
    ) -> bool {
        let buf = &self.buffers[rel];
        let header = format!("{}@v{}", rel.display(), buf.version);
        let version = buf.version;
        let (cut, hits) = scan_lines(&header, &buf.lines, query, remaining, out);
        self.note_hit(actor, rel, version, &hits);
        cut
    }

    /// Add the hits of a file that is not a buffer. `scan` is its parallel
    /// scan. Return `true` when the hit limit cut the scan.
    fn find_on_disk(
        &mut self,
        rel: &Path,
        scan: Option<FileScan>,
        query: &Query,
        remaining: &mut usize,
        out: &mut String,
        actor: &str,
    ) -> bool {
        let Some(mut scan) = scan else {
            return false;
        };
        // The wave scanned with a budget from its start. Scan again with the
        // budget that is left when this file hits more than that.
        if scan.cut || scan.count > *remaining {
            let Some(rescan) = scan_unloaded(&self.store, rel, query, *remaining) else {
                return false;
            };
            scan = rescan;
        }
        out.push_str(&scan.out);
        *remaining -= scan.count;
        // A file that is not loaded yet loads as version 1.
        self.note_hit(actor, rel, 1, &scan.hits);
        scan.cut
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

/// The hits of one file that is not a buffer, as `scan_lines` made them.
struct FileScan {
    out: String,
    hits: Vec<(usize, usize)>,
    count: usize,
    cut: bool,
}

/// What the parallel scan learned about one file of a wave.
enum Probed {
    /// A buffer with staged edits. Its lines are the text to scan.
    Dirty,
    /// A clean buffer. `Some(true)` means the disk text still has the hash
    /// of the buffer. `None` means a file that `find` skips.
    Clean(Option<bool>),
    /// A file that is not a buffer, with its scan.
    Disk(Option<FileScan>),
}

/// Read a file as `find` does. `None` means a file that `find` skips: too
/// big, binary, or gone.
fn read_for_find<S: FileStore>(store: &S, rel: &Path) -> Option<Vec<u8>> {
    let Ok(Some(bytes)) =
        store.read_bytes_capped(rel, MAX_FIND_FILE_BYTES, FIND_BINARY_SNIFF_BYTES)
    else {
        return None;
    };
    (!bytes.contains(&0)).then_some(bytes)
}

/// Scan one file on disk with at most `budget` hits. `None` means a file that
/// `find` skips: too big, binary, not UTF-8, or gone.
fn scan_unloaded<S: FileStore>(
    store: &S,
    rel: &Path,
    query: &Query,
    budget: usize,
) -> Option<FileScan> {
    let bytes = read_for_find(store, rel)?;
    let text = std::str::from_utf8(&bytes).ok()?;
    // Buffer::from_bytes drops a leading BOM, so line 1 must match without it.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let header = format!("{}@v1", rel.display());
    let mut left = budget;
    let mut out = String::new();
    let (cut, hits) = scan_lines(&header, text.lines(), query, &mut left, &mut out);
    Some(FileScan {
        out,
        hits,
        count: budget - left,
        cut,
    })
}

/// Probe the files of `wave` on all cores: scan the files that are not
/// buffers, and compare each clean buffer with its file. The result has one
/// item for each file, in order.
fn scan_wave<S: FileStore>(
    store: &S,
    buffers: &HashMap<PathBuf, Buffer>,
    wave: &[PathBuf],
    query: &Query,
    budget: usize,
) -> Vec<Probed> {
    let scan_one = |rel: &PathBuf| match buffers.get(rel) {
        None => Probed::Disk(scan_unloaded(store, rel, query, budget)),
        Some(buf) if buf.is_dirty() => Probed::Dirty,
        Some(buf) => Probed::Clean(
            read_for_find(store, rel).map(|bytes| sha256_hex(&bytes) == buf.disk_hash),
        ),
    };
    let threads = thread::available_parallelism()
        .map_or(1, NonZero::get)
        .min(FIND_MAX_THREADS);
    if threads == 1 || wave.len() < FIND_SERIAL_BELOW {
        return wave.iter().map(scan_one).collect();
    }
    let scan_one = &scan_one;
    thread::scope(|scope| {
        let mut workers = Vec::new();
        for part in wave.chunks(wave.len().div_ceil(threads)) {
            workers.push(scope.spawn(move || part.iter().map(scan_one).collect::<Vec<_>>()));
        }
        let mut scans = Vec::with_capacity(wave.len());
        for worker in workers {
            match worker.join() {
                Ok(part) => scans.extend(part),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        scans
    })
}
/// Append the hits of one file to `out` below a single `header` line.
/// Return `true` when a hit exists beyond the `remaining` budget, and the
/// line ranges that the reply shows. The lines after a hit print as
/// `LINE|TEXT`, so `tx peek -` does not take them for hits. They do not count
/// toward the budget.
fn scan_lines<Lines>(
    header: &str,
    lines: Lines,
    query: &Query,
    remaining: &mut usize,
    out: &mut String,
) -> (bool, Vec<(usize, usize)>)
where
    Lines: IntoIterator,
    Lines::Item: AsRef<str>,
{
    let mut shown = Vec::new();
    let mut context_left = 0;
    for (idx, line) in lines.into_iter().enumerate() {
        let line = line.as_ref();
        let Some(found) = query.regex.find(line) else {
            if context_left > 0 {
                context_left -= 1;
                let text = clip_hit_text(line.trim_end(), 0);
                let _ = writeln!(out, "{}|{text}", idx + 1);
                // A cut line can hide a change, so it does not count as read.
                if text == line.trim_end() {
                    push_shown(&mut shown, idx + 1);
                }
            }
            continue;
        };
        if *remaining == 0 {
            return (true, shown);
        }
        *remaining -= 1;
        context_left = query.after;
        if shown.is_empty() {
            let _ = writeln!(out, "{header}");
        }
        let text = clip_hit_text(line.trim_end(), found.start());
        let _ = writeln!(out, "{}:{text}", idx + 1);
        push_shown(&mut shown, idx + 1);
    }
    (false, shown)
}

/// Add `line` to the ranges, which are in order. It extends the last range
/// when it is the next line.
fn push_shown(shown: &mut Vec<(usize, usize)>, line: usize) {
    match shown.last_mut() {
        Some((_, end)) if *end + 1 == line => *end = line,
        _ => shown.push((line, line)),
    }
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
