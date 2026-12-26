mod chain;
mod hook;
mod run;

use anyhow::{Result, anyhow};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Parser, Subcommand};
use std::borrow::Cow;
use std::io::{self, IsTerminal as _, Read, Write};
use std::path::PathBuf;
use std::process;
use std::sync::mpsc;
use std::time::Duration;
use tx_domain::block::BlockKind;
use tx_domain::protocol::Request;

const TOP_ABOUT: &str = "\
A staging area between coding agents and your files.

Edits stay in memory, and your disk stays unchanged, until you accept them.
Review them with tx diff and test them with tx run. Then write them to disk
with tx commit, or drop your latest transaction with tx undo.";

const TOP_AFTER_HELP: &str = "\
Commands:
  Read
    find      Search files by regex
    ls        List files
    peek      Read a span or block of lines
    outline   Show a file as closed folds
  Edit
    exec      Stage a program as one transaction
    diff      Show staged edits
    undo      Undo a staged transaction
    commit    Write staged edits to disk
    reload    Reload buffers from disk
  Verify
    run       Run a command on the disk plus your staged edits
  Inspect
    status    Show dirty buffers and the staged count
    log       Show the transaction log
    agents    List actors and their changes
    watch     Show agent edits live in a TUI
  Setup
    init      Make a directory a workspace
    hook      Redirect edits of existing files to tx
  help        Show help for a command

Workflow:
  1. tx find 'pattern'                 # path@vN header, then LINE:TEXT hits
  2. tx peek a.rs:40-80,120 b.rs:5-9   # all the lines you need, in one call
  3. tx exec <<'TX'                    # stage a program in memory as one transaction
     replace(
         file=\"a.rs\",
         find=r\"\"\"old_name\"\"\",
         new=r\"\"\"new_name\"\"\",
     )
     TX
  4. tx run -- cargo test              # test staged edits; disk stays unchanged
  5. tx commit                         # after the checks pass, write staged buffers to disk

Program calls: replace, delete, insert, move, create, delete_file, rename_file.
See tx exec --help, and tx help replace for more about one call.
A program quotes whole lines of a file, without the line numbers.
Review on demand: tx diff, tx status.
One call takes many targets: tx diff a.rs src/, tx undo 7 6, tx commit a.rs src/.
Overview of a file: tx outline a.rs, or a.rs:40,90 (indent folds; a line opens its fold).
List files: tx ls [path...] [--match REGEX]; one path@vN per line, exit 1 when none.
Chain: tx find PATTERN | tx peek -   tx ls | tx find PATTERN -   tx ls | tx outline -
A path of - reads the path@vN and LINE:TEXT lines that tx find and tx ls print.
Lines of a file: a.rs:40, a.rs:40-80, a.rs:1-9,40-80, or the block at a line: a.rs:brace:40
Block kinds: indent, brace, bracket, paren, para
Exit codes: 0 ok, 1 no match, 2 usage error, 3 program failed, 4 conflict or stale, 5 I/O failure";

const PEEK_AFTER_HELP: &str = "\
Examples:
  tx peek src/lib.rs:40-80
  tx peek src/lib.rs:1-40,90-120 app.py:indent:15 README.md

Read everything you need in one call. A missing file does not stop the others.";

#[derive(Parser)]
#[command(
    name = "tx",
    version,
    about = TOP_ABOUT,
    after_help = TOP_AFTER_HELP,
    help_template = "{about}\n\n{usage-heading} {usage}\n\nOptions:\n{options}\n{after-help}"
)]
struct Cli {
    /// Workspace root, a directory with .tx/ (default: the nearest one at or above the current dir)
    #[arg(long, global = true, env = "TX_ROOT")]
    root: Option<PathBuf>,

    /// Actor name recorded on transactions (default: agent)
    #[arg(long, global = true, env = "TX_AGENT")]
    agent: Option<String>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Subcommand)]
enum Cmd {
    /// Make the current directory (or --root) a workspace: create .tx/ for its state
    Init,
    /// Search files by regex; prints path@vN, then LINE:TEXT hits
    Find {
        /// Regular expression to search for
        pattern: String,
        /// Optional file or directory paths to narrow search
        paths: Vec<String>,
        /// Ignore case
        #[arg(short, long)]
        ignore_case: bool,
        /// Keep only files that match this glob; !GLOB drops them (repeatable)
        #[arg(short, long)]
        glob: Vec<String>,
        /// Also show N lines after each match, as LINE|TEXT
        #[arg(short = 'A', long = "after", value_name = "N", default_value_t = 0)]
        after: usize,
        /// Maximum number of matches to return
        #[arg(long, default_value_t = 50, value_parser = nonzero)]
        max: usize,
    },
    /// List files as path@vN, sorted, honoring .gitignore; exit 1 when none
    Ls {
        /// Optional directories or files to narrow the listing
        paths: Vec<String>,
        /// Keep only paths that match this regular expression
        #[arg(long = "match")]
        pattern: Option<String>,
        /// Maximum number of files to list
        #[arg(long, default_value_t = 200)]
        max: usize,
    },
    /// Read lines or blocks of files: a.rs:40-80, a.rs:1-9,40-80, a.rs:brace:40
    #[command(after_help = PEEK_AFTER_HELP)]
    Peek {
        /// File path, then its lines after a colon, with commas between: N, N-M, or the block at line N as indent:N, brace:N, bracket:N, paren:N, para:N
        #[arg(required = true, value_name = "PATH[:LINES]")]
        targets: Vec<String>,
    },
    /// Show files as closed indent folds: top-level lines, deeper runs as "... (N lines)"
    Outline {
        /// File path; a.rs:40,90 opens the folds at these lines, like vim zo: it shows each block one level deeper
        #[arg(required = true, value_name = "PATH[:LINE,...]")]
        targets: Vec<String>,
    },
    /// Stage a program of calls from stdin as one transaction
    #[command(after_help = tx_app::exec_reference())]
    Exec {
        /// Short human-readable reason recorded in the transaction log
        #[arg(long, default_value = "")]
        intent: String,
        /// Print the full diff instead of the boundary view
        #[arg(long)]
        diff: bool,
    },
    /// Show dirty buffers and staged transaction count
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Show transaction log (optionally by files, directories, or actor)
    Log {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        by: Option<String>,
        paths: Vec<String>,
    },
    /// List actors and their staged/committed change summaries
    Agents {
        #[arg(long)]
        json: bool,
    },
    /// Show unified diff of staged edits (optionally by files, directories, tx, or actor)
    Diff {
        paths: Vec<String>,
        /// Show the diff of this transaction (repeatable)
        #[arg(long)]
        tx: Vec<u64>,
        #[arg(long)]
        by: Option<String>,
    },
    /// Undo your latest (or the specified) staged transactions in memory
    ///
    /// Refused when a newer transaction edits one of the same files, unless
    /// you name that one too. Pass ids to undo older transactions, or those
    /// of another actor. All of them are undone, or none.
    Undo { tx_ids: Vec<u64> },
    /// Write staged buffers to disk, each file atomically
    ///
    /// A bare commit takes the files you staged, and a directory takes those
    /// below it. A file that also holds another agent's staged edits is
    /// refused; --all writes it anyway.
    Commit {
        paths: Vec<String>,
        /// Also write other actors' staged edits in these files
        #[arg(long)]
        all: bool,
        /// Emit structured JSON summary (files modified, line counts, transaction IDs)
        #[arg(long)]
        json: bool,
    },
    /// Reload buffer(s) from disk
    Reload { paths: Vec<String> },
    /// Live human TUI watching agent edits and focus
    Watch {
        #[arg(long)]
        follow: Option<String>,
    },
    /// Run a command on a view: the disk plus your staged edits, nothing written back
    ///
    /// The command sees the workspace on disk and the files that your actor
    /// staged. The actor is --agent, then `TX_AGENT`, then the Claude Code
    /// session, then `agent`. Its writes live in memory and are lost at
    /// exit. `target/` and `.tx/` are not in the view. The exit code is the
    /// code of the command, or 128 plus the signal number. One line on
    /// stderr names the actor and the number of staged files.
    Run {
        /// The command and its arguments, after `--`
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },
    /// `PreToolUse` guard that redirects existing-file edits to tx when `TX_ENFORCE=1`
    Hook {
        /// Enforce even when `TX_ENFORCE` is not set
        #[arg(long)]
        enforce: bool,
    },
}

fn parse_span(raw: &str) -> Result<(usize, usize)> {
    let (start, end) = raw.split_once('-').unwrap_or((raw, raw));
    let (Ok(start), Ok(end)) = (start.parse(), end.parse()) else {
        return Err(anyhow!(
            "invalid lines '{raw}', expected 40, 40-80, or a block such as brace:40"
        ));
    };
    Ok((start, end))
}

fn parse_opt_span(span: Option<String>) -> Result<(Option<usize>, Option<usize>)> {
    match span {
        Some(raw) => {
            let (start, end) = parse_span(&raw)?;
            Ok((Some(start), Some(end)))
        }
        None => Ok((None, None)),
    }
}

fn build_exec_request(actor: String, intent: String, diff: bool) -> Result<Request> {
    Ok(Request::Exec {
        program: read_stdin_string("program", "pass it as a heredoc: tx exec <<'TX' ... TX")?,
        actor,
        intent,
        diff,
    })
}

fn read_stdin_string(what: &str, hint: &str) -> Result<String> {
    let secs = std::env::var("TX_EXEC_STDIN_TIMEOUT")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(5);
    let (send, recv) = mpsc::channel();
    // A thread, so a caller that never closes stdin gets an error, not a hang.
    std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = send.send(io::stdin().read_to_string(&mut buf).map(|_| buf));
    });
    let got = if secs == 0 {
        recv.recv().ok()
    } else {
        recv.recv_timeout(Duration::from_secs(secs)).ok()
    };
    match got {
        Some(read) => Ok(read?),
        None => Err(anyhow!(
            "no {what} on stdin after {secs}s; {hint} (TX_EXEC_STDIN_TIMEOUT=0 waits forever)"
        )),
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("tx error: {err}");
        process::exit(5);
    }
}

/// Exit 0 and 1 (no match) print to stdout, like grep; an error, 2 and up,
/// prints to stderr. A reader that closes the pipe early (`tx peek ... | head`)
/// is a normal end. The request is already done, so the exit code stays the one it earned.
pub(crate) fn print_reply(text: &str, code: i32) {
    let written = if code >= 2 {
        let out = io::stderr().lock();
        let terminal = out.is_terminal();
        write_flushed(out, &shown(text, terminal))
    } else {
        let out = io::stdout().lock();
        let terminal = out.is_terminal();
        write_flushed(out, &shown(text, terminal))
    };
    if let Err(err) = written
        && err.kind() != io::ErrorKind::BrokenPipe
    {
        eprintln!("tx error: {err}");
        process::exit(5);
    }
}

/// File text and file names can carry terminal escapes that hide part of a diff.
/// A terminal gets U+FFFD for each control character but line ends and tabs. A
/// pipe gets the exact text.
fn shown(text: &str, terminal: bool) -> Cow<'_, str> {
    if !terminal {
        return Cow::Borrowed(text);
    }
    let unsafe_char = |ch: char| ch.is_control() && !matches!(ch, '\n' | '\t');
    Cow::Owned(text.replace("\r\n", "\n").replace(unsafe_char, "\u{fffd}"))
}

fn write_flushed(mut out: impl Write, text: &str) -> io::Result<()> {
    out.write_all(text.as_bytes())?;
    out.flush()
}

fn run_async<F: std::future::Future<Output = Result<()>>>(fut: F) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(fut)
}

/// `TX_AGENT` names the actor. Without it, a Claude Code session is named after
/// its session id, so parallel sessions never share the default name.
fn resolve_actor(agent: Option<String>) -> String {
    agent
        .filter(|name| !name.is_empty())
        .or_else(|| {
            std::env::var("CLAUDE_CODE_SESSION_ID")
                .ok()
                .and_then(|id| hook::session_actor(&id))
        })
        .unwrap_or_else(|| "agent".to_string())
}

/// The page of `tx help <call>`. A call is no subcommand, so clap refuses
/// the name, and only then are the arguments read again here.
fn call_page(error: &clap::Error) -> Option<&'static str> {
    if error.kind() != ErrorKind::InvalidSubcommand {
        return None;
    }
    let args: Vec<_> = std::env::args_os().collect();
    match args.as_slice() {
        [.., help, name] if help == "help" => tx_app::exec_call_page(name.to_str()?),
        _ => None,
    }
}

/// The tx way to do what a flag of another tool does.
fn flag_hint(error: &clap::Error) -> Option<&'static str> {
    if error.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let Some(ContextValue::String(flag)) = error.get(ContextKind::InvalidArg) else {
        return None;
    };
    if !std::env::args().any(|arg| arg == "find") {
        return None;
    }
    match flag.as_str() {
        "-C" | "-B" => Some("for lines on both sides of each match: tx find PATTERN | tx peek -"),
        "-n" => Some("each match already has its line number"),
        _ => None,
    }
}

/// Print the page of `tx help <call>`, or the error of clap with its hint.
fn exit_unparsed(error: &clap::Error) -> ! {
    if let Some(page) = call_page(error) {
        print_reply(page, 0);
        process::exit(0);
    }
    if let Some(hint) = flag_hint(error) {
        let _ = error.print();
        eprintln!("\nhint: {hint}");
        process::exit(2);
    }
    error.exit();
}

fn run() -> Result<()> {
    let cli = Cli::try_parse().unwrap_or_else(|error| exit_unparsed(&error));

    if let Cmd::Hook { enforce } = cli.cmd {
        let actor = resolve_actor(cli.agent);
        let code = hook::run_hook(enforce, cli.root.as_deref(), &actor);
        if code != 0 {
            process::exit(code);
        }
        return Ok(());
    }

    if matches!(cli.cmd, Cmd::Init) {
        let dir = match cli.root {
            Some(dir) => dir,
            None => std::env::current_dir()?,
        };
        let resp = tx_local::init_workspace(&dir)?;
        print_reply(&resp.output, resp.exit_code);
        process::exit(resp.exit_code);
    }

    let root = match tx_local::resolve_root(cli.root.as_deref(), &std::env::current_dir()?) {
        Ok(root) => root,
        Err(err) => {
            eprintln!("tx error: {err:#}");
            process::exit(2);
        }
    };

    if let Cmd::Watch { follow } = cli.cmd {
        return run_async(tx_tui::run_watch(root, follow));
    }

    let actor = resolve_actor(cli.agent);
    if let Cmd::Run { cmd } = &cli.cmd {
        match run::run_command(&root, &actor, cmd) {
            Ok(code) => process::exit(code),
            Err(err) => {
                eprintln!("tx error: {err:#}");
                process::exit(5);
            }
        }
    }
    let requests = match build_requests(cli.cmd, actor) {
        Ok(requests) => requests,
        Err(err) => {
            eprintln!("tx error: {err}");
            process::exit(2);
        }
    };
    if requests.is_empty() {
        print_reply("0 addresses\n", 1);
        process::exit(1);
    }
    let mut session = tx_local::LocalSession::open(&root)?;
    let mut code = 0;
    for req in requests {
        let resp = session.send(req)?;
        print_reply(&resp.output, resp.exit_code);
        code = code.max(resp.exit_code);
    }
    if code != 0 {
        process::exit(code);
    }
    Ok(())
}

/// One request for each target of a read, and one for any other command. A
/// command whose path is `-` reads addresses from stdin: the lines that
/// `tx find` and `tx ls` print. No requests means no addresses.
fn build_requests(cmd: Cmd, actor: String) -> Result<Vec<Request>> {
    match cmd {
        Cmd::Find { ref paths, .. } if *paths == ["-"] => chain_find(&cmd, &actor),
        Cmd::Peek { targets } if targets.iter().any(|target| target == "-") => {
            chain_peek(targets.len() > 1, &actor)
        }
        Cmd::Peek { targets } => {
            let mut requests = Vec::new();
            for (path, span) in split_targets(targets)? {
                requests.push(build_peek(path, span, actor.clone())?);
            }
            Ok(requests)
        }
        Cmd::Outline { targets } if targets.iter().any(|target| target == "-") => {
            chain_outline(targets.len() > 1, &actor)
        }
        Cmd::Outline { targets } => {
            let mut requests = Vec::new();
            for (path, line) in split_targets(targets)? {
                requests.push(build_outline(path, line, actor.clone())?);
            }
            Ok(requests)
        }
        Cmd::Diff { paths, tx, by } if tx.len() > 1 => {
            let mut requests = Vec::new();
            for id in tx {
                requests.push(Request::Diff {
                    paths: paths.clone(),
                    tx_id: Some(id),
                    by: by.clone(),
                });
            }
            Ok(requests)
        }
        cmd => Ok(vec![build_request(cmd, actor)?]),
    }
}

/// Pair each path with each item of its line list: `a.rs:1-9,40 b.rs` is two
/// items of `a.rs`, then the whole of `b.rs`.
fn split_targets(targets: Vec<String>) -> Result<Vec<(String, Option<String>)>> {
    let mut pairs = Vec::new();
    for target in targets {
        // Lines on their own must not read as a file that does not exist.
        let nameless = !target.contains('/') && !target.contains(char::is_alphabetic);
        if nameless || BlockKind::parse_spec(&target).is_ok() {
            return Err(anyhow!(
                "'{target}' names no file; write lines after the path, as in a.rs:40-80"
            ));
        }
        match target.split_once(':') {
            Some((path, lines)) if is_line_list(lines) => {
                for item in lines.split(',') {
                    pairs.push((path.to_string(), Some(item.to_string())));
                }
            }
            _ => pairs.push((target, None)),
        }
    }
    Ok(pairs)
}

/// Whether the text after the colon of a target is meant as lines. A mistyped
/// list such as `40..80` counts, but not the rest of a file name with a colon.
fn is_line_list(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_digit())
        || text.ends_with(|last: char| last.is_ascii_digit())
}

/// A hit limit of 0 would hide matches that exist, so refuse it.
fn nonzero(raw: &str) -> Result<usize, String> {
    match raw.parse::<usize>() {
        Ok(0) => Err("must be at least 1".to_string()),
        Ok(number) => Ok(number),
        Err(err) => Err(err.to_string()),
    }
}

fn read_addresses() -> Result<Vec<chain::Address>> {
    // No timeout: a pipe from a slow command is not a forgotten heredoc.
    let mut text = String::new();
    io::stdin().read_to_string(&mut text)?;
    // A cut list would read as a search of every file.
    for notice in text.lines().filter(|line| line.starts_with("... ")) {
        eprintln!("tx: the input was cut: {notice}");
    }
    Ok(chain::parse_addresses(&text))
}

fn chain_find(cmd: &Cmd, actor: &str) -> Result<Vec<Request>> {
    let found: Vec<String> = read_addresses()?
        .into_iter()
        .map(|address| address.path)
        .collect();
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let mut request = build_request(cmd.clone(), actor.to_string())?;
    if let Request::Find { paths, .. } = &mut request {
        *paths = found;
    }
    Ok(vec![request])
}

fn chain_peek(narrowed: bool, actor: &str) -> Result<Vec<Request>> {
    if narrowed {
        return Err(anyhow!(
            "peek - takes its lines from stdin: pass no other target"
        ));
    }
    let addresses = read_addresses()?;
    let mut requests = Vec::new();
    for address in &addresses {
        for (start, end) in chain::peek_windows(&address.lines) {
            requests.push(Request::Peek {
                path: address.path.clone(),
                start: Some(start),
                end: Some(end),
                block: None,
                actor: actor.to_string(),
            });
        }
    }
    if requests.is_empty() && !addresses.is_empty() {
        return Err(anyhow!(
            "peek - needs hit lines on stdin: pipe tx find into it"
        ));
    }
    Ok(requests)
}

fn chain_outline(narrowed: bool, actor: &str) -> Result<Vec<Request>> {
    if narrowed {
        return Err(anyhow!(
            "outline - takes its files from stdin: pass no other target"
        ));
    }
    let mut requests = Vec::new();
    for address in read_addresses()? {
        requests.push(Request::Outline {
            path: address.path,
            line: None,
            actor: actor.to_string(),
        });
    }
    Ok(requests)
}

fn build_peek(path: String, span: Option<String>, actor: String) -> Result<Request> {
    let is_block = |raw: &String| BlockKind::parse_spec(raw).is_ok();
    let (block, span) = if span.as_ref().is_some_and(is_block) {
        (span, None)
    } else {
        (None, span)
    };
    let (start, end) = parse_opt_span(span)?;
    Ok(Request::Peek {
        path,
        start,
        end,
        block,
        actor,
    })
}

fn build_outline(path: String, line: Option<String>, actor: String) -> Result<Request> {
    let line = match line {
        Some(raw) => match raw.parse() {
            Ok(number) => Some(number),
            Err(_) => return Err(anyhow!("invalid line '{raw}', expected a line number")),
        },
        None => None,
    };
    Ok(Request::Outline { path, line, actor })
}

fn build_request(cmd: Cmd, actor: String) -> Result<Request> {
    match cmd {
        Cmd::Find {
            pattern,
            paths,
            ignore_case,
            glob,
            after,
            max,
        } => Ok(Request::Find {
            pattern: if ignore_case {
                format!("(?i){pattern}")
            } else {
                pattern
            },
            paths,
            globs: glob,
            max,
            after,
            actor,
        }),
        Cmd::Ls {
            paths,
            pattern,
            max,
        } => Ok(Request::Ls {
            paths,
            pattern,
            max,
        }),
        Cmd::Exec { intent, diff } => build_exec_request(actor, intent, diff),
        Cmd::Status { json, .. } => Ok(Request::Status { json }),
        Cmd::Log {
            limit,
            json,
            by,
            paths,
        } => Ok(Request::Log {
            limit,
            json,
            by,
            paths,
        }),
        Cmd::Agents { json } => Ok(Request::Agents { json }),
        Cmd::Diff { paths, tx, by } => Ok(Request::Diff {
            paths,
            tx_id: tx.first().copied(),
            by,
        }),
        Cmd::Undo { tx_ids } => Ok(Request::Undo { tx_ids, actor }),
        Cmd::Commit { paths, all, json } => Ok(Request::Commit {
            paths,
            actor,
            json,
            all,
        }),
        Cmd::Reload { paths } => Ok(Request::Reload { paths }),
        Cmd::Init
        | Cmd::Peek { .. }
        | Cmd::Outline { .. }
        | Cmd::Watch { .. }
        | Cmd::Hook { .. }
        | Cmd::Run { .. } => unreachable!("handled before build_request"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Cli, TOP_AFTER_HELP, shown};
    use clap::CommandFactory;

    /// The top help lists commands by hand, so a new command must be added there.
    #[test]
    fn top_help_lists_every_command() {
        for sub in Cli::command().get_subcommands() {
            let line = format!("    {:<9} ", sub.get_name());
            let help_line = format!("  {:<11} ", sub.get_name());
            assert!(
                TOP_AFTER_HELP.contains(&line) || TOP_AFTER_HELP.contains(&help_line),
                "{} is missing from TOP_AFTER_HELP",
                sub.get_name()
            );
        }
    }

    #[test]
    fn only_a_terminal_loses_the_control_characters() {
        let text = "+a\u{1b}[2K\tb\r\nc\r";
        assert_eq!(shown(text, false), text);
        assert_eq!(shown(text, true), "+a\u{fffd}[2K\tb\nc\u{fffd}");
    }
}
