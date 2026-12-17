mod gc_cmd;
mod hook;
mod run_cmd;

use anyhow::{Result, anyhow};
use clap::{Parser, Subcommand};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process;
use std::sync::mpsc;
use std::time::Duration;
use tx_domain::protocol::{FileSummary, Request, StagedFile};
use tx_domain::quickfix::{format_diff_quickfix, format_status_quickfix};

const TOP_AFTER_HELP: &str = "\
Workflow:
  1. tx find 'pattern'                 # path@vN header, then LINE:TEXT hits
  2. tx peek path 40..80               # narrow span as LINE|TEXT
  3. tx exec <<'TX'                    # stage a program in RAM as one transaction
     sub
       file
         | a.rs
       target
         | all lines
       find
         | old_name
       with
         | new_name
       expect
         | 1
     end
     TX
  4. tx commit                         # write staged buffers to disk

Program verbs: replace, delete, insert, move, sub, create. tx exec --help prints the notation.
Line numbers from path@vN stay valid after edits to other lines; tx rebases them.
Review on demand: tx diff, tx status.
Blocks: indent:<line>, brace:<line>, bracket:<line>, paren:<line>, para:<line>
Exit codes: 0 ok, 2 conflict/mismatch or usage error, 3 request/I/O failure, 4 stale on disk
tx run exit codes: the code of the command, or 125 tx failed, 126 command cannot run, 127 not found";

const PEEK_AFTER_HELP: &str = "\
Examples:
  tx peek src/lib.rs 1..40
  tx peek src/lib.rs --block brace:42
  tx peek app.py --block indent:15";

#[derive(Parser)]
#[command(
    name = "tx",
    version,
    about = "File-agnostic transactional editor for agents & humans (RAM-first, verified spans, live watch)",
    after_help = TOP_AFTER_HELP
)]
struct Cli {
    /// Workspace root, a folder with .tx/ (default: the nearest one at or above the current dir)
    #[arg(long, global = true, env = "TX_ROOT")]
    root: Option<PathBuf>,

    /// Actor name recorded on transactions (default: agent)
    #[arg(long, global = true, env = "TX_AGENT")]
    agent: Option<String>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Make the current folder (or --root) a workspace: create .tx/ for its state
    Init,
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
    /// Stage a program in the strict edit notation from stdin as one transaction
    #[command(after_help = tx_app::exec_reference())]
    Exec {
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
    ///
    /// A bare undo refuses when another agent staged the latest transaction.
    /// Pass its id to undo it.
    Undo { tx_id: Option<u64> },
    /// Write staged buffers to disk, each file atomically
    ///
    /// A bare commit takes the files you staged. A file that also holds
    /// another agent's staged edits is refused; --all writes it anyway.
    Commit {
        paths: Vec<String>,
        /// Also write other agents' staged edits in these files
        #[arg(long)]
        all: bool,
        /// Emit structured JSON summary (files modified, line counts, tx IDs)
        #[arg(long)]
        json: bool,
    },
    /// Reload buffer(s) from disk
    Reload { paths: Vec<String> },
    /// Run a command against the staged edits of one agent
    ///
    /// The command sees the files on disk with the staged edits of the agent.
    /// It writes to a private copy, so the files on disk do not change.
    /// Each Git-tracked file that the command changes becomes a staged edit.
    /// Use `tx commit` to write those edits to disk.
    ///
    /// Exit code: the code of the command. 125 means that tx failed. 126 means
    /// that the command cannot run. 127 means that it was not found. A signal
    /// that stops the command also stops tx. tx sends SIGINT, SIGTERM and
    /// SIGHUP to the command. Only macOS works now.
    Run {
        /// The program and its arguments, after `--`
        #[arg(required = true, num_args = 1.., trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Remove the views of `tx run`
    ///
    /// A view whose run is in progress stays, and tx names it on stderr.
    /// The next `tx run` builds a removed view again. With `--agent`, tx
    /// removes only the view of that agent. `TX_AGENT` does the same.
    ///
    /// Exit code: 0 success, 3 I/O error.
    Gc,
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
    /// `PreToolUse` guard that redirects existing-file edits to tx when `TX_ENFORCE=1`
    Hook {
        /// Enforce even when `TX_ENFORCE` is not set
        #[arg(long)]
        enforce: bool,
    },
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

fn build_exec_request(actor: String, intent: String, diff: bool) -> Result<Request> {
    Ok(Request::Exec {
        program: read_stdin_string()?,
        actor,
        intent,
        diff,
    })
}

fn read_stdin_string() -> Result<String> {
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
            "no program on stdin after {secs}s; pass it as a heredoc: tx exec <<'TX' ... TX \
             (TX_EXEC_STDIN_TIMEOUT=0 waits forever)"
        )),
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("tx error: {err}");
        process::exit(3);
    }
}

/// A reader that closes the pipe early (`tx peek ... | head`) is a normal end. The request is
/// already done, so the exit code stays the one it earned.
pub(crate) fn print_reply(text: &str) {
    let mut stdout = io::stdout().lock();
    if let Err(err) = stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        && err.kind() != io::ErrorKind::BrokenPipe
    {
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

fn run() -> Result<()> {
    let cli = Cli::parse();

    if let Cmd::Hook { enforce } = cli.cmd {
        let actor = resolve_actor(cli.agent);
        let code = hook::run_hook(enforce, cli.root.as_deref(), &actor);
        if code != 0 {
            process::exit(code);
        }
        return Ok(());
    }

    if let Cmd::Run { command } = &cli.cmd {
        let actor = resolve_actor(cli.agent.clone());
        process::exit(run_cmd::run(cli.root.as_deref(), &actor, command));
    }

    if matches!(cli.cmd, Cmd::Gc) {
        process::exit(gc_cmd::run(cli.root.as_deref(), cli.agent.as_deref()));
    }

    if matches!(cli.cmd, Cmd::Init) {
        let dir = match cli.root {
            Some(dir) => dir,
            None => std::env::current_dir()?,
        };
        let resp = tx_local::init_workspace(&dir)?;
        print_reply(&resp.output);
        process::exit(resp.exit_code);
    }

    let root = match tx_local::resolve_root(cli.root.as_deref(), &std::env::current_dir()?) {
        Ok(root) => root,
        Err(err) => {
            eprintln!("tx error: {err:#}");
            process::exit(2);
        }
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

    let actor = resolve_actor(cli.agent);
    let req = build_request(cli.cmd, actor)?;
    let resp = tx_local::send_local(&root, req)?;
    print_reply(&resp.output);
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
    let resp = tx_local::send_local(
        root,
        Request::NetDiff {
            by,
            path: path_filter.map(str::to_string),
        },
    )?;
    if resp.exit_code != 0 {
        print_reply(&resp.output);
        process::exit(resp.exit_code);
    }
    let files: Vec<FileSummary> = resp
        .data
        .ok_or_else(|| anyhow!("net_diff returned no payload"))
        .and_then(|val| Ok(serde_json::from_value(val)?))?;
    let rendered = match mode {
        QuickfixMode::Status => format_status_quickfix(&files),
        QuickfixMode::Diff => format_diff_quickfix(&files),
    };
    print_reply(&rendered);
    Ok(())
}

fn run_open(
    root: &std::path::Path,
    path: String,
    explicit_editor: Option<&str>,
    line: Option<usize>,
    no_diff: bool,
) -> Result<()> {
    let resp = tx_local::send_local(root, Request::GetStagedFile { path })?;
    if resp.exit_code != 0 {
        print_reply(&resp.output);
        process::exit(resp.exit_code);
    }
    let staged: StagedFile = resp
        .data
        .ok_or_else(|| anyhow!("get_staged_file returned no payload"))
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
    print_reply(&format!(
        "OK opened {}@v{} ({})\n",
        staged.path,
        staged.version,
        spec.display_name()
    ));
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
        Cmd::Exec { intent, diff } => build_exec_request(actor, intent, diff),
        Cmd::Status { json, .. } => Ok(Request::Status { json }),
        Cmd::Log { limit, json, by } => Ok(Request::Log { limit, json, by }),
        Cmd::Agents { json } => Ok(Request::Agents { json }),
        Cmd::Diff { path, tx, by, .. } => Ok(Request::Diff {
            path,
            tx_id: tx,
            by,
        }),
        Cmd::Undo { tx_id } => Ok(Request::Undo { tx_id, actor }),
        Cmd::Commit { paths, all, json } => Ok(Request::Commit {
            paths,
            actor,
            json,
            all,
        }),
        Cmd::Reload { paths } => Ok(Request::Reload { paths }),
        Cmd::Init
        | Cmd::Run { .. }
        | Cmd::Gc
        | Cmd::Watch { .. }
        | Cmd::Open { .. }
        | Cmd::Hook { .. } => {
            unreachable!("handled before build_request")
        }
    }
}
