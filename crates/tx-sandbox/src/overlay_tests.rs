use std::collections::BTreeMap;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use tx_domain::view::ViewSpec;

use crate::overlay::{Attr, Error, Kind, Overlay, SetAttr, join};

struct Tmp(PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tmp() -> Tmp {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let count = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("tx-overlay-{}-{count}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    Tmp(dir.canonicalize().unwrap())
}

fn put_file(root: &Path, rel: &str, data: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn spec(files: &[(&str, &str)]) -> ViewSpec {
    let files = files
        .iter()
        .map(|(path, data)| (PathBuf::from(path), data.as_bytes().to_vec()))
        .collect();
    ViewSpec::new(files, Vec::new(), vec!["target".into(), ".tx".into()]).unwrap()
}

fn open(lower: &Path, files: &[(&str, &str)]) -> Overlay {
    Overlay::new(lower, &spec(files)).unwrap()
}

fn text(overlay: &Overlay, path: &str) -> String {
    let size = usize::try_from(overlay.getattr(path).unwrap().size).unwrap();
    let (bytes, eof) = overlay.read(path, 0, size + 1).unwrap();
    assert!(eof);
    String::from_utf8(bytes).unwrap()
}

/// The listing of `dir` as the NFS server builds it: the names, then the
/// attributes of each one. A name without attributes is not in the listing.
fn listing_of(overlay: &Overlay, dir: &str) -> Vec<(String, Attr)> {
    let mut list = Vec::new();
    for name in overlay.names(dir).unwrap() {
        let Ok(attr) = overlay.getattr(&join(dir, &name)) else {
            continue;
        };
        list.push((name, attr));
    }
    list
}

fn names(overlay: &Overlay, dir: &str) -> Vec<String> {
    let mut list = Vec::new();
    for (name, _) in listing_of(overlay, dir) {
        list.push(name);
    }
    list
}

/// (kind, permission bits, content or link target); symlink perms are not compared.
type Entry = (char, u32, Vec<u8>);

/// Every entry below root with its mtime, for "lower never changed" checks.
fn snapshot(root: &Path) -> BTreeMap<String, (Entry, i64, i64)> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, (Entry, i64, i64)>) {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            let entry = if meta.is_dir() {
                ('d', meta.mode() & 0o7777, Vec::new())
            } else if meta.is_symlink() {
                let target = fs::read_link(&path).unwrap();
                ('l', 0, target.to_str().unwrap().as_bytes().to_vec())
            } else {
                ('f', meta.mode() & 0o7777, fs::read(&path).unwrap())
            };
            out.insert(rel, (entry, meta.mtime(), meta.mtime_nsec()));
            if meta.is_dir() {
                walk(root, &path, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn small_lower(root: &Path) {
    put_file(root, "README", "readme\n");
    put_file(root, "src/main.rs", "fn main() {}\n");
    put_file(root, "src/lib.rs", "// lib\n");
    put_file(root, "src/deep/x.txt", "deep\n");
    put_file(root, "bin/tool", "#!/bin/sh\n");
    fs::set_permissions(root.join("bin/tool"), Permissions::from_mode(0o755)).unwrap();
    put_file(root, "target/junk", "junk");
    put_file(root, ".tx/state", "state");
    fs::create_dir_all(root.join("empty")).unwrap();
    symlink("README", root.join("link")).unwrap();
    symlink("nowhere", root.join("dangling")).unwrap();
    symlink("../README", root.join("src/up")).unwrap();
}

#[test]
fn lower_is_unchanged_after_every_kind_of_write() {
    let lower = tmp();
    small_lower(&lower.0);
    let before = snapshot(&lower.0);
    let overlay = open(&lower.0, &[]);
    overlay.write("README", 0, b"changed").unwrap();
    overlay.create("new.txt", 0o644).unwrap();
    overlay.mkdir("made", 0o755).unwrap();
    overlay.symlink("sym", b"README").unwrap();
    overlay.remove("src/lib.rs").unwrap();
    overlay.rename("bin/tool", "bin/tool2").unwrap();
    overlay.rmdir("empty").unwrap();
    overlay
        .setattr(
            "src/main.rs",
            &SetAttr {
                mode: Some(0o600),
                size: Some(2),
                ..SetAttr::default()
            },
        )
        .unwrap();
    assert_eq!(snapshot(&lower.0), before);
}

#[test]
fn a_whiteout_hides_a_lower_entry() {
    let lower = tmp();
    small_lower(&lower.0);
    let overlay = open(&lower.0, &[]);
    overlay.remove("src/lib.rs").unwrap();
    assert_eq!(overlay.lookup("src", "lib.rs"), Err(Error::NotFound));
    assert_eq!(overlay.getattr("src/lib.rs"), Err(Error::NotFound));
    assert_eq!(names(&overlay, "src"), ["deep", "main.rs", "up"]);
    assert!(lower.0.join("src/lib.rs").exists());
}

#[test]
fn mkdir_after_rmdir_is_opaque() {
    let lower = tmp();
    small_lower(&lower.0);
    let overlay = open(&lower.0, &[]);
    overlay.remove("src/deep/x.txt").unwrap();
    overlay.rmdir("src/deep").unwrap();
    overlay.mkdir("src/deep", 0o755).unwrap();
    assert_eq!(names(&overlay, "src/deep"), Vec::<String>::new());
    assert_eq!(overlay.getattr("src/deep/x.txt"), Err(Error::NotFound));
}

#[test]
fn renaming_a_dir_with_lower_content_is_xdev() {
    let lower = tmp();
    small_lower(&lower.0);
    let overlay = open(&lower.0, &[]);
    assert_eq!(overlay.rename("src", "src2"), Err(Error::XDev));
    assert_eq!(overlay.getattr("src2"), Err(Error::NotFound));
    assert!(overlay.getattr("src/main.rs").is_ok());
    overlay.mkdir("fresh", 0o755).unwrap();
    overlay.create("fresh/a", 0o644).unwrap();
    overlay.rename("fresh", "fresh2").unwrap();
    assert_eq!(names(&overlay, "fresh2"), ["a"]);
}

#[test]
fn a_write_or_truncate_past_the_cap_is_refused() {
    let lower = tmp();
    let overlay = open(&lower.0, &[]);
    overlay.create("big", 0o644).unwrap();
    let past = overlay.write("big", 1 << 40, b"x");
    assert_eq!(past.unwrap_err(), Error::TooBig);
    let set = SetAttr {
        size: Some(1 << 40),
        ..SetAttr::default()
    };
    assert_eq!(overlay.setattr("big", &set).unwrap_err(), Error::TooBig);
    assert_eq!(overlay.getattr("big").unwrap().size, 0);
}

#[test]
fn writes_past_the_total_budget_are_refused_until_a_remove_frees_space() {
    let lower = tmp();
    let overlay = open(&lower.0, &[]);
    let chunk = vec![7; 600 << 10];
    for name in ["a", "b"] {
        overlay.create(name, 0o644).unwrap();
    }
    overlay.write("a", 0, &chunk).unwrap();
    assert_eq!(overlay.write("b", 0, &chunk).unwrap_err(), Error::NoSpace);
    let grow = SetAttr {
        size: Some(600 << 10),
        ..SetAttr::default()
    };
    assert_eq!(overlay.setattr("b", &grow).unwrap_err(), Error::NoSpace);
    overlay.remove("a").unwrap();
    overlay.write("b", 0, &chunk).unwrap();
}

#[test]
fn a_subtree_operation_leaves_a_sibling_with_the_same_prefix_alone() {
    let lower = tmp();
    let overlay = open(&lower.0, &[]);
    for dir in ["a", "ab"] {
        overlay.mkdir(dir, 0o755).unwrap();
        overlay.create(&join(dir, "x"), 0o644).unwrap();
    }
    let id = overlay.getattr("ab/x").unwrap().id;
    overlay.rename("a", "c").unwrap();
    assert_eq!(names(&overlay, "c"), ["x"]);
    assert_eq!(overlay.getattr("ab/x").unwrap().id, id);
    overlay.remove("c/x").unwrap();
    overlay.rmdir("c").unwrap();
    assert_eq!(overlay.getattr("ab/x").unwrap().id, id);
    assert_eq!(overlay.names("").unwrap(), ["ab"]);
}

#[test]
fn a_staged_file_shadows_the_lower_one_and_creates_parents() {
    let lower = tmp();
    small_lower(&lower.0);
    let overlay = open(
        &lower.0,
        &[("src/lib.rs", "staged\n"), ("new/dir/f.txt", "fresh")],
    );
    assert_eq!(text(&overlay, "src/lib.rs"), "staged\n");
    assert_eq!(text(&overlay, "new/dir/f.txt"), "fresh");
    assert_eq!(names(&overlay, "new"), ["dir"]);
    assert_eq!(names(&overlay, "src"), ["deep", "lib.rs", "main.rs", "up"]);
    assert_eq!(
        fs::read_to_string(lower.0.join("src/lib.rs")).unwrap(),
        "// lib\n"
    );
}

#[test]
fn a_removed_file_is_absent_and_can_be_made_again() {
    let lower = tmp();
    small_lower(&lower.0);
    let removed = ["src/lib.rs", "gone/before.rs"].map(PathBuf::from).to_vec();
    let view = ViewSpec::new(Vec::new(), removed, Vec::new()).unwrap();
    let overlay = Overlay::new(&lower.0, &view).unwrap();
    assert_eq!(overlay.getattr("src/lib.rs"), Err(Error::NotFound));
    assert_eq!(names(&overlay, "src"), ["deep", "main.rs", "up"]);
    assert_eq!(overlay.getattr("gone"), Err(Error::NotFound));
    overlay.create("src/lib.rs", 0o644).unwrap();
    assert_eq!(text(&overlay, "src/lib.rs"), "");
    assert_eq!(
        fs::read_to_string(lower.0.join("src/lib.rs")).unwrap(),
        "// lib\n"
    );
}

#[test]
fn a_renamed_file_has_the_mode_of_the_view() {
    let lower = tmp();
    small_lower(&lower.0);
    let files = ["run.sh", "plain.sh"].map(|path| (PathBuf::from(path), b"x".to_vec()));
    let modes = [(PathBuf::from("run.sh"), 0o750)].into();
    let view = ViewSpec::new(files.to_vec(), Vec::new(), Vec::new()).unwrap();
    let overlay = Overlay::new(&lower.0, &view.with_modes(modes)).unwrap();
    assert_eq!(overlay.getattr("run.sh").unwrap().mode & 0o777, 0o750);
    assert_eq!(overlay.getattr("plain.sh").unwrap().mode & 0o777, 0o644);
}

#[test]
fn hidden_names_are_absent_at_the_top_level() {
    let lower = tmp();
    small_lower(&lower.0);
    let overlay = open(&lower.0, &[]);
    assert_eq!(overlay.lookup("", "target"), Err(Error::NotFound));
    assert_eq!(overlay.getattr("target/junk"), Err(Error::NotFound));
    assert!(
        !names(&overlay, "")
            .iter()
            .any(|name| name == "target" || name == ".tx")
    );
    assert!(names(&overlay, "").contains(&"src".to_string()));
}

#[test]
fn attributes_equal_lstat_and_mtime_changes_only_on_write() {
    let lower = tmp();
    small_lower(&lower.0);
    let overlay = open(&lower.0, &[]);
    let meta = fs::symlink_metadata(lower.0.join("bin/tool")).unwrap();
    let attr = overlay.getattr("bin/tool").unwrap();
    assert_eq!(
        (attr.mode, attr.size, attr.kind),
        (0o755, meta.size(), Kind::File)
    );
    assert_eq!(
        (attr.mtime.sec, attr.mtime.nsec),
        (meta.mtime(), meta.mtime_nsec())
    );
    let link = fs::symlink_metadata(lower.0.join("link")).unwrap();
    assert_eq!(overlay.getattr("link").unwrap().kind, Kind::Symlink);
    assert_eq!(overlay.getattr("link").unwrap().size, link.size());
    assert_eq!(overlay.readlink("link").unwrap(), b"README");
    // Reading and a no-op lookup do not copy up or touch the time.
    overlay.read("bin/tool", 0, 4).unwrap();
    assert_eq!(overlay.getattr("bin/tool").unwrap().mtime, attr.mtime);
    let written = overlay.write("bin/tool", 0, b"#!/bin/bash\n").unwrap();
    assert!(written.mtime > attr.mtime);
    assert_eq!(written.mode, 0o755);
    assert_eq!(text(&overlay, "bin/tool"), "#!/bin/bash\n");
}

#[test]
fn ids_are_stable_and_map_back_to_paths() {
    let lower = tmp();
    small_lower(&lower.0);
    let overlay = open(&lower.0, &[]);
    let first = overlay.getattr("src/main.rs").unwrap().id;
    overlay.write("src/main.rs", 0, b"x").unwrap();
    assert_eq!(overlay.getattr("src/main.rs").unwrap().id, first);
    assert_eq!(overlay.path(first).unwrap(), "src/main.rs");
    overlay.rename("src/main.rs", "src/moved.rs").unwrap();
    assert_eq!(overlay.getattr("src/moved.rs").unwrap().id, first);
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }

    fn pick<'a>(&mut self, items: &'a [String]) -> Option<&'a String> {
        if items.is_empty() {
            None
        } else {
            Some(&items[self.below(items.len())])
        }
    }
}

fn copy_tree(from: &Path, to: &Path, hidden: &[&str], top: bool) {
    for item in fs::read_dir(from).unwrap() {
        let item = item.unwrap();
        let name = item.file_name();
        if top && hidden.iter().any(|skip| name == *skip) {
            continue;
        }
        let (src, dst) = (item.path(), to.join(&name));
        let meta = fs::symlink_metadata(&src).unwrap();
        if meta.is_dir() {
            fs::create_dir(&dst).unwrap();
            fs::set_permissions(&dst, meta.permissions()).unwrap();
            copy_tree(&src, &dst, hidden, false);
        } else if meta.is_symlink() {
            symlink(fs::read_link(&src).unwrap(), &dst).unwrap();
        } else {
            fs::copy(&src, &dst).unwrap();
        }
    }
}

/// The overlay's whole tree, walked through its own API.
fn overlay_tree(overlay: &Overlay) -> BTreeMap<String, Entry> {
    fn walk(overlay: &Overlay, dir: &str, out: &mut BTreeMap<String, Entry>) {
        for (name, attr) in listing_of(overlay, dir) {
            let path = join(dir, &name);
            let entry = match attr.kind {
                Kind::Dir => ('d', attr.mode, Vec::new()),
                Kind::Symlink => ('l', 0, overlay.readlink(&path).unwrap()),
                Kind::File => {
                    let size = usize::try_from(attr.size).unwrap();
                    ('f', attr.mode, overlay.read(&path, 0, size + 1).unwrap().0)
                }
                Kind::Other => panic!("unexpected kind at {path}"),
            };
            let is_dir = attr.kind == Kind::Dir;
            out.insert(path.clone(), entry);
            if is_dir {
                walk(overlay, &path, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(overlay, "", &mut out);
    out
}

/// The same tree read from a plain directory.
fn disk_tree(root: &Path) -> BTreeMap<String, Entry> {
    snapshot(root)
        .into_iter()
        .map(|(path, (entry, _, _))| (path, entry))
        .collect()
}

/// Real paths by kind: (dirs including "", files, symlinks). Symlinks are never followed.
fn listing(root: &Path) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut dirs, mut files, mut links) = (vec![String::new()], Vec::new(), Vec::new());
    for (path, ((kind, _, _), _, _)) in snapshot(root) {
        match kind {
            'd' => dirs.push(path),
            'l' => links.push(path),
            _ => files.push(path),
        }
    }
    (dirs, files, links)
}

const NAMES: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
const MODES: [u32; 4] = [0o644, 0o755, 0o600, 0o700];

#[allow(clippy::too_many_lines)] // one linear script is easier to follow than helpers
fn run_seed(seed: u64) {
    let lower = tmp();
    small_lower(&lower.0);
    put_file(&lower.0, "src/deep/y.txt", "yy");
    put_file(&lower.0, "a/b/c", "abc");
    put_file(&lower.0, "b", "file named b");
    let before = snapshot(&lower.0);
    let staged = [("src/lib.rs", "staged\n"), ("new/dir/f.txt", "fresh")];
    let overlay = open(&lower.0, &staged);

    let plain = tmp();
    copy_tree(&lower.0, &plain.0, &["target", ".tx"], true);
    for (path, data) in staged {
        let dest = plain.0.join(path);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(dest, data).unwrap();
    }
    assert_eq!(
        overlay_tree(&overlay),
        disk_tree(&plain.0),
        "seed {seed}: initial trees differ"
    );

    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    for step in 0..2000 {
        let (dirs, files, links) = listing(&plain.0);
        let everything: Vec<String> = dirs
            .iter()
            .skip(1)
            .chain(&files)
            .chain(&links)
            .cloned()
            .collect();
        let fresh = |rng: &mut Rng| {
            let dir = rng.pick(&dirs).unwrap().clone();
            join(&dir, NAMES[rng.below(NAMES.len())])
        };
        let context = format!("seed {seed} step {step}");
        let (ours, theirs): (Result<(), Error>, Option<std::io::Result<()>>) = match rng.below(11) {
            0 => {
                let path = fresh(&mut rng);
                let theirs = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(plain.0.join(&path))
                    .and_then(|_| {
                        fs::set_permissions(plain.0.join(&path), Permissions::from_mode(0o644))
                    });
                (overlay.create(&path, 0o644).map(drop), Some(theirs))
            }
            1 => {
                let path = fresh(&mut rng);
                let theirs = fs::create_dir(plain.0.join(&path)).and_then(|()| {
                    fs::set_permissions(plain.0.join(&path), Permissions::from_mode(0o755))
                });
                (overlay.mkdir(&path, 0o755).map(drop), Some(theirs))
            }
            2 => {
                let path = fresh(&mut rng);
                let target = ["a", "../b", "a/b", "zzz"][rng.below(4)];
                let theirs = symlink(target, plain.0.join(&path));
                (
                    overlay.symlink(&path, target.as_bytes()).map(drop),
                    Some(theirs),
                )
            }
            3 => {
                let Some(path) = rng.pick(&files).cloned() else {
                    continue;
                };
                let len =
                    usize::try_from(fs::metadata(plain.0.join(&path)).unwrap().len()).unwrap();
                let offset = rng.below(len + 4) as u64;
                let bytes: Vec<u8> = (0..rng.below(20))
                    .map(|_| b'a' + u8::try_from(rng.below(26)).unwrap())
                    .collect();
                let theirs = OpenOptions::new()
                    .write(true)
                    .open(plain.0.join(&path))
                    .and_then(|mut file| {
                        file.seek(SeekFrom::Start(offset))?;
                        file.write_all(&bytes)
                    });
                (overlay.write(&path, offset, &bytes).map(drop), Some(theirs))
            }
            4 => {
                let Some(path) = rng.pick(&files).cloned() else {
                    continue;
                };
                let size = rng.below(40) as u64;
                let theirs = OpenOptions::new()
                    .write(true)
                    .open(plain.0.join(&path))
                    .and_then(|file| file.set_len(size));
                let set = SetAttr {
                    size: Some(size),
                    ..SetAttr::default()
                };
                (overlay.setattr(&path, &set).map(drop), Some(theirs))
            }
            5 => {
                let Some(path) = rng.pick(&files).cloned() else {
                    continue;
                };
                let mode = MODES[rng.below(MODES.len())];
                let theirs = fs::set_permissions(plain.0.join(&path), Permissions::from_mode(mode));
                let set = SetAttr {
                    mode: Some(mode),
                    ..SetAttr::default()
                };
                (overlay.setattr(&path, &set).map(drop), Some(theirs))
            }
            6 => {
                let Some(path) = rng.pick(&everything).cloned() else {
                    continue;
                };
                (
                    overlay.remove(&path),
                    Some(fs::remove_file(plain.0.join(&path))),
                )
            }
            7 => {
                let Some(path) = rng.pick(&everything).cloned() else {
                    continue;
                };
                (
                    overlay.rmdir(&path),
                    Some(fs::remove_dir(plain.0.join(&path))),
                )
            }
            _ => {
                let Some(from) = rng.pick(&everything).cloned() else {
                    continue;
                };
                let to = if rng.below(2) == 0 {
                    rng.pick(&everything).unwrap().clone()
                } else {
                    fresh(&mut rng)
                };
                let ours = overlay.rename(&from, &to);
                // The overlay refuses to move lower directories; callers copy instead.
                let theirs = (ours != Err(Error::XDev))
                    .then(|| fs::rename(plain.0.join(&from), plain.0.join(&to)));
                if ours == Err(Error::XDev) {
                    assert!(
                        dirs.contains(&from),
                        "{context}: XDev for a non-directory {from}"
                    );
                }
                (ours, theirs)
            }
        };
        if let Some(theirs) = theirs {
            assert_eq!(
                ours.is_ok(),
                theirs.is_ok(),
                "{context}: overlay {ours:?} vs disk {theirs:?}"
            );
        }
        if step % 100 == 99 {
            assert_eq!(
                overlay_tree(&overlay),
                disk_tree(&plain.0),
                "{context}: trees differ"
            );
            assert_eq!(snapshot(&lower.0), before, "{context}: lower changed");
        }
    }
    assert_eq!(
        overlay_tree(&overlay),
        disk_tree(&plain.0),
        "seed {seed}: final trees differ"
    );
    assert_eq!(snapshot(&lower.0), before, "seed {seed}: lower changed");
}

#[test]
fn another_spelling_never_reaches_a_file_of_a_folding_disk() {
    let lower = tmp();
    put_file(&lower.0, "a.txt", "old");
    put_file(&lower.0, "README.md", "x");
    put_file(&lower.0, ".tx/state.db", "secret");
    symlink("a.txt", lower.0.join("link")).unwrap();
    let overlay = open(&lower.0, &[("a.txt", "new")]);
    assert_eq!(overlay.lookup("", "A.txt"), Err(Error::NotFound));
    assert_eq!(overlay.lookup("", "LINK"), Err(Error::NotFound));
    assert_eq!(overlay.lookup("", ".TX"), Err(Error::NotFound));
    assert_eq!(overlay.remove("readme.md"), Err(Error::NotFound));
    assert_eq!(overlay.lookup("", "link").unwrap(), "link");
    assert_eq!(overlay.lookup("", "README.md").unwrap(), "README.md");
}

#[test]
fn links_resolve_by_their_stored_name_and_see_new_entries() {
    let lower = tmp();
    put_file(&lower.0, "a.txt", "x");
    fs::hard_link(lower.0.join("a.txt"), lower.0.join("b.txt")).unwrap();
    symlink("a.txt", lower.0.join("one")).unwrap();
    let overlay = open(&lower.0, &[]);
    for name in ["a.txt", "b.txt", "one"] {
        assert_eq!(overlay.lookup("", name).unwrap(), name);
    }
    assert_eq!(overlay.lookup("", "B.txt"), Err(Error::NotFound));
    symlink("a.txt", lower.0.join("two")).unwrap();
    assert_eq!(overlay.lookup("", "two").unwrap(), "two");
}

#[test]
fn a_rename_that_only_changes_case_keeps_the_new_spelling() {
    let lower = tmp();
    put_file(&lower.0, "README.md", "x");
    let overlay = open(&lower.0, &[]);
    overlay.rename("README.md", "readme.md").unwrap();
    assert_eq!(names(&overlay, ""), ["readme.md"]);
    assert_eq!(
        text(&overlay, &overlay.lookup("", "readme.md").unwrap()),
        "x"
    );
}

#[test]
fn a_stamp_of_a_path_the_view_does_not_hold_is_skipped() {
    let lower = tmp();
    put_file(&lower.0, "a.rs", "x");
    let overlay = open(&lower.0, &[]);
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(7);
    let stamps = [
        (PathBuf::from("gone.rs"), time),
        (PathBuf::from("a.rs"), time),
    ];
    overlay.stamp(&stamps).unwrap();
    assert_eq!(overlay.getattr("a.rs").unwrap().mtime.sec, 7);
}

#[test]
fn rmdir_ignores_the_files_that_the_view_does_not_list() {
    let lower = tmp();
    put_file(&lower.0, "dir/._meta", "m");
    let overlay = open(&lower.0, &[]);
    overlay.rmdir("dir").unwrap();
    assert_eq!(names(&overlay, ""), Vec::<String>::new());
}

#[test]
fn overlay_matches_a_plain_directory_under_random_ops() {
    for seed in [1, 2, 3, 4, 5] {
        run_seed(seed);
    }
}
