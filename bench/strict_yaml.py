"""Strict YAML for bench data files. Stdlib only.

The writer has one spelling for each value, so a file reads one way only:

- Block style, two spaces per level. A list under a key is indented.
  The only flow forms are [] and {} for an empty list and mapping.
- Every string is double-quoted, with JSON escapes. A key is bare only
  if it is a snake_case word that YAML cannot read as another type.
- Bare scalars: integers, floats with a dot, true, false and null.
- No comments, anchors, tags, multi-line forms or document markers.

load() reads only that subset. It writes the value again and refuses
the text at the first line that differs, so a hand edit that changes
the style is an error and not a second spelling.
"""

from __future__ import annotations

import json
from pathlib import Path
import re
from typing import Any, TypeGuard

BARE_KEY = re.compile(r"[a-z_][a-z0-9_]*")
# YAML 1.1 readers take these words as booleans or null.
RESERVED_KEYS = frozenset({"true", "false", "null", "yes", "no", "on", "off", "y", "n"})
INT = re.compile(r"-?(?:0|[1-9][0-9]*)")
FLOAT = re.compile(r"-?[0-9]+\.[0-9]+(?:e[-+][0-9]+)?")
# Characters outside the YAML printable set must be escaped in a quoted string.
NOT_PRINTABLE = re.compile("[\x7f-\x9f\u2028\u2029\ud800-\udfff\ufeff\ufffe\uffff]")
DECODER = json.JSONDecoder()


class YamlError(ValueError):
    pass


def quote(text: str) -> str:
    quoted = json.dumps(text, ensure_ascii=False)
    return NOT_PRINTABLE.sub(lambda match: f"\\u{ord(match.group()):04x}", quoted)


def scalar(value: object) -> str:
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int):
        return str(value)
    if isinstance(value, float):
        text = repr(value)
        if not re.fullmatch(r"-?[0-9.e+-]+", text):
            raise YamlError(f"float {text} has no YAML spelling")
        mantissa, _, exponent = text.partition("e")
        if "." not in mantissa:
            mantissa += ".0"
        return f"{mantissa}e{exponent}" if exponent else mantissa
    if isinstance(value, str):
        return quote(value)
    if isinstance(value, (list, tuple)) and not value:
        return "[]"
    if isinstance(value, dict) and not value:
        return "{}"
    raise YamlError(f"{type(value).__name__} has no YAML spelling")


def key(name: object) -> str:
    if not isinstance(name, str):
        raise YamlError(f"key {name!r} is not a string")
    if BARE_KEY.fullmatch(name) and name not in RESERVED_KEYS:
        return name
    return quote(name)


def is_block(value: object) -> TypeGuard[dict | list | tuple]:
    return isinstance(value, (dict, list, tuple)) and bool(value)


def block_lines(value: dict | list | tuple, indent: int) -> list[str]:
    pad = " " * indent
    lines = []
    if isinstance(value, dict):
        for name, item in value.items():
            if is_block(item):
                lines.append(f"{pad}{key(name)}:")
                lines += block_lines(item, indent + 2)
            else:
                lines.append(f"{pad}{key(name)}: {scalar(item)}")
        return lines
    for item in value:
        if is_block(item):
            inner = block_lines(item, indent + 2)
            lines.append(f"{pad}- {inner[0][indent + 2:]}")
            lines += inner[1:]
        else:
            lines.append(f"{pad}- {scalar(item)}")
    return lines


def dump(value: object) -> str:
    if is_block(value):
        return "\n".join(block_lines(value, 0)) + "\n"
    return scalar(value) + "\n"


class Reader:
    def __init__(self, text: str) -> None:
        if not text.endswith("\n"):
            raise YamlError("the text does not end with a newline")
        self.lines = text[:-1].split("\n")
        self.pos = 0

    def fail(self, why: str) -> YamlError:
        return YamlError(f"line {self.pos + 1}: {why}")

    def indent_at(self) -> int:
        line = self.lines[self.pos]
        return len(line) - len(line.lstrip(" "))

    def split_key(self, rest: str) -> tuple[str, str] | None:
        """Return (key, text after the colon) when rest starts a mapping entry."""
        if rest.startswith('"'):
            try:
                name, end = DECODER.raw_decode(rest)
            except ValueError:
                return None
        else:
            match = BARE_KEY.match(rest)
            if not match:
                return None
            name, end = match.group(), match.end()
        if rest[end:end + 1] != ":":
            return None
        return name, rest[end + 1:]

    def value(self, text: str) -> object:
        if text.startswith('"'):
            try:
                return json.loads(text)
            except ValueError as error:
                raise self.fail(f"bad quoted string: {error}") from None
        words = {"null": None, "true": True, "false": False, "[]": [], "{}": {}}
        if text in words:
            return words[text]
        if INT.fullmatch(text):
            return int(text)
        if FLOAT.fullmatch(text):
            return float(text)
        raise self.fail(f"unquoted string {text!r}")

    def block(self, indent: int) -> object:
        if self.pos >= len(self.lines) or self.indent_at() != indent:
            raise self.fail(f"expected a block at indent {indent}")
        if self.lines[self.pos][indent:].startswith("- "):
            return self.sequence(indent)
        return self.mapping(indent)

    def sequence(self, indent: int) -> list:
        out = []
        while self.pos < len(self.lines) and self.indent_at() == indent:
            line = self.lines[self.pos]
            if not line[indent:].startswith("- "):
                raise self.fail("expected a list item")
            rest = line[indent + 2:]
            if rest.startswith("- ") or self.split_key(rest):
                # Read "- item" as the item one level deeper.
                self.lines[self.pos] = " " * (indent + 2) + rest
                out.append(self.block(indent + 2))
            else:
                out.append(self.value(rest))
                self.pos += 1
        return out

    def mapping(self, indent: int) -> dict:
        out: dict = {}
        while self.pos < len(self.lines) and self.indent_at() == indent:
            entry = self.split_key(self.lines[self.pos][indent:])
            if entry is None:
                raise self.fail("expected a key")
            name, after = entry
            if name in out:
                raise self.fail(f"duplicate key {name!r}")
            if after:
                out[name] = self.value(after.removeprefix(" "))
                self.pos += 1
            else:
                self.pos += 1
                out[name] = self.block(indent + 2)
        return out

    def document(self) -> object:
        first = self.lines[0]
        if len(self.lines) == 1 and not first.startswith("- ") and not self.split_key(first):
            return self.value(first)
        value = self.block(0)
        if self.pos < len(self.lines):
            raise self.fail("unexpected indent")
        return value


def load(text: str) -> Any:
    value = Reader(text).document()
    canonical = dump(value)
    if canonical != text:
        given, want = text.split("\n"), canonical.split("\n")
        for number, (line, good) in enumerate(zip(given, want), 1):
            if line != good:
                raise YamlError(f"line {number}: not canonical, expected {good!r}")
        raise YamlError("not canonical: the line count differs")
    return value


def read(path: Path) -> Any:
    try:
        return load(path.read_text(encoding="utf-8"))
    except YamlError as error:
        raise YamlError(f"{path}: {error}") from None


def write(path: Path, value: object) -> None:
    path.write_text(dump(value), encoding="utf-8")
