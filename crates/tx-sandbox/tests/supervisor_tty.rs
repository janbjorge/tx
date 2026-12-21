//! Own test binary: the helper runs the supervisor as the foreground job of
//! a pseudo terminal, which `script` makes.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tx_sandbox::supervisor::run;

const HELPER_VAR: &str = "TX_TTY_HELPER";

#[test]
fn helper() {
    if std::env::var_os(HELPER_VAR).is_none() {
        return;
    }
    let cmd = vec!["sh".into(), "-c".into(), "read line; echo got=$line".into()];
    std::process::exit(run(&cmd, Path::new("/"), &[]));
}

#[test]
fn a_command_that_reads_the_terminal_gets_its_input() {
    let exe = std::env::current_exe().expect("test binary");
    let helper = [exe.display().to_string(), "--exact".into(), "helper".into()];
    let mut script = Command::new("script");
    if cfg!(target_os = "macos") {
        script.args(["-q", "/dev/null"]).args(&helper);
    } else {
        script.args(["-qec", &helper.join(" "), "/dev/null"]);
    }
    let mut child = script
        .env(HELPER_VAR, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("script");
    let mut input = child.stdin.take().expect("stdin");
    input.write_all(b"hi\n").expect("write");
    let start = Instant::now();
    while child.try_wait().expect("try_wait").is_none() {
        if start.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            panic!("the command did not get the terminal and hangs");
        }
        thread::sleep(Duration::from_millis(100));
    }
    drop(input);
    let mut output = String::new();
    let mut stdout = child.stdout.take().expect("stdout");
    stdout.read_to_string(&mut output).expect("read");
    assert!(output.contains("got=hi"), "{output}");
}
