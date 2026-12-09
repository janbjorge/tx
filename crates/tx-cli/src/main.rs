mod hook;

use anyhow::{Result, anyhow};
use clap::{Parser, Subcommand};
use std::io::{self, Read};
use std::path::PathBuf;
use std::process;
use tx_domain::protocol::{EditOp, FileSummary, Request, StagedFile};
use tx_domain::quickfix::{format_diff_quickfix, format_status_quickfix};

const TOP_AFTER_HELP: &str = "\
Workflow:
  1. tx find 'pattern'                 # path@vN header, then LINE:TEXT hits
  2. tx peek path 40..80               # narrow span as LINE|TEXT
  3. tx replace path@v1 42..45 --start 'fn f' --end '}' <<'EOF'
     ...
     EOF                               # stage in RAM; the OK line confirms the edit
     tx sub 'old' 'new' a.rs b.rs      # regex substitution across files
  4. tx commit                         # write staged buffers to disk

Line numbers from path@vN stay valid after edits to other lines; tx rebases them.
Review on demand: tx diff, tx status.
Blocks: indent:<line>, brace:<line>, bracket:<line>, paren:<line>, para:<line>
Exit codes: 0 ok, 2 conflict/mismatch (returns viewport), 3 bad args/I/O, 4 stale on disk";

const PEEK_AFTER_HELP: &str = "\
Examples:
  tx peek src/lib.rs 1..40
  tx peek src/lib.rs --block brace:42
  tx peek app.py --block indent:15";

const REPLACE_AFTER_HELP: &str = "\
Examples:
  tx replace src/lib.rs@v1 10..15 --start 'fn run' --end '}' <<'EOF'
  fn run() {}
  EOF
  tx replace app.py@v1 --block indent:12 --match 'def run' <<'EOF'
  def run():
      return 1
  EOF";

const INSERT_AFTER_HELP: &str = "\
Examples:
  tx insert src/lib.rs@v1 after:10 --match 'use std::fs;' <<'EOF'
  use std::io;
  EOF
  tx insert src/lib.rs@v1 before:1 --raw <<'EOF'
  // header
  EOF";

const DELETE_AFTER_HELP: &str = "\
Examples:
  tx delete src/lib.rs@v1 20..25 --start 'fn old' --end '}'
  tx delete src/lib.rs@v1 --block brace:20 --match 'fn old'";

const MOVE_AFTER_HELP: &str = "\
Examples:
  tx move src/lib.rs@v1 20..30 --start 'fn helper' --end '}' --to src/util.rs@v1 --to-pos after:5
  tx move src/lib.rs@v1 --block brace:20 --to src/lib.rs@v1 --to-pos before:1 --to-match 'use '";

const BATCH_AFTER_HELP: &str = r#"Reads JSON from stdin: {"ops": [<EditOp>, ...]}. All ops succeed or none apply.
Ops can share one version; each op rebases across the earlier ops.

EditOp variants (tagged by "op"):
  replace: {"op":"replace","path":"a.rs","version":1,"start":10,"end":12,"start_match":"fn f","end_match":"}","text":"..."}
  insert:  {"op":"insert","path":"a.rs","version":1,"pos":"after:10","match":"use ","raw":false,"text":"..."}
  delete:  {"op":"delete","path":"a.rs","version":1,"block":"brace:10","match":"fn old"}
  move:    {"op":"move","path":"a.rs","version":1,"block":"brace:10","to_path":"b.rs","to_version":1,"to_pos":"after:1"}
  sub:     {"op":"sub","path":"a.rs","version":1,"pattern":"old_(\\w+)","replacement":"new_$1","start":10,"end":40,"expect":3}

Optional match fields may be omitted. Replace, delete, and move accept either start+end or block.
Sub accepts optional start+end (whole file when omitted) and an optional per-op expect count.
A top-level "expect_subs":N requires N substitutions in total across all sub ops."#;

const SUB_AFTER_HELP: &str = "\
Replaces every match on each line in scope. Line counts never change.
PATTERN uses the same regex engine as `tx find`. REPLACEMENT accepts $1 and ${name}.
Use ${1}_suffix when text follows a group, and $$ for a literal dollar sign.
All targets form one transaction. These results reject it with exit 2: zero matches
in a target (NO MATCH), a wrong --expect total (MISMATCH), no changed line (NO CHANGE).
Without --span, sub scans the whole current file and ignores @vN.

Examples:
  tx sub 'old_name' 'new_name' src/a.rs src/b.rs src/c.rs --expect 7
  tx sub 'get_(\\w+)' 'fetch_$1' src/api.rs@v3 --span 40..90
  tx sub '\\bfoo\\b' 'bar' src/lib.rs --diff";

#[derive(Parser)]
#[command(
    name = "tx",
    version,
    about = "File-agnostic transactional editor for agents & humans (RAM-first, verified spans, live watch)",
    after_help = TOP_AFTER_HELP
)]
struct Cli {
    /// Workspace root directory (defaults to current dir)
    #[arg(long, global = true, env = "TX_ROOT")]
    root: Option<PathBuf>,

    /// Actor name recorded on transactions
    #[arg(long, global = true, env = "TX_AGENT", default_value = "agent")]
    agent: String,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args)]
struct TargetArgs {
    /// File path with buffer version: path@vN (path alone means @v1)
    target: String,
    /// Line range (start..end) or single line (N); omit when using --block
    span: Option<String>,
    /// Text the start line contains; snaps to a unique match within 2 lines
    #[arg(long)]
    start: Option<String>,
    /// Text the end line contains; snaps like --start
    #[arg(long)]
    end: Option<String>,
    /// Structural block selector: indent:N, brace:N, bracket:N, paren:N, or para:N
    #[arg(long)]
    block: Option<String>,
    /// Text the block's anchor line contains; snaps like --start
    #[arg(long = "match", value_name = "TEXT")]
    block_match: Option<String>,
    /// Short human-readable reason recorded in the transaction log
    #[arg(long, default_value = "")]
    intent: String,
    /// Print the full diff instead of the boundary view
    #[arg(long)]
    diff: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Search files by regex; prints path@vN, then LINE:TEXT hits
    Find {
        /// Regular expression to search for
        pattern: String,
        /// Optional file or directory paths to narrow search
        paths: Vec<String>,
        /// Maximum number of matches to return
        #[arg(long, default_value_t = 50)]
        max: usize,
    },
    /// Read a narrow line span (40..90) or block (indent:40, brace:40, para:40)
    #[command(after_help = PEEK_AFTER_HELP)]
    Peek {
        /// File path relative to workspace root
        path: String,
        /// Line range (start..end) or single line (N)
        span: Option<String>,
        /// Structural block selector: indent:N, brace:N, bracket:N, paren:N, or para:N
        #[arg(long)]
        block: Option<String>,
    },
    /// Replace a verified line span or block (reads new text from stdin)
    #[command(after_help = REPLACE_AFTER_HELP)]
    Replace {
        #[command(flatten)]
        args: TargetArgs,
    },
    /// Insert text from stdin before:<line> or after:<line> (auto-indents unless --raw)
    #[command(after_help = INSERT_AFTER_HELP)]
    Insert {
        /// File path with buffer version: path@vN (path alone means @v1)
        target: String,
        /// Insertion anchor: before:<line> or after:<line>
        pos: String,
        /// Text the anchor line contains; snaps to a unique match within 2 lines
        #[arg(long = "match", value_name = "TEXT")]
        anchor_match: Option<String>,
        /// Disable auto-indentation of inserted lines
        #[arg(long)]
        raw: bool,
        /// Short human-readable reason recorded in the transaction log
        #[arg(long, default_value = "")]
        intent: String,
        /// Print the full diff instead of the boundary view
        #[arg(long)]
        diff: bool,
    },
    /// Delete a verified line span or block
    #[command(after_help = DELETE_AFTER_HELP)]
    Delete {
        #[command(flatten)]
        args: TargetArgs,
    },
    /// Move a span or block to another position (same or cross-file)
    #[command(after_help = MOVE_AFTER_HELP)]
    Move {
        #[command(flatten)]
        args: TargetArgs,
        /// Destination file with version: path@vN (path alone means @v1)
        #[arg(long)]
        to: String,
        /// Destination anchor: before:<line> or after:<line>
        #[arg(long)]
        to_pos: String,
        /// Text the destination anchor line contains; snaps like --start
        #[arg(long)]
        to_match: Option<String>,
    },
    /// Regex-substitute on every matching line of one or more files (one transaction)
    #[command(after_help = SUB_AFTER_HELP)]
    Sub {
        /// Regular expression applied to each line (same engine as find)
        #[arg(allow_hyphen_values = true)]
        pattern: String,
        /// Replacement text; $1 and ${name} insert capture groups
        #[arg(allow_hyphen_values = true)]
        replacement: String,
        /// File targets: path or path@vN (@vN matters only with --span)
        #[arg(required = true)]
        targets: Vec<String>,
        /// Limit the scope to a line range (start..end) or line (N) in @vN coordinates; one target only
        #[arg(long)]
        span: Option<String>,
        /// Require exactly N substitutions in total across all targets
        #[arg(long, value_name = "N")]
        expect: Option<usize>,
        /// Short human-readable reason recorded in the transaction log
        #[arg(long, default_value = "")]
        intent: String,
        /// Print the full diff after the OK lines
        #[arg(long)]
        diff: bool,
    },
    /// Apply atomic multi-file JSON ops from stdin: {"ops":[...]}
    #[command(after_help = BATCH_AFTER_HELP)]
    Batch {
        /// Short human-readable reason recorded in the transaction log
        #[arg(long, default_value = "")]
        intent: String,
        /// Print the full diff instead of the boundary view
        #[arg(long)]
        diff: bool,
    },
    /// Show dirty buffers and staged tx count
    Status {
        #[arg(long)]
        json: bool,
        /// Emit Vim/Neovim quickfix lines (path:line:col: message)
        #[arg(long, conflicts_with = "json")]
        qf: bool,
    },
    /// Show transaction log (optionally filtered by actor)
    Log {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        by: Option<String>,
    },
    /// List actors and their staged/committed change summaries
    Agents {
        #[arg(long)]
        json: bool,
    },
    /// Show estimated token savings (bytes/4) for this daemon session
    Stats {
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
        /// Filter metrics to a single actor
        #[arg(long)]
        by: Option<String>,
        /// Reset session counters to zero
        #[arg(long)]
        reset: bool,
    },
    /// Show unified diff of staged edits (optionally by file, tx, or actor)
    Diff {
        path: Option<String>,
        #[arg(long)]
        tx: Option<u64>,
        #[arg(long)]
        by: Option<String>,
        /// Emit Vim/Neovim quickfix lines (path:line:col: message)
        #[arg(long, conflicts_with = "tx")]
        qf: bool,
    },
    /// Undo latest (or specified) staged transaction in RAM
    Undo { tx_id: Option<u64> },
    /// Atomically write staged buffers to disk
    Commit {
        paths: Vec<String>,
        /// Emit structured JSON summary (files modified, line counts, tx IDs)
        #[arg(long)]
        json: bool,
    },
    /// Export staged edits as unified patch or .tar.gz of numbered patches
    Export {
        #[arg(long)]
        tar: Option<String>,
        #[arg(long, conflicts_with = "tar")]
        patch: bool,
        #[arg(long)]
        by: Option<String>,
    },
    /// Reload buffer(s) from disk
    Reload { paths: Vec<String> },
    /// Live human TUI watching agent edits and focus
    Watch {
        #[arg(long)]
        follow: Option<String>,
        /// Session name used to save and restore TUI view state
        #[arg(long, default_value = "default")]
        session: String,
    },
    /// Open a staged file preview in Neovim, Zed, or `$TX_EDITOR`
    Open {
        /// File path relative to workspace root
        path: String,
        /// Editor command (nvim, zed, or custom command; overrides `$TX_EDITOR`/`$VISUAL`/`$EDITOR`)
        #[arg(long)]
        editor: Option<String>,
        /// Jump to 1-based line number
        #[arg(long, value_name = "N")]
        line: Option<usize>,
        /// Open only the staged preview instead of a diff against disk
        #[arg(long)]
        no_diff: bool,
    },
    /// Stop the background daemon for this workspace
    Shutdown,
    /// `PreToolUse` guard that redirects existing-file edits to tx when `TX_ENFORCE=1`
    Hook {
        /// Enforce even when `TX_ENFORCE` is not set
        #[arg(long)]
        enforce: bool,
    },
    #[command(name = "__daemon", hide = true)]
    InternalDaemon {
        #[arg(long)]
        root: PathBuf,
    },
}

#[derive(serde::Deserialize)]
struct BatchInput {
    ops: Vec<EditOp>,
    #[serde(default)]
    expect_subs: Option<usize>,
}

fn parse_target(raw: &str) -> Result<(String, u64)> {
    if let Some((path, ver)) = raw.rsplit_once("@v")
        && !path.is_empty()
        && !ver.is_empty()
        && ver.bytes().all(|byte| byte.is_ascii_digit())
    {
        let version: u64 = ver
            .parse()
            .map_err(|_| anyhow!("invalid version '@v{ver}' in '{raw}'"))?;
        return Ok((path.to_string(), version));
    }
    Ok((raw.to_string(), 1))
}

fn parse_span(raw: &str) -> Result<(usize, usize)> {
    if let Some((left, right)) = raw.split_once("..") {
        let start: usize = left
            .parse()
            .map_err(|_| anyhow!("invalid start line '{left}'"))?;
        let end: usize = right
            .parse()
            .map_err(|_| anyhow!("invalid end line '{right}'"))?;
        Ok((start, end))
    } else {
        let line: usize = raw
            .parse()
            .map_err(|_| anyhow!("invalid span '{raw}', expected start..end or line"))?;
        Ok((line, line))
    }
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

fn read_stdin_string() -> Result<String> {
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf)?;
    Ok(buf)
}

fn main() {
    if let Err(err) = run() {
        eprintln!("tx error: {err}");
        process::exit(3);
    }
}

fn run_async<F: std::future::Future<Output = Result<()>>>(fut: F) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(fut)
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    if let Cmd::InternalDaemon { root } = cli.cmd {
        return run_async(tx_daemon::run_daemon(root));
    }

    if let Cmd::Hook { enforce } = cli.cmd {
        let code = hook::run_hook(enforce);
        if code != 0 {
            process::exit(code);
        }
        return Ok(());
    }

    let root = match cli.root {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };

    if let Cmd::Watch { follow, session } = cli.cmd {
        return run_async(tx_tui::run_watch(root, follow, session));
    }

    if let Cmd::Open {
        path,
        editor,
        line,
        no_diff,
    } = cli.cmd
    {
        return run_open(&root, path, editor.as_deref(), line, no_diff);
    }

    if let Cmd::Status { qf: true, .. } = cli.cmd {
        return run_quickfix(&root, QuickfixMode::Status, None, None);
    }

    if let Cmd::Diff {
        path, by, qf: true, ..
    } = cli.cmd
    {
        return run_quickfix(&root, QuickfixMode::Diff, path.as_deref(), by);
    }

    let req = build_request(cli.cmd, cli.agent)?;
    let resp = tx_daemon::send_request_blocking(&root, &req)?;
    print!("{}", resp.output);
    if resp.exit_code != 0 {
        process::exit(resp.exit_code);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum QuickfixMode {
    Status,
    Diff,
}

fn run_quickfix(
    root: &std::path::Path,
    mode: QuickfixMode,
    path_filter: Option<&str>,
    by: Option<String>,
) -> Result<()> {
    let resp = tx_daemon::send_request_blocking(root, &Request::NetDiff { by })?;
    if resp.exit_code != 0 {
        print!("{}", resp.output);
        process::exit(resp.exit_code);
    }
    let mut files: Vec<FileSummary> = resp
        .data
        .ok_or_else(|| anyhow!("daemon returned no net_diff payload"))
        .and_then(|val| Ok(serde_json::from_value(val)?))?;
    if let Some(target_path) = path_filter {
        files.retain(|item| item.path == target_path);
    }
    let rendered = match mode {
        QuickfixMode::Status => format_status_quickfix(&files),
        QuickfixMode::Diff => format_diff_quickfix(&files),
    };
    print!("{rendered}");
    Ok(())
}

fn run_open(
    root: &std::path::Path,
    path: String,
    explicit_editor: Option<&str>,
    line: Option<usize>,
    no_diff: bool,
) -> Result<()> {
    if line == Some(0) {
        return Err(anyhow!("--line must be >= 1"));
    }
    let resp = tx_daemon::send_request_blocking(root, &Request::GetStagedFile { path })?;
    if resp.exit_code != 0 {
        print!("{}", resp.output);
        process::exit(resp.exit_code);
    }
    let staged: StagedFile = resp
        .data
        .ok_or_else(|| anyhow!("daemon returned no staged file payload"))
        .and_then(|val| Ok(serde_json::from_value(val)?))?;
    let spec = tx_tui::editor::EditorSpec::resolve(explicit_editor)?;
    let preview_path = tx_tui::editor::write_preview_file(&staged)?;
    let workspace_file = root.join(&staged.path);
    let opts = tx_tui::editor::OpenOptions {
        diff: !no_diff,
        line,
    };
    let invocation = match tx_tui::editor::build_invocation(
        &spec,
        &workspace_file,
        &preview_path,
        workspace_file.exists(),
        opts,
    ) {
        Ok(inv) => inv,
        Err(err) => {
            tx_tui::editor::cleanup_preview_file(&preview_path);
            return Err(err);
        }
    };
    let run_res = tx_tui::editor::run_blocking(&invocation);
    if spec.should_cleanup_temp() {
        tx_tui::editor::cleanup_preview_file(&preview_path);
    }
    run_res?;
    println!(
        "OK opened {}@v{} ({})",
        staged.path,
        staged.version,
        spec.display_name()
    );
    Ok(())
}

fn build_request(cmd: Cmd, actor: String) -> Result<Request> {
    match cmd {
        Cmd::Find {
            pattern,
            paths,
            max,
        } => Ok(Request::Find {
            pattern,
            paths,
            max,
            actor,
        }),
        Cmd::Peek { path, span, block } => {
            let (start, end) = parse_opt_span(span)?;
            Ok(Request::Peek {
                path,
                start,
                end,
                block,
                actor,
            })
        }
        Cmd::Batch { intent, diff } => {
            let parsed: BatchInput = serde_json::from_str(&read_stdin_string()?)?;
            Ok(Request::Batch {
                ops: parsed.ops,
                actor,
                intent,
                diff,
                expect_subs: parsed.expect_subs,
            })
        }
        Cmd::Sub {
            pattern,
            replacement,
            targets,
            span,
            expect,
            intent,
            diff,
        } => {
            let ops = build_sub_ops(&pattern, &replacement, &targets, span)?;
            Ok(Request::Batch {
                ops,
                actor,
                intent,
                diff,
                expect_subs: expect,
            })
        }
        Cmd::Status { json, .. } => Ok(Request::Status { json }),
        Cmd::Log { limit, json, by } => Ok(Request::Log { limit, json, by }),
        Cmd::Agents { json } => Ok(Request::Agents { json }),
        Cmd::Stats { json, by, reset } => Ok(Request::Stats { json, by, reset }),
        Cmd::Diff { path, tx, by, .. } => Ok(Request::Diff {
            path,
            tx_id: tx,
            by,
        }),
        Cmd::Undo { tx_id } => Ok(Request::Undo { tx_id, actor }),
        Cmd::Commit { paths, json } => Ok(Request::Commit { paths, actor, json }),
        Cmd::Export { tar, patch: _, by } => Ok(match tar {
            Some(out_path) => Request::ExportTar { out_path, by },
            None => Request::ExportPatch { by },
        }),
        Cmd::Reload { paths } => Ok(Request::Reload { paths }),
        Cmd::Shutdown => Ok(Request::Shutdown),
        edit_cmd => build_edit_request(edit_cmd, actor),
    }
}

fn build_move_op(
    args: TargetArgs,
    to: &str,
    to_pos: String,
    to_match: Option<String>,
) -> Result<(EditOp, String, bool)> {
    let (path, version) = parse_target(&args.target)?;
    let (to_path, to_version) = parse_target(to)?;
    let (start, end) = parse_opt_span(args.span)?;
    Ok((
        EditOp::Move {
            path,
            version,
            start,
            end,
            start_match: args.start,
            end_match: args.end,
            block: args.block,
            r#match: args.block_match,
            to_path,
            to_version,
            to_pos,
            to_match,
        },
        args.intent,
        args.diff,
    ))
}

fn build_replace_op(args: TargetArgs) -> Result<(EditOp, String, bool)> {
    let (path, version) = parse_target(&args.target)?;
    let (start, end) = parse_opt_span(args.span)?;
    let text = read_stdin_string()?;
    Ok((
        EditOp::Replace {
            path,
            version,
            start,
            end,
            start_match: args.start,
            end_match: args.end,
            block: args.block,
            r#match: args.block_match,
            text,
        },
        args.intent,
        args.diff,
    ))
}

fn build_edit_request(cmd: Cmd, actor: String) -> Result<Request> {
    let (op, intent, diff) = match cmd {
        Cmd::Replace { args } => build_replace_op(args)?,
        Cmd::Insert {
            target,
            pos,
            anchor_match,
            raw,
            intent,
            diff,
        } => {
            let (path, version) = parse_target(&target)?;
            let text = read_stdin_string()?;
            (
                EditOp::Insert {
                    path,
                    version,
                    pos,
                    r#match: anchor_match,
                    raw,
                    text,
                },
                intent,
                diff,
            )
        }
        Cmd::Delete { args } => {
            let (path, version) = parse_target(&args.target)?;
            let (start, end) = parse_opt_span(args.span)?;
            (
                EditOp::Delete {
                    path,
                    version,
                    start,
                    end,
                    start_match: args.start,
                    end_match: args.end,
                    block: args.block,
                    r#match: args.block_match,
                },
                args.intent,
                args.diff,
            )
        }
        Cmd::Move {
            args,
            to,
            to_pos,
            to_match,
        } => build_move_op(args, &to, to_pos, to_match)?,
        _ => unreachable!(),
    };
    Ok(Request::Batch {
        ops: vec![op],
        actor,
        intent,
        diff,
        expect_subs: None,
    })
}

fn build_sub_ops(
    pattern: &str,
    replacement: &str,
    targets: &[String],
    span: Option<String>,
) -> Result<Vec<EditOp>> {
    if span.is_some() && targets.len() != 1 {
        return Err(anyhow!("--span needs exactly one target"));
    }
    let (start, end) = parse_opt_span(span)?;
    let mut ops = Vec::with_capacity(targets.len());
    for target in targets {
        let (path, version) = parse_target(target)?;
        ops.push(EditOp::Sub {
            path,
            version,
            pattern: pattern.to_string(),
            replacement: replacement.to_string(),
            start,
            end,
            expect: None,
        });
    }
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_target_handles_plain_and_versioned_paths() {
        assert_eq!(
            parse_target("src/lib.rs").unwrap(),
            ("src/lib.rs".into(), 1)
        );
        assert_eq!(
            parse_target("src/lib.rs@v3").unwrap(),
            ("src/lib.rs".into(), 3)
        );
    }

    #[test]
    fn parse_target_preserves_at_v_inside_path_segments() {
        assert_eq!(
            parse_target("packages/@vue/core/index.ts").unwrap(),
            ("packages/@vue/core/index.ts".into(), 1)
        );
        assert_eq!(
            parse_target("packages/@vue/core/index.ts@v4").unwrap(),
            ("packages/@vue/core/index.ts".into(), 4)
        );
        assert_eq!(parse_target("@v2").unwrap(), ("@v2".into(), 1));
        assert_eq!(
            parse_target("src/lib.rs@v").unwrap(),
            ("src/lib.rs@v".into(), 1)
        );
    }

    #[test]
    fn parse_target_rejects_overflowing_version() {
        assert!(parse_target("src/lib.rs@v99999999999999999999999").is_err());
    }
}
