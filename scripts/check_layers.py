#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Enforce hexagonal crate boundaries defined in ADR-0006."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

# Allowed workspace dependencies per crate (inward only).
ALLOWED_WORKSPACE_DEPS: dict[str, set[str]] = {
    "tx-domain": set(),
    "tx-lang": set(),
    "tx-app": {"tx-domain", "tx-lang"},
    "tx-store-sqlite": {"tx-domain", "tx-app"},
    "tx-daemon": {"tx-domain", "tx-app", "tx-store-sqlite"},
    "tx-tui": {"tx-domain", "tx-daemon"},
    "tx-cli": {"tx-domain", "tx-app", "tx-daemon", "tx-tui"},
}

# Crates that must remain pure and synchronous (no tokio, no std::fs / std::net).
PURE_CRATES: set[str] = {"tx-domain", "tx-lang"}
FORBIDDEN_IN_PURE: tuple[str, ...] = ("std::fs", "std::net", "tokio")


def main() -> int:
    raw = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        text=True,
    )
    meta = json.loads(raw)
    workspace_names = {pkg["name"] for pkg in meta["packages"]}
    errors: list[str] = []

    for pkg in meta["packages"]:
        name = pkg["name"]
        if name not in ALLOWED_WORKSPACE_DEPS:
            errors.append(f"unknown workspace crate '{name}'; add it to ALLOWED_WORKSPACE_DEPS")
            continue

        allowed = ALLOWED_WORKSPACE_DEPS[name]
        for dep in pkg["dependencies"]:
            dep_name = dep["name"]
            if dep_name in workspace_names and dep_name not in allowed:
                errors.append(
                    f"layer violation: '{name}' depends on '{dep_name}' (allowed: {sorted(allowed)})"
                )
            if name in PURE_CRATES and dep_name == "tokio":
                errors.append(f"layer violation: pure crate '{name}' depends on 'tokio'")

        if name in PURE_CRATES:
            manifest_dir = Path(pkg["manifest_path"]).parent
            for rs_file in (manifest_dir / "src").rglob("*.rs"):
                text = rs_file.read_text(encoding="utf-8")
                for token in FORBIDDEN_IN_PURE:
                    if token in text:
                        errors.append(
                            f"purity violation: '{rs_file}' in '{name}' references '{token}'"
                        )

    if errors:
        for err in errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1

    print(f"OK: {len(workspace_names)} workspace crates obey ADR-0006 boundaries")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
