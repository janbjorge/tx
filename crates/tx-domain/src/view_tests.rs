use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use proptest::prelude::*;

use super::{
    Change, Files, Hunk, LayerOp, Manifest, SkipReason, UnsafePath, is_safe_path, line_hunks,
    plan_layer, write_back,
};

fn path(text: &str) -> PathBuf {
    PathBuf::from(text)
}

fn files(entries: &[(&str, &str)]) -> Files {
    let mut out = Files::new();
    for (name, content) in entries {
        out.insert(path(name), content.as_bytes().to_vec());
    }
    out
}

fn no_nul(bytes: &[u8]) -> bool {
    !bytes.contains(&0)
}

/// Runs the plan on a layer, as an adapter does.
fn apply(layer: &mut Files, ops: &[LayerOp]) {
    for op in ops {
        match op {
            LayerOp::Write { path, content } => {
                layer.insert(path.clone(), content.clone());
            }
            LayerOp::Remove { path } => {
                layer.remove(path);
            }
        }
    }
}

#[test]
fn safe_paths_are_relative_and_normal() {
    assert!(is_safe_path(&path("src/main.rs")));
    assert!(is_safe_path(&path("a")));
    assert!(!is_safe_path(&path("")));
    assert!(!is_safe_path(&path("/etc/passwd")));
    assert!(!is_safe_path(&path("../outside")));
    assert!(!is_safe_path(&path("src/../../outside")));
    assert!(!is_safe_path(&path("./src")));
}

#[test]
fn plan_writes_new_and_changed_files_and_removes_old_ones() {
    let last = Manifest::of(&files(&[("keep", "same"), ("edit", "old"), ("gone", "x")]));
    let wanted = files(&[("keep", "same"), ("edit", "new"), ("add", "y")]);
    let plan = plan_layer(&wanted, &last).unwrap();
    assert_eq!(
        plan.ops,
        vec![
            LayerOp::Remove { path: path("gone") },
            LayerOp::Write {
                path: path("add"),
                content: b"y".to_vec()
            },
            LayerOp::Write {
                path: path("edit"),
                content: b"new".to_vec()
            },
        ]
    );
    assert_eq!(plan.manifest, Manifest::of(&wanted));
}

#[test]
fn plan_refuses_an_unsafe_wanted_path() {
    let wanted = files(&[("../escape", "x")]);
    let refused = plan_layer(&wanted, &Manifest::default());
    assert_eq!(refused, Err(UnsafePath(path("../escape"))));
}

#[test]
fn plan_refuses_an_unsafe_path_in_a_changed_manifest() {
    let mut last = Manifest::default();
    last.files.insert(path("/etc/passwd"), "0".to_string());
    let refused = plan_layer(&Files::new(), &last);
    assert_eq!(refused, Err(UnsafePath(path("/etc/passwd"))));
}

#[test]
fn write_back_stages_changed_text_of_tracked_files_only() {
    let mut changes = BTreeMap::new();
    changes.insert(path("src/lib.rs"), Change::Written(b"fn x() {}\n".to_vec()));
    changes.insert(path("target/out.o"), Change::Written(b"\0elf".to_vec()));
    let tracked = BTreeSet::from([path("src/lib.rs")]);
    let shown = files(&[("src/lib.rs", "fn old() {}\n")]);
    let result = write_back(&changes, &tracked, &shown, no_nul).unwrap();
    assert_eq!(
        result.stage,
        BTreeMap::from([(path("src/lib.rs"), "fn x() {}\n".to_string())])
    );
    assert!(result.skipped.is_empty());
    assert_eq!(result.clear, BTreeSet::from([path("src/lib.rs")]));
}

#[test]
fn write_back_skips_binary_removed_and_symlinked_tracked_files() {
    let mut changes = BTreeMap::new();
    changes.insert(path("logo.png"), Change::Written(vec![0x89, 0, 0xff]));
    changes.insert(path("bad.txt"), Change::Written(vec![0xff, 0xfe]));
    changes.insert(path("old.rs"), Change::Removed);
    changes.insert(path("link.rs"), Change::Symlink);
    let tracked = BTreeSet::from([
        path("logo.png"),
        path("bad.txt"),
        path("old.rs"),
        path("link.rs"),
    ]);
    let result = write_back(&changes, &tracked, &Files::new(), no_nul).unwrap();
    assert!(result.stage.is_empty());
    assert!(result.clear.is_empty());
    assert_eq!(
        result.skipped,
        BTreeMap::from([
            (path("bad.txt"), SkipReason::NotText),
            (path("link.rs"), SkipReason::Symlink),
            (path("logo.png"), SkipReason::NotText),
            (path("old.rs"), SkipReason::Removed),
        ])
    );
}

#[test]
fn write_back_clears_an_unchanged_copy_without_staging_it() {
    let changes = BTreeMap::from([(path("a.txt"), Change::Written(b"same\n".to_vec()))]);
    let tracked = BTreeSet::from([path("a.txt")]);
    let shown = files(&[("a.txt", "same\n")]);
    let result = write_back(&changes, &tracked, &shown, no_nul).unwrap();
    assert!(result.stage.is_empty());
    assert_eq!(result.clear, BTreeSet::from([path("a.txt")]));
}

#[test]
fn write_back_refuses_an_unsafe_changed_path() {
    let changes = BTreeMap::from([(path("../x"), Change::Removed)]);
    let refused = write_back(&changes, &BTreeSet::new(), &Files::new(), no_nul);
    assert_eq!(refused, Err(UnsafePath(path("../x"))));
}

fn arb_files() -> impl Strategy<Value = Files> {
    let name = "[a-c]{1,2}(/[a-c]{1,2})?".prop_map(PathBuf::from);
    let content = prop::collection::vec(any::<u8>(), 0..6);
    prop::collection::btree_map(name, content, 0..8)
}

fn arb_change() -> impl Strategy<Value = Change> {
    prop_oneof![
        6 => "[a-z\\n]{0,6}".prop_map(|text| Change::Written(text.into_bytes())),
        2 => prop::collection::vec(any::<u8>(), 0..6).prop_map(Change::Written),
        1 => Just(Change::Removed),
        1 => Just(Change::Symlink),
    ]
}

proptest! {
    /// Applying a plan gives exactly the wanted files, and a second plan is empty.
    #[test]
    fn plan_then_apply_gives_wanted(start in arb_files(), wanted in arb_files()) {
        let mut layer = start.clone();
        let plan = plan_layer(&wanted, &Manifest::of(&start)).unwrap();
        apply(&mut layer, &plan.ops);
        prop_assert_eq!(&layer, &wanted);
        prop_assert_eq!(&plan.manifest, &Manifest::of(&layer));
        let again = plan_layer(&wanted, &plan.manifest).unwrap();
        prop_assert!(again.ops.is_empty());
    }

    /// Write-back never stages an untracked path or a symlink, and a view
    /// built after it shows each staged path with the content the command wrote.
    #[test]
    fn write_back_then_plan_shows_the_written_content(
        staged in arb_files(),
        changes in prop::collection::btree_map(
            "[a-c]{1,2}(/[a-c]{1,2})?".prop_map(PathBuf::from), arb_change(), 0..8),
        tracked_bits in prop::collection::vec(any::<bool>(), 8),
    ) {
        let mut tracked = BTreeSet::new();
        for (index, path) in changes.keys().enumerate() {
            if tracked_bits[index] {
                tracked.insert(path.clone());
            }
        }
        let result = write_back(&changes, &tracked, &staged, no_nul).unwrap();
        for (path, text) in &result.stage {
            prop_assert!(tracked.contains(path));
            prop_assert_eq!(changes.get(path), Some(&Change::Written(text.clone().into_bytes())));
        }
        for path in result.clear.iter().chain(result.skipped.keys()) {
            prop_assert!(tracked.contains(path));
        }
        let mut next = staged.clone();
        for (path, text) in &result.stage {
            next.insert(path.clone(), text.clone().into_bytes());
        }
        let mut layer = staged.clone();
        let plan = plan_layer(&next, &Manifest::of(&staged)).unwrap();
        apply(&mut layer, &plan.ops);
        for path in &result.clear {
            let Some(Change::Written(content)) = changes.get(path) else {
                return Err(TestCaseError::fail("cleared a path with no written content"));
            };
            prop_assert_eq!(layer.get(path), Some(content));
        }
        prop_assert!(plan_layer(&next, &plan.manifest).unwrap().ops.is_empty());
    }
}

fn lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split_whitespace() {
        out.push(line.to_string());
    }
    out
}

/// Applies hunks from the bottom up, as a staged edit does.
fn apply_hunks(old: &[String], hunks: &[Hunk]) -> Vec<String> {
    let mut out = old.to_vec();
    for hunk in hunks.iter().rev() {
        let end = hunk.old_start + hunk.old_len;
        out.splice(hunk.old_start..end, hunk.new_lines.clone());
    }
    out
}

#[test]
fn line_hunks_are_minimal_for_replace_insert_and_delete() {
    let old = lines("a b c d e");
    let new = lines("a X c e f");
    let found = line_hunks(&old, &new);
    let hunk = |old_start, old_len, text| Hunk {
        old_start,
        old_len,
        new_lines: lines(text),
    };
    assert_eq!(
        found,
        vec![hunk(1, 1, "X"), hunk(3, 1, ""), hunk(5, 0, "f")]
    );
}

#[test]
fn line_hunks_of_equal_text_are_empty() {
    let same = lines("a b c");
    assert_eq!(line_hunks(&same, &same), Vec::<Hunk>::new());
    assert_eq!(line_hunks(&[], &[]), Vec::<Hunk>::new());
}

proptest! {
    #[test]
    fn line_hunks_rebuild_the_new_text(
        old in proptest::collection::vec("[abc]", 0..12),
        new in proptest::collection::vec("[abc]", 0..12),
    ) {
        let hunks = line_hunks(&old, &new);
        prop_assert_eq!(apply_hunks(&old, &hunks), new);
    }
}
