# CellCraft architecture

CellCraft is a native desktop notebook built with Rust, egui/eframe and the craft-libs UI
ecosystem. It reads and writes standard Jupyter `.ipynb` files and talks to real Jupyter
kernels over the Jupyter messaging protocol, so notebooks stay portable to JupyterLab.

## 1. Layering

```
main.rs            process start-up: tracing, egui context, eframe window
  app.rs           application shell: menus, shortcuts, dialogs, action dispatch
    ui/            immediate-mode views; they render state and emit `Action`s
    core/          pure document model: notebook, cells, execution state, session
    storage/       .ipynb codec, atomic writes, autosave worker
    kernel/        kernel discovery, process lifecycle, Jupyter wire protocol
    config/        persisted preferences (craft-settings, config.toml)
    extensions/    command registry: one source of truth for menus/shortcuts
    utils/         ANSI stripping, text truncation, RFC3339 timestamps
```

Dependency direction is strictly downward: `ui` and `app` may use everything, `kernel` may use
`core` + `utils`, `core` depends on nothing but `serde_json`/`std`, `storage` may use `core`.
`core` never knows about egui, tokio or kernels; the kernel manager never knows about egui.

Two communication rules keep that separation:

* **UI → app** only through `extensions::Action` values collected during a frame and applied
  after it, so rendering never mutates the workspace underneath itself.
* **Kernel → UI** only through `kernel::KernelEvent` values drained once per frame from a
  channel, with `egui::Context::request_repaint` as the wake-up callback. The UI thread never
  awaits, locks or sleeps.

## 2. Threads

| Thread | Owns | Blocks on |
| --- | --- | --- |
| UI thread | `CellCraftApp`, notebooks, egui context | nothing; drains channels with `try_recv` |
| `kernel-runtime` (tokio, 2 workers) | socket tasks, child processes | ZeroMQ I/O |
| `kernel-discovery` (spawned on demand) | kernelspec scan, `pip` install | filesystem / subprocess |
| `storage-saver` | atomic writes of `.ipynb` snapshots | filesystem |

A notebook snapshot is serialised to `serde_json::Value` on the UI thread (cheap, no I/O) and
handed to the saver thread, so autosave and manual save never stall a frame.

## 3. Kernel model

`kernel::manager::KernelManager` is a handle, not a task. `KernelId` → one kernel process:

1. discover `kernel.json` specs (`kernel::discovery`), synthesising a spec for any Python
   interpreter that can `import ipykernel` (including CellCraft's managed venv);
2. allocate five free loopback ports and write a Jupyter connection file;
3. spawn the kernelspec `argv` with `{connection_file}` substituted, logging stdout/stderr;
4. wait for the ports to accept connections, then connect ZeroMQ sockets
   (`DEALER` shell/control, `SUB` iopub, `REQ` heartbeat);
5. send `kernel_info_request` and wait for the reply before reporting the kernel ready;
6. hand the shell/control receive halves to dedicated tasks (a `select!`-cancelled `recv`
   could drop a half-read message, so receives are never cancelled);
7. map `parent_header.msg_id` → `CellId` to attribute `stream`, `execute_result`,
   `display_data` and `error` messages to the right cell;
8. `SIGINT` (Unix) or `interrupt_request` (elsewhere) for interrupt, `shutdown_request` then
   kill for shutdown, and a heartbeat task that reports a dead kernel.

The connection file uses an empty HMAC key: the kernel is a local child process we launched on
ephemeral loopback ports, and no secret ever needs to be persisted. Authenticated sessions are
a contained change in `kernel::connection` for future remote runtimes.

`KernelSpec` is the backend abstraction: adding Julia, R or Rust (evcxr) kernels needs a
kernelspec, not new UI code. A future remote/Colab backend replaces the transport behind
`KernelEvent`/`KernelCommand`, not the notebook.

## 4. Document model

`core::notebook::Notebook` owns ordered `Cell`s, notebook metadata, format versions, file path
and a bounded deleted-cell stack for undo. `CellId` is stable across edits, so outputs, kernel
messages and UI focus survive reordering; ids are assigned by the notebook, never by position.

`storage::ipynb` converts between the model and raw `serde_json::Value`, which is what makes
fidelity possible: notebook metadata, cell metadata, `kernelspec`, unmodelled output types and
unknown mime bundles are carried through unchanged. Outputs are preserved on save, exactly like
JupyterLab.

`core::session::NotebookSession` binds one notebook to one kernel, its execution queue and its
editor state (command/edit mode, active cell, focus request). It is UI-state minus egui types.

## 5. UI composition

* top menu bar — `extensions::CommandRegistry` sections (File/Edit/Cell/Kernel/View/Help)
* tab strip — `craft_ui::tabs::fit` + `craft_ui::tabs::Tab`, with overflow menu
* toolbar — `craft_ui::buttons::IconButton` over `craft_ui::icons::SvgIconSet`
* left sidebar — collapsible resizable file browser + kernel list
* notebook area — cells with execution gutter, highlighted editor, rendered markdown, outputs
* status bar — path, dirty state, message, kernel state
* theme — `craft_ui::theme::aphrody::Palette` (Material 3 semantic roles) applied to egui
  visuals through `craft_ui::theme::WidgetPalette`

Typography, spacing and colour come from the theme module only, so light/dark switching is a
single function call rather than per-widget conditionals.

## 6. Extension points kept open

* `extensions::CommandRegistry` — new commands appear in menus, toolbars and shortcut handling
  without touching the workspace.
* `kernel::KernelSpec` / `KernelEvent` — other languages and remote runtimes.
* `storage::ipynb` — preserved unknown cells/outputs already tolerate future formats.
* `NotebookSession` holds one kernel today; a variable inspector, debugger or terminal panel can
  subscribe to the same event stream.
