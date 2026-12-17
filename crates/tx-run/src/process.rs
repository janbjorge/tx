//! Start a command in its own process group, with a watchdog (D2).

use rustix::process::{Pid, Signal, kill_process_group};
use signal_hook::consts::{SIGCHLD, SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use tx_app::{Command as RunCommand, RunOutcome};

/// A command that runs, and the watchdog that guards it.
///
/// The watchdog is a shell in its own process group. Only this value holds
/// the write end of its stdin pipe. When `tx` dies, the pipe closes and the
/// shell kills the process group of the command. A process that the
/// command forks while the signal is on its way can escape the first
/// kill. So the shell sends the signal again until no member is left.
/// The shell then ends, and so it shows that the group is gone.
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
    /// Wait until the watchdog ends, which is when the group is gone.
    pub fn simulate_tx_death(&mut self) {
        drop(self.watchdog.stdin.take());
        let _ = self.watchdog.wait();
    }

    pub fn try_wait(&mut self) -> Result<Option<RunOutcome>, String> {
        match self.child.try_wait() {
            Ok(Some(status)) => self.finish(status).map(Some),
            Ok(None) => Ok(None),
            Err(err) => Err(format!("cannot wait for the command: {err}")),
        }
    }

    /// Forward SIGINT, SIGTERM and SIGHUP to the process group of the command
    /// and wait for it. A terminal sends Ctrl-C to its own foreground group
    /// only, and the command has another group. SIGCHLD wakes the wait.
    pub fn wait(mut self) -> Result<RunOutcome, String> {
        let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP, SIGCHLD])
            .map_err(|err| format!("cannot catch signals: {err}"))?;
        loop {
            if let Some(outcome) = self.try_wait()? {
                return Ok(outcome);
            }
            for signal in signals.wait() {
                if signal != SIGCHLD {
                    self.forward(signal);
                }
            }
        }
    }

    fn forward(&self, signal: i32) {
        let group = i32::try_from(self.child.id()).ok().and_then(Pid::from_raw);
        if let (Some(group), Some(signal)) = (group, Signal::from_named_raw(signal)) {
            let _ = kill_process_group(group, signal);
        }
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
        .arg(format!(
            "read _; while kill -KILL -- -{group} 2>/dev/null; do sleep 0.05; done"
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
}
