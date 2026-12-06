# CellCraft implementation plan

## Dependencies and why

| Crate | Version | Role and justification |
| --- | --- | --- |
| `eframe` / `egui` | 0.36 | Native window + immediate-mode UI. Version chosen because `craft-ui 1.4.7` is built against egui 0.36; using 0.37+ would put two incompatible egui types in one binary. `glow` backend keeps the build and binary far smaller than wgpu. |
| `egui_extras` | 0.36 | `syntect` syntax highlighting for code cells, `svg` loader for craft-ui icons, `image` loader for `image/png` kernel output. |
| `egui_commonmark` | 0.25 | Rendered markdown for markdown cells and `text/markdown` outputs. 0.25 is the last release on egui 0.36. |
| `craft-ui` | 1.4.7 | craft-libs UI: `tabs` (strip fitting + accessible tabs), `buttons::IconButton`, `icons::SvgIconSet`, `theme::aphrody` Material 3 palette, `theme::WidgetPalette`. |
| `craft-settings` | 1.4.7 | craft-libs settings storage: `config.toml` location, comment-preserving TOML merge, atomic saves, recovery. |
| `tokio` | 1 | Multi-thread runtime for kernel sockets and child processes on a dedicated thread. |
| `zeromq` | 0.7 | Pure-Rust ZeroMQ (no libzmq/system dependency) with tokio runtime and DEALER/SUB/REQ sockets — exactly the Jupyter transport. |
| `bytes` | 1 | Frame type used by `zeromq`'s multipart messages; must match its `bytes` version. |
| `serde` / `serde_json` | 1 | `.ipynb` JSON codec and protocol payloads. `preserve_order` keeps mime-bundle and metadata key order stable on save. |
| `thiserror` | 2 | Explicit, typed errors per layer (`IpynbError`, `KernelError`, `ProtocolError`). |
| `uuid` | 1 v4 | Jupyter message ids and session ids. |
| `base64` | 0.22 | Decoding `image/png`/`image/jpeg` output payloads. |
| `tracing` / `tracing-subscriber` | 0.1 / 0.3 | Structured logs, `RUST_LOG`-controlled. |
| `rfd` | 0.18 | Native open/save dialogs through the XDG portal (no GTK dev headers required). Run on a worker thread so dialogs never block a frame. |
| `libc` | 0.2 (unix) | `SIGINT` for kernel interrupt, as Jupyter's own frontends do. |

Deliberately **not** used: a second egui version, any web view, `zmq` (libzmq bindings, system
dependency), `chrono` (a 20-line civil-date formatter covers RFC3339 timestamps), and any
markdown/LaTeX renderer beyond `egui_commonmark` (LaTeX stays source-faithful rather than
pretending to typeset).

## Module responsibilities

| Module | Responsibility |
| --- | --- |
| `main.rs` | tracing init, `eframe::run_native`, window options |
| `app.rs` | `eframe::App`; owns workspace, settings, kernel manager, saver, dialogs; dispatches actions and keyboard shortcuts; applies kernel events |
| `config/settings.rs` | `Prefs` (theme, font size, autosave, sidebar, recent files) via `craft-settings` |
| `core/cell.rs` | `Cell`, `CellKind`, `Output`, mime bundles |
| `core/notebook.rs` | ordered cells, metadata, ids, insert/move/delete/undo, kernel spec metadata |
| `core/execution.rs` | per-cell `ExecState`, `RunQueue` |
| `core/session.rs` | notebook + kernel binding + editor state (mode, active cell, focus) |
| `kernel/protocol.rs` | Jupyter message headers, multipart encode/decode, RFC3339 dates |
| `kernel/connection.rs` | port allocation, connection file, socket construction |
| `kernel/manager.rs` | kernel process lifecycle, execute/interrupt/restart, iopub/shell routing, heartbeat |
| `kernel/discovery.rs` | kernelspec discovery, managed-venv kernel synthesis |
| `kernel/install.rs` | `pip install ipykernel` into a CellCraft-managed venv, streamed output |
| `storage/ipynb.rs` | `.ipynb` ⇄ model, metadata/output preservation, atomic save, v3 tolerance |
| `storage/autosave.rs` | saver thread + autosave policy |
| `ui/theme.rs` | Material 3 tokens, egui visuals, typography |
| `ui/workspace.rs` | tab strip, cell list, command/edit mode input, status bar |
| `ui/toolbar.rs` | icon toolbar, kernel selector, status pill |
| `ui/sidebar.rs` | file browser, kernel list, install action |
| `ui/cell.rs` | one cell: gutter, header, editor, markdown preview, outputs |
| `ui/editor.rs` | syntax-highlighted `TextEdit` layouter |
| `ui/output.rs` | stream/result/error/image/json rendering |
| `ui/icons.rs` | `SvgIconSet` over embedded SVG assets |
| `extensions/mod.rs` | `Action` + `CommandRegistry` (menus, toolbars, shortcuts) |
| `utils/mod.rs` | ANSI stripping, truncation, RFC3339 now, tracing init |

## Phases

**Phase 1 — foundation (done).** Cargo project, egui 0.36 + craft-libs aligned, module
skeleton, native window, themed workspace with menu bar, tab strip, toolbar, collapsible
sidebar, status bar, light/dark.

**Phase 2 — notebook editing (done).** Cell model, code/markdown/raw cells, all cell
operations, undo of deletion, `.ipynb` load/save with metadata + output preservation, tests.

**Phase 3 — kernel integration (done).** Discovery, process lifecycle, ZeroMQ protocol,
asynchronous execution, stdout/stderr, results, images, tracebacks, interrupt/restart,
multi-kernel support, managed `ipykernel` install.

**Phase 4 — notebook experience (done).** Jupyter shortcuts, command/edit modes, autosave,
multiple notebook tabs, per-tab kernels, native dialogs, dirty-state close protection.

**Phase 5 — advanced (architecture only).** Rich HTML/LaTeX outputs, interactive plots,
dataframe views, variable inspector, terminal, notebook-wide search/replace, remote and Colab
runtimes, debugger. Each is additive: new `Action`s, new `KernelEvent` consumers, new panels.

## Verification strategy

* `cargo test` — notebook operations, `.ipynb` round-trips (including v3, unknown outputs,
  malformed files), protocol framing, ANSI/text utils, settings.
* `cargo build` / `cargo clippy` — type and lint gate.
* `tests/kernel_smoke.rs` — launches a real `ipykernel`, executes code, asserts stdout and
  error capture; skipped with a clear message when no Python kernel is installed.
* Manual GUI run with a screenshot for layout/theme verification.
