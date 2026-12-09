# Alternatives and prior art

Survey of existing tools across agent editors, structural CLIs, live
watch TUIs, and multi-agent version control as of December 2026. This
file states findings only; settled decisions live in `docs/adr/`.

## 1. Agent-driven daemon editors

### `mina` (`github.com/335g/minae`)

- **[R]** Created 2026-08-09, last pushed 2026-09-16, 0 stars, 0 forks
  (checked via GitHub API on 2026-12-09).
- **[R]** Rust daemon (`minad`) owns open documents, undo groups,
  selections, tree-sitter, and LSP (`rust-analyzer`,
  `typescript-language-server`). Headless `minas` CLI sends verified,
  content-addressed edits; optional `minae` ratatui TUI attaches over
  the same socket.
- **[I]** Closest architectural match to `tx`, but couples tightly to
  LSP/tree-sitter and currently targets Rust and TypeScript only.

### `djinnvim` (`github.com/anschnapp/djinnvim`)

- **[R]** Python MCP server and CLI backed by an auto-spawned buffer
  daemon. Uses count-free Vim vocabulary (`ciw`, `dap`, `at each /pat/`)
  with `ed`-style one-command, one-viewport-echo discipline and atomic
  temp-file rename on `write`.
- **[R]** Single-file only; no multi-file batch or live human watch TUI.

### `LLVim` / `VimGPT`

- **[U]** Drive headless Neovim via generated Vim keystrokes. High
  round-trip overhead and fragile on multi-step command sequences.

## 2. Structural and semantic code CLIs

### `ast-grep` (`ast-grep.github.io`)

- **[U]** Mature Rust CLI for AST-aware pattern search and rewrite
  across 20+ languages. Best existing drop-in replacement for `sed` on
  supported code languages; no daemon, no live TUI, no non-code support.

### `Serena` (`github.com/oraios/serena`)

- **[R]** MCP server wrapping LSP for symbolic retrieval and edits. Cut
  read tokens by 66.1% in comprehension benchmarks and beat `codex_like`
  by 11x tokens on hard multi-file tasks, but scored below plain `grep`
  in a broader Claude Code benchmark due to MCP and LSP overhead.

### `tsq` / `dook`

- **[R]** Tree-sitter "jq for code" CLIs for symbol outlines and
  definition lookup. Read-only.

## 3. Live human-watch TUIs (sidecar viewers)

### `sideye` (`github.com/jimmy-guzman/sideye`)

- **[R]** Read-only TUI sitting beside a CLI coding agent. Watches
  filesystem and git diffs, marks recently touched files, shows
  diagnostics. Does not participate in the edit loop.

### `teep` (`github.com/teep-app/teep`)

- **[R]** Rust split-pane live viewer with git diff, markdown rendering,
  and quick inline typo edits (`i`, `Ctrl-S`). Watches disk after writes.

### `hunk` (`github.com/ofirgall/hunk`)

- **[R]** Review-first terminal diff viewer with `--watch` and a local
  loopback daemon (`hunk session navigate`) that lets agents steer the
  human's review window and add inline comments.

## 4. Multi-agent version control

### Zed `DeltaDB` (`delta.dev`)

- **[R]** Public beta Sep 2026. Stores every file edit, chat message,
  comment, and worktree change as deltas in a CRDT DAG (Eg-walker
  style) persisted in SQLite and synced via Durable Objects.
- **[R]** Gives subagents parallel timelines without Git commits,
  tracks "Agent Blame" per line, and syncs back to Git commits as
  checkpoints.
- **[I]** Solves team collaboration and PR replacement at platform
  scale; does not aim to be a tiny local Unix edit primitive or solve
  LLM token-efficient edit addressing.
