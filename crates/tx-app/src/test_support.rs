//! In-memory workspace fixtures shared by the unit test files.

use crate::store::FileStore;
use crate::workspace::Workspace;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tx_domain::protocol::Response;

pub(crate) type Disk = Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>;

pub(crate) struct MemStore {
    pub(crate) files: Disk,
}

impl FileStore for MemStore {
    fn root_display(&self) -> String {
        "/mem".into()
    }

    fn resolve_rel_path(&self, raw: &str) -> Result<PathBuf, String> {
        if raw.contains("..") {
            return Err(format!("path '{raw}' escapes workspace root"));
        }
        Ok(PathBuf::from(raw))
    }

    fn exists(&self, rel: &Path) -> bool {
        self.files.lock().unwrap().contains_key(rel)
    }

    fn read_bytes(&self, rel: &Path) -> Result<Vec<u8>, String> {
        self.files
            .lock()
            .unwrap()
            .get(rel)
            .cloned()
            .ok_or_else(|| format!("missing {}", rel.display()))
    }

    fn write_atomic(&self, rel: &Path, bytes: &[u8]) -> Result<(), String> {
        self.files
            .lock()
            .unwrap()
            .insert(rel.to_path_buf(), bytes.to_vec());
        Ok(())
    }

    fn remove(&self, rel: &Path) -> Result<(), String> {
        self.files.lock().unwrap().remove(rel);
        Ok(())
    }

    fn list_files(&self, _search_roots: &[PathBuf]) -> Vec<PathBuf> {
        self.files.lock().unwrap().keys().cloned().collect()
    }
}

pub(crate) fn setup(entries: &[(&str, &str)]) -> (Workspace<MemStore>, Disk) {
    let mut map = BTreeMap::new();
    for (path, content) in entries {
        map.insert(PathBuf::from(path), content.as_bytes().to_vec());
    }
    let disk = Arc::new(Mutex::new(map));
    let store = MemStore {
        files: Arc::clone(&disk),
    };
    (Workspace::new(store), disk)
}

pub(crate) fn run(workspace: &mut Workspace<MemStore>, program: &str) -> Response {
    workspace.exec(program, "agent", "test intent", false).0
}

pub(crate) fn text(workspace: &Workspace<MemStore>, path: &str) -> String {
    let buf = &workspace.buffers[Path::new(path)];
    String::from_utf8(buf.to_bytes()).unwrap()
}

/// Fails unless the workspace holds no transaction and no edited buffer.
pub(crate) fn assert_nothing_staged(workspace: &Workspace<MemStore>) {
    assert!(workspace.tx_log.is_empty());
    for buf in workspace.buffers.values() {
        assert!(!buf.is_dirty());
        assert_eq!(buf.version, 1);
    }
}
