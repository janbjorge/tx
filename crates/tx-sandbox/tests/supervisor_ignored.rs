//! Own test binary: the helper starts the supervisor with SIGHUP ignored, as
//! `nohup` does.

use std::path::Path;
use std::process::Command;

use tx_sandbox::supervisor::run;

const HELPER_VAR: &str = "TX_IGNORED_HELPER";

#[test]
fn helper() {
    if std::env::var_os(HELPER_VAR).is_none() {
        return;
    }
    let cmd = vec![
        "sh".into(),
        "-c".into(),
        "kill -HUP $$; echo alive >&2".into(),
    ];
    std::process::exit(run(&cmd, Path::new("/"), &[]));
}

#[test]
fn a_signal_that_tx_inherits_as_ignored_stays_ignored_for_the_command() {
    let exe = std::env::current_exe().expect("test binary");
    let output = Command::new("sh")
        .args(["-c", "trap '' HUP; exec \"$0\" --exact helper --nocapture"])
        .arg(exe)
        .env(HELPER_VAR, "1")
        .output()
        .expect("sh");
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{error}");
    assert!(error.contains("alive"), "{error}");
}
