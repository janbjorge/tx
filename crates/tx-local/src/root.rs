//! The workspace root: the folder with a `.tx/` folder, found as Git finds
//! `.git`, and `tx init`, which makes one.

use anyhow::{Context, Result, anyhow};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use tx_domain::protocol::Response;
use tx_store_sqlite::SqliteStore;

/// The folder that marks a workspace root and holds its state.
pub const STATE_DIR: &str = ".tx";

const NO_WORKSPACE_HINT: &str =
    "run `tx init` in the workspace root, or set TX_ROOT to a folder that has .tx/";

/// The workspace root. `explicit` comes from `--root` or `TX_ROOT` and must
/// have `.tx/`. Else the root is the nearest folder at or above `start`
/// that has `.tx/`. The search starts from the canonical path, so a
/// symlink or a wrong-case path gives the same root.
pub fn resolve_root(explicit: Option<&Path>, start: &Path) -> Result<PathBuf> {
    let from = explicit.unwrap_or(start);
    let canonical =
        fs::canonicalize(from).with_context(|| format!("cannot resolve {}", from.display()))?;
    if explicit.is_some() {
        if is_workspace(&canonical) {
            return Ok(canonical);
        }
        return Err(anyhow!(
            "no tx workspace at {}: {NO_WORKSPACE_HINT}",
            canonical.display()
        ));
    }
    for dir in canonical.ancestors() {
        if is_workspace(dir) {
            return Ok(dir.to_path_buf());
        }
    }
    Err(anyhow!(
        "no tx workspace at or above {}: {NO_WORKSPACE_HINT}",
        canonical.display()
    ))
}

fn is_workspace(dir: &Path) -> bool {
    dir.join(STATE_DIR).is_dir()
}

/// The state database of the workspace at `root`.
pub(crate) fn state_db_path(root: &Path) -> PathBuf {
    root.join(STATE_DIR).join("state.db")
}

/// Make `dir` a workspace root: create `.tx/` and its state database.
/// Refuse with exit code 2 when `.tx/` exists.
pub fn init_workspace(dir: &Path) -> Result<Response> {
    let root =
        fs::canonicalize(dir).with_context(|| format!("cannot resolve {}", dir.display()))?;
    let state_dir = root.join(STATE_DIR);
    match fs::create_dir(&state_dir) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {
            return Ok(Response::err(
                2,
                format!(
                    "error: {} already exists; {} is a tx workspace\n",
                    state_dir.display(),
                    root.display()
                ),
            ));
        }
        Err(err) => {
            return Err(err).with_context(|| format!("cannot create {}", state_dir.display()));
        }
    }
    let filled = fill_state_dir(&root, &state_dir);
    if filled.is_err() {
        // A half-made folder would make the next init refuse.
        let _ = fs::remove_dir_all(&state_dir);
    }
    Ok(Response::ok(filled?))
}

fn fill_state_dir(root: &Path, state_dir: &Path) -> Result<String> {
    // The state belongs to this machine, so Git ignores the whole folder.
    fs::write(state_dir.join(".gitignore"), "*\n")?;
    let db_path = state_db_path(root);
    let output = format!("initialized tx workspace {}\n", root.display());
    SqliteStore::open(&db_path)?;
    Ok(output)
}
