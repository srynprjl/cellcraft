//! Notebook sessions: a notebook plus the kernel it runs on and its editor state.

use std::time::Instant;

use super::cell::CellId;
use super::execution::{ExecutionTracker, RunQueue};
use super::notebook::Notebook;

/// Identifier of one running kernel. Multiple notebooks may own separate kernels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KernelId(pub u64);

impl std::fmt::Display for KernelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "kernel-{}", self.0)
    }
}

/// Jupyter's two editing modes. Command mode handles single-letter cell commands; edit mode
/// routes keys to the cell editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditMode {
    Command,
    Edit,
}

/// Lifecycle of the kernel attached to a session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum KernelState {
    #[default]
    NotStarted,
    Starting,
    Idle,
    Busy,
    /// Failed or exited; the message is shown in the status bar.
    Dead(String),
}

impl KernelState {
    pub fn label(&self) -> &str {
        match self {
            Self::NotStarted => "No kernel",
            Self::Starting => "Starting",
            Self::Idle => "Idle",
            Self::Busy => "Busy",
            Self::Dead(_) => "Dead",
        }
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Idle | Self::Busy)
    }
}

/// One open notebook tab: document, kernel binding, run queue and editor state.
#[derive(Debug)]
pub struct NotebookSession {
    pub notebook: Notebook,
    pub kernel: Option<KernelId>,
    pub kernel_state: KernelState,
    /// Consecutive unanswered heartbeats; non-zero means the kernel may be hung.
    pub heartbeat_misses: u32,
    /// Kernelspec used for this session, for restart and for `metadata.kernelspec`.
    pub spec_name: Option<String>,
    pub exec: ExecutionTracker,
    pub queue: RunQueue,
    pub mode: EditMode,
    /// Selected cell in command mode / last edited cell.
    pub active: Option<CellId>,
    /// Set to move keyboard focus into the active cell's editor next frame.
    pub pending_focus: Option<CellId>,
    /// Set to scroll the active cell into view next frame.
    pub scroll_to: Option<CellId>,
    pub last_edit: Option<Instant>,
    pub saved_at: Option<Instant>,
}

impl NotebookSession {
    pub fn new(notebook: Notebook) -> Self {
        let active = notebook.cell(0).map(|cell| cell.id);
        Self {
            notebook,
            kernel: None,
            kernel_state: KernelState::NotStarted,
            heartbeat_misses: 0,
            spec_name: None,
            exec: ExecutionTracker::default(),
            queue: RunQueue::default(),
            mode: EditMode::Command,
            active,
            pending_focus: None,
            scroll_to: None,
            last_edit: None,
            saved_at: None,
        }
    }

    pub fn notebook_id(&self) -> u64 {
        self.notebook.id()
    }

    pub fn title(&self) -> String {
        self.notebook.title()
    }

    pub fn is_dirty(&self) -> bool {
        self.notebook.is_dirty()
    }

    /// Record a document edit; drives autosave and the dirty indicator.
    pub fn mark_edited(&mut self) {
        self.notebook.mark_dirty();
        self.last_edit = Some(Instant::now());
    }

    pub fn active_index(&self) -> Option<usize> {
        let active = self.active?;
        self.notebook.index_of(active)
    }

    pub fn active_cell(&self) -> Option<&super::cell::Cell> {
        self.notebook.cell_by_id(self.active?)
    }

    /// Select a cell by index, keeping command mode. Out-of-range indices select the last cell.
    pub fn select_index(&mut self, index: usize) {
        if self.notebook.is_empty() {
            self.active = None;
            return;
        }
        let index = index.min(self.notebook.len() - 1);
        self.active = self.notebook.cell(index).map(|cell| cell.id);
    }

    pub fn select_id(&mut self, id: CellId) {
        if self.notebook.index_of(id).is_some() {
            self.active = Some(id);
        }
    }

    /// Move the selection by `delta`, clamping at both ends.
    pub fn move_selection(&mut self, delta: isize) {
        if self.notebook.is_empty() {
            self.active = None;
            return;
        }
        let current = self.active_index().unwrap_or(0) as isize;
        let target = (current + delta).clamp(0, self.notebook.len() as isize - 1);
        self.select_index(target as usize);
    }

    /// Switch to edit mode for the active cell and request keyboard focus.
    pub fn begin_edit(&mut self) {
        if let Some(id) = self.active.or_else(|| self.notebook.cell(0).map(|cell| cell.id)) {
            self.active = Some(id);
            self.mode = EditMode::Edit;
            self.pending_focus = Some(id);
        }
    }

    pub fn end_edit(&mut self) {
        self.mode = EditMode::Command;
        self.pending_focus = None;
    }

    /// Keep selection valid after the cell list changed.
    pub fn reconcile(&mut self) {
        let valid = self
            .active
            .map(|id| self.notebook.index_of(id).is_some())
            .unwrap_or(false);
        if !valid {
            self.active = self.notebook.cell(0).map(|cell| cell.id);
            self.mode = EditMode::Command;
            self.pending_focus = None;
        }
    }

    /// Reset transient execution state (used on restart / shutdown).
    pub fn reset_execution(&mut self) {
        self.exec.clear();
        self.queue.clear();
        self.kernel_state = KernelState::NotStarted;
        self.heartbeat_misses = 0;
        self.kernel = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cell::CellKind;

    fn session() -> NotebookSession {
        let mut notebook = Notebook::new(1);
        notebook.cells_mut().clear();
        notebook.insert(CellKind::Code, 0);
        notebook.insert(CellKind::Code, 1);
        let mut session = NotebookSession::new(notebook);
        session.select_index(0);
        session
    }

    #[test]
    fn new_session_selects_first_cell_in_command_mode() {
        let session = session();
        assert_eq!(session.mode, EditMode::Command);
        assert_eq!(session.active_index(), Some(0));
    }

    #[test]
    fn selection_moves_and_clamps() {
        let mut session = session();
        session.move_selection(1);
        assert_eq!(session.active_index(), Some(1));
        session.move_selection(1);
        assert_eq!(session.active_index(), Some(1));
        session.move_selection(-5);
        assert_eq!(session.active_index(), Some(0));
    }

    #[test]
    fn editing_requests_focus_for_the_active_cell() {
        let mut session = session();
        let active = session.active.unwrap();
        session.begin_edit();
        assert_eq!(session.mode, EditMode::Edit);
        assert_eq!(session.pending_focus, Some(active));
        session.end_edit();
        assert_eq!(session.mode, EditMode::Command);
    }

    #[test]
    fn reconcile_recovers_from_a_deleted_active_cell() {
        let mut session = session();
        let active = session.active.unwrap();
        let index = session.notebook.index_of(active).unwrap();
        session.notebook.remove(index);
        session.reconcile();
        assert!(session.active.is_some());
        assert_eq!(session.mode, EditMode::Command);
    }
}
