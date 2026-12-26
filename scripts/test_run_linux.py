#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["testcontainers>=4.16,<5"]
# ///
"""Run the Linux tests of `tx run` in a container, on each host with Docker."""

from __future__ import annotations

import unittest
from pathlib import Path

from testcontainers.core.container import DockerContainer
from testcontainers.core.image import DockerImage

REPOSITORY = Path(__file__).resolve().parent.parent
# The volume keeps the downloaded crates and the build between two runs.
CACHE_VOLUME = "tx-run-e2e"


class LinuxRunTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        image = cls.enterClassContext(
            DockerImage(REPOSITORY / "scripts/run_linux", tag=CACHE_VOLUME, clean_up=False)
        )
        cls.container = cls.enterClassContext(
            DockerContainer(str(image))
            .with_command("sleep infinity")
            .with_volume_mapping(REPOSITORY, "/repo", "ro")
            .with_volume_mapping(CACHE_VOLUME, "/cache", "rw")
            # Bubblewrap needs mounts and user namespaces.
            .with_kwargs(init=True, security_opt=["seccomp=unconfined", "apparmor=unconfined"])
        )

    def cargo_test(self, *arguments: str) -> None:
        cargo = ["cargo", "test", "--locked", "--target-dir", "/cache/target"]
        result = self.container.exec([*cargo, *arguments])
        output = result.output.decode()
        print(output)
        self.assertEqual(result.exit_code, 0, output)

    def test_the_backend(self) -> None:
        self.cargo_test("-p", "tx-sandbox", "--lib")

    def test_the_sandbox(self) -> None:
        # One thread, because the tests look for processes by name.
        run = ["--", "--ignored", "--test-threads=1"]
        self.cargo_test("-p", "tx-sandbox", "--test", "linux_e2e", *run)

    def test_the_command_line(self) -> None:
        self.cargo_test("-p", "tx-cli", "--test", "run", "--", "--include-ignored")


if __name__ == "__main__":
    unittest.main()
