# CellCraft

A native, Jupyter-compatible notebook application for the desktop, written in Rust with
egui/eframe and the craft-libs UI ecosystem.

CellCraft talks to real Jupyter kernels over the ZeroMQ messaging protocol and reads/writes
standard `.ipynb` files, so notebooks stay usable in JupyterLab, VS Code and nbconvert — and
those tools' files open unchanged here.

> **This is an experiment, not a featured application.** Its main objective is to find out how
> fast a working, decent desktop app can be vibe-coded end to end — not to become a product.
> It is **not intended for production use** and should not hold irreplaceable work: use
> JupyterLab or VS Code for anything that matters, and keep backups of every notebook you open
> here.
>
> Status: early (0.1.0). Built, tested and used on Linux. The Windows and macOS code paths exist
> but have not been exercised on those platforms yet.

## How this was built

CellCraft is an experiment in vibe coding: nearly all of it was written by AI coding agents from
natural-language requests rather than typed out by hand, and it has not been audited line by line
by a human. The goal was to measure how quickly a working, decent app could be built this way, so
effort that would normally go into review went into tests instead — unit tests for the document
model, the `.ipynb` codec, the kernel transport and the app's action logic; round-trip tests that
save through nbformat and a real JupyterLab server; and integration tests against a live
`ipykernel`. Treat it accordingly: it is a demonstration, not a production tool. Run the suite,
read the code you rely on, and expect rough edges outside the paths the tests cover.

## Features

- **Cells** — code, markdown and raw cells with syntax highlighting, rich markdown rendering,
  execution counts, collapsed outputs and per-cell run/move/delete controls.
- **Kernels** — discovers all installed kernelspecs (including conda/pyenv environments), starts
  them on demand, and runs execution off the UI thread. Interrupt, restart and shut down from the
  toolbar or Kernel menu. If no Python kernel is present, **Kernel → Install Python Kernel**
  creates a private virtualenv with `ipykernel` under CellCraft's data directory.
- **Project environments** — opening a notebook, or **File → Open Folder…** (Ctrl+Shift+O),
  adopts the nearest `.venv`/`venv`/`env` beside or above it, so the notebook runs with the
  project's own packages. **Kernel → Install Python Packages…** runs `pip install` into that
  environment (or CellCraft's own when the project has none), and a cell that fails with
  `ModuleNotFoundError` offers an **Install <package>** button for the environment it ran in.
- **Outputs** — stdout/stderr, execution results, tracebacks, `image/png` and `image/jpeg`,
  `text/plain`, JSON and rendered `text/markdown`. HTML-rich outputs fall back to their
  `text/plain` representation and say so.
- **Faithful `.ipynb`** — nbformat 4.5 output (v3 notebooks can be read), cell ids preserved,
  attachments and unknown cell/output/notebook keys kept verbatim, atomic saves, autosave,
  save-as, and dirty-state protection when closing tabs or quitting.
- **Notebook tabs** — several notebooks at once, each with its own kernel, plus recent files and
  a sidebar file browser.
- **Light and dark themes** following the desktop preference, with a Material 3 palette.

## Requirements

- Rust 1.95 or newer.
- A Jupyter kernel to execute code: any Python with `ipykernel`, or use the built-in installer.
  Reading, editing and saving notebooks works without a kernel.

## Build and run

```bash
cargo run --release
```

To open a notebook directly:

```bash
cargo run --release -- path/to/notebook.ipynb
```

The same commands are available through [`just`](https://github.com/casey/just): `just build` and
`just run [notebook]` wrap the invocations above, and `just --list` shows every recipe.

## Keyboard shortcuts

Editing works in two modes, as in Jupyter: **command mode** (cell selected, keys control cells)
and **edit mode** (typing in a cell). Click a cell to select it, press `Enter` or double-click to
edit it, `Esc` to return to command mode.

| Command | Shortcut |
| --- | --- |
| Run cell, select below | `Shift+Enter` |
| Run cell, stay | `Ctrl+Enter` |
| Run cell, insert below | `Alt+Enter` |
| Run all cells | `Ctrl+Shift+Enter` |
| Insert cell above / below | `A` / `B` |
| Delete cell | `D` `D` |
| Change to code / markdown / raw | `Y` / `M` / `R` |
| Undo cell deletion | `Z` |
| Copy / cut / paste cell | `C` / `X` / `V` |
| Move selection up / down | `K` / `J` |
| Collapse or expand outputs | `O` |
| Interrupt kernel | `Ctrl+.` |
| Save / Save As | `Ctrl+S` / `Ctrl+Shift+S` |
| New / open / close notebook | `Ctrl+N` / `Ctrl+O` / `Ctrl+W` |
| Toggle sidebar / cycle theme | `Ctrl+B` / `Ctrl+T` |

## Configuration

Preferences (theme, editor font size, autosave interval, sidebar width, recent files, default
kernel, stalled-cell timeout) are stored as `config.toml` in the platform config directory, via
`craft-settings` (`~/.config/cellcraft/config.toml` on Linux). Set `CELLCRAFT_LOG` to change log
verbosity.

`stall_seconds` controls when a running cell with no output is marked stalled: the default is
`300` (five minutes), any positive value is the timeout in seconds, and `0` turns the warning off
for cells that are expected to run silently for a long time. It can also be changed without
editing the file: **View → Preferences…** (Ctrl+,) has a toggle and a slider for it.

## Notebook compatibility

CellCraft writes nbformat 4.5. On load it preserves everything it does not model, including cell
ids, attachments, cell and notebook metadata, unknown output types and unknown top-level keys.
Unknown mime types are kept but shown as a note rather than rendered.

The short version, so the boundaries are clear before you rely on them:

| Area | Status | What you get |
| --- | --- | --- |
| `.ipynb` files (nbformat 4.5) | Works | Reads v3 as well; cell ids, attachments, metadata and unknown keys survive a save |
| Jupyter kernels | Works | Discovery, execution, interrupt, restart and shutdown over the ZeroMQ protocol; local processes only |
| Common outputs | Works | stdout/stderr, execution results, tracebacks, PNG/JPEG images, markdown, JSON and `text/plain` |
| Rich HTML output | Falls back | `text/html` is shown as its `text/plain` form, with a note saying so |
| SVG and other rich mime types | Falls back | Preserved in the file, but shown as "no preview" instead of rendered |
| `update_display_data` | Partial | Arrives as extra output blocks rather than updating the existing one in place |
| Widgets and comms | Missing | No `comm_*` messages, so `ipywidgets` and other comm-based output cannot work |
| `input()` | Missing | The kernel is told stdin is unavailable; calling it raises instead of prompting |
| Math / LaTeX | Missing | Shown as source, no MathJax |
| Completion and inspection | Missing | No `complete_request` or `inspect_request`, so no autocomplete or Shift+Tab help |
| Remote kernels | Missing | No Jupyter server or kernel gateway; kernels are local child processes |

Known limitations:

- `input()` is not supported (the kernel is asked not to allow stdin); a cell that calls it
  raises an error instead of prompting.
- HTML and LaTeX are not rendered: HTML outputs fall back to `text/plain`, and LaTeX in markdown
  is shown as its source.
- "Restart kernel" stops the kernel; a fresh one starts on the next run.
- Kernels run locally; remote kernels are not supported.

## Project layout

```
src/main.rs        process start-up and the eframe window
src/app.rs         application shell: state, actions, dialogs, kernel events
src/ui/            immediate-mode views (cells, editor, outputs, toolbar, sidebar, theme)
src/core/          document model: notebook, cells, execution state, sessions
src/storage/       .ipynb codec, atomic writes, background saver
src/kernel/        discovery, install, process supervision, Jupyter wire protocol
src/config/        persisted preferences
src/extensions/    command registry shared by menus, toolbar and shortcuts
src/utils/         ANSI stripping, text truncation, timestamps, tracing setup
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the layering and communication rules, and
[docs/PLAN.md](docs/PLAN.md) for dependency justification and the phased plan.

## Packaging

[`packaging/`](packaging/README.md) holds recipes for building distribution packages from source:
Arch (`PKGBUILD`), Fedora (RPM spec), Debian/Ubuntu (`debian/`), Windows (ZIP and Inno Setup
installer) and macOS (`.app` bundle). Each target builds the same `cargo build --release --locked`
binary.

These recipes have not been run on real build hosts — shell syntax, the plist and the desktop entry
were checked, nothing was built — so treat the first attempt for each as a work item. Android is
documented but not packaged: the crate has no Android entry point, and without a local Python
kernel it could not execute cells anyway. See [packaging/android/README.md](packaging/android/README.md).

## Tests

```bash
cargo test
```

This runs the unit tests plus an end-to-end kernel test that launches the managed `ipykernel`
and executes real code (it skips when no managed kernel is installed).

`tests/jupyter_roundtrip.rs` checks `.ipynb` fidelity against Jupyter itself: CellCraft saves,
nbformat and a real JupyterLab server read and save the notebook, and CellCraft must reload it
without metadata or output drift. Point `JUPYTER_PYTHON` at an interpreter with `nbformat` and
`jupyterlab` to run it:

```bash
JUPYTER_PYTHON=/path/to/venv/bin/python cargo test --test jupyter_roundtrip
```

Most of these have recipes too: `just test` runs the suite, `just unit` only the unit tests, `just
kernel` the ipykernel tests, and `just roundtrip /path/to/venv/bin/python` sets `JUPYTER_PYTHON`
for you. `just --list` shows the rest.

## License

Licensed under 
- MIT license ([LICENSE](LICENSE))
