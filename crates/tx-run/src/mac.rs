//! The macOS `ViewHost`: a clone of the repository for each agent.
//!
//! Layout under `<root>/.tx/views/<agent>/`: `tree/` is the view that the
//! command runs in, `manifest.json` is the staged layer, `state` records
//! what `tx` last copied or wrote, and `lock` is the lock of the agent.

use crate::process::{self, Start};
use crate::safefs::{self, Inspect};
use crate::state::State;
use crate::sync;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use tx_app::{Command as RunCommand, RunOutcome, Tracked, ViewHost};
use tx_domain::view::{Change, LayerOp, Manifest, is_safe_path};

const TREE: &str = "tree";
const MANIFEST: &str = "manifest.json";
const STATE: &str = "state";

pub struct MacViewHost {
    root: PathBuf,
    cwd: PathBuf,
    tracked: crate::GitTracked,
    copies: AtomicUsize,
}

fn failed(what: &str, path: &Path, err: &io::Error) -> String {
    format!("cannot {what} {}: {err}", path.display())
}

fn remove_tree(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(failed("remove", path, &err)),
    }
}

impl MacViewHost {
    /// `relative_cwd` is the directory of the caller below `root`.
    pub fn new(root: PathBuf, relative_cwd: PathBuf) -> Self {
        let tracked = crate::GitTracked::new(root.clone());
        Self {
            root,
            cwd: relative_cwd,
            tracked,
            copies: AtomicUsize::new(0),
        }
    }

    /// The number of files that the base resync copied, over all runs.
    pub fn copied(&self) -> usize {
        self.copies.load(Ordering::Relaxed)
    }

    fn agent_dir(&self, agent: &str) -> Result<PathBuf, String> {
        let bad = agent.is_empty() || agent == "." || agent == ".." || agent.contains(['/', '\0']);
        if bad {
            return Err(format!("the agent name {agent:?} is not valid"));
        }
        Ok(self.root.join(".tx").join("views").join(agent))
    }

    fn tree(&self, agent: &str) -> Result<PathBuf, String> {
        Ok(self.agent_dir(agent)?.join(TREE))
    }

    fn load_state(&self, agent: &str) -> Result<State, String> {
        Ok(State::load(&self.agent_dir(agent)?.join(STATE)))
    }

    fn save_state(&self, agent: &str, state: &State) -> Result<(), String> {
        state.save(&self.agent_dir(agent)?.join(STATE))
    }

    /// Bring the tracked files of the tree in line with the repository.
    fn resync(&self, agent: &str) -> Result<(), String> {
        let tree = self.tree(agent)?;
        let manifest = self.read_manifest(agent)?.unwrap_or_default();
        let tracked = self.tracked.tracked()?;
        let mut state = self.load_state(agent)?;
        let copied = sync::resync(&self.root, &tree, &tracked, &manifest, &mut state)?;
        self.copies.fetch_add(copied, Ordering::Relaxed);
        self.save_state(agent, &state)
    }

    /// Start the command and give back the running process, so that a test
    /// can stop the watchdog pipe.
    pub fn start(&self, agent: &str, command: &RunCommand) -> Result<Start, String> {
        self.resync(agent)?;
        let tree = self.tree(agent)?;
        if !is_safe_path(&self.cwd) && !self.cwd.as_os_str().is_empty() {
            return Err(format!("unsafe working directory {}", self.cwd.display()));
        }
        let cwd = tree.join(&self.cwd);
        if !cwd.is_dir() {
            return Err(format!("{} does not exist in the view", self.cwd.display()));
        }
        process::start(&cwd, command)
    }

    fn clone_root(&self, destination: &Path) -> Result<(), String> {
        let entries = fs::read_dir(&self.root).map_err(|err| failed("read", &self.root, &err))?;
        for entry in entries {
            let entry = entry.map_err(|err| failed("read", &self.root, &err))?;
            if entry.file_name() == ".tx" {
                continue;
            }
            let output = Command::new("cp")
                .args(["-c", "-R", "-P"])
                .arg(entry.path())
                .arg(destination)
                .output()
                .map_err(|err| failed("start cp for", &entry.path(), &err))?;
            if !output.status.success() {
                return Err(format!(
                    "cp failed for {}: {}",
                    entry.path().display(),
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
        }
        Ok(())
    }

    /// The state of a tree that is a fresh clone of the repository.
    fn fresh_state(&self, tree: &Path) -> Result<State, String> {
        let mut state = State::default();
        for rel in self.tracked.tracked()? {
            if !is_safe_path(&rel) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(self.root.join(&rel)) else {
                continue;
            };
            let Ok(Inspect::Entry(seen)) = safefs::inspect(tree, &rel) else {
                continue;
            };
            if !meta.is_dir() && !seen.is_dir() {
                state
                    .repo
                    .insert(rel.clone(), crate::state::Stat::of(&meta));
                state.tree.insert(rel, seen);
            }
        }
        Ok(state)
    }
}

impl ViewHost for MacViewHost {
    type Guard = File;

    fn lock(&self, agent: &str) -> Result<File, String> {
        let dir = self.agent_dir(agent)?;
        fs::create_dir_all(&dir).map_err(|err| failed("create", &dir, &err))?;
        let path = dir.join("lock");
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|err| failed("open", &path, &err))?;
        file.lock().map_err(|err| failed("lock", &path, &err))?;
        Ok(file)
    }

    fn read_manifest(&self, agent: &str) -> Result<Option<Manifest>, String> {
        let path = self.agent_dir(agent)?.join(MANIFEST);
        match fs::read(&path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(failed("read", &path, &err)),
        }
    }

    fn reset_layer(&self, agent: &str) -> Result<(), String> {
        let dir = self.agent_dir(agent)?;
        let tree = dir.join(TREE);
        let fresh = dir.join(format!("{TREE}.new-{}", std::process::id()));
        remove_tree(&fresh)?;
        fs::create_dir_all(&fresh).map_err(|err| failed("create", &fresh, &err))?;
        self.clone_root(&fresh)?;
        remove_tree(&tree)?;
        fs::rename(&fresh, &tree).map_err(|err| failed("rename", &fresh, &err))?;
        self.save_state(agent, &self.fresh_state(&tree)?)
    }

    fn remove_manifest(&self, agent: &str) -> Result<(), String> {
        let path = self.agent_dir(agent)?.join(MANIFEST);
        match fs::remove_file(&path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(failed("remove", &path, &err)),
            _ => Ok(()),
        }
    }

    fn apply(&self, agent: &str, ops: &[LayerOp]) -> Result<(), String> {
        let tree = self.tree(agent)?;
        let mut state = self.load_state(agent)?;
        for op in ops {
            match op {
                LayerOp::Write { path, content } => {
                    check_path(path)?;
                    safefs::write_file(&tree, path, content)
                        .map_err(|err| failed("write", path, &err))?;
                    state.repo.remove(path);
                    match safefs::inspect(&tree, path) {
                        Ok(Inspect::Entry(seen)) => state.tree.insert(path.clone(), seen),
                        _ => state.tree.remove(path),
                    };
                }
                LayerOp::Remove { path } => {
                    check_path(path)?;
                    safefs::remove_path(&tree, path).map_err(|err| failed("remove", path, &err))?;
                    state.repo.remove(path);
                    state.tree.remove(path);
                }
            }
        }
        self.save_state(agent, &state)
    }

    fn write_manifest(&self, agent: &str, manifest: &Manifest) -> Result<(), String> {
        let path = self.agent_dir(agent)?.join(MANIFEST);
        let bytes = serde_json::to_vec(manifest).map_err(|err| err.to_string())?;
        safefs::write_atomic(&path, &bytes).map_err(|err| failed("write", &path, &err))
    }

    fn run(&self, agent: &str, command: &RunCommand) -> Result<RunOutcome, String> {
        match self.start(agent, command)? {
            Start::Running(running) => running.wait(),
            Start::Ended(outcome) => Ok(outcome),
        }
    }

    fn changes(&self, agent: &str) -> Result<BTreeMap<PathBuf, Change>, String> {
        let tree = self.tree(agent)?;
        let state = self.load_state(agent)?;
        let mut changes = BTreeMap::new();
        for (rel, recorded) in &state.tree {
            if !is_safe_path(rel) {
                continue;
            }
            match safefs::inspect(&tree, rel).map_err(|err| failed("inspect", rel, &err))? {
                Inspect::Missing => {
                    changes.insert(rel.clone(), Change::Removed);
                }
                Inspect::ThroughSymlink => {
                    changes.insert(rel.clone(), Change::Symlink);
                }
                Inspect::Entry(seen) if seen == *recorded => {}
                Inspect::Entry(seen) if seen.is_symlink() => {
                    changes.insert(rel.clone(), Change::Symlink);
                }
                Inspect::Entry(seen) if seen.is_dir() => {
                    changes.insert(rel.clone(), Change::Removed);
                }
                Inspect::Entry(_) => {
                    let content =
                        safefs::read_file(&tree, rel).map_err(|err| failed("read", rel, &err))?;
                    changes.insert(rel.clone(), Change::Written(content));
                }
            }
        }
        Ok(changes)
    }

    /// The tree is the staged layer, so `clear` only accepts the content that
    /// the command left: it records the new state of each path.
    fn clear(&self, agent: &str, paths: &BTreeSet<PathBuf>) -> Result<(), String> {
        let tree = self.tree(agent)?;
        let mut state = self.load_state(agent)?;
        for rel in paths {
            check_path(rel)?;
            match safefs::inspect(&tree, rel).map_err(|err| failed("inspect", rel, &err))? {
                Inspect::Entry(seen) => state.tree.insert(rel.clone(), seen),
                _ => state.tree.remove(rel),
            };
        }
        self.save_state(agent, &state)
    }
}

fn check_path(path: &Path) -> Result<(), String> {
    if is_safe_path(path) {
        Ok(())
    } else {
        Err(format!("unsafe path in a view: {}", path.display()))
    }
}
