#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Tests for bench/strict_yaml.py."""

from __future__ import annotations

from pathlib import Path
import sys
import unittest

BENCH_DIR = Path(__file__).resolve().parent
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

from strict_yaml import YamlError, dump, load  # noqa: E402

SAMPLE = {
    "slug": "tmux",
    "count": 3,
    "cost_usd": 0.25,
    "tiny": 1e-05,
    "ok": True,
    "missing": None,
    "empty_list": [],
    "empty_map": {},
    "message": 'line one\nsays "hi"\ttab',
    "files": ["a.py", "b/c.go"],
    "counts": [["candidates", 10], ["kept", 2]],
    "rows": [{"task": "x", "pass": False}, {"task": "y", "nested": {"k": 1}}],
    "ghostty/5bc6588e43": {"yes": "no", "123": "456"},
}

TEXT = """slug: "tmux"
count: 3
cost_usd: 0.25
tiny: 1.0e-05
ok: true
missing: null
empty_list: []
empty_map: {}
message: "line one\\nsays \\"hi\\"\\ttab"
files:
  - "a.py"
  - "b/c.go"
counts:
  - - "candidates"
    - 10
  - - "kept"
    - 2
rows:
  - task: "x"
    pass: false
  - task: "y"
    nested:
      k: 1
"ghostty/5bc6588e43":
  "yes": "no"
  "123": "456"
"""


class StrictYamlTest(unittest.TestCase):
    def test_dump_has_one_spelling(self) -> None:
        self.assertEqual(dump(SAMPLE), TEXT)

    def test_load_reads_dump(self) -> None:
        self.assertEqual(load(TEXT), SAMPLE)

    def test_scalars_at_top_level(self) -> None:
        for value in ("text", 7, 1.5, True, None, [], {}):
            self.assertEqual(load(dump(value)), value)

    def test_appended_lists_read_as_one_list(self) -> None:
        self.assertEqual(load(dump([{"a": 1}]) + dump([{"a": 2}])), [{"a": 1}, {"a": 2}])

    def test_strings_that_look_like_other_types_stay_strings(self) -> None:
        for text in ("true", "null", "12", "1.5", "no", "- x", "a: b", "#c", "", " pad "):
            self.assertEqual(load(dump({"v": text})), {"v": text})
            self.assertEqual(load(dump([text])), [text])

    def test_line_separators_are_escaped(self) -> None:
        text = "a" + chr(0x2028) + "b" + chr(0x85) + "c" + chr(0x7F)
        out = dump(text)
        self.assertNotIn(chr(0x2028), out)
        self.assertEqual(load(out), text)

    def test_refuses_other_spellings(self) -> None:
        bad = [
            "slug: tmux\n",
            "slug: 'tmux'\n",
            "files: [\"a\"]\n",
            "files:\n- \"a\"\n",
            "slug: \"tmux\"  # comment\n",
            "slug:  \"tmux\"\n",
            "\"slug\": \"tmux\"\n",
            "tiny: 1e-05\n",
            "ok: True\n",
            "a: 1\na: 2\n",
            "slug: \"tmux\"",
            "a:\n\tb: 1\n",
            "---\na: 1\n",
        ]
        for text in bad:
            with self.subTest(text=text), self.assertRaises(YamlError):
                load(text)

    def test_refuses_values_without_a_spelling(self) -> None:
        for value in (float("nan"), float("inf"), {1: "a"}, {"a": object()}):
            with self.subTest(value=value), self.assertRaises(YamlError):
                dump(value)


if __name__ == "__main__":
    unittest.main()
