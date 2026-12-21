use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use tx_sandbox::supervisor::run;

fn sh(script: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), script.into()]
}

#[test]
fn exit_code_passes_through() {
    assert_eq!(run(&sh("exit 7"), Path::new("/"), &[]), 7);
}

#[test]
fn child_killed_by_sigterm_gives_143() {
    assert_eq!(run(&sh("kill -TERM $$"), Path::new("/"), &[]), 143);
}

#[test]
fn env_and_cwd_reach_the_child() {
    let env = [("TX_PROBE".to_string(), "5".to_string())];
    let script = "test \"$TX_PROBE\" = 5 && test \"$(pwd -P)\" = \"$(cd /tmp && pwd -P)\"";
    assert_eq!(run(&sh(script), Path::new("/tmp"), &env), 0);
}

#[test]
fn missing_program_gives_127() {
    let cmd = vec!["tx-no-such-program".to_string()];
    assert_eq!(run(&cmd, Path::new("/"), &[]), 127);
}

#[test]
fn a_background_process_of_the_command_does_not_outlive_the_run() {
    let pid_file = std::env::temp_dir().join(format!("tx-sandbox-bg-{}.pid", std::process::id()));
    let script = format!("sleep 30 & echo $! > {}", pid_file.display());
    assert_eq!(run(&sh(&script), Path::new("/"), &[]), 0);
    let pid = std::fs::read_to_string(&pid_file).expect("pid file");
    std::fs::remove_file(&pid_file).expect("remove pid file");
    // A killed process can stay a zombie until its parent reaps it.
    let gone = (0..50).any(|_| {
        thread::sleep(Duration::from_millis(100));
        let state = Command::new("ps")
            .args(["-o", "stat=", "-p", pid.trim()])
            .output()
            .expect("ps");
        let state = String::from_utf8_lossy(&state.stdout);
        state.trim().is_empty() || state.trim().starts_with('Z')
    });
    assert!(gone, "background process {} still runs", pid.trim());
}
