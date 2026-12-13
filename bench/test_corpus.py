#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.14"
# dependencies = []
# ///
"""Unit tests for the tx benchmark corpus builder (bench/corpus.py). No network."""

from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import unittest

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

import corpus  # noqa: E402
from corpus import Commit, FileChange  # noqa: E402
import strict_yaml  # noqa: E402


def make_commit(**overrides) -> Commit:
    fields = {"sha": "a" * 40, "parents": ["b" * 40], "message": "fix the parser bug", "files": [FileChange("a.c")]}
    return Commit(**(fields | overrides))


def added_file(path: str = "new.c") -> FileChange:
    return FileChange(path, status="A", old_mode="000000")


class FilterTests(unittest.TestCase):
    def test_merge_and_shallow_boundary_dropped(self) -> None:
        self.assertTrue(corpus.keep_single_parent(make_commit()))
        self.assertFalse(corpus.keep_single_parent(make_commit(parents=["x", "y"])))
        self.assertFalse(corpus.keep_single_parent(make_commit(parents=[])))

    def test_revert_dropped(self) -> None:
        self.assertFalse(corpus.keep_not_revert(make_commit(message='Revert "fix the parser"')))
        self.assertTrue(corpus.keep_not_revert(make_commit(message="not a Revert here")))

    def test_bot_authors_dropped(self) -> None:
        for field, value in [
            ("author_name", "dependabot"),
            ("author_email", "49699333+dependabot[bot]@users.noreply.github.com"),
            ("author_name", "R. RyanTM"),
            ("author_name", "renovate"),
            ("author_name", "tmux update bot"),
            ("author_email", "github-actions@github.com"),
        ]:
            self.assertFalse(corpus.keep_not_bot(make_commit(**{field: value})), value)
        self.assertTrue(corpus.keep_not_bot(make_commit(author_name="Robert Smith", committer_name="Ann")))

    def test_bot_committer_is_kept(self) -> None:
        mirrored = make_commit(author_name="nicm", committer_name="tmux update bot", committer_email="actions@github.com")
        self.assertTrue(corpus.keep_not_bot(mirrored))

    def test_bot_coauthor_dropped(self) -> None:
        bot = "fix it now\n\nCo-authored-by: dependabot[bot] <49699333+dependabot[bot]@users.noreply.github.com>"
        self.assertFalse(corpus.keep_not_bot_coauthor(make_commit(message=bot)))
        self.assertFalse(corpus.keep_not_bot_coauthor(make_commit(message="fix it now\n\nCo-authored-by: Ann <a@b>\nco-authored-by: Fix <x@users.noreply.github.com> bot")))
        self.assertTrue(corpus.keep_not_bot_coauthor(make_commit(message="fix it now\n\nCo-authored-by: Ann <a@b>")))
        self.assertTrue(corpus.keep_not_bot_coauthor(make_commit(message="fix the dependabot[bot] bug")))

    def test_ai_markers_dropped(self) -> None:
        trailer = "fix it now\n\nCo-authored-by: Claude <noreply@anthropic.com>"
        self.assertFalse(corpus.keep_not_ai(make_commit(message=trailer)))
        self.assertFalse(corpus.keep_not_ai(make_commit(message="fix it\n\nCo-authored-by: Copilot <x@y>")))
        self.assertFalse(corpus.keep_not_ai(make_commit(message="fix it\n\nGenerated with a tool")))
        self.assertTrue(corpus.keep_not_ai(make_commit(message="fix it\n\nCo-authored-by: Ann <a@b>")))

    def test_file_count_one_to_three(self) -> None:
        self.assertFalse(corpus.keep_file_count(make_commit(files=[])))
        self.assertTrue(corpus.keep_file_count(make_commit(files=[FileChange(f"{n}.c") for n in "abc"])))
        self.assertFalse(corpus.keep_file_count(make_commit(files=[FileChange(f"{n}.c") for n in "abcd"])))

    def test_edits_and_adds_kept(self) -> None:
        self.assertTrue(corpus.keep_plain_edits(make_commit()))
        self.assertTrue(corpus.keep_plain_edits(make_commit(files=[added_file(), FileChange("a.c")])))

    def test_deletes_renames_modes_symlinks_dropped(self) -> None:
        for change in [
            FileChange("a.c", status="D", new_mode="000000"),
            FileChange("a.c", status="R"),
            FileChange("a.c", new_mode="100755"),
            FileChange("a.c", old_mode="120000", new_mode="120000"),
            FileChange("sub", old_mode="160000", new_mode="160000"),
            FileChange("l", status="A", old_mode="000000", new_mode="120000"),
        ]:
            self.assertFalse(corpus.keep_plain_edits(make_commit(files=[change])), change)

    def test_create_class(self) -> None:
        self.assertTrue(corpus.is_create(make_commit(files=[added_file()])))
        self.assertFalse(corpus.is_create(make_commit()))

    def test_binary_dropped(self) -> None:
        self.assertFalse(corpus.keep_text(make_commit(files=[FileChange("a.c", binary=True)])))
        self.assertTrue(corpus.keep_text(make_commit()))

    def test_diff_size_limit(self) -> None:
        self.assertTrue(corpus.keep_small_diff(make_commit(files=[FileChange("a.c", added=30, deleted=30)])))
        self.assertFalse(corpus.keep_small_diff(make_commit(files=[FileChange("a.c", added=30, deleted=31)])))

    def test_generated_files_dropped(self) -> None:
        for path in ["flake.lock", "x/Cargo.lock", "a/package-lock.json", "app.min.js", "app.min.css", "x/go.sum", "go.mod", "t/__snapshots__/a.snap"]:
            self.assertFalse(corpus.keep_not_generated(make_commit(files=[FileChange(path)])), path)
        self.assertTrue(corpus.keep_not_generated(make_commit(files=[FileChange("lock.c")])))

    def test_message_needs_three_words(self) -> None:
        self.assertFalse(corpus.keep_words(make_commit(message="fix bug")))
        self.assertTrue(corpus.keep_words(make_commit(message="foo: 1.2 -> 1.3")))

    def test_answer_leak_dropped(self) -> None:
        line = "    return compute_total(items) + tax"
        self.assertFalse(corpus.keep_no_leak(make_commit(message=f"use {line.strip()} now", added_lines=[line])))
        self.assertTrue(corpus.keep_no_leak(make_commit(message="use it now", added_lines=[line])))
        self.assertTrue(corpus.keep_no_leak(make_commit(message="the x = 1 line", added_lines=["x = 1"])))


class HelperTests(unittest.TestCase):
    def test_pick_spread_is_spread_not_newest(self) -> None:
        picked = corpus.pick_spread(list(range(100)), 5)
        self.assertEqual(picked, [10, 30, 50, 70, 90])
        self.assertEqual(corpus.pick_spread([1, 2], 5), [1, 2])

    def test_pick_more_keeps_earlier_picks(self) -> None:
        commits = [make_commit(sha=str(i) * 40) for i in range(10)]
        have = {"2" * 10, "7" * 10}
        picked = corpus.pick_more(commits, have, 4)
        self.assertEqual(len(picked), 4)
        self.assertEqual({c.sha[:10] for c in picked} & have, have)

    def test_hunk_shapes(self) -> None:
        self.assertEqual(corpus.hunk_shapes(b"a\nb\n", b"a\nx\nb\n"), ["insert"])
        self.assertEqual(corpus.hunk_shapes(b"a\nx\nb\n", b"a\nb\n"), ["delete"])
        self.assertEqual(corpus.hunk_shapes(b"version = 1.2.3\n", b"version = 1.2.4\n"), ["inside-line"])
        self.assertEqual(corpus.hunk_shapes(b"alpha\n", b"zzzzzzzzzz\n"), ["replace"])

    def test_one_shape_per_hunk(self) -> None:
        before = b"a\nb\nc\nd\ne\nf\n"
        after = b"a\nB1\nc\nd\ne\nf\ng\n"
        self.assertEqual(corpus.hunk_shapes(before, after), ["replace", "insert"])

    def test_created_file_is_one_create_hunk(self) -> None:
        self.assertEqual(corpus.hunk_shapes(None, b"new\n"), ["create"])

    def test_task_shape(self) -> None:
        self.assertEqual(corpus.task_shape(["insert", "insert"]), "insert")
        self.assertEqual(corpus.task_shape(["create"]), "create")
        self.assertEqual(corpus.task_shape(["replace", "insert"]), "mixed")

    def test_file_properties(self) -> None:
        self.assertEqual(corpus.file_properties(b"\xef\xbb\xbfa\r\n\tb"), ["crlf", "bom", "tabs", "no-final-newline", "non-ascii"])
        self.assertIn("long-lines", corpus.file_properties(b"x" * 121 + b"\n"))
        self.assertEqual(corpus.file_properties(b"plain\n"), [])


class CheckTests(unittest.TestCase):
    def make_corpus(self, root: Path, **meta_overrides) -> Path:
        task = root / "tasks" / "demo" / "abc"
        for side, text in (("before", "one\n"), ("after", "two\n")):
            (task / side).mkdir(parents=True)
            (task / side / "a.c").write_text(text)
        (task / "task.md").write_text("fix a thing\n")
        meta = {
            "repo": "o/demo", "slug": "demo", "sha": "a", "parent": "b", "author_date": "2026-07-02T00:00:00Z",
            "licence": "MIT", "file_types": [".c"], "edit_shape": "replace", "hunk_shapes": ["replace"],
            "files": ["a.c"], "created": [], "properties": {"a.c": []},
        } | meta_overrides
        strict_yaml.write(task / "meta.yml", meta)
        (root / "LICENSES").mkdir()
        (root / "LICENSES" / "demo.txt").write_text("MIT licence text\n")
        return task

    def errors(self, root: Path) -> list[str]:
        return corpus.check_corpus(root)

    def test_good_corpus_passes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.make_corpus(Path(tmp))
            self.assertEqual(self.errors(Path(tmp)), [])

    def test_created_file_has_no_before(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            task = self.make_corpus(Path(tmp), created=["a.c"], edit_shape="create", hunk_shapes=["create"])
            self.assertTrue(any("has a before" in e for e in self.errors(Path(tmp))))
            (task / "before" / "a.c").unlink()
            self.assertEqual(self.errors(Path(tmp)), [])

    def test_empty_corpus_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.assertEqual(self.errors(Path(tmp)), ["no tasks found"])

    def test_missing_file_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            task = self.make_corpus(Path(tmp))
            (task / "after" / "a.c").unlink()
            self.assertTrue(any("missing" in e for e in self.errors(Path(tmp))))

    def test_unchanged_file_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            task = self.make_corpus(Path(tmp))
            (task / "after" / "a.c").write_text("one\n")
            self.assertTrue(any("equals" in e for e in self.errors(Path(tmp))))

    def test_big_task_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            task = self.make_corpus(Path(tmp))
            (task / "after" / "a.c").write_text("x" * 1_000_000)
            self.assertTrue(any("1 MB" in e for e in self.errors(Path(tmp))))

    def test_missing_meta_field_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            task = self.make_corpus(Path(tmp))
            meta = strict_yaml.read(task / "meta.yml")
            del meta["hunk_shapes"]
            strict_yaml.write(task / "meta.yml", meta)
            self.assertTrue(any("lacks hunk_shapes" in e for e in self.errors(Path(tmp))))

    def test_bad_licence_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.make_corpus(Path(tmp), licence="GPL-3.0-only")
            self.assertTrue(any("allowlist" in e for e in self.errors(Path(tmp))))

    def test_missing_licence_file_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            self.make_corpus(Path(tmp))
            (Path(tmp) / "LICENSES" / "demo.txt").unlink()
            self.assertTrue(any("licence file" in e for e in self.errors(Path(tmp))))


if __name__ == "__main__":
    unittest.main()
