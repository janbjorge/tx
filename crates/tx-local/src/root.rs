//! The workspace root: the directory with a `.tx/` directory, found as Git finds
//! `.git`, and `tx init`, which makes one.

use anyhow::{Context, Result, anyhow};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use tx_domain::protocol::Response;
use tx_store_sqlite::SqliteStore;

/// The directory that marks a workspace root and holds its state.
pub const STATE_DIR: &str = ".tx";

/// Holds the inode of `.tx/`. A clone or a copy gets a new inode, so tx refuses
/// state that another person made.
const ORIGIN_FILE: &str = "origin";

const NO_WORKSPACE_HINT: &str =
    "run `tx init` in the workspace root, or set TX_ROOT to a directory that has .tx/";

/// The workspace root. `explicit` comes from `--root` or `TX_ROOT` and must
/// have `.tx/`. Else the root is the nearest directory at or above `start`
/// that has `.tx/`. The search starts from the canonical path, so a
/// symlink or a wrong-case path gives the same root.
pub fn resolve_root(explicit: Option<&Path>, start: &Path) -> Result<PathBuf> {
    let from = explicit.unwrap_or(start);
    let canonical =
        fs::canonicalize(from).with_context(|| format!("cannot resolve {}", from.display()))?;
    if explicit.is_some() {
        if is_workspace(&canonical) {
            check_origin(&canonical)?;
            return Ok(canonical);
        }
        return Err(anyhow!(
            "no tx workspace at {}: {NO_WORKSPACE_HINT}",
            canonical.display()
        ));
    }
    for dir in canonical.ancestors() {
        if is_workspace(dir) {
            check_origin(dir)?;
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

fn check_origin(root: &Path) -> Result<()> {
    let state_dir = root.join(STATE_DIR);
    let inode = fs::metadata(&state_dir)
        .with_context(|| format!("cannot open {}", state_dir.display()))?
        .ino();
    let recorded = fs::read_to_string(state_dir.join(ORIGIN_FILE)).unwrap_or_default();
    if recorded.trim() == inode.to_string() {
        return Ok(());
    }
    Err(anyhow!(
        "{} was not made here by this tx (a clone, a copy, or an older tx): \
         delete it and run `tx init`",
        state_dir.display()
    ))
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
    match fs::DirBuilder::new().mode(0o700).create(&state_dir) {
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
        // A half-made directory would make the next init refuse.
        let _ = fs::remove_dir_all(&state_dir);
    }
    Ok(Response::ok(filled?))
}

fn fill_state_dir(root: &Path, state_dir: &Path) -> Result<String> {
    // The state belongs to this machine, so Git ignores the whole directory.
    fs::write(state_dir.join(".gitignore"), "*\n")?;
    let inode = fs::metadata(state_dir)?.ino();
    fs::write(state_dir.join(ORIGIN_FILE), inode.to_string())?;
    let db_path = state_db_path(root);
    let output = format!("initialized tx workspace {}\n", root.display());
    SqliteStore::open(&db_path)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tx-root-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create dir");
        dir
    }

    fn mode_of(path: &Path) -> u32 {
        fs::metadata(path).expect("metadata").permissions().mode() & 0o777
    }

    // The state database holds the text of every file that tx read.
    // Other users must not reach it, whatever the mode of the file was.
    #[test]
    fn init_makes_a_state_directory_that_only_the_owner_can_enter() {
        let dir = temp_dir("private");
        let reply = init_workspace(&dir).expect("init");
        assert_eq!(reply.exit_code, 0, "{}", reply.output);
        let state = dir.join(STATE_DIR);
        assert_eq!(mode_of(&state), 0o700);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn init_refuses_a_second_time_and_keeps_the_directory() {
        let dir = temp_dir("twice");
        init_workspace(&dir).expect("first init");
        let again = init_workspace(&dir).expect("second init");
        assert_eq!(again.exit_code, 2);
        assert!(dir.join(STATE_DIR).join("state.db").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copied_state_directory_is_refused() {
        let source = temp_dir("origin-source");
        let copy = temp_dir("origin-copy");
        init_workspace(&source).expect("init");
        assert!(resolve_root(None, &source).is_ok());
        fs::create_dir(copy.join(STATE_DIR)).expect("create state dir");
        for name in ["origin", "state.db"] {
            let from = source.join(STATE_DIR).join(name);
            fs::copy(from, copy.join(STATE_DIR).join(name)).expect("copy state");
        }
        for explicit in [None, Some(copy.as_path())] {
            let err = resolve_root(explicit, &copy).expect_err("a copy must fail");
            assert!(err.to_string().contains("was not made here"), "{err}");
        }
        let _ = fs::remove_dir_all(&source);
        let _ = fs::remove_dir_all(&copy);
    }
}
