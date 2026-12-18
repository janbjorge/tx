"""Time clonefile(2) on a repository, one call for each subtree. macOS only.

Usage: python3 clone_time.py ROOT BASE

ROOT is the repository. BASE is a new folder on the same volume as ROOT,
for example ROOT/.tx/views/zz-probe. The script creates BASE, fills it
with clones, removes each part with rm -rf, and removes BASE. It fails
when BASE exists.

Parts:
A: each top-level entry except target and .tx, one call each.
B: target in one call.
C: target with 8 threads, one call for each subtree two levels down.
D: only the files that Git tracks, one call for each file.
E: the time to remove each part.
"""

import ctypes
import os
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

libc = ctypes.CDLL(None, use_errno=True)
libc.clonefile.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32]
NOFOLLOW = 1


def clone(src, dst):
    if libc.clonefile(os.fsencode(src), os.fsencode(dst), NOFOLLOW) != 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err), src)


def count(path):
    if not os.path.isdir(path) or os.path.islink(path):
        return 1
    total = 0
    for _, _, files in os.walk(path):
        total += len(files)
    return total


ROOT, BASE = sys.argv[1], sys.argv[2]
os.makedirs(BASE)

# A: everything except target and .tx, one kernel call per top-level entry
os.makedirs(BASE + "/a")
rows = []
start = time.perf_counter()
for name in sorted(os.listdir(ROOT)):
    if name in (".tx", "target"):
        continue
    t = time.perf_counter()
    clone(ROOT + "/" + name, BASE + "/a/" + name)
    rows.append((time.perf_counter() - t, name))
total_a = time.perf_counter() - start
files_a = sum(count(ROOT + "/" + name) for _, name in rows)
print(f"A non-target one-call-per-top-entry: {total_a:.3f} s for {files_a} files")
for seconds, name in sorted(rows, reverse=True)[:6]:
    print(f"   {seconds:.3f} s {name} ({count(ROOT + '/' + name)} files)")

# B: target, one kernel call
os.makedirs(BASE + "/b")
t = time.perf_counter()
clone(ROOT + "/target", BASE + "/b/target")
total_b = time.perf_counter() - t
files_t = count(ROOT + "/target")
print(f"B target one call: {total_b:.3f} s for {files_t} files")

# C: target, parallel over the children two levels down
os.makedirs(BASE + "/c/target")
jobs = []
for name in os.listdir(ROOT + "/target"):
    src = ROOT + "/target/" + name
    dst = BASE + "/c/target/" + name
    if os.path.isdir(src) and not os.path.islink(src):
        os.makedirs(dst)
        for child in os.listdir(src):
            jobs.append((src + "/" + child, dst + "/" + child))
    else:
        jobs.append((src, dst))
for workers in (8,):
    t = time.perf_counter()
    with ThreadPoolExecutor(workers) as pool:
        list(pool.map(lambda job: clone(*job), jobs))
    seconds = time.perf_counter() - t
    print(f"C target parallel x{workers} over {len(jobs)} subtrees: {seconds:.3f} s")

# D: only the files Git tracks, one call per file
listed = subprocess.run(
    ["git", "-C", ROOT, "ls-files", "-z"], capture_output=True, check=True
).stdout.split(b"\0")
tracked = [os.fsdecode(p) for p in listed if p]
t = time.perf_counter()
made = set()
for rel in tracked:
    parent = os.path.dirname(BASE + "/d/" + rel)
    if parent not in made:
        os.makedirs(parent, exist_ok=True)
        made.add(parent)
    clone(ROOT + "/" + rel, BASE + "/d/" + rel)
seconds = time.perf_counter() - t
print(f"D tracked files only, per file: {seconds:.3f} s for {len(tracked)} files")

# E: removal cost
for part in ("a", "b", "c", "d"):
    t = time.perf_counter()
    subprocess.run(["rm", "-rf", BASE + "/" + part], check=True)
    print(f"E rm -rf {part}: {time.perf_counter() - t:.3f} s")
os.rmdir(BASE)
