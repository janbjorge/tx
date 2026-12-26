//! Runs a command in its own process group and forwards SIGHUP, SIGINT and SIGTERM.

use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;

use nix::sys::signal::{SigSet, Signal, killpg};
use nix::unistd::{Pid, getpgrp, tcgetpgrp, tcsetpgrp};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

const SPAWN_FAILED: i32 = 127;

/// Runs `cmd` in `cwd` and returns its exit code, or 128 + the signal number.
/// When the command ends, the processes it left in its group get SIGTERM.
///
/// Spawn and wait happen on the calling thread: on Linux a child spawned from
/// a thread that exits receives PDEATHSIG from the sandbox runtime.
pub fn run(cmd: &[String], cwd: &Path, env: &[(String, String)]) -> i32 {
    let Some((program, args)) = cmd.split_first() else {
        eprintln!("tx: empty command");
        return SPAWN_FAILED;
    };
    // Register before spawn so a signal in the spawn window is queued, not lost.
    let Ok(mut signals) = Signals::new([SIGHUP, SIGINT, SIGTERM]) else {
        eprintln!("tx: cannot install signal handlers");
        return SPAWN_FAILED;
    };
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd).process_group(0);
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("tx: cannot run {program}: {error}");
            return SPAWN_FAILED;
        }
    };
    let group = i32::try_from(child.id()).ok().map(Pid::from_raw);
    let _watcher = group.and_then(Watcher::start);
    let handle = signals.handle();
    let forwarder = thread::spawn(move || {
        for raw in signals.forever() {
            let (Some(group), Ok(signal)) = (group, Signal::try_from(raw)) else {
                continue;
            };
            // The group can be gone already; nothing is left to signal then.
            let _ = killpg(group, signal);
        }
    });
    // A background group stops when it reads the terminal (SIGTTIN), so a
    // foreground `tx` hands the terminal to the command while it runs.
    // In a pipeline, a pager after `tx` needs the terminal too.
    // shortcut: a piped command cannot read the terminal, pass it on when someone needs that.
    let foreground =
        tcgetpgrp(std::io::stdin()).is_ok_and(|owner| owner == getpgrp()) && !stdout_is_pipe();
    if foreground && let Some(group) = group {
        hand_terminal(group);
        // The command can stop on SIGTTIN before the handover.
        let _ = killpg(group, Signal::SIGCONT);
    }
    let status = child.wait();
    if foreground {
        hand_terminal(getpgrp());
    }
    if let Some(group) = group {
        // Linux ends them with the pid namespace; macOS has none.
        let _ = killpg(group, Signal::SIGTERM);
    }
    handle.close();
    let _ = forwarder.join();
    match status {
        Ok(status) => status
            .code()
            .or_else(|| status.signal().map(|number| 128 + number))
            .unwrap_or(SPAWN_FAILED),
        Err(error) => {
            eprintln!("tx: wait failed: {error}");
            SPAWN_FAILED
        }
    }
}

/// Kills the group of the command when `tx` dies: its pipe then ends without
/// a line. macOS does not end a process when its parent dies.
struct Watcher(Child);

impl Watcher {
    fn start(group: Pid) -> Option<Self> {
        Command::new("/bin/sh")
            .args(["-c", "read -r line || kill -KILL -- \"-$1\"", "sh"])
            .arg(group.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // A signal to the group of `tx` must not end the watcher.
            .process_group(0)
            .spawn()
            .ok()
            .map(Self)
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Some(mut pipe) = self.0.stdin.take() {
            let _ = pipe.write_all(b"\n");
        }
        let _ = self.0.wait();
    }
}

fn stdout_is_pipe() -> bool {
    let stdout = std::io::stdout().as_fd().try_clone_to_owned();
    stdout
        .and_then(|fd| File::from(fd).metadata())
        .is_ok_and(|meta| meta.file_type().is_fifo())
}

/// Makes `group` the foreground group of the terminal on stdin. SIGTTOU is
/// blocked, because the call from a background group stops `tx` otherwise.
// shortcut: Ctrl-Z stops the command and `tx` waits until it continues, report the stop when someone needs job control.
fn hand_terminal(group: Pid) {
    let mut ttou = SigSet::empty();
    ttou.add(Signal::SIGTTOU);
    let _ = ttou.thread_block();
    // A closed terminal leaves the command without it; nothing else to do.
    let _ = tcsetpgrp(std::io::stdin(), group);
    let _ = ttou.thread_unblock();
}
