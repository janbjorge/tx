//! The size limit for files that tx loads into a buffer.

use crate::test_support::{assert_nothing_staged, run, setup};
use std::path::PathBuf;

/// The documented limit: 32 MiB.
const CAP: usize = 32 * 1024 * 1024;
const TOO_LARGE: &str = "cannot load big.log: the file is larger than the 32 MiB limit\n";

/// Lines of 1023 bytes and a line end, `len` bytes in total.
fn text_of_len(len: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(len);
    while bytes.len() + 1024 <= len {
        bytes.extend_from_slice(&[b'a'; 1023]);
        bytes.push(b'\n');
    }
    bytes.resize(len - 1, b'b');
    bytes.push(b'\n');
    bytes
}

#[test]
fn peek_refuses_file_over_load_limit() {
    let (mut workspace, disk) = setup(&[]);
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("big.log"), text_of_len(CAP + 1));

    let (resp, events) = workspace.peek("big.log", Some(1), Some(1), None, "agent");

    assert_eq!(resp.exit_code, 3);
    assert_eq!(resp.output, TOO_LARGE);
    assert!(events.is_empty());
    assert!(workspace.buffers.is_empty());
}

#[test]
fn exec_refuses_file_over_load_limit_and_stages_nothing() {
    let (mut workspace, disk) = setup(&[]);
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("big.log"), text_of_len(CAP + 1));

    let resp = run(
        &mut workspace,
        "insert\n  file\n    | big.log\n  place\n    | after last line\n  with\n    | tail\nend\n",
    );

    assert_eq!(resp.exit_code, 3);
    assert!(
        resp.output.contains("larger than the 32 MiB limit"),
        "{}",
        resp.output
    );
    assert_nothing_staged(&workspace);
    assert!(workspace.buffers.is_empty());
}

#[test]
fn peek_loads_file_at_load_limit() {
    let (mut workspace, disk) = setup(&[]);
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("big.log"), text_of_len(CAP));

    let (resp, _) = workspace.peek("big.log", Some(1), Some(1), None, "agent");

    assert_eq!(resp.exit_code, 0, "{}", resp.output);
    assert_eq!(workspace.buffers.len(), 1);
}

#[test]
fn clean_file_that_grows_over_load_limit_is_refused() {
    let (mut workspace, disk) = setup(&[("big.log", "small\n")]);
    let (first, _) = workspace.peek("big.log", Some(1), Some(1), None, "agent");
    assert_eq!(first.exit_code, 0);
    disk.lock()
        .unwrap()
        .insert(PathBuf::from("big.log"), text_of_len(CAP + 1));

    let (peek_resp, _) = workspace.peek("big.log", Some(1), Some(1), None, "agent");
    let (reload_resp, _) = workspace.reload(&["big.log".into()]);

    assert_eq!(peek_resp.exit_code, 3);
    assert_eq!(peek_resp.output, TOO_LARGE);
    assert_eq!(reload_resp.exit_code, 3);
    assert_eq!(reload_resp.output, TOO_LARGE);
}

#[test]
fn file_with_nul_bytes_under_load_limit_still_loads() {
    let (mut workspace, _disk) = setup(&[("nul.txt", "a\0b\n")]);

    let (resp, _) = workspace.peek("nul.txt", Some(1), Some(1), None, "agent");

    assert_eq!(resp.exit_code, 0, "{}", resp.output);
}
