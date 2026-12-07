//! The eframe application: owns every session, service and piece of transient UI state.
//!
//! Rendering lives in `crate::ui` and only emits [`Action`]s. This module is where an action
//! becomes a document edit, a kernel command, a dialog or a filesystem write, which keeps the
//! order of side effects in one readable place.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Context, RichText, ViewportCommand};

use crate::config::Prefs;
use crate::core::cell::{Cell, CellId, CellKind};
use crate::core::execution::ExecState;
use crate::core::notebook::Notebook;
use crate::core::session::{KernelId, KernelState, NotebookSession};
use crate::extensions::{Action, CommandRegistry};
use crate::kernel::discovery::{self, Discovery, KernelSpec};
use crate::kernel::install::{self, InstallEvent};
use crate::kernel::{HEARTBEAT_MISS_LIMIT, KernelEvent, KernelManager};
use crate::storage::autosave::{self, SaveOutcome, Saver};
use crate::storage::ipynb;
use crate::ui;
use crate::ui::sidebar::Browser;
use crate::ui::theme::Tokens;

const KERNEL_START_HINT: &str =
    "No kernel is available. Install one with Kernel → Install Python Kernel.";

#[derive(Clone, Copy)]
enum DialogPurpose {
    Open,
    /// Pick a directory to use as the project: file browser and project virtualenv.
    OpenFolder,
    /// Ask for a path for this notebook (by id), then save it.
    SaveAs(u64),
    /// Ask for a path for this notebook (by id) as part of "Save all and quit".
    SaveAsForQuit(u64),
}

/// True when this notebook's work exists only in memory and it has no file yet.
fn needs_file_name(session: &NotebookSession) -> bool {
    session.is_dirty() && session.notebook.path().is_none()
}

/// Result of the off-thread `import ipykernel` probe for a project environment.
struct VenvCheck {
    notebook: u64,
    venv: PathBuf,
    /// True when the interpreter can host a kernel.
    ready: bool,
}

/// A kernel that went away while cells were queued or running.
#[derive(Clone)]
struct KernelLoss {
    notebook: u64,
    title: String,
    detail: String,
    cells: Vec<CellId>,
}

/// Give up on one stalled cell: mark it cancelled so a late reply is ignored, stop tracking it as
/// running and drop it from the queue. Returns whether the cell was still in the stalled set.
fn cancel_stalled(session: &mut NotebookSession, id: CellId) -> bool {
    if !session.stalled.contains(&id) {
        return false;
    }
    session.exec.set(id, ExecState::Cancelled);
    session.clear_running(id);
    session.queue.remove(id);
    true
}

/// Reset a session after its kernel died and queue the cells that were interrupted, so a fresh
/// kernel can pick the work up where it stopped.
fn requeue_interrupted(session: &mut NotebookSession, cells: &[CellId]) -> Vec<CellId> {
    session.kernel = None;
    session.kernel_state = KernelState::NotStarted;
    session.queue.clear();
    let mut requeued = Vec::new();
    for id in cells {
        let runnable = session
            .notebook
            .cell_by_id(*id)
            .is_some_and(|cell| cell.is_code() && !cell.is_blank());
        if !runnable {
            session.exec.forget(*id);
            continue;
        }
        if let Some(cell) = session.notebook.cell_by_id_mut(*id) {
            cell.clear_outputs();
        }
        session.exec.set(*id, ExecState::Queued);
        session.queue.push_back(*id);
        requeued.push(*id);
    }
    if !requeued.is_empty() {
        session.mark_edited();
    }
    requeued
}

struct PendingDialog {
    purpose: DialogPurpose,
    rx: Receiver<Option<PathBuf>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogChoice {
    Primary,
    Secondary,
    Cancel,
}

/// Where the selection goes after running a cell.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RunMode {
    Stay,
    Advance,
    InsertBelow,
}

pub struct App {
    prefs: Prefs,
    settings: Option<craft_settings::SettingsStore<Prefs>>,
    registry: CommandRegistry,
    tokens: Tokens,

    sessions: Vec<NotebookSession>,
    active_tab: usize,
    next_notebook: u64,
    next_kernel: u64,

    collapsed: HashSet<CellId>,
    paste: Option<Cell>,
    last_d: Option<Instant>,
    markdown: egui_commonmark::CommonMarkCache,

    kernels: KernelManager,
    saver: Saver,
    pending_saves: HashMap<PathBuf, Option<Instant>>,
    last_autosave: Instant,

    specs: Vec<KernelSpec>,
    /// Kernel specs for project `.venv`s found when notebooks or folders were opened. Kept apart
    /// from a discovery pass so a refresh does not drop them.
    project_specs: Vec<KernelSpec>,
    discovery_notes: Vec<String>,
    discovery_rx: Option<Receiver<Discovery>>,
    install_rx: Option<Receiver<InstallEvent>>,
    install_status: Option<String>,
    /// Project virtualenvs whose interpreter is being checked in the background. Starting a Python
    /// interpreter takes long enough that doing it while opening a notebook would stall the frame.
    venv_checks: Vec<Receiver<VenvCheck>>,
    /// Whether the install currently running is pip for extra packages rather than the kernel.
    packages_install: bool,
    packages_open: bool,
    packages_input: String,

    browser: Browser,
    dialog: Option<PendingDialog>,
    status: String,
    error: Option<String>,
    about: bool,
    preferences: bool,
    /// Last positive stall timeout, so re-enabling the warning does not jump to an arbitrary value.
    stall_backup: f32,
    close_prompt: bool,
    close_confirm: Option<usize>,
    /// Notebook id (not tab index) waiting to be closed as soon as its save succeeds.
    close_after_save: Option<u64>,
    /// "Save all and quit" is running: every notebook must be saved before the window closes.
    quit_pending: bool,
    /// Cells interrupted by a kernel death, offered as a restart-and-rerun.
    kernel_lost: Option<KernelLoss>,
    allow_close: bool,
    window_title: String,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (settings, _report) =
            craft_settings::SettingsStore::<Prefs>::open(craft_settings::paths::Location::Auto);
        let prefs = settings.get().clone();
        let dark = prefs.theme.resolve(
            cc.egui_ctx
                .system_theme()
                .map(|theme| theme == egui::Theme::Dark),
        );
        let tokens = ui::theme::install(&cc.egui_ctx, dark);

        let wake = {
            let ctx = cc.egui_ctx.clone();
            move || ctx.request_repaint()
        };
        let browser_dir = prefs
            .last_directory
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        // Remember a usable timeout even when the warning starts out switched off.
        let stall_backup = if prefs.stall_seconds > 0.0 {
            prefs.stall_seconds
        } else {
            300.0
        };

        let mut app = Self {
            prefs,
            settings: Some(settings),
            registry: CommandRegistry::standard(),
            tokens,
            sessions: Vec::new(),
            active_tab: 0,
            next_notebook: 1,
            next_kernel: 1,
            collapsed: HashSet::new(),
            paste: None,
            last_d: None,
            markdown: egui_commonmark::CommonMarkCache::default(),
            kernels: KernelManager::new(wake),
            saver: Saver::new(),
            pending_saves: HashMap::new(),
            last_autosave: Instant::now(),
            specs: Vec::new(),
            project_specs: Vec::new(),
            discovery_notes: Vec::new(),
            discovery_rx: None,
            install_rx: None,
            install_status: None,
            venv_checks: Vec::new(),
            packages_install: false,
            packages_open: false,
            packages_input: String::new(),
            browser: Browser::new(browser_dir),
            dialog: None,
            status: "Ready".to_owned(),
            error: None,
            about: false,
            preferences: false,
            stall_backup,
            close_prompt: false,
            close_confirm: None,
            close_after_save: None,
            quit_pending: false,
            kernel_lost: None,
            allow_close: false,
            window_title: String::new(),
        };

        app.start_discovery();
        if let Some(path) = std::env::args().nth(1).map(PathBuf::from) {
            if path.is_file() {
                app.open_path(&path);
            } else {
                app.error = Some(format!("{} is not a file", path.display()));
            }
        }
        if app.sessions.is_empty() {
            app.new_notebook();
        }
        app
    }

    // ---------------------------------------------------------------- documents

    fn new_notebook(&mut self) {
        let mut notebook = Notebook::new(self.next_notebook);
        self.next_notebook += 1;
        let spec = self
            .specs
            .iter()
            .find(|spec| spec.name == self.prefs.default_kernel)
            .or_else(|| self.specs.first());
        if let Some(spec) = spec {
            notebook.set_kernelspec(&spec.name, &spec.display_name, &spec.language);
        }
        let mut session = NotebookSession::new(notebook);
        session.spec_name = spec.map(|spec| spec.name.clone());
        self.sessions.push(session);
        self.active_tab = self.sessions.len() - 1;
        self.status = "New notebook".to_owned();
    }

    fn open_path(&mut self, path: &Path) {
        match ipynb::load(path, self.next_notebook) {
            Ok(notebook) => {
                self.next_notebook += 1;
                let mut session = NotebookSession::new(notebook);
                session.spec_name = session
                    .notebook
                    .kernelspec_name()
                    .map(str::to_owned)
                    .or_else(|| Some(self.prefs.default_kernel.clone()));
                self.prefs.push_recent(path);
                self.prefs.last_directory = path.parent().map(Path::to_path_buf);
                self.sessions.push(session);
                self.active_tab = self.sessions.len() - 1;
                self.status = format!("Opened {}", path.display());
                if let Some(dir) = path.parent() {
                    self.adopt_project_venv(dir);
                }
            }
            Err(error) => {
                self.prefs.remove_recent(path);
                self.error = Some(format!(
                    "Could not open {}:\n{error}\n\nThe file was not changed.",
                    path.display()
                ));
            }
        }
    }

    fn close_tab(&mut self, index: usize) {
        let Some(session) = self.sessions.get(index) else {
            return;
        };
        if session.is_dirty() {
            self.close_confirm = Some(index);
            return;
        }
        self.remove_tab(index);
    }

    fn remove_tab(&mut self, index: usize) {
        if index >= self.sessions.len() {
            return;
        }
        let session = self.sessions.remove(index);
        if self.close_after_save == Some(session.notebook.id()) {
            self.close_after_save = None;
        }
        if let Some(kernel) = session.kernel {
            self.kernels.shutdown(kernel);
            self.kernels.forget(kernel);
        }
        self.closed_cells(&session);
        if index < self.active_tab {
            self.active_tab -= 1;
        }
        if self.active_tab >= self.sessions.len() {
            self.active_tab = self.sessions.len().saturating_sub(1);
        }
    }

    fn closed_cells(&mut self, session: &NotebookSession) {
        for cell in session.notebook.cells() {
            self.collapsed.remove(&cell.id);
        }
    }

    fn copy_cell(&mut self, cut: bool) {
        let tab = self.active_tab;
        let Some(session) = self.sessions.get_mut(tab) else {
            return;
        };
        let Some(cell) = session.active_cell().cloned() else {
            return;
        };
        self.paste = Some(cell);
        self.status = if cut {
            "Cell cut".to_owned()
        } else {
            "Cell copied".to_owned()
        };
        if cut {
            if let Some(index) = session.active_index() {
                session.notebook.remove(index);
                session.reconcile();
            }
        }
    }

    fn index_of_notebook(&self, notebook: u64) -> Option<usize> {
        self.sessions
            .iter()
            .position(|session| session.notebook.id() == notebook)
    }

    fn save_tab(&mut self, index: usize, save_as: bool) {
        let Some(session) = self.sessions.get(index) else {
            return;
        };
        if save_as || session.notebook.path().is_none() {
            self.ask_save_as(index);
        } else if let Some(path) = session.notebook.path().map(Path::to_path_buf) {
            self.submit_save(index, path);
        }
    }

    fn submit_save(&mut self, index: usize, path: PathBuf) {
        let Some(session) = self.sessions.get_mut(index) else {
            return;
        };
        session.notebook.set_path(Some(path.clone()));
        let value = ipynb::to_value(&session.notebook);
        let stamp = session.last_edit;
        self.pending_saves.insert(path.clone(), stamp);
        self.saver.submit(path.clone(), value);
        self.prefs.push_recent(&path);
        self.prefs.last_directory = path.parent().map(Path::to_path_buf);
        self.status = format!("Saving {}", path.display());
    }

    /// Save every notebook on the way out. A notebook that was never saved needs a file name
    /// first: closing it without a path would drop its work without the user noticing.
    fn continue_quit_save(&mut self, ctx: &Context) {
        if !self.quit_pending || self.dialog.is_some() {
            return;
        }
        if let Some(index) = self.sessions.iter().position(needs_file_name) {
            let id = self.sessions[index].notebook_id();
            self.prompt_save_as(id, DialogPurpose::SaveAsForQuit(id));
            self.status = "Choose a file name for the unsaved notebook".to_owned();
            return;
        }
        let failures = self.save_all_sync();
        self.quit_pending = false;
        if failures.is_empty() {
            self.allow_close = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            self.error = Some(format!(
                "Some notebooks could not be saved:\n{}",
                failures.join("\n")
            ));
            self.close_prompt = true;
        }
    }

    fn save_all_sync(&mut self) -> Vec<String> {
        let mut failures = Vec::new();
        for session in &mut self.sessions {
            if !session.is_dirty() {
                continue;
            }
            let Some(path) = session.notebook.path().map(Path::to_path_buf) else {
                continue;
            };
            match ipynb::save(&path, &session.notebook) {
                Ok(()) => {
                    session.notebook.mark_clean();
                }
                Err(error) => failures.push(format!("{}: {error}", path.display())),
            }
        }
        failures
    }

    // ---------------------------------------------------------------- kernels

    fn start_discovery(&mut self) {
        if self.discovery_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("kernel-discovery".into())
            .spawn(move || {
                let _ = tx.send(discovery::discover());
            });
        match spawned {
            Ok(_) => self.discovery_rx = Some(rx),
            Err(error) => {
                self.status = format!("Could not search for kernels: {error}");
            }
        }
    }

    fn poll_discovery(&mut self) {
        let found = self
            .discovery_rx
            .as_ref()
            .and_then(|rx| rx.try_recv().ok());
        let Some(found) = found else {
            return;
        };
        self.discovery_rx = None;
        self.specs = found.specs;
        for spec in &self.project_specs {
            if !self.specs.iter().any(|known| known.name == spec.name) {
                self.specs.push(spec.clone());
            }
        }
        self.discovery_notes = found.notes;
        if !self.specs.is_empty()
            && !self.specs.iter().any(|spec| spec.name == self.prefs.default_kernel)
        {
            self.prefs.default_kernel = self.specs[0].name.clone();
        }
        if self.specs.is_empty() {
            self.status = KERNEL_START_HINT.to_owned();
        }
    }

    fn poll_install(&mut self) {
        let mut finished = None;
        if let Some(rx) = &self.install_rx {
            loop {
                match rx.try_recv() {
                    Ok(InstallEvent::Status(status)) => self.install_status = Some(status),
                    Ok(InstallEvent::Finished(result)) => {
                        finished = Some(result);
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        if let Some(result) = finished {
            self.install_rx = None;
            let packages = std::mem::replace(&mut self.packages_install, false);
            match result {
                Ok(_) if packages => {
                    self.install_status = Some("Packages installed".to_owned());
                    self.status = "Python packages installed".to_owned();
                }
                Ok(python) => {
                    self.install_status = Some(format!("Installed {}", python.display()));
                    self.status = "Python kernel installed".to_owned();
                    self.start_discovery();
                }
                Err(error) => {
                    self.install_status = None;
                    self.error = Some(if packages {
                        format!("The packages could not be installed:\n{error}")
                    } else {
                        format!("The Python kernel could not be installed:\n{error}")
                    });
                }
            }
        }
    }

    fn ensure_kernel(&mut self, tab: usize) -> Option<KernelId> {
        let session = self.sessions.get(tab)?;
        if let Some(id) = session.kernel {
            if !matches!(session.kernel_state, KernelState::Dead(_)) {
                return Some(id);
            }
        }
        let wanted = session
            .spec_name
            .clone()
            .or_else(|| session.notebook.kernelspec_name().map(str::to_owned))
            .unwrap_or_else(|| self.prefs.default_kernel.clone());
        let spec = self
            .specs
            .iter()
            .find(|spec| spec.name == wanted)
            .or_else(|| self.specs.first())?
            .clone();
        let cwd = session
            .notebook
            .path()
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .or_else(|| self.prefs.last_directory.clone());

        let id = KernelId(self.next_kernel);
        self.next_kernel += 1;
        self.kernels.launch(id, &spec, cwd);
        self.status = format!("Starting {}…", spec.display_name);

        let session = self.sessions.get_mut(tab)?;
        session.kernel = Some(id);
        session.kernel_state = KernelState::Starting;
        session.spec_name = Some(spec.name.clone());
        Some(id)
    }

    fn pump(&mut self, tab: usize) {
        let (kernel, cell, code) = {
            let Some(session) = self.sessions.get_mut(tab) else {
                return;
            };
            if session.kernel_state != KernelState::Idle {
                return;
            }
            let Some(kernel) = session.kernel else {
                return;
            };
            let Some(cell) = session.queue.pop_front() else {
                return;
            };
            let Some(code) = session
                .notebook
                .cell_by_id(cell)
                .map(|cell| cell.source.clone())
            else {
                return;
            };
            (kernel, cell, code)
        };
        if let Some(session) = self.sessions.get_mut(tab) {
            session.exec.set(cell, ExecState::Running);
            session.mark_running(cell);
            session.kernel_state = KernelState::Busy;
        }
        self.kernels.execute(kernel, cell, code);
        self.status = "Executing…".to_owned();
    }

    fn run_cell(&mut self, tab: usize, cell: CellId) {
        let runnable = self
            .sessions
            .get(tab)
            .and_then(|session| session.notebook.cell_by_id(cell))
            .is_some_and(|cell| cell.is_code() && !cell.is_blank());
        if !runnable {
            return;
        }
        if self.ensure_kernel(tab).is_none() {
            self.status = KERNEL_START_HINT.to_owned();
            return;
        }
        if let Some(session) = self.sessions.get_mut(tab) {
            if let Some(target) = session.notebook.cell_by_id_mut(cell) {
                target.clear_outputs();
            }
            session.exec.set(cell, ExecState::Queued);
            session.queue.push_back(cell);
            session.mark_edited();
            session.scroll_to = Some(cell);
        }
        self.pump(tab);
    }

    fn run_selected(&mut self, mode: RunMode) {
        let tab = self.active_tab;
        let Some(session) = self.sessions.get(tab) else {
            return;
        };
        let Some(cell) = session.active else {
            return;
        };
        self.run_cell(tab, cell);
        let Some(session) = self.sessions.get_mut(tab) else {
            return;
        };
        match mode {
            RunMode::Stay => session.mode = crate::core::session::EditMode::Command,
            RunMode::Advance => {
                session.mode = crate::core::session::EditMode::Command;
                session.move_selection(1);
            }
            RunMode::InsertBelow => {
                let index = session
                    .notebook
                    .index_of(cell)
                    .map(|index| index + 1)
                    .unwrap_or(session.notebook.len());
                let new_cell = session.notebook.insert(CellKind::Code, index);
                session.select_id(new_cell);
                session.begin_edit();
            }
        }
    }

    fn run_all(&mut self) {
        let tab = self.active_tab;
        let Some(session) = self.sessions.get(tab) else {
            return;
        };
        let cells = session.notebook.runnable_cells();
        if cells.is_empty() {
            self.status = "Nothing to run".to_owned();
            return;
        }
        if self.ensure_kernel(tab).is_none() {
            self.status = KERNEL_START_HINT.to_owned();
            return;
        }
        if let Some(session) = self.sessions.get_mut(tab) {
            for cell in cells {
                if let Some(target) = session.notebook.cell_by_id_mut(cell) {
                    target.clear_outputs();
                }
                session.exec.set(cell, ExecState::Queued);
                session.queue.push_back(cell);
            }
            session.mark_edited();
        }
        self.pump(tab);
    }

    /// Apply the aftermath of losing a session's kernel: stop calling it busy, drop the queued
    /// work, and remember what was interrupted so it can be rerun on a fresh kernel. Returns
    /// whether any cell was lost, which decides if the user has to be asked about rerunning it.
    fn record_kernel_loss(&mut self, tab: usize, detail: &str) -> bool {
        let Some(session) = self.sessions.get_mut(tab) else {
            return false;
        };
        session.kernel = None;
        session.kernel_state = KernelState::Dead(detail.to_owned());
        session.heartbeat_misses = 0;
        session.running.clear();
        session.stalled.clear();
        let interrupted = session.exec.active();
        for id in &interrupted {
            session.exec.set(*id, ExecState::Error);
        }
        session.queue.clear();
        if interrupted.is_empty() {
            return false;
        }
        let loss = KernelLoss {
            notebook: session.notebook.id(),
            title: session.title(),
            detail: detail.to_owned(),
            cells: interrupted,
        };
        self.kernel_lost = Some(loss);
        true
    }

    /// Start a fresh kernel for the notebook and run the cells the dead one never finished.
    fn restart_and_rerun(&mut self, loss: &KernelLoss) {
        let Some(tab) = self.index_of_notebook(loss.notebook) else {
            return;
        };
        if let Some(kernel) = self.sessions[tab].kernel.take() {
            self.kernels.shutdown(kernel);
            self.kernels.forget(kernel);
        }
        let requeued = requeue_interrupted(&mut self.sessions[tab], &loss.cells);
        self.active_tab = tab;
        if requeued.is_empty() {
            self.status = "Those cells are gone; nothing to rerun".to_owned();
            return;
        }
        if self.ensure_kernel(tab).is_none() {
            self.status = KERNEL_START_HINT.to_owned();
            return;
        }
        self.status = format!(
            "Restarting the kernel to rerun {} cell(s)…",
            requeued.len()
        );
    }

    fn restart_kernel(&mut self) {
        let tab = self.active_tab;
        let Some(session) = self.sessions.get_mut(tab) else {
            return;
        };
        if let Some(kernel) = session.kernel.take() {
            self.kernels.shutdown(kernel);
            self.kernels.forget(kernel);
        }
        for cell in session.notebook.cells() {
            session.exec.forget(cell.id);
        }
        session.queue.clear();
        session.heartbeat_misses = 0;
        session.running.clear();
        session.stalled.clear();
        session.kernel_state = KernelState::NotStarted;
        self.status = "Kernel stopped; it will restart on the next run".to_owned();
    }

    fn handle_kernel_event(&mut self, event: KernelEvent) {
        match event {
            KernelEvent::Started {
                kernel,
                pid,
                language,
                ..
            } => {
                if let Some(tab) = self.tab_of_kernel(kernel) {
                    if let Some(session) = self.sessions.get_mut(tab) {
                        session.kernel_state = KernelState::Idle;
                        session.heartbeat_misses = 0;
                    }
                    self.status = format!("Kernel ready (pid {pid}, {language})");
                    self.pump(tab);
                }
            }
            KernelEvent::Busy { kernel, busy } => {
                if let Some(tab) = self.tab_of_kernel(kernel) {
                    if let Some(session) = self.sessions.get_mut(tab) {
                        session.kernel_state = if busy {
                            KernelState::Busy
                        } else {
                            KernelState::Idle
                        };
                    }
                    if !busy {
                        self.pump(tab);
                    }
                }
            }
            KernelEvent::Heartbeat { kernel, misses } => {
                if let Some(tab) = self.tab_of_kernel(kernel) {
                    if let Some(session) = self.sessions.get_mut(tab) {
                        session.heartbeat_misses = misses;
                    }
                    self.status = if misses == 0 {
                        "Kernel responding again".to_owned()
                    } else {
                        format!(
                            "Kernel not responding ({misses} of {HEARTBEAT_MISS_LIMIT} heartbeats missed)"
                        )
                    };
                }
            }
            KernelEvent::ExecCount { kernel, cell, count } => {
                if let Some(tab) = self.tab_of_kernel(kernel) {
                    if let Some(session) = self.sessions.get_mut(tab) {
                        if session.exec.state(cell) == ExecState::Cancelled {
                            return;
                        }
                        if let Some(target) = session.notebook.cell_by_id_mut(cell) {
                            target.execution_count = Some(count);
                        }
                        session.note_activity(cell);
                    }
                }
            }
            KernelEvent::Output {
                kernel,
                cell,
                output,
            } => {
                if let Some(tab) = self.tab_of_kernel(kernel) {
                    if let Some(session) = self.sessions.get_mut(tab) {
                        // A cancelled cell may still deliver output; it no longer belongs to anything
                        // the user is waiting for, so it is dropped rather than shown.
                        if session.exec.state(cell) == ExecState::Cancelled {
                            return;
                        }
                        if let Some(target) = session.notebook.cell_by_id_mut(cell) {
                            target.push_output(output);
                        }
                        session.note_activity(cell);
                        session.mark_edited();
                    }
                }
            }
            KernelEvent::ExecDone { kernel, cell, ok } => {
                if let Some(tab) = self.tab_of_kernel(kernel) {
                    if let Some(session) = self.sessions.get_mut(tab) {
                        // A reply for a cell the user gave up on must not flip it back to a result.
                        if session.exec.state(cell) != ExecState::Cancelled {
                            session
                                .exec
                                .set(cell, if ok { ExecState::Ok } else { ExecState::Error });
                        }
                        session.clear_running(cell);
                    }
                }
            }
            KernelEvent::Error { kernel, message } => {
                if let Some(tab) = self.tab_of_kernel(kernel) {
                    let starting = self
                        .sessions
                        .get(tab)
                        .map(|session| session.kernel_state == KernelState::Starting)
                        .unwrap_or(false);
                    if starting {
                        // The kernel never came up, so its queued work would never run either.
                        // When cells were waiting, the "Kernel stopped" prompt already says so.
                        let lost = self.record_kernel_loss(tab, &message);
                        self.status = message.clone();
                        if !lost {
                            self.error = Some(message);
                        }
                    } else {
                        self.status = message;
                    }
                }
            }
            KernelEvent::Exited { kernel, detail } => {
                if let Some(tab) = self.tab_of_kernel(kernel) {
                    self.record_kernel_loss(tab, &detail);
                    self.status = detail;
                }
            }
        }
    }

    fn tab_of_kernel(&self, kernel: KernelId) -> Option<usize> {
        self.sessions
            .iter()
            .position(|session| session.kernel == Some(kernel))
    }

    // ---------------------------------------------------------------- actions

    fn apply(&mut self, action: Action, ctx: &Context) {
        use Action as A;
        let tab = self.active_tab;
        match action {
            A::NewNotebook => self.new_notebook(),
            A::OpenNotebook => self.ask_open(),
            A::OpenFolder => self.ask_open_folder(),
            A::OpenPath(path) => {
                if path.is_file() {
                    self.open_path(&path);
                } else {
                    self.error = Some(format!("{} no longer exists", path.display()));
                }
            }
            A::Save => self.save_tab(tab, false),
            A::SaveAs => self.save_tab(tab, true),
            A::CloseTab => self.close_tab(tab),
            A::Quit => {
                if self.sessions.iter().any(|session| session.is_dirty()) {
                    self.close_prompt = true;
                } else {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            A::UndoDeleteCell => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    if let Some(index) = session.notebook.undo_delete() {
                        session.select_index(index);
                        session.mode = crate::core::session::EditMode::Command;
                        self.status = "Cell restored".to_owned();
                    } else {
                        self.status = "Nothing to undo".to_owned();
                    }
                }
            }
            A::CopyCell => self.copy_cell(false),
            A::CutCell => self.copy_cell(true),
            A::PasteCell => {
                let Some(cell) = self.paste.clone() else {
                    return;
                };
                if let Some(session) = self.sessions.get_mut(tab) {
                    let index = session.active_index().map(|index| index + 1).unwrap_or(0);
                    let new_id = session.notebook.insert(cell.kind, index);
                    if let Some(target) = session.notebook.cell_by_id_mut(new_id) {
                        target.source = cell.source;
                        target.outputs = cell.outputs;
                        target.metadata = cell.metadata;
                        target.extra = cell.extra;
                        target.execution_count = cell.execution_count;
                    }
                    session.select_index(index);
                    self.status = "Cell pasted".to_owned();
                }
            }
            A::DuplicateCell => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    if let Some(index) = session.active_index() {
                        if let Some(copy) = session.notebook.duplicate(index) {
                            session.select_index(copy);
                        }
                    }
                }
            }
            A::RunCell => self.run_selected(RunMode::Stay),
            A::RunCellAndAdvance => self.run_selected(RunMode::Advance),
            A::RunCellAndInsertBelow => self.run_selected(RunMode::InsertBelow),
            A::RunAll => self.run_all(),
            A::InsertAbove | A::InsertBelow | A::InsertTextBelow => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    let index = session.active_index().unwrap_or(0);
                    let at = if action == A::InsertAbove { index } else { index + 1 };
                    let kind = if action == A::InsertTextBelow {
                        CellKind::Markdown
                    } else {
                        CellKind::Code
                    };
                    let id = session.notebook.insert(kind, at);
                    session.select_id(id);
                    session.begin_edit();
                }
            }
            A::DeleteCell => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    if let Some(index) = session.active_index() {
                        let id = session.notebook.cell(index).map(|cell| cell.id);
                        session.notebook.remove(index);
                        if let Some(id) = id {
                            session.exec.forget(id);
                            session.queue.remove(id);
                            self.collapsed.remove(&id);
                        }
                        session.select_index(index);
                        session.reconcile();
                    }
                }
            }
            A::ToCode | A::ToMarkdown | A::ToRaw => {
                let kind = match action {
                    A::ToMarkdown => CellKind::Markdown,
                    A::ToRaw => CellKind::Raw,
                    _ => CellKind::Code,
                };
                if let Some(session) = self.sessions.get_mut(tab) {
                    if let Some(index) = session.active_index() {
                        session.notebook.set_kind(index, kind);
                    }
                }
            }
            A::CancelStalledCell(id) => {
                let mut cancel = false;
                let mut kernel = None;
                if let Some(session) = self.sessions.get_mut(tab) {
                    cancel = cancel_stalled(session, id);
                    kernel = session.kernel;
                }
                if cancel {
                    self.status = "Cancelled the stalled cell".to_owned();
                }
                if cancel {
                    if let Some(kernel) = kernel {
                        // The reply may never come, but the code the cell sent can still be stopped.
                        self.kernels.interrupt(kernel);
                    }
                }
            }
            A::ClearCellOutputs => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    if let Some(index) = session.active_index() {
                        if let Some(cell) = session.notebook.cell_mut(index) {
                            cell.clear_outputs();
                        }
                        session.mark_edited();
                    }
                }
            }
            A::ClearAllOutputs => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    session.notebook.clear_all_outputs();
                    session.exec.clear();
                }
            }
            A::MoveCellUp | A::MoveCellDown => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    if let Some(index) = session.active_index() {
                        let moved = if action == A::MoveCellUp {
                            session.notebook.move_up(index)
                        } else {
                            session.notebook.move_down(index)
                        };
                        if moved {
                            let delta = if action == A::MoveCellUp { -1 } else { 1 };
                            session.select_index((index as isize + delta).max(0) as usize);
                        }
                    }
                }
            }
            A::ToggleCellOutput => {
                if let Some(session) = self.sessions.get(tab) {
                    if let Some(id) = session.active {
                        if !self.collapsed.remove(&id) {
                            self.collapsed.insert(id);
                        }
                    }
                }
            }
            A::InterruptKernel => {
                if let Some(session) = self.sessions.get(tab) {
                    if let Some(kernel) = session.kernel {
                        self.kernels.interrupt(kernel);
                        self.status = "Interrupt requested".to_owned();
                    } else {
                        self.status = "No kernel is running".to_owned();
                    }
                }
            }
            A::RestartKernel => self.restart_kernel(),
            A::ShutdownKernel => {
                if let Some(session) = self.sessions.get(tab) {
                    if let Some(kernel) = session.kernel {
                        self.kernels.shutdown(kernel);
                        self.status = "Kernel shutdown requested".to_owned();
                    }
                }
            }
            A::InstallKernel => {
                if self.install_rx.is_none() {
                    self.install_rx = Some(install::install_python_kernel());
                    self.install_status = Some("Preparing the CellCraft Python environment…".into());
                }
            }
            A::InstallPackages => {
                self.packages_input.clear();
                self.packages_open = true;
            }
            A::InstallPackage(name) => self.install_package(name),
            A::RefreshKernels => self.start_discovery(),
            A::ToggleSidebar => self.prefs.sidebar_visible = !self.prefs.sidebar_visible,
            A::CycleTheme => {
                self.prefs.theme = self.prefs.theme.next();
                self.status = format!("Theme: {}", self.prefs.theme.label());
            }
            A::EnterEditMode => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    session.begin_edit();
                }
            }
            A::ExitEditMode => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    session.end_edit();
                }
            }
            A::SelectPreviousCell => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    session.move_selection(-1);
                }
            }
            A::SelectNextCell => {
                if let Some(session) = self.sessions.get_mut(tab) {
                    session.move_selection(1);
                }
            }
            A::RefreshFiles => self.browser.refresh(),
            A::About => self.about = true,
            A::Preferences => self.preferences = true,
        }
    }

    // ---------------------------------------------------------------- dialogs

    fn ask_open(&mut self) {
        let start = self.prefs.last_directory.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new()
                .add_filter("Jupyter notebook", &["ipynb"])
                .add_filter("All files", &["*"]);
            if let Some(dir) = start {
                dialog = dialog.set_directory(dir);
            }
            let _ = tx.send(dialog.pick_file());
        });
        self.dialog = Some(PendingDialog {
            purpose: DialogPurpose::Open,
            rx,
        });
    }

    fn ask_open_folder(&mut self) {
        let start = self.prefs.last_directory.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new();
            if let Some(dir) = start {
                dialog = dialog.set_directory(dir);
            }
            let _ = tx.send(dialog.pick_folder());
        });
        self.dialog = Some(PendingDialog {
            purpose: DialogPurpose::OpenFolder,
            rx,
        });
    }

    /// Point the file browser at `dir` and run its notebooks with its `.venv`, when it has one.
    fn open_folder(&mut self, dir: PathBuf) {
        self.browser.dir = dir.clone();
        self.browser.refresh();
        self.prefs.last_directory = Some(dir.clone());
        if !self.adopt_project_venv(&dir) {
            self.status = format!(
                "Opened folder {} — no .venv found, using the selected kernel",
                dir.display()
            );
        }
    }

    /// Adopt the `.venv` of the project containing `dir`, if there is one.
    ///
    /// Finding the environment is only filesystem work, so it happens here; whether it can host a
    /// kernel is probed on a worker thread and applied by [`Self::poll_project_checks`], because
    /// starting a cold interpreter on the UI thread would freeze the window.
    ///
    /// A project venv without `ipykernel` is still remembered as the install target, so the button
    /// in the error output can put a package there, but it is not selected as the kernel.
    fn adopt_project_venv(&mut self, dir: &Path) -> bool {
        let Some(venv) = discovery::project_venv(dir) else {
            return false;
        };
        let spec = discovery::project_kernel_spec(&venv);
        if !self.specs.iter().any(|known| known.name == spec.name) {
            self.project_specs.push(spec.clone());
            self.specs.push(spec.clone());
        }
        let Some(notebook) = self.sessions.get(self.active_tab).map(|session| session.notebook.id())
        else {
            return true;
        };
        if let Some(session) = self.sessions.get_mut(self.active_tab) {
            session.project_venv = Some(venv.clone());
        }

        let python = discovery::venv_python(&venv);
        let checked = venv.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("venv-check".into())
            .spawn(move || {
                let ready = discovery::python_has_ipykernel(&python);
                let _ = tx.send(VenvCheck {
                    notebook,
                    venv: checked,
                    ready,
                });
            });
        match spawned {
            Ok(_) => self.venv_checks.push(rx),
            Err(error) => {
                self.status = format!("Could not check {}: {error}", venv.display());
                return true;
            }
        }
        self.status = format!("Checking the project environment {}", venv.display());
        true
    }

    /// Apply the results of finished project-environment probes.
    fn poll_project_checks(&mut self) {
        let mut finished = Vec::new();
        let mut index = 0;
        while index < self.venv_checks.len() {
            match self.venv_checks[index].try_recv() {
                Ok(check) => {
                    finished.push(check);
                    self.venv_checks.remove(index);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => index += 1,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.venv_checks.remove(index);
                }
            }
        }
        for check in finished {
            let Some(index) = self.index_of_notebook(check.notebook) else {
                continue;
            };
            // The notebook may have moved on to another environment while the probe ran.
            if self.sessions[index].project_venv.as_deref() != Some(check.venv.as_path()) {
                continue;
            }
            let active = index == self.active_tab;
            if check.ready {
                let spec = discovery::project_kernel_spec(&check.venv);
                if let Some(session) = self.sessions.get_mut(index) {
                    session.spec_name = Some(spec.name);
                }
                if active {
                    self.status =
                        format!("Using the project environment {}", check.venv.display());
                }
            } else if active {
                self.status = format!(
                    "{} has no ipykernel; Kernel → Install Python Packages… installs into it",
                    check.venv.display()
                );
            }
        }
    }

    /// The interpreter packages go into: the notebook's project venv, else CellCraft's.
    fn package_target(&self) -> Option<PathBuf> {
        let python = self
            .sessions
            .get(self.active_tab)
            .and_then(|session| session.project_venv.as_ref())
            .map(|venv| discovery::venv_python(venv))
            .or_else(|| {
                discovery::managed_venv_dir().map(|venv| discovery::venv_python(&venv))
            })?;
        python.is_file().then_some(python)
    }

    /// Install one package, because a cell said it could not import it.
    fn install_package(&mut self, name: String) {
        if self.install_rx.is_some() {
            self.status = "Another install is still running".to_owned();
            return;
        }
        let target = self.package_target();
        self.packages_install = true;
        self.install_status = Some(format!("Installing {name}…"));
        self.status = format!("Installing {name}…");
        self.install_rx = Some(install::install_packages(target, vec![name]));
    }

    fn ask_save_as(&mut self, tab: usize) {
        let Some(id) = self.sessions.get(tab).map(NotebookSession::notebook_id) else {
            return;
        };
        self.prompt_save_as(id, DialogPurpose::SaveAs(id));
    }

    /// Open a save dialog for one notebook; `purpose` decides what happens to the chosen path.
    fn prompt_save_as(&mut self, id: u64, purpose: DialogPurpose) {
        let Some(index) = self.index_of_notebook(id) else {
            return;
        };
        let Some(session) = self.sessions.get(index) else {
            return;
        };
        let mut dialog = rfd::FileDialog::new()
            .add_filter("Jupyter notebook", &["ipynb"])
            .set_file_name(session.notebook.title());
        if let Some(dir) = self
            .prefs
            .last_directory
            .clone()
            .or_else(|| session.notebook.path().and_then(|path| path.parent().map(Path::to_path_buf)))
        {
            dialog = dialog.set_directory(dir);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(dialog.save_file());
        });
        self.dialog = Some(PendingDialog { purpose, rx });
    }

    fn poll_dialog(&mut self, ctx: &Context) {
        let ready = self
            .dialog
            .as_ref()
            .and_then(|dialog| match dialog.rx.try_recv() {
                Ok(path) => Some((dialog.purpose, path)),
                Err(_) => None,
            });
        let Some((purpose, path)) = ready else {
            return;
        };
        self.dialog = None;
        match purpose {
            DialogPurpose::Open => {
                if let Some(path) = path {
                    self.open_path(&path);
                }
            }
            DialogPurpose::OpenFolder => {
                if let Some(dir) = path {
                    self.open_folder(dir);
                }
            }
            DialogPurpose::SaveAs(id) => {
                let Some(mut path) = path else {
                    // The user cancelled: a close waiting on this save must not fire later.
                    self.close_after_save = None;
                    return;
                };
                if path.extension().is_none() {
                    path.set_extension("ipynb");
                }
                if let Some(index) = self.index_of_notebook(id) {
                    self.submit_save(index, path);
                }
            }
            DialogPurpose::SaveAsForQuit(id) => {
                let Some(mut path) = path else {
                    // With no file there is nowhere to keep the work, so quitting stops here and
                    // the quit prompt comes back: discarding now takes an explicit choice.
                    self.quit_pending = false;
                    self.close_prompt = true;
                    self.status = "Quit cancelled: the notebook was not saved".to_owned();
                    return;
                };
                if path.extension().is_none() {
                    path.set_extension("ipynb");
                }
                if let Some(index) = self.index_of_notebook(id) {
                    if let Some(session) = self.sessions.get_mut(index) {
                        session.notebook.set_path(Some(path.clone()));
                    }
                    self.prefs.push_recent(&path);
                    self.prefs.last_directory = path.parent().map(Path::to_path_buf);
                }
                self.continue_quit_save(ctx);
            }
        }
    }

    fn poll_saver(&mut self) {
        for outcome in self.saver.poll() {
            match outcome {
                SaveOutcome::Saved { path } => {
                    let stamp = self.pending_saves.remove(&path).flatten();
                    let mut close = None;
                    for session in &mut self.sessions {
                        if session.notebook.path() == Some(path.as_path()) {
                            if stamp == session.last_edit {
                                session.notebook.mark_clean();
                            }
                            session.saved_at = Some(Instant::now());
                            if self.close_after_save == Some(session.notebook.id()) {
                                close = Some(session.notebook.id());
                            }
                        }
                    }
                    match close {
                        Some(notebook) => {
                            self.close_after_save = None;
                            if let Some(index) = self.index_of_notebook(notebook) {
                                self.remove_tab(index);
                            }
                            self.status = format!("Saved and closed {}", path.display());
                        }
                        None => self.status = format!("Saved {}", path.display()),
                    }
                }
                SaveOutcome::Failed { path, message } => {
                    self.pending_saves.remove(&path);
                    // Saving before closing failed: the tab stays open so the work is not lost.
                    self.close_after_save = None;
                    self.error = Some(format!("Could not save {}:\n{message}", path.display()));
                }
            }
        }
    }

    fn poll_kernels(&mut self) {
        for event in self.kernels.poll() {
            self.handle_kernel_event(event);
        }
    }

    // ---------------------------------------------------------------- frame

    fn autosave(&mut self) {
        if self.last_autosave.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_autosave = Instant::now();
        let Some(interval) = self.prefs.autosave_interval() else {
            return;
        };
        let mut jobs = Vec::new();
        for session in &self.sessions {
            let Some(path) = session.notebook.path().map(Path::to_path_buf) else {
                continue;
            };
            let busy = session.kernel_state == KernelState::Busy || session.exec.is_busy();
            let since = session.last_edit.map(|edited| edited.elapsed());
            if autosave::autosave_due(session.is_dirty(), true, busy, since, interval) {
                jobs.push((path, ipynb::to_value(&session.notebook), session.last_edit));
            }
        }
        for (path, value, stamp) in jobs {
            self.pending_saves.insert(path.clone(), stamp);
            self.saver.submit(path, value);
            self.status = "Autosaving…".to_owned();
        }
    }

    /// Flag the running cell when the kernel has gone quiet on it for too long. Heartbeats can be
    /// flowing perfectly while one cell's reply never arrives, so this is a separate signal from
    /// the kernel-health warning.
    fn check_stalled_cells(&mut self, ctx: &Context) {
        let Some(timeout) = self.prefs.stall_timeout() else {
            for session in &mut self.sessions {
                session.stalled.clear();
            }
            return;
        };
        let mut waiting = false;
        for session in &mut self.sessions {
            session.detect_stalls(timeout);
            // A quiet kernel sends no events to wake the UI, so keep ticking until every running
            // cell has either finished or been flagged.
            if session.stalled.len() < session.running.len() {
                waiting = true;
            }
        }
        if waiting {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn check_close(&mut self, ctx: &Context) {
        if !ctx.input(|input| input.viewport().close_requested()) || self.allow_close {
            return;
        }
        if self.sessions.iter().any(|session| session.is_dirty()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_prompt = true;
        }
    }

    fn update_title(&mut self, ctx: &Context) {
        let title = match self.sessions.get(self.active_tab) {
            Some(session) => format!(
                "{}{} — CellCraft",
                session.title(),
                if session.is_dirty() { " •" } else { "" }
            ),
            None => "CellCraft".to_owned(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    /// Settings that would otherwise need a hand-edited `config.toml`.
    fn preferences_dialog(&mut self, ctx: &Context) {
        let tokens = self.tokens;
        let backup = self.stall_backup;
        let mut open = true;
        let mut closed = false;
        // Edited on a copy so a half-finished drag never lands in the saved preferences.
        let seconds = self.prefs.stall_seconds;
        let mut enabled = seconds > 0.0;
        let mut shown = if seconds > 0.0 { seconds } else { backup };

        egui::Window::new("Preferences")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_max_width(430.0);
                ui.label(RichText::new("Stalled cells").strong());
                if ui
                    .checkbox(&mut enabled, "Warn when a running cell stops responding")
                    .changed()
                {
                    shown = if enabled { backup.max(30.0) } else { 0.0 };
                }
                ui.add_enabled(
                    enabled,
                    egui::Slider::new(&mut shown, 30.0..=1800.0)
                        .suffix(" s")
                        .text("after"),
                );
                ui.label(
                    RichText::new(
                        "A cell that shows no activity for this long is marked stalled and can be \
                         cancelled. Turn this off for cells that legitimately run silently for \
                         minutes.",
                    )
                    .size(11.0)
                    .color(tokens.text_dim),
                );
                ui.add_space(8.0);
                if ui.button("Close").clicked() {
                    closed = true;
                }
            });

        let seconds = if enabled { shown } else { 0.0 };
        if seconds > 0.0 {
            self.stall_backup = seconds;
        }
        self.prefs.stall_seconds = seconds;
        self.preferences = open && !closed;
    }

    /// `pip install` into CellCraft's own virtualenv, so a notebook can use packages the system
    /// Python does not have without touching that interpreter.
    fn packages_dialog(&mut self, ctx: &Context) {
        let tokens = self.tokens;
        let mut open = true;
        let mut close = false;
        let mut install_now = false;

        egui::Window::new("Install Python packages")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_max_width(430.0);
                let target = self
                    .package_target()
                    .map(|python| python.display().to_string())
                    .unwrap_or_else(|| "CellCraft's virtualenv (install the kernel first)".to_owned());
                ui.label(
                    RichText::new(format!("Installed with {target}"))
                        .size(12.0)
                        .color(tokens.text_dim),
                );
                ui.add_space(6.0);
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.packages_input)
                        .hint_text("pandas seaborn")
                        .desired_width(f32::INFINITY),
                );
                if edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    install_now = true;
                }
                ui.label(
                    RichText::new("Separate package names with spaces or commas.")
                        .size(11.0)
                        .color(tokens.text_dim),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Install").clicked() {
                        install_now = true;
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
                if let Some(status) = &self.install_status {
                    ui.add_space(6.0);
                    ui.label(RichText::new(status).size(11.0).color(tokens.text_dim));
                }
            });

        if install_now {
            match crate::kernel::install::parse_requirements(&self.packages_input) {
                Ok(specs) => {
                    if self.install_rx.is_some() {
                        self.install_status = Some("Another install is still running".to_owned());
                    } else {
                        self.install_status = Some(format!("Installing {}…", specs.join(" ")));
                        self.packages_install = true;
                        let target = self.package_target();
                        self.install_rx = Some(crate::kernel::install::install_packages(target, specs));
                        close = true;
                    }
                }
                Err(message) => self.install_status = Some(message),
            }
        }

        if !open || close {
            self.packages_open = false;
        }
    }

    fn modals(&mut self, ctx: &Context) {
        if self.about {
            egui::Window::new("About CellCraft")
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.heading("CellCraft");
                    ui.label("A native notebook environment for Jupyter kernels.");
                    ui.add_space(6.0);
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label("Notebooks are stored as standard .ipynb files.");
                    ui.add_space(10.0);
                    if ui.button("Close").clicked() {
                        self.about = false;
                    }
                });
        }

        if self.preferences {
            self.preferences_dialog(ctx);
        }

        if self.packages_open {
            self.packages_dialog(ctx);
        }

        if let Some(message) = self.error.clone() {
            let mut dismiss = false;
            egui::Window::new("CellCraft")
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.set_max_width(520.0);
                    ui.label(message);
                    ui.add_space(8.0);
                    if ui.button("Dismiss").clicked() {
                        dismiss = true;
                    }
                });
            if dismiss {
                self.error = None;
            }
        }

        if let Some(index) = self.close_confirm {
            if self.sessions.get(index).is_none() {
                self.close_confirm = None;
            } else {
                let title = self.sessions[index].title();
                let mut choice: Option<DialogChoice> = None;
                egui::Window::new("Close notebook")
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        ui.label(format!("{title} has unsaved changes."));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Save and close").clicked() {
                                choice = Some(DialogChoice::Primary);
                            }
                            if ui.button("Discard changes").clicked() {
                                choice = Some(DialogChoice::Secondary);
                            }
                            if ui.button("Cancel").clicked() {
                                choice = Some(DialogChoice::Cancel);
                            }
                        });
                    });
                match choice {
                    Some(DialogChoice::Primary) => {
                        self.close_confirm = None;
                        if let Some(notebook) =
                            self.sessions.get(index).map(|session| session.notebook.id())
                        {
                            self.close_after_save = Some(notebook);
                        }
                        self.save_tab(index, false);
                    }
                    Some(DialogChoice::Secondary) => {
                        self.close_confirm = None;
                        self.close_after_save = None;
                        self.remove_tab(index);
                    }
                    Some(DialogChoice::Cancel) | None => self.close_confirm = None,
                }
            }
        }

        if let Some(loss) = self.kernel_lost.clone() {
            let mut choice: Option<DialogChoice> = None;
            egui::Window::new("Kernel stopped")
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.set_max_width(480.0);
                    ui.label(format!("{}: {}", loss.title, loss.detail));
                    ui.add_space(4.0);
                    ui.label(format!(
                        "{} cell(s) were queued or running and did not finish.",
                        loss.cells.len()
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Restart and rerun").clicked() {
                            choice = Some(DialogChoice::Primary);
                        }
                        if ui.button("Not now").clicked() {
                            choice = Some(DialogChoice::Cancel);
                        }
                    });
                });
            match choice {
                Some(DialogChoice::Primary) => {
                    self.kernel_lost = None;
                    self.restart_and_rerun(&loss);
                }
                Some(DialogChoice::Cancel) => self.kernel_lost = None,
                _ => {}
            }
        }

        if self.close_prompt {
            let unsaved: Vec<String> = self
                .sessions
                .iter()
                .filter(|session| session.is_dirty())
                .map(|session| {
                    if session.notebook.path().is_some() {
                        session.title()
                    } else {
                        format!("{} (never saved to a file)", session.title())
                    }
                })
                .collect();
            let mut choice: Option<DialogChoice> = None;
            egui::Window::new("Quit CellCraft")
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.set_max_width(460.0);
                    ui.label("These notebooks have unsaved changes:");
                    for name in &unsaved {
                        ui.label(format!("• {name}"));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save all and quit").clicked() {
                            choice = Some(DialogChoice::Primary);
                        }
                        if ui.button("Quit without saving").clicked() {
                            choice = Some(DialogChoice::Secondary);
                        }
                        if ui.button("Cancel").clicked() {
                            choice = Some(DialogChoice::Cancel);
                        }
                    });
                });
            match choice {
                Some(DialogChoice::Primary) => {
                    self.close_prompt = false;
                    self.quit_pending = true;
                    self.continue_quit_save(ctx);
                }
                Some(DialogChoice::Secondary) => {
                    self.close_prompt = false;
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                Some(DialogChoice::Cancel) | None => self.close_prompt = false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(path: Option<&str>) -> NotebookSession {
        let mut notebook = Notebook::new(1);
        notebook.set_path(path.map(PathBuf::from));
        NotebookSession::new(notebook)
    }

    #[test]
    fn only_a_dirty_pathless_notebook_needs_a_file_name_before_quitting() {
        assert!(!needs_file_name(&session(None)));
        assert!(!needs_file_name(&session(Some("/tmp/notebook.ipynb"))));

        let mut untitled = session(None);
        untitled.mark_edited();
        assert!(needs_file_name(&untitled));
    }

    #[test]
    fn a_dirty_notebook_with_a_path_is_saved_without_a_prompt() {
        let mut saved = session(Some("/tmp/notebook.ipynb"));
        saved.mark_edited();
        assert!(saved.is_dirty());
        assert!(!needs_file_name(&saved));
    }

    fn code_cell(notebook: &mut Notebook, at: usize) -> CellId {
        let id = notebook.insert(CellKind::Code, at);
        if let Some(cell) = notebook.cell_by_id_mut(id) {
            cell.source = "1 + 1".to_owned();
        }
        id
    }

    #[test]
    fn interrupted_cells_are_requeued_in_order_and_cleared_for_a_rerun() {
        let mut notebook = Notebook::new(7);
        let first = code_cell(&mut notebook, 0);
        let markdown = notebook.insert(CellKind::Markdown, 1);
        let second = code_cell(&mut notebook, 2);
        if let Some(cell) = notebook.cell_by_id_mut(second) {
            cell.execution_count = Some(3);
        }
        let mut session = NotebookSession::new(notebook);
        session.exec.set(first, ExecState::Running);
        session.exec.set(second, ExecState::Queued);
        session.exec.set(markdown, ExecState::Queued);

        let requeued = requeue_interrupted(&mut session, &[first, markdown, second]);

        assert_eq!(requeued, vec![first, second]);
        assert_eq!(session.queue.len(), 2);
        assert_eq!(session.exec.state(first), ExecState::Queued);
        assert_eq!(session.exec.state(second), ExecState::Queued);
        assert_eq!(session.exec.state(markdown), ExecState::Idle);
        assert_eq!(
            session
                .notebook
                .cell_by_id_mut(second)
                .and_then(|cell| cell.execution_count),
            None
        );
        assert!(session.is_dirty());
        assert_eq!(session.kernel_state, KernelState::NotStarted);
    }

    #[test]
    fn cancelling_a_stalled_cell_drops_it_from_tracking_and_the_queue() {
        let mut notebook = Notebook::new(9);
        let stuck = code_cell(&mut notebook, 0);
        let waiting = code_cell(&mut notebook, 1);
        let mut session = NotebookSession::new(notebook);
        session.exec.set(stuck, ExecState::Running);
        session.exec.set(waiting, ExecState::Queued);
        session.mark_running(stuck);
        session.stalled.insert(stuck);
        session.queue.push_back(waiting);

        assert!(cancel_stalled(&mut session, stuck));

        assert_eq!(session.exec.state(stuck), ExecState::Cancelled);
        assert!(session.running.is_empty());
        assert!(session.stalled.is_empty());
        assert_eq!(session.queue.len(), 1, "other queued cells are untouched");
        assert_eq!(session.exec.state(waiting), ExecState::Queued);
        // Clicking cancel again (or on a cell that recovered) does nothing.
        assert!(!cancel_stalled(&mut session, stuck));
    }

    #[test]
    fn rerun_skips_cells_deleted_while_the_kernel_was_gone() {
        let mut notebook = Notebook::new(8);
        let kept = code_cell(&mut notebook, 0);
        let removed = code_cell(&mut notebook, 1);
        notebook.remove(1);
        let mut session = NotebookSession::new(notebook);

        let requeued = requeue_interrupted(&mut session, &[kept, removed]);

        assert_eq!(requeued, vec![kept]);
        assert_eq!(session.queue.len(), 1);
        assert!(!session.exec.state(removed).is_active());
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        let ctx = &context;

        let dark = self.prefs.theme.resolve(
            ctx.system_theme()
                .map(|theme| theme == egui::Theme::Dark),
        );
        if dark != self.tokens.dark {
            self.tokens = ui::theme::install(ctx, dark);
        }

        self.poll_kernels();
        self.poll_saver();
        self.poll_discovery();
        self.poll_install();
        self.poll_project_checks();
        self.poll_dialog(ctx);
        self.check_stalled_cells(ctx);

        // Keyboard first: selection and run changes should be visible in this same frame.
        // Any cell editor with the keyboard focus counts, not only the selected cell's: a click that
        // moves the selection lands one frame after the focus moves, and in that window the
        // single-letter command shortcuts would otherwise eat what the user is typing.
        let focused = ctx.memory(|memory| memory.focused());
        let editor_focused = self.sessions.get(self.active_tab).is_some_and(|session| {
            focused.is_some_and(|id| {
                session
                    .notebook
                    .cells()
                    .iter()
                    .any(|cell| ui::editor::editor_id(cell.id) == id)
            })
        });
        if let Some(session) = self.sessions.get_mut(self.active_tab) {
            let actions =
                ui::workspace::shortcut(ctx, session, &mut self.last_d, editor_focused);
            for action in actions {
                self.apply(action, ctx);
            }
        }

        let mut actions: Vec<Action> = Vec::new();
        let tokens = self.tokens;

        egui::Panel::top("cellcraft-menu")
            .frame(
                egui::Frame::new()
                    .fill(tokens.surface)
                    .inner_margin(egui::Margin::symmetric(8, 3)),
            )
            .show(ui, |ui| {
                actions.extend(ui::workspace::menu_bar(
                    ui,
                    &tokens,
                    &self.registry,
                    &self.prefs.recent_files,
                    !self.specs.iter().any(|spec| spec.matches_language("python")),
                ));
            });

        let mut tab_click: Option<(u8, usize)> = None;
        egui::Panel::top("cellcraft-tabs")
            .frame(
                egui::Frame::new()
                    .fill(tokens.surface_low)
                    .inner_margin(egui::Margin::symmetric(8, 3)),
            )
            .show(ui, |ui| {
                match ui::workspace::tab_bar(ui, &tokens, &self.sessions, self.active_tab) {
                    ui::workspace::TabAction::Select(index) => tab_click = Some((0, index)),
                    ui::workspace::TabAction::Close(index) => tab_click = Some((1, index)),
                    ui::workspace::TabAction::New => tab_click = Some((2, 0)),
                    ui::workspace::TabAction::None => {}
                }
            });
        match tab_click {
            Some((0, index)) => self.active_tab = index,
            Some((1, index)) => self.close_tab(index),
            Some((2, _)) => self.new_notebook(),
            _ => {}
        }

        egui::Panel::top("cellcraft-toolbar")
            .frame(
                egui::Frame::new()
                    .fill(tokens.surface)
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| {
                let tab = self.active_tab;
                if let Some(session) = self.sessions.get_mut(tab) {
                    actions.extend(ui::toolbar::toolbar(
                        ui,
                        &tokens,
                        session,
                        &self.specs,
                        self.prefs.sidebar_visible,
                    ));
                }
            });

        egui::Panel::bottom("cellcraft-status")
            .frame(
                egui::Frame::new()
                    .fill(tokens.surface_low)
                    .inner_margin(egui::Margin::symmetric(10, 2)),
            )
            .show(ui, |ui| {
                actions.extend(ui::workspace::status_bar(
                    ui,
                    &tokens,
                    self.sessions.get(self.active_tab),
                    &self.status,
                ));
            });

        if self.prefs.sidebar_visible {
            egui::Panel::left("cellcraft-sidebar")
                .resizable(true)
                .default_size(self.prefs.sidebar_width)
                .min_size(190.0)
                .max_size(440.0)
                .frame(
                    egui::Frame::new()
                        .fill(tokens.surface)
                        .inner_margin(egui::Margin::symmetric(8, 6)),
                )
                .show(ui, |ui| {
                    let tab = self.active_tab;
                    let specs = self.specs.clone();
                    if let Some(session) = self.sessions.get_mut(tab) {
                        actions.extend(ui::sidebar::sidebar(
                            ui,
                            &tokens,
                            &mut self.browser,
                            session,
                            &specs,
                            &self.discovery_notes,
                            self.install_status.as_deref(),
                        ));
                    }
                    self.prefs.sidebar_width = ui.available_width();
                });
        }

        egui::CentralPanel::default().show(ui, |ui| {
            if self.sessions.is_empty() {
                actions.extend(ui::workspace::welcome(ui, &tokens));
                return;
            }
            let tab = self.active_tab.min(self.sessions.len() - 1);
            let mut changed = false;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let session = &mut self.sessions[tab];
                    let result = ui::workspace::cell_list(
                        ui,
                        session,
                        &tokens,
                        self.prefs.editor_font_size,
                        &self.collapsed,
                        &mut self.markdown,
                    );
                    actions.extend(result.actions);
                    changed = result.changed;
                });
            if changed {
                if let Some(session) = self.sessions.get_mut(tab) {
                    session.mark_edited();
                }
            }
        });

        for action in actions {
            self.apply(action, ctx);
        }

        self.autosave();
        self.check_close(ctx);
        self.update_title(ctx);
        self.modals(ctx);

        if let Some(settings) = &mut self.settings {
            settings.update(|prefs| *prefs = self.prefs.clone());
            let tick = settings.tick(Instant::now());
            if let Some(deadline) = tick.next_deadline {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
    }
}
