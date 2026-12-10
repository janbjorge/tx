#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Test the release installer and installed binary without public uploads."""

from __future__ import annotations

import functools
import hashlib
import http.server
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading

from prepare_installer import ORIGINAL_SHA256, VERIFIED_SHA256, prepare_installer


def run(
    command: list[str],
    directory: Path,
    environment: dict[str, str],
    success: bool = True,
    stdin: str | None = None,
) -> str:
    result = subprocess.run(
        command,
        cwd=directory,
        env=environment,
        input=stdin,
        capture_output=True,
        text=True,
        timeout=30,
    )
    output = result.stdout + result.stderr
    assert (result.returncode == 0) == success, output
    return output


def environment_for(home: Path) -> dict[str, str]:
    environment = dict(os.environ)
    for key in list(environment):
        if key.startswith(("TX_", "INSTALLER_", "CARGO_DIST_", "XDG_")):
            del environment[key]
    environment.pop("GITHUB_PATH", None)
    environment.update(
        HOME=str(home),
        PATH="/usr/bin:/bin:/usr/sbin",
        XDG_CONFIG_HOME=str(home / ".config"),
        ZDOTDIR=str(home),
        no_proxy="127.0.0.1,localhost",
    )
    return environment


def check_archive(archive: Path, installer: Path) -> None:
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    checksum = archive.with_suffix(archive.suffix + ".sha256").read_text().split()[0]
    assert digest == checksum, "Archive does not match its published checksum"
    assert digest in installer.read_text(), "Installer lacks this archive's checksum"
    with tarfile.open(archive) as package:
        paths = {str(Path(member.name).relative_to(archive.name.removesuffix(".tar.gz")))
                 for member in package.getmembers()}
    for required in ("tx", "SKILL.md", "references/hooks.md", "nvim/plugin/tx.lua", "LICENSE"):
        assert required in paths, f"Archive lacks {required}"


def check_workflow(binary: Path, directory: Path, environment: dict[str, str]) -> None:
    workspace = directory / "workspace"
    workspace.mkdir()
    greeting = workspace / "greeting.txt"
    greeting.write_text("Hello, world.\nKeep this line.\n")

    def command(*arguments: str, success: bool = True, stdin: str | None = None) -> str:
        return run([str(binary), *arguments], workspace, environment, success, stdin)

    def substitute(pattern: str, expect: int, success: bool = True) -> str:
        program = (
            "sub {\n"
            "  file { greeting.txt }\n"
            "  target { all lines }\n"
            f"  find {{ {pattern} }}\n"
            "  with { Hello from tx. }\n"
            f"  expect {{ {expect} }}\n"
            "}\n"
        )
        return command("exec", success=success, stdin=program)

    try:
        assert "greeting.txt@v1" in command("find", "Hello", "greeting.txt")
        substitute(r"Hello, world\.", 1)
        assert greeting.read_text() == "Hello, world.\nKeep this line.\n"
        assert "+Hello from tx." in command("diff", "greeting.txt")
        substitute("missing", 1, success=False)
        assert "+Hello from tx." in command("diff", "greeting.txt")
        command("undo")
        assert command("diff", "greeting.txt").strip() == ""
        substitute(r"Hello, world\.", 1)
        command("commit", "greeting.txt")
        assert greeting.read_text() == "Hello from tx.\nKeep this line.\n"
    finally:
        command("shutdown")


def check_preparation(directory: Path, environment: dict[str, str]) -> None:
    assert prepare_installer(ORIGINAL_SHA256) == VERIFIED_SHA256
    assert prepare_installer(VERIFIED_SHA256) == VERIFIED_SHA256
    for invalid in ("", ORIGINAL_SHA256 * 2, VERIFIED_SHA256 * 2,
                    ORIGINAL_SHA256 + VERIFIED_SHA256):
        try:
            prepare_installer(invalid)
        except ValueError:
            continue
        raise AssertionError("Unexpected verifier template was accepted")
    shell = 'check_cmd() { return 1; }; err() { echo "$1" >&2; exit 1; };\n'
    output = run(["sh", "-c", shell + VERIFIED_SHA256], directory, environment, success=False)
    assert "SHA-256 verification requires" in output, output


def check_install(
    directory: Path, artifacts: Path, target: str, base_url: str, environment: dict[str, str]
) -> None:
    installer = artifacts / "tx-cli-installer.sh"
    command = ["sh", str(installer)]
    environment["TX_CLI_DOWNLOAD_URL"] = base_url
    binary = Path(environment["HOME"]) / ".local/bin/tx"
    if sys.platform == "darwin":
        assert shutil.which("sha256sum", path=environment["PATH"]) is None
    check_preparation(directory, environment)
    assert prepare_installer(installer.read_text()) == installer.read_text()
    manifest = json.loads((artifacts / "dist-manifest.json").read_text())
    version = manifest["releases"][0]["app_version"]

    run(command, directory, environment)
    assert run([str(binary), "--version"], directory, environment).strip() == f"tx {version}"
    assert "watch" in run([str(binary), "--help"], directory, environment)
    resolved = run(["sh", "-c", '. "$HOME/.profile"; command -v tx'], directory, environment)
    assert resolved.strip() == str(binary), "Shell setup does not expose the installed binary"
    check_workflow(binary, directory, environment)

    run(command, directory, environment)
    original = binary.read_bytes()
    for suffix in ("missing", "corrupt", "tampered"):
        environment["TX_CLI_DOWNLOAD_URL"] = f"{base_url}/{suffix}"
        output = run(command, directory, environment, success=False)
        if suffix == "tampered":
            assert "checksum mismatch" in output, output
        assert binary.read_bytes() == original, "Failed update changed the installed binary"

    environment["TX_CLI_DOWNLOAD_URL"] = base_url
    environment["TX_CLI_INSTALL_DIR"] = str(directory / "custom bin")
    environment["TX_CLI_NO_MODIFY_PATH"] = "1"
    run(command, directory, environment)
    custom = Path(environment["TX_CLI_INSTALL_DIR"]) / "tx"
    assert custom.read_bytes() == original
    print(f"OK: {target}: install, PATH, edit, undo, commit, reinstall, failed updates, custom path")


def tamper_archive(source: Path, destination: Path) -> None:
    replacement = b"#!/bin/sh\nprintf '%s\\n' 'tampered tx'\n"
    with tarfile.open(source) as original, tarfile.open(destination, "w:gz") as tampered:
        changed = False
        for member in original.getmembers():
            if member.isfile() and Path(member.name).name == "tx":
                member.size = len(replacement)
                tampered.addfile(member, io.BytesIO(replacement))
                changed = True
            else:
                tampered.addfile(member, original.extractfile(member) if member.isfile() else None)
        assert changed, "Fixture did not change the executable"


def main() -> None:
    target, location = sys.argv[1:]
    artifacts = Path(location).resolve()
    archive = artifacts / f"tx-cli-{target}.tar.gz"
    check_archive(archive, artifacts / "tx-cli-installer.sh")
    # Short paths keep macOS Unix sockets below the platform path limit.
    with tempfile.TemporaryDirectory(prefix="tx-release-", dir="/tmp") as temporary:
        directory = Path(temporary)
        home = directory / "home"
        home.mkdir()
        downloads = directory / "downloads"
        downloads.mkdir()
        shutil.copy2(archive, downloads / archive.name)
        corrupt = downloads / "corrupt"
        corrupt.mkdir()
        (corrupt / archive.name).write_bytes(b"not a release archive")
        tampered = downloads / "tampered"
        tampered.mkdir()
        tamper_archive(archive, tampered / archive.name)
        handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(downloads))
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            base_url = f"http://127.0.0.1:{server.server_port}"
            check_install(directory, artifacts, target, base_url, environment_for(home))
        finally:
            server.shutdown()
            server.server_close()
            thread.join()


if __name__ == "__main__":
    main()
