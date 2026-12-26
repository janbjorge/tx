//! `tx run`: the CLI surface, and the end to end test that needs a real
//! backend (bubblewrap on Linux, an NFS mount on macOS). Run the ignored
//! test through `just run-e2e` or `just run-e2e-linux`.

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("tx-run-{name}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create repo");
        let dir = fs::canonicalize(dir).expect("canonical repo");
        let repo = Self { dir };
        repo.git(&["init", "-q"]);
        repo.tx("agent", &["init"], None);
        repo
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(&self.dir)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    }

    fn command(&self, agent: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tx"));
        cmd.arg("--root").arg(&self.dir).args(args);
        cmd.current_dir(&self.dir)
            .env("TX_AGENT", agent)
            // Set when the tests run inside tx run.
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CLAUDE_CODE_SESSION_ID");
        cmd
    }

    fn tx(&self, agent: &str, args: &[&str], stdin: Option<&str>) -> Output {
        use std::io::Write as _;
        let mut cmd = self.command(agent, args);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = cmd.spawn().expect("spawn tx");
        if let Some(text) = stdin {
            let mut pipe = child.stdin.take().expect("stdin pipe");
            pipe.write_all(text.as_bytes()).expect("write stdin");
        }
        child.wait_with_output().expect("wait for tx")
    }

    fn write(&self, rel: &str, text: &str) {
        fs::write(self.dir.join(rel), text).expect("write file");
    }

    fn stage(&self, agent: &str, rel: &str, old: &str, new: &str) {
        let program = format!(
            "replace(\n    files=[\"{rel}\"],\n    find=r\"\"\"{old}\"\"\",\n    new=r\"\"\"{new}\"\"\",\n)\n"
        );
        let out = self.tx(agent, &["exec"], Some(&program));
        assert_eq!(out.status.code(), Some(0), "exec: {}", both(&out));
    }

    fn run_stdout(&self, agent: &str, cmd: &[&str]) -> String {
        let mut args = vec!["run", "--"];
        args.extend(cmd);
        let out = self.tx(agent, &args, None);
        assert_eq!(out.status.code(), Some(0), "tx run: {}", both(&out));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn both(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn run_help_describes_the_command() {
    let repo = Repo::new("help");
    let out = repo.tx("agent", &["run", "--help"], None);
    assert_eq!(out.status.code(), Some(0), "{}", both(&out));
    let text = both(&out);
    assert!(text.contains("staged edits"), "{text}");
    assert!(text.contains("<CMD>"), "{text}");
    let top = repo.tx("agent", &["--help"], None);
    assert!(both(&top).contains("run "), "{}", both(&top));
}

#[test]
fn run_without_a_command_is_a_usage_error() {
    let repo = Repo::new("usage");
    let out = repo.tx("agent", &["run"], None);
    assert_eq!(out.status.code(), Some(2), "{}", both(&out));
    assert!(both(&out).contains("<CMD>"), "{}", both(&out));
}

/// Wait until the first run holds its lock, then start the second run.
fn second_run_of_a(repo: &Repo, first: &mut Child) -> Output {
    let lock = repo.dir.join(".tx/run/a.lock");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !lock.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    // The lock file exists a moment before the lock is taken.
    thread::sleep(Duration::from_secs(1));
    assert!(
        first.try_wait().expect("poll").is_none(),
        "the first run ended"
    );
    repo.tx("a", &["run", "--", "true"], None)
}

fn interrupt(child: &mut Child) {
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("run kill");
    assert!(sent.success());
    child.wait().expect("wait for the first run");
}

#[test]
#[ignore = "needs a sandbox backend: run through just run-e2e or just run-e2e-linux"]
fn each_agent_sees_only_its_own_staged_edit() {
    let repo = Repo::new("e2e");
    repo.write("f.txt", "base-f\n");
    repo.write("g.txt", "base-g\n");
    repo.stage("a", "f.txt", "base-f", "from-a");
    repo.stage("b", "g.txt", "base-g", "from-b");

    // I3: each view holds its own edit and the disk text of the rest.
    assert_eq!(
        repo.run_stdout("a", &["cat", "f.txt", "g.txt"]),
        "from-a\nbase-g\n"
    );
    assert_eq!(
        repo.run_stdout("b", &["cat", "f.txt", "g.txt"]),
        "base-f\nfrom-b\n"
    );
    assert_eq!(
        fs::read_to_string(repo.dir.join("f.txt")).expect("read"),
        "base-f\n"
    );

    // I6: the exit code of the command is the exit code of tx run.
    let out = repo.tx("a", &["run", "--", "sh", "-c", "exit 7"], None);
    assert_eq!(out.status.code(), Some(7), "{}", both(&out));

    // I9: a second run of the same agent is refused while the first runs.
    let mut first = repo
        .command("a", &["run", "--", "sleep", "60"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the first run");
    let second = second_run_of_a(&repo, &mut first);
    let refusal = both(&second);
    assert_eq!(second.status.code(), Some(5), "{refusal}");
    assert!(refusal.contains("run"), "{refusal}");
    interrupt(&mut first);
    assert_eq!(repo.run_stdout("a", &["cat", "f.txt"]), "from-a\n");
}

/// The install stores the path of the repository on disk, and uv writes to the
/// cache in the home of the user.
#[test]
#[ignore = "needs a sandbox backend: run through just run-e2e or just run-e2e-linux"]
fn uv_tests_the_staged_code_of_an_editable_install() {
    let repo = Repo::new("uv");
    fs::create_dir_all(repo.dir.join("src/demo")).expect("create src");
    repo.write("src/demo/__init__.py", "VALUE = 'disk'\n");
    repo.write(
        "pyproject.toml",
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\nrequires-python = \">=3.9\"\n\
         [build-system]\nrequires = [\"uv_build>=0.8,<1\"]\nbuild-backend = \"uv_build\"\n",
    );
    let sync = Command::new("uv")
        .args(["sync", "--offline", "--quiet"])
        .current_dir(&repo.dir)
        .status();
    assert!(sync.expect("run uv").success());
    repo.stage("a", "src/demo/__init__.py", "disk", "staged");
    let script = "import demo; print(demo.VALUE)";
    let cmd = ["uv", "run", "--offline", "python", "-c", script];
    assert_eq!(repo.run_stdout("a", &cmd), "staged\n");
}

#[test]
#[ignore = "needs a sandbox backend: run through just run-e2e or just run-e2e-linux"]
fn a_build_script_that_watches_a_folder_sees_an_undone_create() {
    let repo = Repo::new("undone");
    fs::create_dir_all(repo.dir.join("src")).expect("create src");
    fs::create_dir_all(repo.dir.join("sql")).expect("create sql");
    repo.write("sql/1.sql", "select 1;\n");
    repo.write(
        "Cargo.toml",
        "[package]\nname = \"tiny\"\nedition = \"2021\"\n",
    );
    repo.write(
        "build.rs",
        "fn main() {\n    println!(\"cargo:rerun-if-changed=sql\");\n    \
         let count = std::fs::read_dir(\"sql\").unwrap().count();\n    \
         println!(\"cargo:rustc-env=COUNT={count}\");\n}\n",
    );
    repo.write(
        "src/main.rs",
        "fn main() {\n    println!(\"{}\", env!(\"COUNT\"));\n}\n",
    );
    let build = ["cargo", "run", "--offline", "--quiet"];
    assert_eq!(repo.run_stdout("a", &build), "1\n");
    let program = "create(\n    file=\"sql/2.sql\",\n    new=r\"\"\"\nselect 2;\n\"\"\",\n)\n";
    let created = repo.tx("a", &["exec"], Some(program));
    assert_eq!(created.status.code(), Some(0), "{}", both(&created));
    assert_eq!(repo.run_stdout("a", &build), "2\n");
    let undone = repo.tx("a", &["undo"], None);
    assert_eq!(undone.status.code(), Some(0), "{}", both(&undone));
    assert_eq!(repo.run_stdout("a", &build), "1\n");
}

#[test]
fn run_refuses_a_file_that_changed_on_disk_after_the_edit() {
    let repo = Repo::new("stale");
    repo.write("a.txt", "one\ntwo\n");
    repo.stage("alice", "a.txt", "one", "ONE");
    repo.write("a.txt", "one\nother\n");
    let out = repo.tx("alice", &["run", "--", "true"], None);
    assert_eq!(out.status.code(), Some(5), "{}", both(&out));
    assert!(both(&out).contains("STALE a.txt"), "{}", both(&out));
}

#[test]
fn run_names_the_other_agents_whose_edits_it_shows() {
    let repo = Repo::new("foreign");
    repo.write("a.txt", "one\ntwo\n");
    repo.write("b.txt", "three\n");
    repo.stage("alice", "a.txt", "one", "ONE");
    repo.stage("bob", "a.txt", "two", "TWO");
    repo.stage("bob", "b.txt", "three", "THREE");
    let out = both(&repo.tx("alice", &["run", "--", "true"], None));
    assert!(
        out.contains("a.txt has staged edits from tx#2 by bob\n"),
        "{out}"
    );
    assert!(!out.contains("b.txt"), "{out}");
}

#[test]
fn run_names_its_actor_and_staged_count_on_stderr() {
    let repo = Repo::new("actor-line");
    repo.write("a.txt", "one\n");
    let none = repo.tx("alice", &["run", "--", "true"], None);
    let stderr = String::from_utf8_lossy(&none.stderr);
    assert!(
        stderr.contains("tx run: actor=alice, staged=0"),
        "{}",
        both(&none)
    );
    repo.stage("alice", "a.txt", "one", "two");
    let one = repo.tx("alice", &["run", "--", "true"], None);
    let stderr = String::from_utf8_lossy(&one.stderr);
    assert!(
        stderr.contains("tx run: actor=alice, staged=1"),
        "{}",
        both(&one)
    );
    assert_eq!(
        String::from_utf8_lossy(&one.stdout),
        "",
        "stdout stays the command's"
    );
}
