//! `tx run` (ADR-0013): run a command in the view of one agent.
//!
//! The command owns stdout. `tx` writes its own messages to stderr only.

use std::path::Path;

/// The exit code for a failure of `tx` itself (D9).
const TX_FAILED: i32 = 125;

#[cfg(not(target_os = "macos"))]
pub(crate) fn run(_root: Option<&Path>, _agent: &str, _argv: &[String]) -> i32 {
    eprintln!("tx run: this platform is not supported yet");
    TX_FAILED
}

#[cfg(target_os = "macos")]
pub(crate) fn run(root: Option<&Path>, agent: &str, argv: &[String]) -> i32 {
    match run_in_view(root, agent, argv) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("tx run: {message}");
            TX_FAILED
        }
    }
}

#[cfg(target_os = "macos")]
fn run_in_view(root: Option<&Path>, agent: &str, argv: &[String]) -> Result<i32, String> {
    use tx_app::{Command, Job};
    use tx_run::{GitTracked, MacViewHost};

    let cwd =
        std::env::current_dir().map_err(|err| format!("cannot read the current dir: {err}"))?;
    let root = tx_local::resolve_root(root, &cwd).map_err(|err| format!("{err:#}"))?;
    let relative = relative_cwd(&root, &cwd)?;
    let Some((program, rest)) = argv.split_first() else {
        return Err("no command".to_string());
    };
    let command = Command {
        program: program.clone(),
        args: rest.to_vec(),
    };
    let host = MacViewHost::new(root.clone(), relative);
    let tracked = GitTracked::new(root.clone());
    let job = Job {
        agent,
        command: &command,
    };
    let report =
        tx_local::run_local(&root, &host, &tracked, &job).map_err(|err| format!("{err:#}"))?;
    if let Some(error) = &report.error {
        match report.outcome {
            Some(outcome) => eprintln!("tx run: {error} ({outcome})"),
            None => eprintln!("tx run: {error}"),
        }
    } else if let Some(line) = summary(&report) {
        eprintln!("{line}");
    }
    if let Some(signal) = report.signal() {
        // The default action ends tx, so the parent shell sees the same signal.
        // It returns only when that fails, and then the exit code says it.
        let _ = signal_hook::low_level::emulate_default_handler(signal);
    }
    Ok(report.exit_code())
}

/// The directory of the caller below the workspace root. Both paths go
/// through `canonicalize`, because a temporary dir can be a symlink.
#[cfg(target_os = "macos")]
fn relative_cwd(root: &Path, cwd: &Path) -> Result<std::path::PathBuf, String> {
    let canonical = |path: &Path| {
        path.canonicalize()
            .map_err(|err| format!("cannot resolve {}: {err}", path.display()))
    };
    let (root, cwd) = (canonical(root)?, canonical(cwd)?);
    let relative = cwd
        .strip_prefix(&root)
        .map_err(|_| format!("{} is outside {}", cwd.display(), root.display()))?;
    Ok(relative.to_path_buf())
}

/// One line for stderr: the files that write-back staged and skipped.
#[cfg(target_os = "macos")]
fn summary(report: &tx_app::RunReport) -> Option<String> {
    use tx_domain::view::SkipReason;

    if report.staged.is_empty() && report.skipped.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !report.staged.is_empty() {
        let mut names = Vec::new();
        for path in &report.staged {
            names.push(path.display().to_string());
        }
        parts.push(format!("staged {}", names.join(", ")));
    }
    if !report.skipped.is_empty() {
        let mut names = Vec::new();
        for (path, reason) in &report.skipped {
            let why = match reason {
                SkipReason::NotText => "not text",
                SkipReason::Removed => "removed",
                SkipReason::Symlink => "symlink",
            };
            names.push(format!("{} ({why})", path.display()));
        }
        parts.push(format!("skipped {}", names.join(", ")));
    }
    Some(format!("tx run: {}", parts.join("; ")))
}
