"""Measure how a clonefile(2) clone grows when a build runs in it. macOS only.

Usage: python3 clone_growth.py ROOT BASE

ROOT is this repository. BASE is a new folder on the same volume as
ROOT, for example ROOT/.tx/views/zz-probe. The script clones every
top-level entry except .tx into BASE/tree. In the clone it adds one
comment line to crates/tx-domain/src/lib.rs, runs cargo build
--workspace, and runs cargo test --workspace --no-run. Then it removes
BASE. It does not change ROOT. It fails when BASE exists, and it stops
when less than 12 GB is free.

Disk use is the change of free space (statvfs). Other writers on the
volume change the result.
"""

import ctypes
import os
import subprocess
import sys
import time

libc = ctypes.CDLL(None, use_errno=True)
libc.clonefile.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32]


def clone(src, dst):
    if libc.clonefile(os.fsencode(src), os.fsencode(dst), 1) != 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err), src)


def free_mb(path):
    s = os.statvfs(path)
    return s.f_bavail * s.f_frsize / 1e6


def cargo(args, cwd, env):
    t = time.perf_counter()
    run = subprocess.run(
        ["cargo", *args, "--offline"], cwd=cwd, env=env, capture_output=True, text=True
    )
    compiled = sum(
        1 for line in run.stderr.splitlines() if line.strip().startswith("Compiling")
    )
    return run.returncode, time.perf_counter() - t, compiled


ROOT, BASE = sys.argv[1], sys.argv[2]
free0 = free_mb(ROOT)
if free0 < 12000:
    sys.exit("less than 12 GB free: probe not run")
os.makedirs(BASE + "/tree")
for name in sorted(os.listdir(ROOT)):
    if name != ".tx":
        clone(ROOT + "/" + name, BASE + "/tree/" + name)
time.sleep(2)
free1 = free_mb(ROOT)
print(f"fresh clone: {free0 - free1:.0f} MB")

tree = BASE + "/tree"
env = {k: v for k, v in os.environ.items() if k != "CARGO_TARGET_DIR"}
with open(tree + "/crates/tx-domain/src/lib.rs", "a") as handle:
    handle.write("\n// probe edit\n")

code, seconds, compiled = cargo(["build", "--workspace"], tree, env)
time.sleep(2)
free2 = free_mb(ROOT)
print(
    f"edit lowest crate, cargo build --workspace: exit {code}, {seconds:.1f} s, "
    f"{compiled} crates compiled, disk +{free1 - free2:.0f} MB"
)

code, seconds, compiled = cargo(["test", "--workspace", "--no-run"], tree, env)
time.sleep(2)
free3 = free_mb(ROOT)
print(
    f"then cargo test --workspace --no-run: exit {code}, {seconds:.1f} s, "
    f"{compiled} crates compiled, disk +{free2 - free3:.0f} MB"
)
print(f"slot total after clone, build and test build: {free0 - free3:.0f} MB")

t = time.perf_counter()
subprocess.run(["rm", "-rf", BASE], check=True)
print(f"rm -rf: {time.perf_counter() - t:.1f} s")
time.sleep(2)
print(f"free after removal: {free_mb(ROOT):.0f} MB (before: {free0:.0f} MB)")
