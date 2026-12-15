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

# Check locked dependencies against RustSec advisories.
audit:
    cargo audit

# Find dead code and unused crate dependencies.
dead-code:
    cargo clippy --workspace --all-targets -- -D unused -D unreachable_pub
    cargo machete

# Verify hexagonal crate boundaries (ADR-0006).
layers:
    uv run --script scripts/check_layers.py

# Verify skill sync, documentation sources, and checker tests.
docs:
    uv run --script scripts/check_docs.py
    uv run --python 3.11 python -m unittest discover -s scripts -p 'test_docs.py'

# Build the static site and verify rendered links.
docs-build: docs
    mdbook build
    uv run --script scripts/check_book.py

# Run the tutorial against a built or explicitly supplied tx binary.
docs-examples binary="target/debug/tx":
    TX_DOCS_BINARY="$1" uv run --python 3.11 python -m unittest discover -s scripts -p 'test_docs.py'

# Preview the documentation at http://localhost:3000.
docs-serve:
    mdbook serve --hostname 127.0.0.1

# Run all workspace tests.
test *args:
    cargo test --workspace {{args}}

# Run the property tests with many cases in release mode.
fuzz-deep cases="1000000":
    PROPTEST_CASES="$1" cargo test --release -p tx-lang -p tx-app fuzz_tests

# Run one coverage-guided fuzz target with libFuzzer (needs nightly and cargo-bolero).
fuzz-cover package target time="60s":
    cargo +nightly bolero test -p "$1" "$2" -T "$3" --target "$(rustc +nightly -vV | sed -n 's/^host: //p')"

# Run the A/B token-savings benchmark harness.
bench *args:
    uv run --script bench/run_ab.py {{args}}

# Run benchmark harness unit and end-to-end tests.
bench-test:
    uv run --script bench/test_harness.py

# Measure verified edit workflows with two tokenizers.
bench-api *args:
    uv run --script bench/study_api.py {{args}}

# Test transcript counting and workflow equivalence.
bench-api-test:
    uv run --script bench/test_study_api.py

# Run the Python unit tests for the benchmark and the layer check.
py-test:
    uv run --script bench/test_harness.py
    uv run --script bench/test_run.py
    uv run --script bench/test_replay.py
    uv run --script scripts/test_check_layers.py

# Run the Neovim plugin tests (needs nvim; not part of check or CI).
nvim-test:
    nvim --headless -u NONE -l editors/nvim/tests/actor.lua

# Validate the release version and packaging plan.
release-plan tag="":
    dist plan ${1:+--tag="$1"}

# Build one platform archive.
release-build target tag="":
    rustup target add "$1"
    mkdir -p target
    dist build --artifacts=local --target "$1" ${2:+--tag="$2"} --output-format=json > target/release-manifest.json
    cp target/release-manifest.json "target/distrib/$1-dist-manifest.json"

# Build the universal installer from all platform archives.
release-package tag="":
    mkdir -p target
    dist build --artifacts=global ${1:+--tag="$1"} --output-format=json > target/release-manifest.json
    uv run --script scripts/prepare_installer.py target/distrib/tx-cli-installer.sh
    cp target/release-manifest.json target/distrib/dist-manifest.json

# Test installation and the first-edit workflow in temporary directories.
release-smoke target directory="target/distrib":
    uv run --script scripts/test_release.py "$1" "$2"

# Run all local gates before committing.
check: (fmt "--check") lint layers docs py-test test
