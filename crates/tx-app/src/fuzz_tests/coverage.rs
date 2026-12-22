//! Coverage-guided targets for `tx exec`, on raw bytes.
//!
//! The input holds a file and a program. The first 0x00 byte ends the file.
//! Most random programs fail to parse, so a second target puts the bytes
//! after a valid program prefix.

use crate::test_support::{MemStore, assert_nothing_staged, run, setup};
use crate::workspace::Workspace;
use std::path::Path;

const PATH: &str = "f.txt";
const PREFIX: &str = "replace(\n    file=\"f.txt\",\n";

fn file_bytes(workspace: &Workspace<MemStore>) -> Option<Vec<u8>> {
    let buffer = workspace.buffers.get(Path::new(PATH))?;
    Some(buffer.to_bytes())
}

fn check_program(file: &[u8], program: &str) {
    let (mut workspace, disk) = setup(&[]);
    disk.lock().unwrap().insert(PATH.into(), file.to_vec());
    let response = run(&mut workspace, program);
    if response.exit_code != 0 {
        assert_nothing_staged(&workspace);
        assert_eq!(disk.lock().unwrap()[Path::new(PATH)], file);
        if let Some(bytes) = file_bytes(&workspace) {
            assert_eq!(bytes, file);
        }
        return;
    }
    let (undone, _) = workspace.undo(None, "agent");
    assert_eq!(undone.exit_code, 0, "{}", undone.output);
    if let Some(bytes) = file_bytes(&workspace) {
        assert_eq!(bytes, file);
    }
}

fn split_input(bytes: &[u8]) -> (&[u8], String) {
    let at = bytes.iter().position(|byte| *byte == 0);
    let (file, rest) = match at {
        Some(at) => (&bytes[..at], &bytes[at + 1..]),
        None => (&[][..], bytes),
    };
    (file, String::from_utf8_lossy(rest).into_owned())
}

#[test]
fn exec_bytes() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let (file, program) = split_input(bytes);
        check_program(file, &program);
    });
}

#[test]
fn exec_program_bytes() {
    bolero::check!().for_each(|bytes: &[u8]| {
        let (file, tail) = split_input(bytes);
        check_program(file, &format!("{PREFIX}{tail}"));
    });
}

/// The seed files must stay useful: most of them must run.
#[test]
fn seeds_run() {
    for target in ["exec_bytes", "exec_program_bytes"] {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "src/fuzz_tests/__fuzz__/fuzz_tests__coverage__{target}/corpus"
        ));
        let mut total = 0;
        let mut accepted = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            let (file, tail) = split_input(&bytes);
            let program = if target == "exec_bytes" {
                tail
            } else {
                format!("{PREFIX}{tail}")
            };
            let (mut workspace, disk) = setup(&[]);
            disk.lock().unwrap().insert(PATH.into(), file.to_vec());
            if run(&mut workspace, &program).exit_code == 0 {
                accepted += 1;
            }
            total += 1;
        }
        assert!(total >= 10, "{target}: {total} seed files");
        assert!(accepted >= 5, "{target}: {accepted} of {total} seeds run");
    }
}
