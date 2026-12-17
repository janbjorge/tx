use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;
use tx_app::Tracked;

/// The files that Git tracks in one repository.
pub struct GitTracked {
    root: PathBuf,
}

impl GitTracked {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

impl Tracked for GitTracked {
    fn tracked(&self) -> Result<BTreeSet<PathBuf>, String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["ls-files", "-z"])
            .output()
            .map_err(|err| format!("cannot start git: {err}"))?;
        if !output.status.success() {
            return Err(format!(
                "tx run needs a git repository, but {} is not one: {}",
                self.root.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let mut paths = BTreeSet::new();
        for name in output.stdout.split(|byte| *byte == 0) {
            if !name.is_empty() {
                paths.insert(PathBuf::from(OsStr::from_bytes(name)));
            }
        }
        Ok(paths)
    }
}
