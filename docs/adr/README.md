# Decisions

One record per subject; each says what holds today (ADR-0001). Numbers
are never reused, so a dropped record leaves a gap.

| Record | Subject |
| --- | --- |
| [0001](0001-decisions-are-recorded-by-subject.md) | How decisions are recorded |
| [0002](0002-edits-target-verified-spans-and-universal-blocks-with-no-ast.md) | Edit addressing: verified spans, universal blocks, no AST |
| [0003](0003-shared-staged-buffers-rebase-concurrent-edits.md) | Shared staged buffers, concurrent line rebasing |
| [0004](0004-tx-is-a-cli-first-binary-with-a-live-watch-tui.md) | CLI-first interface, no MCP requirement, live human TUI |
| [0005](0005-disk-stays-untouched-until-commit.md) | Atomic disk commits |
| [0006](0006-crates-depend-inward-around-a-synchronous-domain.md) | Hexagonal crate layers around a synchronous domain |
| [0007](0007-code-reads-plainly-and-clippy-holds-it-there.md) | Plain Rust style, zero `unsafe`, clippy enforcement |
| [0008](0008-prose-follows-asd-ste100-simplified-technical-english.md) | Prose in ASD-STE100 Simplified Technical English |
| [0009](0009-client-reconnect-recovers-state-from-sequenced-snapshots.md) | Client reconnect, sequenced snapshots, and session state |
| [0010](0010-documentation-uses-mdbook-and-github-pages.md) | Why-first documentation with mdBook and GitHub Pages |
| [0011](0011-edit-programs-use-a-strict-notation.md) | Edit programs: `tx exec` and its strict notation |
| [0012](0012-workspace-state-lives-in-a-tx-folder-behind-the-store-port.md) | Daemonless state in `.tx/`, the `Store` port |
| [0013](0013-read-commands-print-addresses-and-read-them-back.md) | Read commands print addresses and read them back |
| [0014](0014-tx-run-builds-on-staged-edits-in-a-memory-view.md) | `tx run`: builds on staged edits in a memory view |
| [0015](0015-tx-does-not-write-git-or-agent-host-files.md) | No writes to `.git/` or `.claude/` |
