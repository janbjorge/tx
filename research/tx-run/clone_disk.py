"""Measure the real disk use of a clonefile(2) clone. macOS only.

Usage: python3 clone_disk.py ROOT BASE

ROOT is a Cargo repository. BASE is a new folder on the same volume as
ROOT, for example ROOT/.tx/views/zz-probe. The script clones every
top-level entry except .tx into BASE/tree, runs cargo build --workspace
there two times, and removes BASE. It fails when BASE exists, and it
stops when less than 8 GB is free.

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


ROOT, BASE = sys.argv[1], sys.argv[2]
free0 = free_mb(ROOT)
print(f"free before: {free0:.0f} MB")
if free0 < 8000:
    sys.exit("less than 8 GB free: probe not run")

os.makedirs(BASE + "/tree")
t = time.perf_counter()
for name in sorted(os.listdir(ROOT)):
    if name != ".tx":
        clone(ROOT + "/" + name, BASE + "/tree/" + name)
print(f"clone of everything except .tx: {time.perf_counter() - t:.2f} s")
time.sleep(2)
free1 = free_mb(ROOT)
print(f"disk taken by the fresh clone: {free0 - free1:.0f} MB")

env = {k: v for k, v in os.environ.items() if k != "CARGO_TARGET_DIR"}
command = ["cargo", "build", "--workspace", "--offline"]
t = time.perf_counter()
build = subprocess.run(
    command, cwd=BASE + "/tree", env=env, capture_output=True, text=True
)
seconds = time.perf_counter() - t
print(f"cargo build --workspace in the clone: exit {build.returncode}, {seconds:.2f} s")
print("   " + "\n   ".join(build.stderr.strip().splitlines()[-3:]))
compiled = sum(
    1 for line in build.stderr.splitlines() if line.strip().startswith("Compiling")
)
print(f"   crates compiled: {compiled}")
time.sleep(2)
free2 = free_mb(ROOT)
print(f"disk taken by that build: {free1 - free2:.0f} MB")

t = time.perf_counter()
build = subprocess.run(
    command, cwd=BASE + "/tree", env=env, capture_output=True, text=True
)
seconds = time.perf_counter() - t
print(f"second cargo build in the clone: exit {build.returncode}, {seconds:.2f} s")

t = time.perf_counter()
subprocess.run(["rm", "-rf", BASE], check=True)
print(f"rm -rf: {time.perf_counter() - t:.2f} s")
time.sleep(2)
print(f"free after removal: {free_mb(ROOT):.0f} MB (before: {free0:.0f} MB)")
