//! The files that a command sees on top of the repository: the view of one
//! agent. It is pure data. A backend in another crate builds the view.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, PathBuf};

/// Staged files to show over the repository, files that the view must not
/// show, and top-level names to hide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewSpec {
    files: Vec<(PathBuf, Vec<u8>)>,
    removed: Vec<PathBuf>,
    hidden: Vec<String>,
    modes: BTreeMap<PathBuf, u32>,
}

impl ViewSpec {
    /// Refuse a path that is empty, absolute, or not plain (`..`, `.`), a
    /// path that two files share, and a file under a hidden name.
    pub fn new(
        files: Vec<(PathBuf, Vec<u8>)>,
        removed: Vec<PathBuf>,
        hidden: Vec<String>,
    ) -> Result<Self, String> {
        let mut seen = HashSet::new();
        for path in files.iter().map(|(path, _)| path).chain(&removed) {
            let shown = path.display();
            if path.as_os_str().is_empty() {
                return Err("view path is empty".into());
            }
            if path.is_absolute() {
                return Err(format!("view path {shown} is absolute"));
            }
            if path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
            {
                return Err(format!("view path {shown} must hold only plain names"));
            }
            if !seen.insert(path) {
                return Err(format!("view path {shown} appears twice"));
            }
            if let Some(Component::Normal(top)) = path.components().next()
                && hidden.iter().any(|name| top == name.as_str())
            {
                return Err(format!("view path {shown} is under a hidden name"));
            }
        }
        Ok(Self {
            files,
            removed,
            hidden,
            modes: BTreeMap::new(),
        })
    }

    /// Give renamed files the mode that they had at their old path.
    #[must_use]
    pub fn with_modes(mut self, modes: BTreeMap<PathBuf, u32>) -> Self {
        self.modes = modes;
        self
    }

    #[must_use]
    pub fn modes(&self) -> &BTreeMap<PathBuf, u32> {
        &self.modes
    }

    #[must_use]
    pub fn files(&self) -> &[(PathBuf, Vec<u8>)] {
        &self.files
    }

    #[must_use]
    pub fn removed(&self) -> &[PathBuf] {
        &self.removed
    }

    #[must_use]
    pub fn hidden(&self) -> &[String] {
        &self.hidden
    }
}

#[cfg(test)]
mod tests {
    use super::ViewSpec;
    use std::path::PathBuf;

    fn spec(paths: &[&str]) -> Result<ViewSpec, String> {
        let files = paths
            .iter()
            .map(|path| (PathBuf::from(path), b"x".to_vec()))
            .collect();
        ViewSpec::new(files, Vec::new(), vec!["target".into(), ".tx".into()])
    }

    #[test]
    fn a_removed_path_follows_the_rules_of_a_file() {
        let remove = |path: &str| {
            let files = vec![(PathBuf::from("a"), b"x".to_vec())];
            ViewSpec::new(files, vec![path.into()], vec!["target".into()])
        };
        assert_eq!(remove("b").unwrap().removed(), [PathBuf::from("b")]);
        assert!(remove("a").unwrap_err().contains("twice"));
        assert!(remove("../b").unwrap_err().contains("plain names"));
        assert!(remove("target/x").unwrap_err().contains("hidden"));
    }

    #[test]
    fn a_valid_spec_keeps_its_files_and_hidden_names() {
        let view = spec(&["a.txt", "src/b.rs", "targets/c"]).unwrap();
        assert_eq!(view.files().len(), 3);
        assert_eq!(view.files()[1], (PathBuf::from("src/b.rs"), b"x".to_vec()));
        assert_eq!(view.hidden(), ["target", ".tx"]);
    }

    #[test]
    fn an_empty_spec_is_valid() {
        assert!(spec(&[]).is_ok());
    }

    #[test]
    fn refuses_an_absolute_path() {
        assert!(spec(&["/etc/passwd"]).unwrap_err().contains("absolute"));
    }

    #[test]
    fn refuses_a_parent_component() {
        assert!(spec(&["a/../b"]).unwrap_err().contains("plain names"));
        assert!(spec(&["../b"]).unwrap_err().contains("plain names"));
    }

    #[test]
    fn refuses_an_empty_path() {
        assert!(spec(&[""]).unwrap_err().contains("empty"));
    }

    #[test]
    fn refuses_a_duplicate_path() {
        assert!(spec(&["a", "b", "a"]).unwrap_err().contains("twice"));
    }

    #[test]
    fn refuses_a_file_under_a_hidden_name() {
        assert!(spec(&["target/x"]).unwrap_err().contains("hidden"));
        assert!(spec(&[".tx/state.db"]).unwrap_err().contains("hidden"));
    }
}
