set positional-arguments

# List recipes.
default:
    @just --list

# Build the workspace binaries.
build *args:
    cargo build --workspace {{args}}

# Install the release tx binary to ~/.cargo/bin.
install:
    cargo install --path crates/tx-cli --force

# Format or check formatting across the workspace.
fmt *args:
    cargo fmt --all {{args}}

# Run clippy with warnings denied.
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Verify hexagonal crate boundaries (ADR-0006).
layers:
    uv run python scripts/check_layers.py

# Verify agent skill sync and doc links.
docs:
    uv run python scripts/check_docs.py

# Run all workspace tests.
test *args:
    cargo test --workspace {{args}}

# Run the A/B token-savings benchmark harness.
bench *args:
    uv run python bench/run_ab.py {{args}}

# Run benchmark harness unit and end-to-end tests.
bench-test:
    uv run python -m unittest discover -s bench -p 'test_*.py'

# Run all local gates before committing.
check: (fmt "--check") lint layers docs test
