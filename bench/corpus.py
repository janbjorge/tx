#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Build the tx benchmark corpus from real commits (D12, T7). Stdlib only.

select:  clone each source (bare, blobless, shallow) and filter commits.
extract: add tasks under bench/corpus/tasks/<slug>/<short-sha>/; tasks already there stay.
check:   offline validation of the stored corpus.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass, field
import difflib
import itertools
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

import strict_yaml

BENCH_DIR = Path(__file__).resolve().parent
REPO_ROOT = BENCH_DIR.parent
CORPUS_DIR = BENCH_DIR / "corpus"
LICENCE_ALLOWLIST = frozenset({"MIT", "Apache-2.0", "ISC", "BSD-2-Clause", "BSD-3-Clause"})
META_FIELDS = (
    "repo",
    "slug",
    "sha",
    "parent",
    "author_date",
    "licence",
    "file_types",
    "edit_shape",
    "hunk_shapes",
    "files",
    "created",
    "properties",
)
MAX_EDIT_TASKS_PER_REPO = 350
MAX_CREATE_TASKS_PER_REPO = 5
MAX_CHANGED_LINES = 60
MAX_TASK_BYTES = 1_000_000
LICENCE_NAMES = (
    "LICENSE",
    "LICENSE.md",
    "LICENSE.txt",
    "LICENCE",
    "COPYING",
    "COPYING.md",
    "COPYING.txt",
    "MIT-LICENSE",
)
REGULAR_MODES = frozenset({"100644", "100755"})
SHORT_SHA = 10


class CorpusError(Exception):
    pass


@dataclass
class FileChange:
    path: str
    status: str = "M"
    old_mode: str = "100644"
    new_mode: str = "100644"
    added: int = 0
    deleted: int = 0
    binary: bool = False


@dataclass
class Commit:
    sha: str
    parents: list[str] = field(default_factory=list)
    author_name: str = ""
    author_email: str = ""
    committer_name: str = ""
    committer_email: str = ""
    author_date: str = ""
    message: str = ""
    files: list[FileChange] = field(default_factory=list)
    added_lines: list[str] = field(default_factory=list)


def is_create(commit: Commit) -> bool:
    """A create commit adds at least one file; the others only edit files."""
    return any(f.status == "A" for f in commit.files)


# ---------------------------------------------------------------- filters

BOT_RE = re.compile(
    r"\[bot\]|dependabot|renovate|ryantm|github-actions|(?:^|[^a-z])bot(?:$|[^a-z])",
    re.IGNORECASE,
)
AI_TRAILER_RE = re.compile(
    r"^\s*co-authored-by:.*(claude|copilot|cursor|codex|devin|aider)", re.IGNORECASE | re.MULTILINE
)
GENERATED_NAMES = frozenset({"package-lock.json", "flake.lock", "pnpm-lock.yaml", "go.sum", "go.mod"})
GENERATED_SUFFIXES = (".lock", ".min.js", ".min.css", ".snap")
COAUTHOR_RE = re.compile(r"^\s*co-authored-by:(.*)$", re.IGNORECASE | re.MULTILINE)


def keep_single_parent(commit: Commit) -> bool:
    # Exactly one parent: drops merges and the parentless commits at the shallow boundary.
    return len(commit.parents) == 1


def keep_not_revert(commit: Commit) -> bool:
    # A message that starts with "Revert" marks a revert commit.
    return not commit.message.startswith("Revert")


def keep_not_bot(commit: Commit) -> bool:
    # Bot name or email on the author only; mirrors can have a bot as committer of human work.
    return not (BOT_RE.search(commit.author_name) or BOT_RE.search(commit.author_email))


def keep_not_bot_coauthor(commit: Commit) -> bool:
    # A bot named in any Co-authored-by trailer marks a bot-made change.
    return not any(BOT_RE.search(trailer) for trailer in COAUTHOR_RE.findall(commit.message))


def keep_not_ai(commit: Commit) -> bool:
    # AI co-author trailers and "Generated with" markers mark agent-written commits.
    return not AI_TRAILER_RE.search(commit.message) and "generated with" not in commit.message.lower()


def keep_words(commit: Commit) -> bool:
    # At least 3 words, so the message says something; no imperative-verb rule.
    return len(commit.message.split()) >= 3


def keep_file_count(commit: Commit) -> bool:
    # One to three changed files keeps the task small.
    return 1 <= len(commit.files) <= 3


def keep_plain_edits(commit: Commit) -> bool:
    # Only edits (M) and additions (A) of regular files: no delete, rename, mode change, symlink or submodule.
    return all(
        not f.path.startswith('"')
        and (
            (f.status == "M" and f.old_mode == f.new_mode and f.old_mode in REGULAR_MODES)
            or (f.status == "A" and f.new_mode in REGULAR_MODES)
        )
        for f in commit.files
    )


def is_generated(path: str) -> bool:
    name = path.rsplit("/", 1)[-1]
    return name in GENERATED_NAMES or name.endswith(GENERATED_SUFFIXES)


def keep_not_generated(commit: Commit) -> bool:
    # Lockfiles and minified files are generated, not edited by hand.
    return not any(is_generated(f.path) for f in commit.files)


def keep_text(commit: Commit) -> bool:
    # git numstat reports binary files as "-"; drop the commit if any file is binary.
    return not any(f.binary for f in commit.files)


def keep_small_diff(commit: Commit) -> bool:
    # At most 60 added plus deleted lines in total.
    return sum(f.added + f.deleted for f in commit.files) <= MAX_CHANGED_LINES


def keep_no_leak(commit: Commit) -> bool:
    # Drop the commit if an added line of 20+ characters appears verbatim in the message.
    return not any(
        len(line.strip()) >= 20 and line.strip() in commit.message for line in commit.added_lines
    )


# ------------------------------------------------------- shape and properties


def hunk_shapes(before: bytes | None, after: bytes) -> list[str]:
    """One shape per hunk, in file order; a new file is one "create" hunk."""
    if before is None:
        return ["create"]
    old = before.decode("utf-8", "replace").splitlines()
    new = after.decode("utf-8", "replace").splitlines()
    shapes = []
    matcher = difflib.SequenceMatcher(None, old, new, autojunk=False)
    for tag, i1, i2, j1, j2 in matcher.get_opcodes():
        if tag == "replace":
            one_line = i2 - i1 == 1 and j2 - j1 == 1 and _inside(old[i1], new[j1])
            shapes.append("inside-line" if one_line else "replace")
        elif tag != "equal":
            shapes.append(tag)
    return shapes


def _inside(old: str, new: str) -> bool:
    # inside-line: one line changed and the shared prefix and suffix cover half the shorter line.
    prefix = len(os.path.commonprefix([old, new]))
    suffix = len(os.path.commonprefix([old[::-1], new[::-1]]))
    return prefix + suffix >= min(len(old), len(new)) / 2


def task_shape(shapes: list[str]) -> str:
    return shapes[0] if len(set(shapes)) == 1 else "mixed"


def file_properties(data: bytes) -> list[str]:
    props = []
    if b"\r\n" in data:
        props.append("crlf")
    if data.startswith(b"\xef\xbb\xbf"):
        props.append("bom")
    if b"\t" in data:
        props.append("tabs")
    if any(len(line) > 120 for line in data.split(b"\n")):
        props.append("long-lines")
    if data and not data.endswith(b"\n"):
        props.append("no-final-newline")
    if any(byte > 127 for byte in data):
        props.append("non-ascii")
    return props


def pick_spread(items: list, count: int) -> list:
    """Pick count items spread evenly over an ordered list."""
    size = len(items)
    if size <= count:
        return list(items)
    return [items[(2 * i + 1) * size // (2 * count)] for i in range(count)]


def pick_more(commits: list[Commit], have: set[str], count: int) -> list[Commit]:
    """Keep the commits in have (short shas), then spread new picks over the rest up to count."""
    kept = [c for c in commits if c.sha[:SHORT_SHA] in have]
    rest = [c for c in commits if c.sha[:SHORT_SHA] not in have]
    return kept + pick_spread(rest, count - len(kept))


# ------------------------------------------------------------------- git


def run_git(*args: str, repo: Path | None = None, stdin: bytes | None = None) -> bytes:
    cmd = ["git", "--no-pager", "-c", "core.quotepath=false"]
    if repo is not None:
        cmd += ["-C", str(repo)]
    env = {**os.environ, "GIT_TERMINAL_PROMPT": "0"}
    done = subprocess.run(cmd + list(args), input=stdin, capture_output=True, env=env, check=False)
    if done.returncode != 0:
        raise CorpusError(f"git {' '.join(args[:3])} failed: {done.stderr.decode(errors='replace').strip()}")
    return done.stdout


def cache_dir() -> Path:
    path = Path(os.environ.get("TX_BENCH_CACHE") or "~/.cache/tx-bench").expanduser().resolve()
    if path == REPO_ROOT or REPO_ROOT in path.parents:
        raise CorpusError(f"cache {path} is inside the tx repo; set TX_BENCH_CACHE elsewhere")
    return path


def load_sources(path: Path | None = None) -> list[dict]:
    """Read sources.yml. A licence is an SPDX id on LICENCE_ALLOWLIST.

    Every text file type is allowed; only generated files are filtered.
    """
    return strict_yaml.read(path or CORPUS_DIR / "sources.yml")["repos"]


def clone_or_fetch(source: dict, cache: Path) -> Path:
    repo = cache / "repos" / f"{source['slug']}.git"
    since = f"--shallow-since={source['since']}"
    if (repo / "HEAD").exists():
        run_git("fetch", "--filter=blob:none", since, "origin", "HEAD", repo=repo)
        run_git("update-ref", "HEAD", run_git("rev-parse", "FETCH_HEAD", repo=repo).decode().strip(), repo=repo)
    else:
        repo.parent.mkdir(parents=True, exist_ok=True)
        run_git("clone", "--bare", "--filter=blob:none", since, source["url"], str(repo))
    return repo


COMMIT_FORMAT = "%x1e%H%x1f%P%x1f%an%x1f%ae%x1f%cn%x1f%ce%x1f%aI%x1f%B%x1f"


def list_commits(repo: Path, since: str) -> list[Commit]:
    """One git log over the window: metadata and changed file names (trees only, no blobs)."""
    out = run_git(
        "log", f"--since={since}", "--raw", "--no-renames", "--no-abbrev", f"--format={COMMIT_FORMAT}", "HEAD",
        repo=repo,
    ).decode("utf-8", "replace")
    commits = []
    for record in out.split("\x1e")[1:]:
        sha, parents, an, ae, cn, ce, date, message, tail = record.split("\x1f", 8)
        files = []
        for line in tail.split("\n"):
            if line.startswith(":"):
                meta, path = line.split("\t", 1)
                old_mode, new_mode, _, _, status = meta[1:].split()
                files.append(FileChange(path, status[0], old_mode, new_mode))
        commits.append(Commit(sha, parents.split(), an, ae, cn, ce, date, message, files))
    return commits


def diff_tree(repo: Path, commits: list[Commit], *flags: str) -> dict[str, list[str]]:
    """Run diff-tree on many commits in one process; return output lines keyed by commit sha."""
    stdin = "".join(f"{c.sha}\n" for c in commits).encode()
    out = run_git("diff-tree", "--stdin", "-r", "--no-renames", *flags, repo=repo, stdin=stdin)
    result: dict[str, list[str]] = {}
    current: list[str] = []
    for line in out.decode("utf-8", "replace").split("\n"):
        if re.fullmatch(r"[0-9a-f]{40}", line):
            current = result.setdefault(line, [])
        else:
            current.append(line)
    return result


def backfill_blobs(repo: Path) -> None:
    # One batched download of the window's blobs; lazy per-blob fetches cost about 1 second each.
    run_git("backfill", repo=repo)


def load_numstat(repo: Path, commits: list[Commit]) -> None:
    lines = diff_tree(repo, commits, "--numstat")
    for commit in commits:
        stats = {}
        for line in lines.get(commit.sha, []):
            if line.count("\t") == 2:
                added, deleted, path = line.split("\t")
                stats[path] = (added, deleted)
        for change in commit.files:
            added, deleted = stats.get(change.path, ("-", "-"))
            change.binary = added == "-"
            change.added, change.deleted = (0, 0) if change.binary else (int(added), int(deleted))


def load_added(repo: Path, commits: list[Commit]) -> None:
    lines = diff_tree(repo, commits, "-p", "-U0")
    for commit in commits:
        commit.added_lines = [
            line[1:] for line in lines.get(commit.sha, []) if line.startswith("+") and not line.startswith("+++")
        ]


# ---------------------------------------------------------------- select


def select_repo(source: dict, cache: Path) -> tuple[list[Commit], dict]:
    slug = source["slug"]
    timing: dict = {}
    start = time.monotonic()
    repo = clone_or_fetch(source, cache)
    timing["clone_s"] = round(time.monotonic() - start, 1)
    start = time.monotonic()
    commits = list_commits(repo, source["since"])
    counts = [("candidates", len(commits))]

    def report(name: str) -> None:
        counts.append((name, len(commits)))
        print(f"  {slug:22} {name:34} {len(commits):6} {time.monotonic() - start:6.0f}s", flush=True)

    def stage(name: str, keep) -> None:
        nonlocal commits
        commits = [c for c in commits if keep(c)]
        report(name)

    report("candidates")
    # Cheap stages first: metadata and file names only.
    stage("no merges (one parent)", keep_single_parent)
    stage("no reverts", keep_not_revert)
    stage("no bot authors", keep_not_bot)
    stage("no bot co-authors", keep_not_bot_coauthor)
    stage("no AI markers", keep_not_ai)
    stage("message >= 3 words", keep_words)
    stage("1-3 files", keep_file_count)
    stage("edits and adds of plain files", keep_plain_edits)
    stage("no generated files", keep_not_generated)
    # Content stages last, on the commits that are left.
    if commits:
        backfill_blobs(repo)
        timing["backfill_s"] = round(time.monotonic() - start, 1)
        load_numstat(repo, commits)
    stage("text only", keep_text)
    stage(f"diff <= {MAX_CHANGED_LINES} lines", keep_small_diff)
    if commits:
        load_added(repo, commits)
    stage("no answer leak", keep_no_leak)
    timing["select_s"] = round(time.monotonic() - start, 1)
    timing["counts"] = counts
    commits.sort(key=lambda c: c.author_date)
    return commits, timing


def cmd_select(sources: list[dict]) -> int:
    cache = cache_dir()
    (cache / "select").mkdir(parents=True, exist_ok=True)
    for source in sources:
        print(f"{source['slug']}: select", flush=True)
        commits, timing = select_repo(source, cache)
        payload = {"timing": timing, "commits": [c.__dict__ | {"files": [f.__dict__ for f in c.files]} for c in commits]}
        strict_yaml.write(cache / "select" / f"{source['slug']}.yml", payload)
        edits = sum(not is_create(c) for c in commits)
        print(
            f"{source['slug']}: clone {timing['clone_s']}s select {timing['select_s']}s "
            f"-> {edits} edit and {len(commits) - edits} create candidates"
        )
    return 0


# --------------------------------------------------------------- extract


def read_blob(repo: Path, rev: str, path: str) -> bytes:
    return run_git("show", f"{rev}:{path}", repo=repo)


def dir_bytes(path: Path) -> int:
    return sum(item.stat().st_size for item in path.rglob("*") if item.is_file())


def extract_commit(source: dict, repo: Path, commit: Commit, out_root: Path) -> Path | None:
    parent = commit.parents[0]
    shapes, props = [], {}
    task_dir = out_root / commit.sha[:SHORT_SHA]
    for change in commit.files:
        created = change.status == "A"
        before = None if created else read_blob(repo, parent, change.path)
        after = read_blob(repo, commit.sha, change.path)
        for side, data in (("before", before), ("after", after)):
            if data is None:
                continue
            target = task_dir / side / change.path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        shapes += hunk_shapes(before, after)
        props[change.path] = sorted(set(file_properties(before or b"")) | set(file_properties(after)))
    (task_dir / "task.md").write_bytes(commit.message.encode())
    meta = {
        "repo": source["url"].removesuffix(".git").removeprefix("https://github.com/"),
        "slug": source["slug"],
        "sha": commit.sha,
        "parent": parent,
        "author_date": commit.author_date,
        "licence": source["licence"],
        "file_types": sorted({Path(f.path).suffix or Path(f.path).name for f in commit.files}),
        "edit_shape": task_shape(shapes),
        "hunk_shapes": shapes,
        "files": [f.path for f in commit.files],
        "created": [f.path for f in commit.files if f.status == "A"],
        "properties": props,
        "changed_lines": sum(f.added + f.deleted for f in commit.files),
    }
    strict_yaml.write(task_dir / "meta.yml", meta)
    if dir_bytes(task_dir) >= MAX_TASK_BYTES:
        shutil.rmtree(task_dir)
        return None
    return task_dir


def copy_licence(repo: Path, revs: list[str], slug: str, corpus: Path) -> None:
    # Newest picked commit first; HEAD last, because mirrored histories can lack a licence file.
    for rev, name in itertools.product(revs, LICENCE_NAMES):
        try:
            data = read_blob(repo, rev, name)
        except CorpusError:
            continue
        target = corpus / "LICENSES" / f"{slug}.txt"
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
        return
    raise CorpusError(f"{slug}: no licence file in {len(revs)} revisions")


def cmd_extract(sources: list[dict], corpus: Path = CORPUS_DIR) -> int:
    cache = cache_dir()
    status = 0
    for source in sources:
        slug = source["slug"]
        saved = cache / "select" / f"{slug}.yml"
        if not saved.exists():
            print(f"{slug}: no select result, skipped")
            status = 1
            continue
        commits = [
            Commit(**(item | {"files": [FileChange(**f) for f in item["files"]]}))
            for item in strict_yaml.read(saved)["commits"]
        ]
        edits = [c for c in commits if not is_create(c)]
        creates = [c for c in commits if is_create(c)]
        out_root = corpus / "tasks" / slug
        # Tasks from an earlier extract stay as they are, so old results still match them by id.
        have = {p.name for p in out_root.iterdir()} if out_root.is_dir() else set()
        picked = pick_more(edits, have, MAX_EDIT_TASKS_PER_REPO) + pick_more(creates, have, MAX_CREATE_TASKS_PER_REPO)
        repo = cache / "repos" / f"{slug}.git"
        done = [
            (c, out_root / c.sha[:SHORT_SHA] if c.sha[:SHORT_SHA] in have else extract_commit(source, repo, c, out_root))
            for c in picked
        ]
        kept = [c for c, path in done if path is not None]
        print(f"{slug}: extracted {len(kept)} of {len(picked)} picked ({len(edits)} edit, {len(creates)} create candidates)")
        if kept:
            newest = sorted(kept, key=lambda c: c.author_date, reverse=True)
            copy_licence(repo, [c.sha for c in newest] + ["HEAD"], slug, corpus)
    return status


# ----------------------------------------------------------------- check


def check_task(task_dir: Path, licences_dir: Path) -> list[str]:
    name = f"{task_dir.parent.name}/{task_dir.name}"
    if not (task_dir / "task.md").is_file() or not (task_dir / "task.md").read_text().strip():
        return [f"{name}: task.md missing or empty"]
    try:
        meta = strict_yaml.read(task_dir / "meta.yml")
    except (OSError, ValueError):
        return [f"{name}: meta.yml missing or invalid"]
    errors = [f"{name}: meta.yml lacks {key}" for key in META_FIELDS if key not in meta]
    if errors:
        return errors
    if meta["licence"] not in LICENCE_ALLOWLIST:
        errors.append(f"{name}: licence {meta['licence']} not on the allowlist")
    if not (licences_dir / f"{meta['slug']}.txt").is_file():
        errors.append(f"{name}: no licence file LICENSES/{meta['slug']}.txt")
    if not meta["files"]:
        errors.append(f"{name}: no files listed")
    for rel in meta["files"]:
        before, after = task_dir / "before" / rel, task_dir / "after" / rel
        if not after.is_file():
            errors.append(f"{name}: after missing for {rel}")
        elif rel in meta["created"]:
            if before.exists():
                errors.append(f"{name}: created file {rel} has a before")
        elif not before.is_file():
            errors.append(f"{name}: before missing for {rel}")
        elif before.read_bytes() == after.read_bytes():
            errors.append(f"{name}: after equals before for {rel}")
    if dir_bytes(task_dir) >= MAX_TASK_BYTES:
        errors.append(f"{name}: task directory is 1 MB or more")
    return errors


def check_corpus(corpus: Path = CORPUS_DIR) -> list[str]:
    tasks = sorted(p.parent for p in (corpus / "tasks").glob("*/*/task.md")) if (corpus / "tasks").is_dir() else []
    if not tasks:
        return ["no tasks found"]
    errors = []
    for task_dir in tasks:
        errors += check_task(task_dir, corpus / "LICENSES")
    return errors


def cmd_check() -> int:
    errors = check_corpus()
    for source in load_sources():
        if source["licence"] not in LICENCE_ALLOWLIST:
            errors.append(f"sources.yml: {source['slug']} licence {source['licence']} not allowed")
    for error in errors:
        print(error)
    print("check: FAIL" if errors else "check: ok")
    return 1 if errors else 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("select", "extract"):
        sub.add_parser(name).add_argument("slugs", nargs="*", help="repo slugs (default: all)")
    sub.add_parser("check")
    args = parser.parse_args(argv)
    if args.command == "check":
        return cmd_check()
    sources = [s for s in load_sources() if not args.slugs or s["slug"] in args.slugs]
    try:
        return (cmd_select if args.command == "select" else cmd_extract)(sources)
    except CorpusError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
