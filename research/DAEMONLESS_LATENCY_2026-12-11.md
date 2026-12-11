# Latency baseline before the daemon removal

Status: 2026-12-11. Baseline for task 1 of `plans/drop-daemon.md`.
This note records measurements and makes no decision.

The numbers are **[R]**: `bench/latency.py` printed them on one run.
Explanations of the numbers are **[I]** unless a line says otherwise.

## Setup

- Binary: `target/debug/tx` (`tx 0.3.0`, dev profile), built from
  commit `551c007` plus the uncommitted work in the tree. **[R]**
- Machine: Apple M2 Pro, arm64, macOS. Other agents and daemons ran on
  the same machine during the run. **[R]**
- Workspace: a temp copy of the `before/` tree of
  `bench/corpus/tasks/gleam/02e8e613d6`. It is the largest task. It
  holds one file, `language-server/src/code_action.rs`, 481,699 bytes.
  **[R]**
- Each command runs as a new process with `--root`. One warm-up
  `status` call spawns the daemon before the timed calls. **[R]**
- 50 calls for each command. p50 and p95 are nearest-rank values. **[R]**

What each row times:

- `peek`: `tx peek <file> 100..140`.
- `status`, `log`: the default output.
- `exec`: a program that inserts one comment line after the last line
  of the main file. The staged state grows by one transaction per call.
- `commit`: `tx commit <file>`. An untimed `exec` stages one edit
  before each timed commit.
- `peek x8`: 10 rounds of 8 threads that start `tx peek` at one
  barrier, each on a different span. "per call" is the time of each
  process (80 samples). "wall" is the time of each round (10 samples).
- `--version`: process start and exit with no daemon call. It is the
  floor for every other row.

## Results

Process start floor: `--version` p50 10.4 ms, p95 13.4 ms. **[R]**

The first call in a fresh workspace took 35.2 ms. It includes the
daemon spawn. **[R]**

| Command | Small p50 ms | Small p95 ms | Large p50 ms | Large p95 ms |
| --- | ---: | ---: | ---: | ---: |
| peek | 11.8 | 16.8 | 11.1 | 14.2 |
| status | 11.5 | 15.5 | 11.2 | 15.0 |
| log | 11.1 | 14.7 | 11.7 | 15.2 |
| exec | 22.8 | 24.4 | 22.2 | 23.7 |
| commit | 129.8 | 132.8 | 128.6 | 136.4 |
| peek x8, per call | 26.2 | 46.9 | 28.1 | 53.9 |
| peek x8, wall | 44.6 | 53.9 | 44.1 | 61.6 |

Store size, the SQLite file plus its WAL and SHM files: **[R]**

| Point | Bytes |
| --- | ---: |
| After the small run | 6,640,992 |
| Large state, before the timed calls | 14,256,168 |
| After the large run | 14,293,032 |

## How the large state was built

`build_large_state` in `bench/latency.py` runs after the small run.
**[R]**

1. It writes 49 extra files, `extra/file_00.rs` to
   `extra/file_48.rs`. Each file is the first 1000 lines of the main
   file. With the main file, the workspace has 50 files.
2. It runs 950 `exec` calls. Each call inserts one line in one file,
   round robin over the 50 files. Then one bare `tx commit` writes them
   all. These 950 transactions become finished log rows.
3. It runs one more `exec` on each of the 50 files. This leaves 50
   dirty buffers and 50 staged transactions.

The script reads `tx status --json` and `tx log --json` to check the
result. It printed "50 dirty buffers, 1050 log rows". The build took
14.0 s. **[R]**

The log has 1050 rows, not 1000. The small run left 100 finished rows.
`FINISHED_TX_LIMIT` (`crates/tx-app/src/workspace.rs:47`) keeps the
newest 1000 finished rows. The 50 staged rows are extra. **[R]**

During the timed large run, each `commit` writes only the main file.
The other 49 buffers stay dirty. The script printed "49 dirty buffers,
1049 log rows" at the end. **[R]**

## Observations

- With the daemon, `peek`, `status` and `log` cost 0.7 ms to 1.4 ms
  more than process start at p50. **[R]** The daemon holds the state in
  memory, so the store size does not reach these calls. **[I]**
- Between the two states, the p50 of each row moves by 1.9 ms or less.
  The largest move is `peek x8` per call. **[R]**
  A daemonless build that loads the whole store on every call can
  change this. The plan estimates a full snapshot load of 9.5 ms to
  26.6 ms in Python. **[R]** (`plans/drop-daemon.md`, A4)
- `commit` is the slowest command, near 130 ms in both states. **[R]**
  `crates/tx-app/src/store.rs:201` and `:227` call `sync_all` on the
  temp file and on its directory. **[R]** On macOS, Rust `sync_all`
  uses `F_FULLFSYNC`, which can take tens of ms per call. **[U]**
  The fsync calls are a likely cause of most of the 130 ms. **[I]**
- 8 parallel peeks take about 26 ms to 28 ms per call at p50, against
  about 11 ms for one peek. **[R]** Process start contention on the
  machine and the daemon's lock can both add to this. The data does
  not separate the two. **[I]**
- The plan's estimate of process start is 12.2 ms. This run measured
  10.4 ms at p50 for the debug binary. **[R]**

## Limits

- One run on one machine with other load. Single numbers can move by a
  few ms between runs. A 3-call trial run gave the same order of
  numbers. **[R]**
- Debug build only. No release profile was built. **[R]**
- The 49 extra files are copies of one Rust file, not real projects.
  The store is 14.3 MB, larger than the 5.8 MB of the real database in
  the plan estimate. **[R]**

## Rerun

```bash
cargo build -p tx-cli
uv run --script bench/latency.py
uv run --script bench/latency.py --tx target/debug/tx --calls 50
```

The script runs `tx init` when the binary lists an `init` command. It
runs `tx shutdown` when the binary lists `shutdown`. It reads the
store size from `.tx/state.db` or from `~/.cache/tx/<hash>.db`. It
deletes the temp workspace and its cache files at the end. **[R]**
