//! Own test binary: the signal handlers are process wide, so a SIGINT here
//! must not reach other tests.

use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use signal_hook::consts::SIGINT;
use tx_sandbox::supervisor::run;

#[test]
fn sigint_stops_the_child_with_130_and_leaves_no_process() {
    let pid_file = std::env::temp_dir().join(format!("tx-sandbox-{}.pid", std::process::id()));
    let script = format!("echo $$ > {}; exec sleep 30", pid_file.display());
    let cmd = vec!["sh".to_string(), "-c".to_string(), script];
    let raiser = thread::spawn(|| {
        thread::sleep(Duration::from_millis(500));
        signal_hook::low_level::raise(SIGINT).expect("raise");
    });
    let start = Instant::now();
    let code = run(&cmd, Path::new("/"), &[]);
    raiser.join().expect("raiser");
    assert_eq!(code, 130);
    assert!(start.elapsed() < Duration::from_secs(2));
    let pid = std::fs::read_to_string(&pid_file).expect("pid file");
    std::fs::remove_file(&pid_file).expect("remove pid file");
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .status()
        .expect("kill");
    assert!(!alive.success(), "child {} still alive", pid.trim());
}
