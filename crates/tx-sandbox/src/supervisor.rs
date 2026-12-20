//! Runs a command in its own process group and forwards SIGINT and SIGTERM.

use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::Command;
use std::thread;

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

const SPAWN_FAILED: i32 = 127;

/// Runs `cmd` in `cwd` and returns its exit code, or 128 + the signal number.
///
/// Spawn and wait happen on the calling thread: on Linux a child spawned from
/// a thread that exits receives PDEATHSIG from the sandbox runtime.
pub fn run(cmd: &[String], cwd: &Path, env: &[(String, String)]) -> i32 {
    let Some((program, args)) = cmd.split_first() else {
        eprintln!("tx: empty command");
        return SPAWN_FAILED;
    };
    // Register before spawn so a signal in the spawn window is queued, not lost.
    let Ok(mut signals) = Signals::new([SIGINT, SIGTERM]) else {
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
    let group = i32::try_from(child.id()).map_or(None, |pid| Some(Pid::from_raw(pid)));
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
    let status = child.wait();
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
