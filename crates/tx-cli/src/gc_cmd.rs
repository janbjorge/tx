//! `tx gc` (ADR-0013): remove the views of `tx run`.
//!
//! The report goes to stderr only. Exit code 0 is success, and 3 is an
//! I/O error (ADR-0004).

use std::path::Path;

pub(crate) fn run(root: Option<&Path>, agent: Option<&str>) -> i32 {
    match collect(root, agent) {
        Ok(line) => {
            eprintln!("{line}");
            0
        }
        Err(message) => {
            eprintln!("tx gc: {message}");
            3
        }
    }
}

fn collect(root: Option<&Path>, agent: Option<&str>) -> Result<String, String> {
    let cwd =
        std::env::current_dir().map_err(|err| format!("cannot read the current dir: {err}"))?;
    let root = tx_local::resolve_root(root, &cwd).map_err(|err| format!("{err:#}"))?;
    let report = tx_run::gc::collect(&root, agent)?;
    Ok(tx_run::gc::summary(&report))
}
