//! Each sample program of the help pages runs on a real workspace, so that
//! a page never shows a form that tx refuses.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const CALLS: [&str; 7] = [
    "replace",
    "delete",
    "insert",
    "move",
    "create",
    "delete_file",
    "rename_file",
];

/// The files that the samples edit.
const FILES: [(&str, &str); 8] = [
    ("old.py", "x = 1\n"),
    ("old_name.py", "x = 1\n"),
    (
        "client.rs",
        "use std::fmt;\nfn unused() {\n}\n\nfn timeout(secs: u64) -> u64 {\n    secs\n}\n",
    ),
    ("server.rs", "get_timeout\n"),
    ("main.rs", "get_timeout\n"),
    ("routes.py", "from x import run\n"),
    ("parsers.py", "y = 1\n"),
    (
        "pipeline.py",
        "from parsers import run\n\n\ndef parse_kv_pairs(text):\n    a\n    return pairs\n",
    ),
];

fn tx(dir: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tx"))
        .args(args)
        .current_dir(dir)
        .env("TX_ROOT", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start tx");
    let mut pipe = child.stdin.take().expect("stdin");
    pipe.write_all(stdin.as_bytes()).expect("write stdin");
    drop(pipe);
    child.wait_with_output().expect("tx ends")
}

fn workspace(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tx-pages-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create workspace");
    for (path, text) in FILES {
        fs::write(dir.join(path), text).expect("write file");
    }
    assert!(tx(&dir, &["init"], "").status.success());
    dir
}

/// The page that these arguments print, without the text that clap adds.
fn page(args: &[&str]) -> String {
    let out = tx(&std::env::temp_dir(), args, "");
    assert_eq!(out.status.code(), Some(0), "{args:?}");
    let text = String::from_utf8(out.stdout).expect("UTF-8 help");
    let Some(at) = text.find("A program is one or more calls") else {
        return text;
    };
    text[at..].to_string()
}

/// The heredoc programs of a page, or else each call that it shows.
fn samples(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for part in text.split("<<'TX'\n").skip(1) {
        if let Some((program, _)) = part.split_once("\nTX\n") {
            found.push(format!("{program}\n"));
        }
    }
    if !found.is_empty() {
        return found;
    }
    let mut open = String::new();
    for line in text.lines() {
        let starts = CALLS.iter().any(|call| line == format!("{call}("));
        if starts || !open.is_empty() {
            open.push_str(line);
            open.push('\n');
        }
        if line == ")" && !open.is_empty() {
            found.push(std::mem::take(&mut open));
        }
    }
    found
}

#[test]
fn each_sample_of_each_page_stages() {
    let mut pages = vec![("exec", page(&["exec", "--help"]))];
    for call in CALLS {
        pages.push((call, page(&["help", call])));
    }
    for (name, text) in pages {
        for line in text.lines() {
            assert!(line.chars().count() <= 88, "{name}: {line}");
        }
        let programs = samples(&text);
        assert!(!programs.is_empty(), "{name} shows no program");
        for (index, program) in programs.iter().enumerate() {
            let dir = workspace(&format!("{name}-{index}"));
            let out = tx(&dir, &["exec"], program);
            let reply = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(0), "{name}\n{program}\n{reply}");
            fs::remove_dir_all(&dir).expect("remove workspace");
        }
    }
}

#[test]
fn an_unknown_help_name_fails() {
    for name in ["rename", "stage"] {
        let out = tx(&std::env::temp_dir(), &["help", name], "");
        assert_eq!(out.status.code(), Some(2), "{name}");
    }
}
