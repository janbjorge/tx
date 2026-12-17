//! Start a command in its own process group, with a watchdog (D2).

use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use tx_app::{Command as RunCommand, RunOutcome};

/// A command that runs, and the watchdog that guards it.
///
/// The watchdog is a shell in its own process group. Only this value holds
/// the write end of its stdin pipe. When `tx` dies, the pipe closes and the
/// shell kills the process group of the command.
#[derive(Debug)]
pub struct Running {
    child: Child,
    watchdog: Child,
}

/// The result of an attempt to start a command.
#[derive(Debug)]
pub enum Start {
    Running(Running),
    /// The command never started: not found, or not executable.
    Ended(RunOutcome),
}

impl Running {
    /// The process group of the command.
    pub fn group(&self) -> u32 {
        self.child.id()
    }

    /// Close the pipe of the watchdog, as the death of `tx` does.
    pub fn simulate_tx_death(&mut self) {
        drop(self.watchdog.stdin.take());
    }

    pub fn try_wait(&mut self) -> Result<Option<RunOutcome>, String> {
        match self.child.try_wait() {
            Ok(Some(status)) => self.finish(status).map(Some),
            Ok(None) => Ok(None),
            Err(err) => Err(format!("cannot wait for the command: {err}")),
        }
    }

    pub fn wait(mut self) -> Result<RunOutcome, String> {
        let status = self
            .child
            .wait()
            .map_err(|err| format!("cannot wait for the command: {err}"))?;
        self.finish(status)
    }

    /// End the watchdog first. Its pipe must not close while it still runs,
    /// because it would kill a process group that the system can reuse.
    fn finish(&mut self, status: ExitStatus) -> Result<RunOutcome, String> {
        let _ = self.watchdog.kill();
        let _ = self.watchdog.wait();
        if let Some(code) = status.code() {
            return Ok(RunOutcome::Exited(code));
        }
        status
            .signal()
            .map(RunOutcome::Signaled)
            .ok_or_else(|| "the command ended with an unknown status".to_string())
    }
}

pub(crate) fn start(cwd: &Path, command: &RunCommand) -> Result<Start, String> {
    let spawned = Command::new(&command.program)
        .args(&command.args)
        .current_dir(cwd)
        .env("PWD", cwd)
        .process_group(0)
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(Start::Ended(RunOutcome::NotFound));
        }
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            return Ok(Start::Ended(RunOutcome::NotExecutable));
        }
        Err(err) => return Err(format!("cannot start {}: {err}", command.program)),
    };
    match spawn_watchdog(child.id()) {
        Ok(watchdog) => Ok(Start::Running(Running { child, watchdog })),
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(format!("cannot start the watchdog: {err}"))
        }
    }
}

fn spawn_watchdog(group: u32) -> io::Result<Child> {
    Command::new("sh")
        .arg("-c")
        .arg(format!("read _; kill -KILL -- -{group}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
}
