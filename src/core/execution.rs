use std::collections::{HashMap, VecDeque};

use super::cell::CellId;

/// Execution state of one cell, driving gutter markers and cell tinting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecState {
    /// Never executed, or outputs were cleared.
    #[default]
    Idle,
    /// Waiting in the run queue.
    Queued,
    /// Sent to the kernel and not finished yet.
    Running,
    /// Finished successfully.
    Ok,
    /// Finished with an exception.
    Error,
    /// The user stopped waiting for this cell. It is no longer active, and a reply that turns up
    /// later is ignored.
    Cancelled,
}

impl ExecState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    /// Gutter text shown next to a code cell.
    pub fn marker(self) -> &'static str {
        match self {
            Self::Idle => "",
            Self::Queued => "…",
            Self::Running => "*",
            Self::Ok => "",
            Self::Error => "",
            Self::Cancelled => "×",
        }
    }
}

/// Per-cell execution state for one session.
#[derive(Debug, Default, Clone)]
pub struct ExecutionTracker {
    states: HashMap<CellId, ExecState>,
}

impl ExecutionTracker {
    pub fn state(&self, id: CellId) -> ExecState {
        self.states.get(&id).copied().unwrap_or_default()
    }

    pub fn set(&mut self, id: CellId, state: ExecState) {
        if state == ExecState::Idle {
            self.states.remove(&id);
        } else {
            self.states.insert(id, state);
        }
    }

    pub fn forget(&mut self, id: CellId) {
        self.states.remove(&id);
    }

    pub fn clear(&mut self) {
        self.states.clear();
    }

    pub fn running(&self) -> usize {
        self.states
            .values()
            .filter(|state| **state == ExecState::Running)
            .count()
    }

    pub fn pending(&self) -> usize {
        self.states.values().filter(|state| state.is_active()).count()
    }

    /// Cells that are queued or running, in id order (ids are allocated in creation order).
    pub fn active(&self) -> Vec<CellId> {
        let mut ids: Vec<CellId> = self
            .states
            .iter()
            .filter(|(_, state)| state.is_active())
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// True while a kernel is working, used for the toolbar's busy indicator.
    pub fn is_busy(&self) -> bool {
        self.pending() > 0
    }
}

/// FIFO of cells waiting to be executed. Kernel execution is serial per kernel, so the queue is
/// the UI's model of what has been asked for but not yet sent.
#[derive(Debug, Default, Clone)]
pub struct RunQueue {
    order: VecDeque<CellId>,
}

impl RunQueue {
    pub fn push_back(&mut self, id: CellId) {
        if !self.order.contains(&id) {
            self.order.push_back(id);
        }
    }

    pub fn extend<I: IntoIterator<Item = CellId>>(&mut self, ids: I) {
        for id in ids {
            self.push_back(id);
        }
    }

    pub fn pop_front(&mut self) -> Option<CellId> {
        self.order.pop_front()
    }

    pub fn remove(&mut self, id: CellId) {
        self.order.retain(|queued| *queued != id);
    }

    pub fn contains(&self, id: CellId) -> bool {
        self.order.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn clear(&mut self) {
        self.order.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_queue_is_fifo_and_deduplicates() {
        let mut queue = RunQueue::default();
        queue.extend([1, 2, 3]);
        queue.push_back(2);
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.pop_front(), Some(1));
        queue.remove(3);
        assert_eq!(queue.pop_front(), Some(2));
        assert!(queue.is_empty());
        assert_eq!(queue.pop_front(), None);
    }

    #[test]
    fn tracker_reports_active_work() {
        let mut tracker = ExecutionTracker::default();
        assert!(!tracker.is_busy());
        tracker.set(1, ExecState::Queued);
        tracker.set(2, ExecState::Running);
        assert_eq!(tracker.pending(), 2);
        assert_eq!(tracker.running(), 1);
        tracker.set(1, ExecState::Ok);
        tracker.set(2, ExecState::Error);
        assert!(!tracker.is_busy());
        tracker.set(1, ExecState::Idle);
        assert_eq!(tracker.state(1), ExecState::Idle);
    }

    #[test]
    fn active_lists_queued_and_running_cells_in_id_order() {
        let mut tracker = ExecutionTracker::default();
        assert!(tracker.active().is_empty());
        tracker.set(30, ExecState::Running);
        tracker.set(10, ExecState::Queued);
        tracker.set(20, ExecState::Ok);
        tracker.set(40, ExecState::Error);
        assert_eq!(tracker.active(), vec![10, 30]);
    }
}
