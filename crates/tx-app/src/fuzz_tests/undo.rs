//! Undo by several actors over several files, against a model: an undo takes a
//! staged tx unless a later staged tx has one of its files. It then restores the
//! text that those files had before the tx, and no other file changes. A staged
//! `delete_file` or `rename_file` is a tx like the others, and the old path is
//! gone until its undo.

use super::{arg, printed};
use crate::test_support::{setup, text};
use proptest::prelude::*;
use std::path::Path;
use tx_lang::{Place, Target, Verb};

const FILES: [&str; 6] = ["a.txt", "b.txt", "c.txt", "d.txt", "new1.txt", "new2.txt"];
/// The first files are on disk. Only a rename brings a file to the others.
const ON_DISK: usize = 4;
const ACTORS: [&str; 3] = ["alice", "bob", "carol"];

#[derive(Clone, Debug)]
enum Step {
    /// Edit each of `files`: put `count` new lines on top, or in place of line 1.
    Exec {
        actor: usize,
        files: Vec<usize>,
        count: usize,
        insert: bool,
    },
    DeleteFile {
        actor: usize,
        file: usize,
    },
    RenameFile {
        actor: usize,
        file: usize,
        to: usize,
    },
    UndoOwn(usize),
    /// Undo the staged tx at this index, modulo the number of them.
    UndoAny(usize),
}

struct Staged {
    id: u64,
    actor: usize,
    before: Vec<(usize, Lines)>,
}

/// The lines of a file, or `None` when there is no file at the path.
type Lines = Option<Vec<String>>;

fn step() -> impl Strategy<Value = Step> {
    let files = prop::sample::subsequence((0..FILES.len()).collect::<Vec<_>>(), 1..=2);
    prop_oneof![
        4 => (0..ACTORS.len(), files, 1usize..=3, any::<bool>()).prop_map(
            |(actor, files, count, insert)| Step::Exec { actor, files, count, insert }
        ),
        1 => (0..ACTORS.len(), 0..FILES.len())
            .prop_map(|(actor, file)| Step::DeleteFile { actor, file }),
        2 => (0..ACTORS.len(), 0..FILES.len(), 0..FILES.len())
            .prop_map(|(actor, file, to)| Step::RenameFile { actor, file, to }),
        2 => (0..ACTORS.len()).prop_map(Step::UndoOwn),
        1 => any::<usize>().prop_map(Step::UndoAny),
    ]
}

fn edit(path: &str, first_line: &str, new: Vec<String>, insert: bool) -> Verb {
    let file = arg(path.to_string());
    let new = arg(new);
    if insert {
        return Verb::Insert {
            file,
            place: Place::Top,
            new,
        };
    }
    Verb::Replace {
        file,
        target: Target::Old(arg(vec![first_line.to_string()])),
        new,
    }
}

fn blocked(staged: &[Staged], at: usize) -> bool {
    let holds = |tx: &Staged, file: usize| tx.before.iter().any(|(held, _)| *held == file);
    staged[at + 1..].iter().any(|later| {
        staged[at]
            .before
            .iter()
            .any(|(file, _)| holds(later, *file))
    })
}

/// A deletion needs a file that is there and has no staged edit of another
/// actor.
fn deletable(model: &[Lines], staged: &[Staged], file: usize, actor: usize) -> bool {
    let holds = |tx: &Staged| tx.before.iter().any(|(held, _)| *held == file);
    model[file].is_some() && !staged.iter().any(|tx| tx.actor != actor && holds(tx))
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn undo_agrees_with_the_model(steps in prop::collection::vec(step(), 1..16)) {
        let entries: Vec<(&str, &str)> =
            FILES[..ON_DISK].iter().map(|path| (*path, "start\n")).collect();
        let (mut workspace, disk) = setup(&entries);
        let mut model: Vec<Lines> = vec![Some(vec!["start".to_string()]); ON_DISK];
        model.resize(FILES.len(), None);
        let mut staged: Vec<Staged> = Vec::new();
        for (number, step) in steps.into_iter().enumerate() {
            let (at, id, actor) = match step {
                Step::Exec { actor, files, count, insert } => {
                    let mut verbs = Vec::new();
                    let mut before = Vec::new();
                    if files.iter().any(|file| model[*file].is_none()) {
                        continue;
                    }
                    for file in files {
                        let new: Vec<String> =
                            (0..count).map(|line| format!("s{number}.{line}")).collect();
                        before.push((file, model[file].clone()));
                        let Some(lines) = &mut model[file] else { continue };
                        verbs.push(edit(FILES[file], &lines[0], new.clone(), insert));
                        lines.splice(0..usize::from(!insert), new);
                    }
                    let (response, _) = workspace.exec(&printed(verbs), ACTORS[actor], "", false);
                    prop_assert_eq!(response.exit_code, 0, "{}", response.output);
                    let id = workspace.tx_log.last().unwrap().id;
                    staged.push(Staged { id, actor, before });
                    continue;
                }
                Step::DeleteFile { actor, file } => {
                    let verb = Verb::DeleteFile { file: arg(FILES[file].to_string()) };
                    let (response, _) = workspace.exec(&printed(vec![verb]), ACTORS[actor], "", false);
                    let allowed = deletable(&model, &staged, file, actor);
                    prop_assert_eq!(response.exit_code == 0, allowed, "{}", response.output);
                    if allowed {
                        let id = workspace.tx_log.last().unwrap().id;
                        let before = vec![(file, model[file].take())];
                        staged.push(Staged { id, actor, before });
                    }
                    continue;
                }
                Step::RenameFile { actor, file, to } => {
                    let verb = Verb::RenameFile {
                        file: arg(FILES[file].to_string()),
                        to: arg(FILES[to].to_string()),
                    };
                    let (response, _) = workspace.exec(&printed(vec![verb]), ACTORS[actor], "", false);
                    // A path with a staged deletion is still on disk.
                    let free = to >= ON_DISK && model[to].is_none();
                    let allowed = free && deletable(&model, &staged, file, actor);
                    prop_assert_eq!(response.exit_code == 0, allowed, "{}", response.output);
                    if allowed {
                        let id = workspace.tx_log.last().unwrap().id;
                        let lines = model[file].take();
                        staged.push(Staged { id, actor, before: vec![(file, lines.clone()), (to, None)] });
                        model[to] = lines;
                    }
                    continue;
                }
                Step::UndoOwn(actor) => {
                    (staged.iter().rposition(|tx| tx.actor == actor), None, actor)
                }
                Step::UndoAny(pick) => {
                    let at = pick.checked_rem(staged.len());
                    (at, Some(at.map_or(u64::MAX, |at| staged[at].id)), 0)
                }
            };
            let (response, _) = workspace.undo(id, ACTORS[actor]);
            let done = at.filter(|at| !blocked(&staged, *at));
            prop_assert_eq!(response.exit_code == 0, done.is_some(), "{}", response.output);
            if let Some(at) = done {
                for (file, lines) in staged.remove(at).before {
                    model[file] = lines;
                }
            }
            for (file, (path, lines)) in FILES.iter().zip(&model).enumerate() {
                let Some(buf) = workspace.buffers.get(Path::new(path)) else { continue };
                prop_assert_eq!(buf.deleted, lines.is_none() && file < ON_DISK);
                prop_assert_eq!(buf.is_new() && buf.is_dirty(), lines.is_some() && file >= ON_DISK);
                if let Some(lines) = lines {
                    prop_assert_eq!(text(&workspace, path), format!("{}\n", lines.join("\n")));
                }
            }
        }
        let (response, _) = workspace.commit(&[], ACTORS[0], true, false);
        prop_assert_eq!(response.exit_code, 0, "{}", response.output);
        let disk = disk.lock().unwrap();
        for (path, lines) in FILES.iter().zip(&model) {
            let want = lines.as_ref().map(|lines| format!("{}\n", lines.join("\n")).into_bytes());
            prop_assert_eq!(disk.get(Path::new(path)), want.as_ref());
        }
    }
}
