use std::path::Path;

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
