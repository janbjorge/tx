# `tx run`: builds on staged edits, and where the work stopped

Status: 2026-12-18. jb stopped the work on this date. This note records what
was built, what was measured, and what the sources say. It makes no decision.

Tags are those of the [research index](../README.md). A number from a local
run is **[R]**: a script in this folder, or a command that this note names,
printed it on one run. A web source is **[R]** when a script fetched the page
on 2026-12-18 and found the quoted text in it. A claim from a search summary,
from a page that the script did not get, or from memory is **[U]**.

## The goal

`tx run --agent A -- <cmd>` runs any command on a view. A view is the
repository on disk plus the staged edits of agent A. The command writes to a
private place, and the repository does not change. Two agents can then build
two versions at the same time with no Git worktree.

The plan of 2026-12-17 is in [plan-2026-12-17.md](plan-2026-12-17.md). It
holds 15 design decisions (D1 to D15), 6 known limits (L1 to L6) and 13 tasks
with the proof for each task. It is a record of that date. It does not include
the pool idea of this note.

## Why the work stopped

jb gave the requirement on 2026-12-18. The view must be a union of the
repository and the staged edits. Its cost must be near the number of changed
files. jb uses macOS and builds `tx` for that use.

These findings did not meet the requirement:

- macOS has no union or overlay file system that a normal user can mount. See
  "Ways to get a union on macOS".
- The macOS backend that was built copies the repository with `clonefile`. Its
  cost grows with the number of files in the repository. See "Measurements".
- A pool of such copies stays close to Git worktrees. See "Compared with Git
  worktrees".

Linux has the union (overlayfs). The Linux backend was planned and not built.

## What exists

The code is at the Git tag `shelved/tx-run`, commit `41e199e`. On 2026-12-18
the tag was only in the local clone of jb. **[R]** The tag holds 8 commits
after `2597bd3`:

| Commit | Content |
|---|---|
| `611062e` | ADR-0013, and revisions of ADR-0003, 0004, 0005, 0006 and 0012 |
| `6d52f13` | `.github/workflows/spike-bwrap.yml`, a spike for the Linux backend |
| `2e45101` | `tx-domain`: `view.rs`, the pure plan of a view and of write-back |
| `a172209` | `tx-app`: `run.rs`, the use case, and the ports `ViewHost` and `Tracked` |
| `2b0aa66` | New crate `tx-run`: the macOS adapter |
| `376e6ca` | `tx-cli`: the command `tx run`, macOS only |
| `58f8743` | `tx-cli`: the command `tx gc`, which removes views |
| `41e199e` | The watchdog repeats its kill until the process group is empty |

To read a file of the tag:

```sh
git show shelved/tx-run:docs/adr/0013-tx-run-builds-staged-edits-in-a-view.md
git show shelved/tx-run:crates/tx-app/src/run.rs
```

What the code does:

- **Three phases.** Phase 1 reads the staged edits of the agent in a read
  transaction. Phase 2 locks the view, syncs it, runs the command and reads
  the changes, with no store transaction. Phase 3 stages the changes of the
  command as one transaction of the agent.
- **Crash-only sync.** The view keeps a manifest of the staged files that it
  holds. The sync removes the manifest, applies the plan, and writes the
  manifest last. A missing manifest means that the view is broken, and the
  next run builds it again.
- **Write-back.** Files that the command changed come back as staged edits of
  the agent. The code skips a file that `tx` cannot load as text. It refuses a
  hunk next to an edit of another agent.
- **Overlap.** `tx run` refuses to start when another agent has a staged edit
  that overlaps an edit of this agent.
- **Unix exit codes.** The exit code of the command passes through. A signal
  that stops the command stops `tx run` by the same signal. 127 means not
  found, 126 means cannot run, and 125 means a failure of `tx`.
- **macOS view.** A folder `.tx/views/<agent>/` holds a clone of each
  top-level entry (made with `cp -c -R`), a state file and a lock. The command
  runs in its own process group. A watchdog process kills the group when `tx`
  dies.

Test counts when each part was committed **[R]**: `tx-domain` view tests 13
passed, `tx-app` run tests 26 passed, `tx-run` macOS tests 11 passed, `tx-cli`
`run` tests 12 passed and `gc` tests 10 passed. The watchdog test passed 20 of
20 runs after `41e199e`.

Not done **[R]**:

- The Linux backend. No code exists for it. The spike workflow never ran.
- A compile of the new crates on Linux.
- A test with a terminal. No interactive command was tried.
- Plan tasks 10 (`tx commit --git`) and 12 (benchmarks), and most of task 5
  (the Git adapter).

**[I]** The `tx-domain` and `tx-app` parts do not depend on how a view is
made. A union backend would be a new adapter behind the `ViewHost` port.

## Measurements

Setup **[R]**: Apple M2 Pro, 10 cores, macOS 27.0.1 (26A434), APFS. The
subject is this repository on 2026-12-17 and 2026-12-18:

- 303 tracked files, and 10,103 untracked files that Git does not ignore.
- 70,602 files outside `target/` and `.tx/`.
- 325,581 files in `target/`.
- `du -d2 -h` gave 21G for the repository and 19G for `target/`.

Other processes ran on the machine during each run. Each number is from one
run.

### The backend that was built

A debug build of the shelved code. **[R]**

| Step | Time |
|---|---|
| First `tx run --agent X -- true`, which makes the view | 122.09 s |
| Second run | 0.12 s |
| Third run | 0.14 s |
| `cargo build -p tx-domain` in the repository | 1.72 s |
| The same build in the view, first time | 1.64 s |
| The same build in the view, second time | 0.21 s |

**[I]** The first run is slow because `cp -c -R` walks the tree and clones one
file at a time.

### One `clonefile` call for each subtree

Script: [clone_time.py](clone_time.py). **[R]**

| Part | Files | Time | Per file |
|---|---|---|---|
| Each top-level entry except `target/` and `.tx/`, one call each | 70,602 | 3.684 s | |
| Of that: `bench/` | 49,803 | 2.346 s | 47.1 µs |
| Of that: `research/` | 10,111 | 0.958 s | 94.7 µs |
| Of that: `crates/` | 8,108 | 0.264 s | |
| Of that: `.git/` | 2,318 | 0.092 s | |
| `target/` in one call | 325,581 | 7.454 s | 22.9 µs |
| `target/` with 8 threads over 262 subtrees | 325,581 | 4.248 s | 13.0 µs |
| Only the tracked files, one call for each file | 303 | 0.090 s | 297.0 µs |

An earlier run of `target/` in one call gave 5.66 s. **[R]** The sum of 3.684
s and 4.248 s is 7.93 s, which is 15.4 times faster than 122.09 s. **[R]** No
run timed all subtrees in parallel in one pass.

The `clonefile(2)` manual page on this machine says: "Cloning directories with
these functions is strongly discouraged. Use copyfile(3) to clone directories
instead." **[R]**

### Real disk use of a clone

Scripts: [clone_disk.py](clone_disk.py) and
[clone_growth.py](clone_growth.py). Disk use is the change of free space, read
with `statvfs`. **[R]**

| Step in one clone | Disk | Time |
|---|---|---|
| Clone of everything except `.tx/` | 182 MB, and 180 MB in a second run | 8.05 s |
| `cargo build --workspace` with no edit | -2 MB, 0 crates compiled | 0.58 s |
| The same build again | | 0.16 s |
| One comment line added to `crates/tx-domain/src/lib.rs`, then `cargo build --workspace` | +192 MB, 7 crates compiled | 6.4 s |
| Then `cargo test --workspace --no-run` | +611 MB, 13 crates compiled | 8.4 s |
| The clone after these steps | 983 MB | |

- Four clones in that state take 3,932 MB. **[R]**
- `du` gave 37G for a view of the built backend, 36G of it in `target/`.
  **[R]** `du` counts shared blocks again in each clone. **[I]**
- The growth of a clone after a change of toolchain or dependencies was not
  measured. Each clone then compiles everything and holds its own full build
  output. **[I]**

### Removal

`rm -rf` of each of the three large parts took 23.0 s to 26.2 s in
`clone_time.py`. `rm -rf` of a full clone took 50.36 s and 50.1 s. **[R]**
Removal costs more time than creation.

## Ways to get a union on macOS

A union here means a view made of layers. Its cost does not grow with the
number of files in the repository.

- **Kernel union mount (`mount -o union`).** "Earlier versions of macOS have
  supported the union mount file system as expected, but Sonoma 14.4.1 doesn't
  appear to behave as intended." **[R]** [Eclectic Light] A mail of 2018 says:
  "Mac OS does not support union mounts. They're there, they are honored by
  posix programs, but everything that using the apple file system interface
  bypasses it." **[R]** [MacPorts list]
- **nullfs.** The kernel has it, "behind the `com.apple.private.nullfs_allow`
  entitlement on modern versions of macOS". **[R]** [mount_nullfs README]
- **APFS snapshots.** They need the entitlement
  `com.apple.developer.vfs.snapshot`, which Apple gives to backup
  applications. **[U]** [Apple forum 786595] The script got a bot check and
  not the page.
- **Disk image with a shadow file.** `hdiutil attach -shadow` "prevents
  modification of the original image and allows read-only images to be
  attached read/write". New formats such as ASIF "are available exclusively
  through diskutil image". **[R]** [hdiutil manual] The repository must then
  be in a disk image. **[I]** No source says if one image can be attached more
  than once, each time with its own shadow file.
- **File Provider.** "You implement an app extension that integrates with the
  system." **[R]** [WWDC21 10182] A command-line tool with no app bundle
  cannot do that. **[I]**
- **FSKit.** "FSKit is a user-space API and has been introduced in macOS
  15.4." **[R]** [macFUSE backends] "FSKit lets an app extension do that job
  in user space instead." A file system that takes a folder or a URL "needs
  macOS 26 or later". The user turns it on in System Settings: "In the File
  System Extensions row, click the info button on the right, then turn on the
  extension you want." **[R]** [Sidemount] Speed: "I/O performance of FSKit
  volumes is not on par with volumes using the kernel extension backend."
  **[R]** [macFUSE backends] In one benchmark, `find` over 282 files took 5 ms
  native and 132 ms on FSKit, and `cat` of 16 files took 11 ms and 47 ms.
  **[R]** [turnkey issue 25] An Apple engineer is said to call the performance
  "not great". **[U]** [Apple forum 799283]
- **macFUSE.** Its two backends are a kernel extension and FSKit. **[R]**
  [macFUSE backends]
- **FUSE-T.** "FUSE-T is a kext-less implementation of FUSE for macOS that
  uses NFS v4 local server instead of a kernel extension." **[R]**
  [FUSE-T README] For "bundling with commercial software", "The software
  vendor has to obtain a commercial license from the FUSE-T authors". **[R]**
  [FUSE-T licence] The user must install it. **[U]**
- **Library interposition (`DYLD_INSERT_LIBRARIES`).** "dyld strips these
  variables from any binary protected by System Integrity Protection (SIP) or
  launched with the hardened runtime". **[R]** [North Pole] One test found:
  "/bin/sh cleared both DYLD_INSERT_LIBRARIES and DYLD_LIBRARY_PATH". **[R]**
  [nix dyld experiment] "Ninja runs every command through /bin/sh -c, and SIP
  purges DYLD_* variables when a protected binary like /bin/sh is launched."
  **[R]** [chipStar issue 1690] The `libredirect` library of nixpkgs uses this
  method: "The library can be used also on Darwin". **[R]** [nixpkgs PR 50246]
  A build that starts a shell loses the redirection for all processes below
  that shell. **[I]**
- **Symlink farm.** Bazel "builds a sandbox directory consisting of symlinks
  that point to the original source files". **[R]** [Bazel sandboxing] One iOS
  app got "a 55% performance penalty when using sandboxfs instead of the 270%
  penalty it got from symlink forests". **[R]** [sandboxfs retrospective] "The
  problem occurs when tools use functions such as fs.realpath (or similar) to
  expand symlinks." **[R]** [rules_nodejs issue 1487] A toolchain wrapper that
  "computes the execroot by resolving symlinks first" failed in the same way.
  **[R]** [gcc-toolchain issue 261] A path with `..` through a symlinked
  folder resolves in the real parent. A write through a symlink changes the
  original file. **[I]**
- **Own file system over loopback NFS.** This is the one way found that needs
  no install and gives a union. Turso AgentFS does it: "Instead, we use NFS,
  which macOS has supported natively for decades. We start a localhost NFS
  server that exposes the same overlay filesystem, then mount it using the
  built-in /sbin/mount_nfs." Its sandbox profile "allows all file reads but
  restricts writes to the NFS mountpoint". **[R]** [AgentFS overlay post]
  Version 0.4.0 removed "macFUSE support on macOS (replaced by NFS)". **[R]**
  [AgentFS changelog] "This software is in BETA." **[R]** [AgentFS README] In
  its overlay, "Base layer is never modified", and a delete makes a whiteout
  marker. **[R]** [AgentFS overlay guide]
  - Mount. The `nfsserve` README gives the command below for macOS. **[R]**
    [nfsserve README] Another project used such a mount and "Checked as an
    admin and as a standard user." **[R]** [sacdfs issue 420] No mount was
    tried here.
  - Rust crates on [crates.io] on 2026-12-18 **[R]**: `nfs3_server` 0.12.1
    (2026-12-13), 0.12.0 (2026-12-06) and 0.11.1 (2026-10-21). `nfsserve`
    0.11.0 (2026-04-01) and 0.10.2 (2024-04-03).
  - Speed. One project measured builds over loopback NFS on macOS against
    native: "No-op build: 2.5x to 3.4x. One-line-edit rebuild: 2.6x to 3.2x
    (0.8s to 0.96s against 0.3s)." Its first server "was 3-5x on clean builds
    and 9x to 55x on warm builds". **[R]** [cowfs issue 18]
  - Costs **[I]**: `tx` must then implement and keep a file system (lookup,
    copy-up, whiteouts, rename, stable file numbers, locks). Each file access
    of the build goes through the `tx` process. A server that dies leaves a
    mount that hangs, which is against the crash-only cleanup of plan decision
    D3.
- **Linux virtual machine.** The Linux union works in the guest. The build
  then makes Linux binaries. **[I]** One measurement of `stat` through
  virtiofs on one host: root file system in the guest 1.2 µs, OrbStack 16 µs,
  Docker Desktop 531 µs, Apple container 613 µs. **[R]** [ossein issue 192] No
  source says if overlayfs accepts a virtiofs folder as its lower layer.

The mount command of the `nfsserve` README:

```sh
mount_nfs -o nolocks,vers=3,tcp,rsize=131072,actimeo=120,port=11111,mountport=11111 localhost:/ demo
```

## What other tools do

- **uv.** The link mode "Defaults to clone (also known as Copy-on-Write) on
  macOS and Linux, and hardlink on Windows." **[R]** [uv settings] Its code:
  "On macOS with APFS, tries to clone the entire directory in a single
  syscall." When that fails, it logs "falling back to per-file reflink".
  **[R]** [uv link.rs] It links files from a cache. It is not a union. **[I]**
- **pnpm.** "On Linux and Windows it tries hardlinking before cloning; on
  macOS it tries cloning before hardlinking." **[R]** [pnpm settings]
- **Bazel.** "darwin-sandbox is similar, but for macOS. It uses Apple's
  sandbox-exec tool to achieve roughly the same as the Linux sandbox." **[R]**
  [Bazel sandboxing] "Today, sandboxfs is effectively abandoned, and macOS
  sandboxing performance remains an unsolved problem." **[R]**
  [sandboxfs retrospective] The sandboxfs repository "was archived by the
  owner on Jun 19, 2026". **[R]** [sandboxfs repository]
- **Buck2.** "Buck2 currently does not sandbox local-only build steps".
  **[R]** [Buck2 README]
- **Nix on macOS.** It is said to use `sandbox-exec` profiles. **[U]**
- **BranchFS.** It needs "Linux with FUSE support or macOS with macFUSE".
  **[R]** [BranchFS README]
- **try.** It "uses Linux's namespaces (via `unshare`) and the overlayfs union
  filesystem". **[R]** [try README]
- **Anthropic sandbox-runtime.** It "uses native OS sandboxing primitives
  (`sandbox-exec` on macOS, `bubblewrap` on Linux)". **[R]**
  [sandbox-runtime README] It allows or denies access. It gives no overlay.
  **[I]**
- **Dagger container-use.** "This repository was archived by the owner on Dec
  17, 2026." **[R]** [container-use]
- **cow.** A clone tool. On macOS "clonefile(2) clones the whole tree in a
  single call rather than per file", and "no macOS timings are claimed here".
  **[R]** [cow README]
- **A clone benchmark.** "One fclonefileat per file is the largest single cost
  of the clone path (~110–150 µs per file; 2.27 s at 20k, 11.66 s at 100k),
  and APFS per-file clones barely parallelise. One clonefile(2) per directory
  subtree is 8–15× faster." **[R]** [tadpole issue 641]
- **Git worktrees.** One benchmark on one repository: `git worktree add` 826
  ms, `git clone --shared` 870 ms, local `git clone` 982 ms. **[R]** [Fletch]
- **Other agent tools.** Codex CLI is said to use Seatbelt to allow and deny.
  Cursor and Conductor are said to use Git worktrees. Sprites is said to use
  micro-VMs in the cloud. **[U]**

## Papers

The title and the abstract of each paper were read on arXiv. The full papers
were not read.

- [2602.08199][arxiv-2602.08199] "Fork, Explore, Commit: OS Primitives for
  Agentic Exploration". A "branch context" gives "copy-on-write state
  isolation with independent filesystem views and process groups" and a
  "lifecycle of fork, explore, and commit/abort". **[R]** Its file system is
  said to be BranchFS, on FUSE. **[U]**
- [2510.05556][arxiv-2510.05556] "Toward Systems Foundations for Agentic
  Exploration". "generic tools such as CRIU or container commits are not fast
  enough". It names open problems, with "fork semantics" and "external
  side-effects" among them. **[R]**
- [2612.26545][arxiv-2612.26545] "PruneFS: Regeneration-Aware Filesystem
  Checkpointing for Coding Agents". "many of these files, such as build
  artifacts, can be regenerated by the agent on rollback and need not be
  checkpointed". **[R]**
- [2612.19986][arxiv-2612.19986] "Fast Agent-native Filesystem Recovery via
  Dependency-Guided Rollback with Lancet". "dependency-guided rollback: undo
  effects related to user-specified files or directories while preserving
  unrelated effects". **[R]**
- [2611.32255][arxiv-2611.32255] "TimeTravelContainer: A Live Forking Sandbox
  for Stateful Agent Exploration". "TimeTravelContainer (TTC), a rootless
  container runtime". **[R]** It is said to run Linux binaries on macOS
  through a hypervisor. **[U]**
- [2612.18011][arxiv-2612.18011] "Promptly Crashed: Systematic Crash
  Consistency Testing for LLM Agents". For an agent that writes files, "what a
  power failure or kernel crash leaves on disk remains unstudied". **[R]**
- [1810.02904][arxiv-1810.02904] "Finding Crash-Consistency Bugs with Bounded
  Black-Box Crash Testing". B3 "exhaustively generates workloads within this
  bounded space" and tests each one "by simulating power-loss crashes while
  the workload is being executed". **[R]** The test in `tx-app` that stops the
  view sync at each step follows this model. **[I]**

## The pool idea

This idea was not built. All of this section is **[I]**.

- `tx` keeps a small set of view folders, named slots here. The number of
  slots is the number of commands that run at the same moment. It is not the
  number of agents.
- `tx run` locks a free slot. It makes the files of the slot equal to the
  repository plus the staged edits of the agent. It runs the command, stages
  the changes, and frees the slot.
- The next agent takes the same slot. The build output in the slot stays, so
  the next build is incremental.
- `tx` clones a new slot only when all slots are busy.
- Only `tx gc` removes a slot, in the background, because removal is slow.
- The time to give a slot to a different agent was not measured.

## Compared with Git worktrees

All of this section is **[I]**, apart from the tagged numbers.

A clone view differs from a worktree in these ways:

- It holds all files on disk, with ignored files (build output, installed
  dependencies) and uncommitted work. A new worktree holds tracked files only.
- A build in a new clone compiled 0 crates. **[R]** A new worktree has no
  build output.
- It needs no branch, no merge and no cherry-pick. The work lands with
  `tx commit`.
- `tx` refuses an overlapping edit when the agent stages it. With worktrees, a
  conflict shows at the merge.
- The agent stays in the repository root.

A worktree is better in these ways:

- It needs no new tool. Coding agents support worktrees now.
- Each agent has a branch, so each agent can have a pull request.
- Any tool can edit the files. `tx run` sees only the edits made with `tx`.
- An editor, a server or a debugger can stay open in a worktree. A view exists
  for one command.

The two are equal in these ways:

- Tests that share a port or a database collide.
- Each build that runs at the same time grows its own build output.

On the level of the file system, a pool of clones is a managed set of folders
like worktrees, with no Git.

## Linux

- Plan decision D1 is `bwrap` 0.11 or later with an overlay in user, mount and
  PID namespaces. It was not built, and its spike never ran. **[R]**
- Ubuntu LTS can ship a `bwrap` older than 0.11 (plan limit L6). **[U]**
- For a clone backend on Linux: ext4 has no reflink. btrfs and XFS have a
  reflink for each file. No call clones a directory tree at once. **[U]**
  These three claims are from memory.

## Questions for a restart

1. Is a build in AgentFS on macOS fast enough? This tests loopback NFS with no
   new code.
2. Can a normal user mount loopback NFS on a folder of their own, on the macOS
   version in use?
3. Does macOS now have an overlay or union mount for normal users? Is FSKit
   now fast, and can a command-line tool use it?
4. What does the Linux spike print?
5. How long does it take to give a clone to a different agent?
6. How large does a clone get after a change of toolchain or dependencies?

## Not checked

- The two Apple forum threads. A bot check stopped the script.
- The full text of each paper.
- Nix on macOS, Codex CLI, Cursor, Conductor and Sprites. The claims are from
  search summaries.
- A disk image attached more than once with separate shadow files.
- Linux. Nothing ran on Linux.

[Eclectic Light]: https://eclecticlight.co/2024/05/05/last-week-on-my-mac-one-week-three-bugs/
[MacPorts list]: https://www.mail-archive.com/macports-users@lists.macports.org/msg03977.html
[mount_nullfs README]: https://github.com/JamaicanMoose/mount_nullfs
[Apple forum 786595]: https://developer.apple.com/forums/thread/786595
[hdiutil manual]: https://keith.github.io/xcode-man-pages/hdiutil.1.html
[WWDC21 10182]: https://developer.apple.com/videos/play/wwdc2021/10182/
[macFUSE backends]: https://github.com/macfuse/macfuse/wiki/FUSE-Backends
[Sidemount]: https://sidemount.app/blog/fskit-macos-26
[turnkey issue 25]: https://github.com/firefly-engineering/turnkey/issues/25
[Apple forum 799283]: https://developer.apple.com/forums/thread/799283
[FUSE-T README]: https://github.com/macos-fuse-t/fuse-t
[FUSE-T licence]: https://github.com/macos-fuse-t/fuse-t/blob/main/License.txt
[North Pole]: https://northpole.security/cookbook/block-dyld-injection
[nix dyld experiment]: https://github.com/smorinlabs/mac-relocatable-nix-dyld-interpose
[chipStar issue 1690]: https://github.com/CHIP-SPV/chipStar/issues/1690
[nixpkgs PR 50246]: https://github.com/NixOS/nixpkgs/pull/50246
[Bazel sandboxing]: https://bazel.build/docs/sandboxing
[sandboxfs retrospective]: https://blogsystem5.substack.com/p/whatever-happened-to-sandboxfs
[sandboxfs repository]: https://github.com/bazelbuild/sandboxfs
[rules_nodejs issue 1487]: https://github.com/bazel-contrib/rules_nodejs/issues/1487
[gcc-toolchain issue 261]: https://github.com/f0rmiga/gcc-toolchain/issues/261
[AgentFS overlay post]: https://turso.tech/blog/agentfs-overlay
[AgentFS changelog]: https://github.com/tursodatabase/agentfs/blob/main/CHANGELOG.md
[AgentFS README]: https://github.com/tursodatabase/agentfs
[AgentFS overlay guide]: https://docs.turso.tech/agentfs/guides/overlay
[nfsserve README]: https://github.com/huggingface/nfsserve
[sacdfs issue 420]: https://github.com/dsd-toolbox/sacdfs/issues/420
[crates.io]: https://crates.io/crates/nfs3_server
[cowfs issue 18]: https://github.com/zeeshanhaque21/cowfs/issues/18
[ossein issue 192]: https://github.com/farcloser/ossein/issues/192
[uv settings]: https://docs.astral.sh/uv/reference/settings/
[uv link.rs]: https://github.com/astral-sh/uv/blob/main/crates/uv-fs/src/link.rs
[pnpm settings]: https://pnpm.io/settings/node-modules
[Buck2 README]: https://github.com/facebook/buck2
[BranchFS README]: https://github.com/multikernel/branchfs
[try README]: https://github.com/binpash/try
[sandbox-runtime README]: https://github.com/anthropics/sandbox-runtime
[container-use]: https://github.com/dagger/container-use
[cow README]: https://github.com/cesarferreira/cow
[tadpole issue 641]: https://github.com/dills122/tadpole/issues/641
[Fletch]: https://fletch.sh/blog/git-worktrees-vs-clones-for-ai-agents/
[arxiv-2602.08199]: https://arxiv.org/abs/2602.08199
[arxiv-2510.05556]: https://arxiv.org/abs/2510.05556
[arxiv-2612.26545]: https://arxiv.org/abs/2612.26545
[arxiv-2612.19986]: https://arxiv.org/abs/2612.19986
[arxiv-2611.32255]: https://arxiv.org/abs/2611.32255
[arxiv-2612.18011]: https://arxiv.org/abs/2612.18011
[arxiv-1810.02904]: https://arxiv.org/abs/1810.02904
