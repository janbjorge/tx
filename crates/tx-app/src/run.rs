//! The `run` use case: build a command's view from the staged edits of one
//! agent, then hand it to the `Sandbox` port. The port owns every process,
//! mount and file of the run (ADR-0014).

use crate::persist::PersistDelta;
use crate::service::save_probe;
use crate::store::{FileStore, LogDetail, Store};
use crate::workspace::Workspace;
use tx_domain::protocol::Event;
use tx_domain::view::ViewSpec;

/// Top-level names that no view holds. `tx run` keeps build output and the
/// workspace state out of the view (ADR-0014, D4).
pub const HIDDEN_NAMES: [&str; 2] = ["target", ".tx"];

/// Port: run a command on a view of the repository and return its exit
/// code. An implementation shows `spec.files()` over the repository, hides
/// `spec.removed()` and `spec.hidden()`, and discards at exit every write
/// that the command makes through the view. The command can create a removed
/// file again. Not every write outside the view is blocked: the Linux view
/// keeps the crate downloads of cargo writable, and the macOS fence covers
/// only the repository on disk.
pub trait Sandbox {
    fn run(&self, spec: &ViewSpec, cmd: &[String], env: &[(String, String)])
    -> Result<i32, String>;
}

/// Read the staged files of `actor` in one read transaction, end that
/// transaction, then run `cmd` through `sandbox`. Later edits do not change
/// the view. It writes one `Action` event after the command ends.
pub fn run<F: FileStore, S: Store, B: Sandbox>(
    files: F,
    store: &mut S,
    actor: &str,
    sandbox: &B,
    cmd: &[String],
    env: &[(String, String)],
) -> Result<i32, String> {
    store.begin_read()?;
    let loaded = load_dirty(store);
    // End the read transaction before the command starts, as `handle` does.
    let ended = if loaded.is_ok() {
        store.commit()
    } else {
        store.rollback()
    };
    ended?;
    let mut ws = Workspace::new(files);
    if let Some(snapshot) = loaded? {
        ws.restore_snapshot(snapshot);
    }
    let mut staged = ws
        .view_changes(actor)
        .map_err(|refusal| refusal.output.trim_end().to_string())?;
    staged.files.retain(|(path, _)| !is_hidden(path));
    staged.removed.retain(|path| !is_hidden(path));
    let count = staged.files.len() + staged.removed.len();
    eprintln!("tx run: actor={actor}, staged={count}");
    let shown = staged.files.iter().map(|(path, _)| path);
    let foreign = ws.foreign_edits(shown.chain(&staged.removed), actor);
    eprint!("{foreign}");
    let hidden = HIDDEN_NAMES
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    let spec = ViewSpec::new(staged.files, staged.removed, hidden)?.with_modes(staged.modes);
    let code = sandbox.run(&spec, cmd, env)?;
    record_run(store, actor, cmd, code);
    Ok(code)
}

/// Record the run as an `Action` event, so watch shows it. The command has
/// already run, so a store failure here must not hide its exit code.
fn record_run<S: Store>(store: &mut S, actor: &str, cmd: &[String], code: i32) {
    let event = Event::Action {
        actor: actor.into(),
        verb: "run".into(),
        target: cmd.join(" "),
        exit_code: code,
        detail: String::new(),
    };
    if store.begin().is_err() {
        return;
    }
    let saved = save_probe(store, &mut PersistDelta::default(), vec![event]);
    let _ = if saved.is_ok() {
        store.commit()
    } else {
        store.rollback()
    };
}

fn load_dirty<S: Store>(store: &S) -> Result<Option<crate::workspace::WorkspaceSnapshot>, String> {
    let (dirty, _rows) = store.dirty_candidates()?;
    store.load_snapshot_of(LogDetail::Summary, &dirty)
}

fn is_hidden(path: &std::path::Path) -> bool {
    path.components()
        .next()
        .is_some_and(|top| HIDDEN_NAMES.iter().any(|name| top.as_os_str() == *name))
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
