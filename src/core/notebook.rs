use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::cell::{Cell, CellId, CellKind};

/// Default on-disk format written for new notebooks (what JupyterLab writes today).
pub const NBFORMAT: u32 = 4;
pub const NBFORMAT_MINOR: u32 = 5;

/// How many deleted cells `Z` can restore.
const UNDO_DEPTH: usize = 32;

/// An open notebook: ordered cells, notebook metadata, format versions and file identity.
///
/// The notebook is the single source of truth for document data. UI state (selection, mode,
/// kernel) lives in [`crate::core::session::NotebookSession`].
#[derive(Debug, Clone)]
pub struct Notebook {
    id: u64,
    cells: Vec<Cell>,
    metadata: Map<String, Value>,
    /// Top-level keys CellCraft does not model, kept so saving never drops another tool's data.
    extra: Map<String, Value>,
    nbformat: u32,
    nbformat_minor: u32,
    path: Option<PathBuf>,
    next_cell_id: CellId,
    dirty: bool,
    deleted: Vec<(usize, Cell)>,
}

impl Notebook {
    /// An empty notebook titled `Untitled.ipynb` until it is saved.
    pub fn new(id: u64) -> Self {
        let mut notebook = Self {
            id,
            cells: Vec::new(),
            metadata: Map::new(),
            extra: Map::new(),
            nbformat: NBFORMAT,
            nbformat_minor: NBFORMAT_MINOR,
            path: None,
            next_cell_id: 1,
            dirty: false,
            deleted: Vec::new(),
        };
        notebook.set_kernelspec("python3", "Python 3", "python");
        let first_cell = notebook.alloc_id();
        notebook.cells.push(Cell::new(first_cell, CellKind::Code));
        notebook
    }

    /// Rebuild a notebook loaded from disk. `id` is the session-scoped notebook id.
    pub fn from_parts(
        id: u64,
        cells: Vec<Cell>,
        metadata: Map<String, Value>,
        extra: Map<String, Value>,
        nbformat: u32,
        nbformat_minor: u32,
        path: Option<PathBuf>,
    ) -> Self {
        let next_cell_id = cells.iter().map(|cell| cell.id).max().unwrap_or(0) + 1;
        Self {
            id,
            cells,
            metadata,
            extra,
            nbformat,
            nbformat_minor,
            path,
            next_cell_id,
            dirty: false,
            deleted: Vec::new(),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn set_path(&mut self, path: Option<PathBuf>) {
        self.path = path;
    }

    /// File name (or `Untitled`) used for the tab and window title.
    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.ipynb".to_owned())
    }

    pub fn display_path(&self) -> String {
        self.path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "Not saved yet".to_owned())
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    pub fn metadata(&self) -> &Map<String, Value> {
        &self.metadata
    }

    pub fn metadata_mut(&mut self) -> &mut Map<String, Value> {
        &mut self.metadata
    }

    /// Top-level `.ipynb` keys CellCraft does not interpret, preserved verbatim.
    pub fn extra(&self) -> &Map<String, Value> {
        &self.extra
    }

    pub fn extra_mut(&mut self) -> &mut Map<String, Value> {
        &mut self.extra
    }

    pub fn nbformat(&self) -> u32 {
        self.nbformat
    }

    pub fn nbformat_minor(&self) -> u32 {
        self.nbformat_minor
    }

    pub fn set_format(&mut self, nbformat: u32, nbformat_minor: u32) {
        self.nbformat = nbformat;
        self.nbformat_minor = nbformat_minor;
    }

    /// Kernel language from `metadata.kernelspec.language`, defaulting to Python.
    pub fn language(&self) -> String {
        self.metadata
            .get("kernelspec")
            .and_then(|spec| spec.get("language"))
            .and_then(Value::as_str)
            .unwrap_or("python")
            .to_owned()
    }

    /// Write `metadata.kernelspec` the way JupyterLab does, so exports open with the right kernel.
    pub fn set_kernelspec(&mut self, name: &str, display_name: &str, language: &str) {
        let mut spec = Map::new();
        spec.insert("name".into(), Value::String(name.to_owned()));
        spec.insert(
            "display_name".into(),
            Value::String(display_name.to_owned()),
        );
        spec.insert("language".into(), Value::String(language.to_owned()));
        self.metadata
            .insert("kernelspec".into(), Value::Object(spec));
        self.metadata.insert(
            "language_info".into(),
            Value::Object(Map::from_iter([(
                "name".into(),
                Value::String(language.to_owned()),
            )])),
        );
    }

    pub fn kernelspec_name(&self) -> Option<&str> {
        self.metadata
            .get("kernelspec")
            .and_then(|spec| spec.get("name"))
            .and_then(Value::as_str)
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    pub fn cells_mut(&mut self) -> &mut Vec<Cell> {
        &mut self.cells
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn cell(&self, index: usize) -> Option<&Cell> {
        self.cells.get(index)
    }

    pub fn cell_mut(&mut self, index: usize) -> Option<&mut Cell> {
        self.cells.get_mut(index)
    }

    pub fn index_of(&self, id: CellId) -> Option<usize> {
        self.cells.iter().position(|cell| cell.id == id)
    }

    pub fn cell_by_id(&self, id: CellId) -> Option<&Cell> {
        self.cells.iter().find(|cell| cell.id == id)
    }

    pub fn cell_by_id_mut(&mut self, id: CellId) -> Option<&mut Cell> {
        self.cells.iter_mut().find(|cell| cell.id == id)
    }

    pub fn alloc_id(&mut self) -> CellId {
        let id = self.next_cell_id;
        self.next_cell_id += 1;
        id
    }

    /// Insert a cell at `index` (clamped). Returns its id.
    pub fn insert(&mut self, kind: CellKind, index: usize) -> CellId {
        let id = self.alloc_id();
        let index = index.min(self.cells.len());
        self.cells.insert(index, Cell::new(id, kind));
        self.mark_dirty();
        id
    }

    pub fn insert_above(&mut self, index: usize, kind: CellKind) -> CellId {
        self.insert(kind, index)
    }

    pub fn insert_below(&mut self, index: usize, kind: CellKind) -> CellId {
        self.insert(kind, index + 1)
    }

    /// Remove `index`, remembering it for undo. Returns the removed cell's id.
    pub fn remove(&mut self, index: usize) -> Option<CellId> {
        if index >= self.cells.len() {
            return None;
        }
        let cell = self.cells.remove(index);
        let id = cell.id;
        self.deleted.push((index, cell));
        if self.deleted.len() > UNDO_DEPTH {
            self.deleted.remove(0);
        }
        self.mark_dirty();
        Some(id)
    }

    /// Restore the most recently deleted cell. Returns the index it was restored to.
    pub fn undo_delete(&mut self) -> Option<usize> {
        let (index, cell) = self.deleted.pop()?;
        let index = index.min(self.cells.len());
        self.cells.insert(index, cell);
        self.mark_dirty();
        Some(index)
    }

    pub fn can_undo_delete(&self) -> bool {
        !self.deleted.is_empty()
    }

    pub fn move_up(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.cells.len() {
            return false;
        }
        self.cells.swap(index, index - 1);
        self.mark_dirty();
        true
    }

    pub fn move_down(&mut self, index: usize) -> bool {
        if index + 1 >= self.cells.len() {
            return false;
        }
        self.cells.swap(index, index + 1);
        self.mark_dirty();
        true
    }

    /// Insert a deep copy of `index` right after it. Returns the new index.
    pub fn duplicate(&mut self, index: usize) -> Option<usize> {
        let original = self.cells.get(index)?.clone();
        let id = self.alloc_id();
        let mut copy = original;
        copy.id = id;
        // A duplicated cell is a new cell as far as Jupyter is concerned, so it needs a fresh id.
        copy.ipynb_id = uuid::Uuid::new_v4().to_string();
        self.cells.insert(index + 1, copy);
        self.mark_dirty();
        Some(index + 1)
    }

    pub fn set_kind(&mut self, index: usize, kind: CellKind) -> bool {
        let Some(cell) = self.cells.get_mut(index) else {
            return false;
        };
        if cell.kind == kind {
            return false;
        }
        cell.kind = kind;
        self.mark_dirty();
        true
    }

    pub fn clear_all_outputs(&mut self) {
        for cell in &mut self.cells {
            cell.clear_outputs();
        }
        self.mark_dirty();
    }

    /// Cells that `Run all` should execute, in order.
    pub fn runnable_cells(&self) -> Vec<CellId> {
        self.cells
            .iter()
            .filter(|cell| cell.is_code() && !cell.is_blank())
            .map(|cell| cell.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::cell::Output;

    fn notebook() -> Notebook {
        let mut notebook = Notebook::new(1);
        notebook.cells.clear();
        notebook
    }

    #[test]
    fn new_notebook_has_one_code_cell_and_a_kernelspec() {
        let notebook = Notebook::new(1);
        assert_eq!(notebook.len(), 1);
        assert!(notebook.cell(0).unwrap().is_code());
        assert_eq!(notebook.kernelspec_name(), Some("python3"));
        assert_eq!(notebook.language(), "python");
        assert!(!notebook.is_dirty());
    }

    #[test]
    fn insert_above_and_below_keep_order_and_ids_unique() {
        let mut notebook = notebook();
        let first = notebook.insert(CellKind::Code, 0);
        let second = notebook.insert_below(0, CellKind::Markdown);
        let third = notebook.insert_above(0, CellKind::Raw);
        assert_eq!(
            notebook.cells().iter().map(|cell| cell.id).collect::<Vec<_>>(),
            vec![third, first, second]
        );
        let mut ids: Vec<CellId> = notebook.cells().iter().map(|cell| cell.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 3);
        assert!(notebook.is_dirty());
    }

    #[test]
    fn deleting_and_undoing_restores_the_same_cell_and_source() {
        let mut notebook = notebook();
        notebook.insert(CellKind::Code, 0);
        notebook.insert(CellKind::Code, 1);
        notebook.cell_mut(1).unwrap().source = "print(42)".into();
        let removed = notebook.remove(0).unwrap();
        assert!(!notebook.cells().iter().any(|cell| cell.id == removed));
        let restored_at = notebook.undo_delete().unwrap();
        assert_eq!(restored_at, 0);
        assert_eq!(notebook.cell(1).unwrap().source, "print(42)");
        assert!(notebook.undo_delete().is_none());
    }

    #[test]
    fn move_and_duplicate_track_cells_by_id() {
        let mut notebook = notebook();
        let a = notebook.insert(CellKind::Code, 0);
        let b = notebook.insert(CellKind::Code, 1);
        assert!(notebook.move_down(0));
        assert_eq!(notebook.cells()[0].id, b);
        assert!(!notebook.move_down(1));
        assert!(notebook.move_up(1));
        assert_eq!(notebook.cells()[0].id, a);

        let copy_index = notebook.duplicate(0).unwrap();
        assert_eq!(copy_index, 1);
        assert_ne!(notebook.cells()[1].id, a);
        assert_eq!(notebook.cells().len(), 3);
    }

    #[test]
    fn changing_kind_keeps_outputs_and_marks_dirty() {
        let mut notebook = notebook();
        notebook.insert(CellKind::Code, 0);
        notebook
            .cell_mut(0)
            .unwrap()
            .push_output(Output::stream("stdout", "1"));
        notebook.mark_clean();
        assert!(notebook.set_kind(0, CellKind::Markdown));
        assert_eq!(notebook.cell(0).unwrap().outputs.len(), 1);
        assert!(notebook.is_dirty());
        assert!(!notebook.set_kind(0, CellKind::Markdown));
    }

    #[test]
    fn runnable_cells_skips_blank_and_non_code_cells() {
        let mut notebook = notebook();
        notebook.insert(CellKind::Code, 0);
        notebook.insert(CellKind::Markdown, 1);
        notebook.insert(CellKind::Code, 2);
        notebook.cell_mut(2).unwrap().source = "x = 1".into();
        let runnable = notebook.runnable_cells();
        assert_eq!(runnable.len(), 1);
        assert_eq!(runnable[0], notebook.cell(2).unwrap().id);
    }
}
