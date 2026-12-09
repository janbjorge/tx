"""Regression tests for documentation checks and the first-edit tutorial."""

from __future__ import annotations

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

from check_book import check_book
from check_docs import (
    check_layout,
    check_source_links,
    check_summary,
    markdown_targets,
)


class DocumentationChecks(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)

    def write(self, name: str, text: str) -> Path:
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
        return path

    def test_source_links_include_inline_and_reference_targets(self) -> None:
        self.write("guide.md", "# Guide\n")
        source = self.write(
            "index.md",
            "[Guide](guide.md#guide)\n[More][guide]\n[guide]: guide.md\n",
        )
        self.assertEqual(check_source_links(source, self.root), [])

    def test_missing_inline_and_reference_targets_fail(self) -> None:
        source = self.write(
            "index.md", "[Guide](missing.md)\n[guide]: absent.md\n"
        )
        self.assertEqual(len(check_source_links(source, self.root)), 2)

    def test_code_and_external_links_do_not_require_local_files(self) -> None:
        text = (
            "```sh\n[Example](missing.md)\n```\n"
            "`[Inline](missing.md)`\n"
            "[Site](https://example.com)\n[Mail](mailto:docs@example.com)\n"
        )
        source = self.write("index.md", text)
        self.assertEqual(check_source_links(source, self.root), [])
        self.assertEqual(
            markdown_targets(text),
            ["https://example.com", "mailto:docs@example.com"],
        )

    def test_nested_short_fence_does_not_end_code(self) -> None:
        text = "````text\n```\n[Example](missing.md)\n```\n````\n"
        self.assertEqual(markdown_targets(text), [])

    def test_layout_rejects_long_prose_and_em_dashes(self) -> None:
        source = self.write("index.md", "word " * 20 + "\nUse this\u2014now.\n")
        self.assertEqual(len(check_layout(source, self.root)), 2)

    def test_layout_exempts_code_tables_and_link_destinations(self) -> None:
        source = self.write(
            "index.md",
            "```text\n" + "x" * 100 + "\u2014\n```\n"
            "| " + "column " * 20 + " |\n"
            "[Guide](https://example.com/" + "a" * 100 + ")\n"
            "[guide]: https://example.com/" + "a" * 100 + "\n",
        )
        self.assertEqual(check_layout(source, self.root), [])

    def test_summary_requires_all_markdown_pages(self) -> None:
        self.write("SUMMARY.md", "[Home](index.md)\n")
        self.write("index.md", "# Home\n")
        self.assertEqual(check_summary(self.root), [])
        self.write("forgotten.md", "# Forgotten\n")
        self.assertIn("forgotten.md", check_summary(self.root)[0])

    def test_missing_summary_and_built_index_fail(self) -> None:
        self.assertTrue(check_summary(self.root))
        self.assertTrue(check_book(self.root, "/tx/"))

    def test_built_links_support_project_base_and_encoded_fragments(self) -> None:
        self.write(
            "index.html",
            '<a href="/tx/guide.html?q=1#some%20id">Guide</a>'
            '<a href="https://example.com/missing">External</a>'
            '<img src="image.svg">',
        )
        self.write("guide.html", '<h1 id="some id">Guide</h1>')
        self.write("image.svg", "<svg></svg>")
        self.assertEqual(check_book(self.root, "/tx/"), [])

    def test_built_links_reject_missing_pages_assets_and_fragments(self) -> None:
        self.write(
            "index.html",
            '<a href="missing.html">Missing</a><img src="absent.svg">'
            '<a href="guide.html#absent">Fragment</a>',
        )
        self.write("guide.html", '<h1 id="guide">Guide</h1>')
        self.assertEqual(len(check_book(self.root, "/tx/")), 3)

    def test_built_links_cannot_leave_project_site(self) -> None:
        self.write(
            "index.html",
            '<a href="/guide.html">Wrong base</a>'
            '<a href="../outside.html">Outside</a>',
        )
        self.assertEqual(len(check_book(self.root, "/tx/")), 2)

    def test_built_directory_and_same_page_links(self) -> None:
        self.write(
            "index.html",
            '<h1 id="home">Home</h1><a href="#home">Home</a>'
            '<a href="nested/">Nested</a>',
        )
        self.write("nested/index.html", '<a href="../index.html">Home</a>')
        self.assertEqual(check_book(self.root, "/tx/"), [])


@unittest.skipUnless(os.environ.get("TX_DOCS_BINARY"), "set TX_DOCS_BINARY")
class TutorialExample(unittest.TestCase):
    def test_first_edit_uses_the_published_commands(self) -> None:
        root = Path(__file__).resolve().parent.parent
        binary = Path(os.environ["TX_DOCS_BINARY"]).resolve()
        text = (root / "docs/getting-started.md").read_text(encoding="utf-8")
        example = text.split("## Create a small workspace\n", 1)[1]
        blocks = re.findall(r"```sh\n(.*?)\n```", example, re.DOTALL)
        self.assertEqual(len(blocks), 5)
        with tempfile.TemporaryDirectory() as temporary:
            environment = dict(os.environ)
            for name in ("TX_ROOT", "TX_AGENT", "XDG_RUNTIME_DIR"):
                environment.pop(name, None)
            environment["HOME"] = temporary
            environment["PATH"] = f"{binary.parent}:{environment['PATH']}"
            cleanup = "trap 'status=$?; if [ $status -ne 0 ]; then tx shutdown; fi' EXIT"
            script = blocks[0] + "\n" + cleanup + "\n" + "\n".join(blocks[1:])
            result = subprocess.run(
                ["sh", "-eu", "-c", script],
                cwd=temporary,
                env=environment,
                capture_output=True,
                text=True,
                timeout=30,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            content = Path(temporary, "tx-demo/greeting.txt").read_text()
            self.assertEqual(content, "Hello from tx.\nKeep this line.\n")
            self.assertIn("Hello, world.\nKeep this line.\n", result.stdout)
            self.assertIn("dirty: 0", result.stdout)


if __name__ == "__main__":
    unittest.main()
