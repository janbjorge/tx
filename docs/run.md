# Build on staged edits with tx run

A build reads the disk, but your edits are still staged in memory.
`tx run` runs a build or a test on the workspace plus your staged
files. It needs no commit and does not touch other agents.

```sh
tx run -- cargo test
```

## How it works

The command sees one view: the workspace on disk plus your staged files.
Its writes live in memory and vanish at exit. Nothing returns to disk.
`tx run` reads your staged edits once, before the command starts.
Later edits do not change a running view. The disk is live: a commit of
another agent shows in a running view.

The view holds the staged files of one actor. The actor is `--agent`, then
`TX_AGENT`, then the name of your Claude Code session. Agents that share a
session id must set `TX_AGENT`, or they share one view. `tx run` prints one
line on stderr that names the actor and the staged file count, for
example `tx run: actor=alice, staged=2`. A count of 0 means the build
sees the disk only.

A file can also hold staged edits of another agent. The view shows them too,
and `tx run` names those agents on stderr. If a file changed on disk after
you staged it, `tx run` stops with `STALE`, as `tx commit` does.

- **Linux:** a bubblewrap sandbox (0.11 or later) puts a memory overlay
  over the workspace. Your staged files go on top. Your home directory gets
  a memory overlay too, so tool caches work.
- **macOS:** `tx` mounts a small NFS server under `.tx/run/` and starts
  the command there. macOS unmounts the view when `tx` ends. `sandbox-exec`
  keeps the command off the workspace on disk.

Each agent builds into its own cache, `.tx/cache/<agent>/target`, which
`tx` sets as `CARGO_TARGET_DIR`. A rerun with the same inputs compiles
no crates. If you set `CARGO_TARGET_DIR` yourself, `tx` keeps it. `tx`
never deletes a cache. Delete `.tx/cache/<agent>` when that agent is done.

## Why not a git worktree

A worktree gives each agent a full copy of the repository. The staged
edits of other agents sit behind branches and merges. `tx run` shares
one set of staged buffers (ADR-0003).

| Question | Worktree or clone | `tx run` |
|---|---|---|
| Start | Full checkout, cold `target/`. A clone took 8 s. (a) | 0.04 to 0.27 s. (b) |
| Cleanup | `rm -rf` took about 50 s. | Nothing. The view is gone at exit. |
| Rebuild | A cold `target/` for each copy. | A cache for each agent. (b) |

(a) Clone probe of 2026-12-18, `research/tx-run/README.md`.
(b) Spike 9 of 2026-12-20. Its notes are not in the repository.

## Python on macOS

The macOS view has another path than the workspace. An editable install
stores the path of the workspace, so Python looks for your code on disk.
There, a file with staged edits cannot be read, and the import fails. Use one
of these commands:

```sh
tx run -- uv run pytest                    # installs the project from the view
tx run -- env PYTHONPATH=src pytest        # reads src/ of the view first
```

## Limits

- `tx run` keeps no output. `target/` and `.tx/` are not in the view, and
  the count leaves out a staged file there.
  Run a normal build after `tx commit` when you need the build result.
- A build compiles a file again after `tx undo`. The view gives a file
  that had staged edits the time of its last content change.
- On a disk that ignores case, write each name as the disk stores it. In the
  macOS view, another spelling reads the file without your staged edits.
- On macOS, the NFS server listens on loopback, so every local user can
  connect while a run is active. Do not use `tx run` on a Mac that you
  share with users you do not trust.
- On macOS, an absolute path to the workspace goes to the disk. The command
  cannot write there, and it cannot read a file that you staged or deleted.
- On macOS, a command that starts `sandbox-exec` itself fails. For Swift, use
  `swift build --disable-sandbox`.
- The macOS view has no hard links, sockets, or FIFOs. They fail with
  `Input/output error`.
- On macOS, a `tx` that hangs for about 8 s loses the view. The command then
  gets I/O errors until it ends.
- On Linux, `/tmp` starts empty. Writes to it and to your home directory
  vanish at exit. Other paths outside the workspace are read-only.
- When the output of `tx run` goes into a pipe, the command cannot read the
  terminal. A program after the pipe, such as a pager, can.
- `tx` passes a hangup on to the command, so `nohup tx run` does not keep the
  command alive. Write `tx run -- nohup <cmd>` and redirect the output.
- `tx run` refuses a symlink on the paths that it writes under `.tx/`.
- The macOS view is at `.tx/run/<agent>/view` inside the repository. A
  relative path that leaves the repository, such as `../dep`, does not reach
  its target, and a write to it fails. A tool
  that reads config files from parent directories, such as Cargo, reads the
  repository files a second time.

Other platform limits are in [limits.md](limits.md).
