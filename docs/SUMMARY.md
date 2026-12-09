# Summary

[Why tx](index.md)

# Start here

- [Install and try tx](getting-started.md)

# Use tx

- [Review and commit](workflow.md)
- [Coordinate agents](agents.md)
- [Recover from conflicts](recovery.md)
- [Watch and editor tools](watch.md)
- [Command reference](commands.md)

# Understand tx

- [Buffers, versions, and transactions](concepts.md)
- [Architecture](architecture.md)
- [Limits and guarantees](limits.md)

# Contribute

- [Development](development.md)
- [Release tx](releasing.md)
- [Write documentation](writing.md)
- [Design decisions](adr/README.md)
  - [0001: Decision records](adr/0001-decisions-are-recorded-by-subject.md)
  - [0002: Verified spans and blocks](adr/0002-edits-target-verified-spans-and-universal-blocks-with-no-ast.md)
  - [0003: Daemon and rebasing](adr/0003-a-local-daemon-owns-buffers-and-rebases-concurrent-edits.md)
  - [0004: CLI and TUI](adr/0004-tx-is-a-cli-first-binary-with-a-live-watch-tui.md)
  - [0005: Commit and export](adr/0005-disk-stays-untouched-until-commit-or-patch-export.md)
  - [0006: Crate boundaries](adr/0006-crates-depend-inward-around-a-synchronous-domain.md)
  - [0007: Code style](adr/0007-code-reads-plainly-and-clippy-holds-it-there.md)
  - [0008: Simplified Technical English](adr/0008-prose-follows-asd-ste100-simplified-technical-english.md)
  - [0009: Client recovery](adr/0009-client-reconnect-recovers-state-from-sequenced-snapshots.md)
  - [0010: Documentation site](adr/0010-documentation-uses-mdbook-and-github-pages.md)
