# Build on staged edits with tx run

A build reads the disk, but your edits are still in memory. `tx run` runs
a build or a test on your staged edits, without a commit and without
touching other agents.

```sh
tx run -- cargo test
```

## How it works

The command sees one view. The view is the repository on disk plus the
files that you staged. The command writes into memory, and the writes are
gone when it exits. Nothing returns to disk.

```
repository on disk (read only) ─┐
staged edits of agent A ────────┼─> view (memory) ─> cargo test
writes of the command ──────────┘   gone at exit
```

On Linux, `tx` starts the command in a bubblewrap sandbox. The sandbox
puts a memory overlay over the repository and puts your staged files on
top of it. The kernel frees the overlay when the last process ends, even
after a crash.

On macOS, `tx` runs a small NFS server inside the `tx` process. It
mounts the server on a path under `.tx/run/` and starts the command
there. When the `tx` process ends, the server stops, and macOS unmounts
the view.

Each agent builds into its own cache, `.tx/cache/<agent>/target`, which
`tx` sets as `CARGO_TARGET_DIR`. If you set `CARGO_TARGET_DIR` yourself,
`tx` keeps your folder, and the Linux view makes it writable. An empty
value counts as not set. On Linux, `tx run` refuses a folder that holds
the repository or the start folder, because the command would then write
to disk. A second run with the same inputs compiles no crates again.
`tx run` reads your staged edits once, before the command starts. Edits
that you stage later do not change a running view.

## Why not a git worktree

A worktree gives each agent a full copy of the repository. That copy
hides the staged edits of the other agents behind branches and merges.
The table compares the two ways.

| Question | Worktree or clone | `tx run` |
|---|---|---|
| Start | Full checkout and a cold `target/`. A clone took 8 s. (a) | 0.04 to 0.27 s. The mount took 0.06 s. (b) |
| Disk | 180 MB at start, then 0.2 to 1 GB after a build. (a) | Only the changed files. |
| Cleanup | `rm -rf` of a clone took about 50 s. Leftovers stay. | Nothing. The view is gone at exit, also after SIGKILL. |
| Sharing | Staged edits of others sit behind branches. | One shared set of staged buffers (ADR-0003). |
| Rebuild | A cold `target/` for each copy. | A cache for each agent. A rerun compiles 0 crates. (b) |

(a) Clone probe of 2026-12-18, `research/tx-run/README.md`.
(b) Spike 9 of 2026-12-20, `research/tx-run/plan-2026-12-20.md`.

## Limits

`tx run` keeps no output. `target/` and `.tx/` are not in the view, so
run a normal build after `tx commit` when you need the build result. If
a staged edit deletes a file, the file still shows in the view, because
the view carries no deletions.

When `tx run` is the foreground job of a terminal, the command gets the
terminal while it runs. Ctrl-Z then stops the command, and `tx` waits
until the command continues.

The macOS view keeps the files that the command writes in the memory of
`tx`, up to 4 GiB in total. Past that limit, a write fails with "No space
left on device".

The macOS NFS server listens on loopback, so every local user can connect
to it while a run is active. The server cannot prove who the caller is.
Do not use `tx run` on a Mac that you share with users you do not trust.

On Linux, the view binds only `registry`, `git`, and the lock file
`.package-cache` of your cargo home writable, so builds can fetch crates.
The rest of the cargo home, such as
`bin`, `env`, `config.toml`, and `credentials.toml`, stays read-only, and a
command cannot create a missing file there. On macOS, the view covers only the
repository, so the command can write to your cargo home.

After a crash, macOS needs about 8 s to drop the mount. A command that
uses the mount in that time gets an I/O error.

Linux needs bubblewrap 0.11 or later. `/tmp` in the Linux view is a fresh
tmpfs.
