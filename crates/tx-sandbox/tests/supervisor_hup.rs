//! Own test binary: the signal handlers are process wide, so a SIGHUP here
//! must not reach other tests.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use signal_hook::consts::SIGHUP;
use tx_sandbox::supervisor::run;

#[test]
fn sighup_stops_the_child_with_129() {
    let cmd = vec!["sleep".to_string(), "30".to_string()];
    let raiser = thread::spawn(|| {
        thread::sleep(Duration::from_millis(500));
        signal_hook::low_level::raise(SIGHUP).expect("raise");
    });
    let start = Instant::now();
    let code = run(&cmd, Path::new("/"), &[]);
    raiser.join().expect("raiser");
    assert_eq!(code, 129);
    assert!(start.elapsed() < Duration::from_secs(2));
}
