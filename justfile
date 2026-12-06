# CellCraft developer commands. Run `just --list` to see them all.
# Requires `just` (https://github.com/casey/just); everything else is plain cargo.

# List the available recipes.
default:
    @just --list

# Compile the app in debug mode (faster to iterate on than the release profile).
build:
    cargo build

# Run the app. Pass a notebook: `just run path/to/notebook.ipynb`.
run *args:
    cargo run --release {{args}}

# Run every test. Integration tests skip themselves without the named environments.
test:
    cargo test

# Run only the unit tests, which need no Python at all.
unit:
    cargo test --lib

# Check .ipynb fidelity against nbformat and a real JupyterLab server.
# Point it at an interpreter that has both: `just roundtrip /path/to/venv/bin/python`.
roundtrip python="python3":
    JUPYTER_PYTHON={{python}} cargo test --test jupyter_roundtrip

# Launch the managed ipykernel and exercise execution, errors and heartbeat loss.
kernel:
    cargo test --test kernel_smoke

# Type-check the crate, its tests and binaries without building an executable.
check:
    cargo check --all-targets

# Format the tree.
fmt:
    cargo fmt

# Lint without denying warnings, so existing pedantic lints do not block work.
lint:
    cargo clippy --all-targets
