//! `tx run -- <cmd>`: pick the sandbox backend of this OS and run the command
//! on a view of the staged edits of one agent (ADR-0014).

use anyhow::{Result, anyhow};
use std::path::Path;

/// Run `cmd` and return its exit code: the code of the command, or 128 + the
/// number of the signal that ended it.
pub(crate) fn run_command(root: &Path, actor: &str, cmd: &[String]) -> Result<i32> {
    let root = std::fs::canonicalize(root)?;
    let cwd = std::fs::canonicalize(std::env::current_dir()?)?;
    if !cwd.starts_with(&root) {
        return Err(anyhow!(
            "tx run starts the command inside the workspace root {}; the current directory is outside it",
            root.display()
        ));
    }
    let mut session = tx_local::LocalSession::open(&root)?;
    #[cfg(target_os = "macos")]
    {
        let sandbox = tx_sandbox::macos::MacosSandbox::new(root, actor, cwd);
        session.run_view(actor, &sandbox, cmd)
    }
    #[cfg(target_os = "linux")]
    {
        let sandbox = tx_sandbox::linux::LinuxSandbox::new(root, actor.to_string(), cwd);
        session.run_view(actor, &sandbox, cmd)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (&mut session, actor, cmd);
        Err(anyhow!("tx run supports macOS and Linux only"))
    }
}
