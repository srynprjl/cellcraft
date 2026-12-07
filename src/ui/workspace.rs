//! Workspace chrome: menu bar, tab strip, cell list, status bar and keyboard handling.
//!
//! These functions only draw and translate input into [`Action`]s; `App` owns the state and
//! decides what an action means. That keeps rendering free of side effects and makes the
//! keyboard map readable in one place.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Align, Context, Key, KeyboardShortcut, Layout, Modifiers, Response, RichText, Sense, Ui};
use egui_commonmark::CommonMarkCache;

use crate::core::cell::CellId;
use crate::core::session::{EditMode, NotebookSession};
use crate::extensions::{Action, CommandRegistry, Section};
use crate::kernel::HEARTBEAT_MISS_LIMIT;

use super::cell::{self, CellParams};
use super::theme::Tokens;
use super::{icons, editor};

/// Result of clicking in the tab strip.
pub enum TabAction {
    None,
    Select(usize),
    Close(usize),
    New,
}

/// Draw the menu bar, hiding the kernel installer once `offer_kernel_install` is false because a
/// Python kernel is already available.
pub fn menu_bar(
    ui: &mut Ui,
    tokens: &Tokens,
    registry: &CommandRegistry,
    recent: &[PathBuf],
    offer_kernel_install: bool,
) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::containers::menu::MenuBar::new().ui(ui, |ui| {
        for section in Section::ALL {
            ui.menu_button(section.label(), |ui| {
                for command in registry.in_section(section) {
                    if !offer_kernel_install && command.action == Action::InstallKernel {
                        continue;
                    }
                    if command.separator_before {
                        ui.separator();
                    }
                    let text = if command.shortcut.is_empty() {
                        command.label.to_owned()
                    } else {
                        format!("{}\t{}", command.label, command.shortcut)
                    };
                    if ui.button(text).clicked() {
                        actions.push(command.action.clone());
                        ui.close();
                    }
                }
                if section == Section::File && !recent.is_empty() {
                    ui.separator();
                    ui.menu_button("Open Recent", |ui| {
                        for path in recent {
                            let label = path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            if ui
                                .button(label)
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                actions.push(Action::OpenPath(path.clone()));
                                ui.close();
                            }
                        }
                    });
                }
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new("CellCraft")
                    .size(11.5)
                    .color(tokens.text_dim),
            );
        });
    });
    actions
}

/// Tab caption: the file name, a dot for unsaved edits, and a warning when the kernel attached to
/// this notebook has stopped answering heartbeats (but has not been given up on yet).
pub fn tab_label(session: &NotebookSession) -> String {
    let mut label = session.title();
    if session.is_dirty() {
        label.push_str(" •");
    }
    if session.heartbeat_misses > 0 {
        label.push_str(" ⚠");
    }
    label
}

/// Status-bar note shown while a kernel is missing heartbeats but is still being tolerated.
pub fn stall_note(misses: u32) -> Option<String> {
    (misses > 0).then(|| {
        format!("Kernel not responding ({misses}/{HEARTBEAT_MISS_LIMIT})")
    })
}

/// Status-bar note for a cell whose reply never arrived, named by position so it can be found even
/// when it is scrolled out of view. Returns the cell to cancel with the text to show.
pub fn stalled_cell_note(session: &NotebookSession) -> Option<(CellId, String)> {
    let mut stalled: Vec<CellId> = session.stalled.iter().copied().collect();
    stalled.sort_unstable();
    let first = *stalled.first()?;
    let label = match session.notebook.index_of(first) {
        Some(index) => format!("Cell {}", index + 1),
        None => "A cell".to_owned(),
    };
    let extra = stalled.len() - 1;
    let note = if extra == 0 {
        format!("{label} not responding")
    } else {
        format!("{label} (+{extra} more) not responding")
    };
    Some((first, note))
}

pub fn tab_bar(
    ui: &mut Ui,
    tokens: &Tokens,
    sessions: &[NotebookSession],
    active: usize,
) -> TabAction {
    let mut result = TabAction::None;
    ui.horizontal(|ui| {
        for (index, session) in sessions.iter().enumerate() {
            let title = tab_label(session);
            let selected = index == active;
            if ui
                .selectable_label(selected, RichText::new(title).size(12.0))
                .clicked()
            {
                result = TabAction::Select(index);
            }
            let close = ui
                .add(egui::Button::new(RichText::new("×").size(13.0)).frame(false))
                .on_hover_text("Close notebook");
            if close.clicked() {
                result = TabAction::Close(index);
            }
            ui.add_space(4.0);
            if index + 1 < sessions.len() {
                ui.separator();
            }
        }
        if ui
            .add(egui::Button::new(RichText::new("+").size(14.0)).frame(false))
            .on_hover_text("New notebook (Ctrl+N)")
            .clicked()
        {
            result = TabAction::New;
        }
        let _ = tokens;
    });
    result
}

/// Draw every cell of `session`.
pub struct CellListOut {
    pub actions: Vec<Action>,
    pub changed: bool,
}

pub fn cell_list(
    ui: &mut Ui,
    session: &mut NotebookSession,
    tokens: &Tokens,
    font_size: f32,
    collapsed: &HashSet<CellId>,
    cache: &mut CommonMarkCache,
) -> CellListOut {
    let mut out = CellListOut {
        actions: Vec::new(),
        changed: false,
    };
    let language = session.notebook.language();
    let active = session.active;
    let editing = session.mode == EditMode::Edit;

    if session.notebook.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("This notebook has no cells")
                    .size(13.0)
                    .color(tokens.text_dim),
            );
            ui.horizontal(|ui| {
                if ui.button("+ Code").clicked() {
                    out.actions.push(Action::InsertBelow);
                }
                if ui.button("+ Text").clicked() {
                    out.actions.push(Action::InsertTextBelow);
                }
            });
        });
        return out;
    }

    let mut select: Option<CellId> = None;
    let mut edit: Option<CellId> = None;
    let mut consumed_focus = false;
    let mut scrolled = false;

    for index in 0..session.notebook.len() {
        let Some(id) = session.notebook.cell(index).map(|cell| cell.id) else {
            continue;
        };
        let want_focus = session.pending_focus == Some(id);
        let state = session.exec.state(id);
        let is_active = active == Some(id);
        let params = CellParams {
            tokens: *tokens,
            language: &language,
            font_size,
            active: is_active,
            editing: editing && is_active,
            want_focus,
            collapsed: collapsed.contains(&id),
            state,
            stalled: session.stalled.contains(&id),
        };
        let Some(cell) = session.notebook.cell_mut(index) else {
            continue;
        };
        let result = cell::cell_ui(ui, cell, &params, cache);
        if result.changed {
            out.changed = true;
        }
        if result.editor_focused {
            select = Some(id);
        }
        if result.clicked {
            select = Some(id);
        }
        if result.edit_requested {
            select = Some(id);
            edit = Some(id);
        }
        out.actions.extend(result.actions);
        if want_focus {
            consumed_focus = true;
        }
        if session.scroll_to == Some(id) {
            scrolled = true;
            ui.scroll_to_rect(result.rect, Some(Align::Center));
        }
        // Colab's insert row: appears between cells under the pointer, always after the last one.
        if let Some(action) = insert_strip(ui, tokens) {
            select = Some(id);
            out.actions.push(action);
        }
    }

    if consumed_focus {
        session.pending_focus = None;
    }
    if scrolled {
        session.scroll_to = None;
    }
    if let Some(id) = select {
        session.active = Some(id);
    }
    if let Some(id) = edit {
        session.active = Some(id);
        session.mode = EditMode::Edit;
        session.pending_focus = Some(id);
    } else {
        let focused = ui.ctx().memory(|memory| memory.focused());
        let editor_id = session.active.map(editor::editor_id);
        if session.mode == EditMode::Edit && session.pending_focus.is_none() {
            if focused != editor_id {
                session.end_edit();
            }
        } else if session.mode == EditMode::Command {
            // Leaving edit mode has to take the keyboard focus away from the editor too, or the
            // letters meant for command shortcuts would be typed into the cell instead.
            if let (Some(editor), Some(focused)) = (editor_id, focused) {
                if focused == editor {
                    ui.ctx()
                        .memory_mut(|memory| memory.surrender_focus(editor));
                }
            }
        }
    }

    out
}

/// The "+ Code" / "+ Text" buttons that add a cell below `above`. Returns the action to run, so the
/// caller can select `above` first and have the new cell land in the gap the user pointed at.
fn insert_strip(ui: &mut Ui, tokens: &Tokens) -> Option<Action> {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 18.0),
        Sense::hover(),
    );
    if !response.hovered() {
        return None;
    }
    let mut action = None;
    let mut strip = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    strip.add_space(cell::GUTTER);
    if insert_button(&mut strip, "+ Code", tokens).clicked() {
        action = Some(Action::InsertBelow);
    }
    if insert_button(&mut strip, "+ Text", tokens).clicked() {
        action = Some(Action::InsertTextBelow);
    }
    action
}

fn insert_button(ui: &mut Ui, label: &str, tokens: &Tokens) -> Response {
    let response = ui.add(
        egui::Button::new(RichText::new(label).size(11.5).color(tokens.text_dim))
            .frame(false)
            .small(),
    );
    response.on_hover_text(format!("Insert a {} cell here", label.trim_start_matches("+ ")))
}

/// Global and notebook keyboard shortcuts.
///
/// Called before the frame is drawn, because consuming a key keeps it from reaching the focused
/// `TextEdit`. `editor_focused` comes from the previous frame's focus state.
pub fn shortcut(
    ctx: &Context,
    session: &mut NotebookSession,
    last_d: &mut Option<Instant>,
    editor_focused: bool,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let shortcut = |modifiers: Modifiers, key: Key| -> bool {
        ctx.input_mut(|input| input.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
    };
    let key = |modifiers: Modifiers, key: Key| -> bool {
        ctx.input_mut(|input| input.consume_key(modifiers, key))
    };

    // Application shortcuts work in both modes.
    if shortcut(Modifiers::COMMAND, Key::S) {
        actions.push(Action::Save);
    }
    if shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::S) {
        actions.push(Action::SaveAs);
    }
    if shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::O) {
        actions.push(Action::OpenFolder);
    }
    if shortcut(Modifiers::COMMAND, Key::O) {
        actions.push(Action::OpenNotebook);
    }
    if shortcut(Modifiers::COMMAND, Key::N) {
        actions.push(Action::NewNotebook);
    }
    if shortcut(Modifiers::COMMAND, Key::W) {
        actions.push(Action::CloseTab);
    }
    if shortcut(Modifiers::COMMAND, Key::B) {
        actions.push(Action::ToggleSidebar);
    }
    if shortcut(Modifiers::COMMAND, Key::T) {
        actions.push(Action::CycleTheme);
    }
    if shortcut(Modifiers::COMMAND, Key::Comma) {
        actions.push(Action::Preferences);
    }
    if shortcut(Modifiers::COMMAND, Key::Period) {
        actions.push(Action::InterruptKernel);
    }
    if shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::Enter) {
        actions.push(Action::RunAll);
    }

    if editor_focused {
        if shortcut(Modifiers::SHIFT, Key::Enter) {
            actions.push(Action::RunCellAndAdvance);
        } else if shortcut(Modifiers::COMMAND, Key::Enter) {
            actions.push(Action::RunCell);
        } else if shortcut(Modifiers::ALT, Key::Enter) {
            actions.push(Action::RunCellAndInsertBelow);
        } else if key(Modifiers::NONE, Key::Escape) {
            session.end_edit();
        }
        return actions;
    }

    if shortcut(Modifiers::SHIFT, Key::Enter) {
        actions.push(Action::RunCellAndAdvance);
    }
    if shortcut(Modifiers::NONE, Key::Enter) && session.mode == EditMode::Command {
        session.begin_edit();
        return actions;
    }

    if session.mode != EditMode::Command {
        return actions;
    }

    if key(Modifiers::NONE, Key::ArrowUp) || key(Modifiers::NONE, Key::K) {
        session.move_selection(-1);
    }
    if key(Modifiers::NONE, Key::ArrowDown) || key(Modifiers::NONE, Key::J) {
        session.move_selection(1);
    }
    if key(Modifiers::NONE, Key::A) {
        actions.push(Action::InsertAbove);
    }
    if key(Modifiers::NONE, Key::B) {
        actions.push(Action::InsertBelow);
    }
    if key(Modifiers::NONE, Key::Y) {
        actions.push(Action::ToCode);
    }
    if key(Modifiers::NONE, Key::M) {
        actions.push(Action::ToMarkdown);
    }
    if key(Modifiers::NONE, Key::R) {
        actions.push(Action::ToRaw);
    }
    if key(Modifiers::NONE, Key::Z) {
        actions.push(Action::UndoDeleteCell);
    }
    if key(Modifiers::NONE, Key::C) {
        actions.push(Action::CopyCell);
    }
    if key(Modifiers::NONE, Key::X) {
        actions.push(Action::CutCell);
    }
    if key(Modifiers::NONE, Key::V) {
        actions.push(Action::PasteCell);
    }
    if key(Modifiers::NONE, Key::O) {
        actions.push(Action::ToggleCellOutput);
    }
    if key(Modifiers::NONE, Key::D) {
        let repeated = last_d.is_some_and(|pressed| pressed.elapsed() < Duration::from_millis(700));
        if repeated {
            actions.push(Action::DeleteCell);
            *last_d = None;
        } else {
            *last_d = Some(Instant::now());
        }
    }

    actions
}

pub fn status_bar(
    ui: &mut Ui,
    tokens: &Tokens,
    session: Option<&NotebookSession>,
    message: &str,
) -> Vec<Action> {
    let mut actions = Vec::new();
    ui.horizontal(|ui| {
        ui.label(RichText::new(message).size(11.5).color(tokens.text_dim));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(session) = session {
                let position = session
                    .active_index()
                    .map(|index| format!("Cell {}/{}", index + 1, session.notebook.len()))
                    .unwrap_or_else(|| format!("{} cells", session.notebook.len()));
                ui.label(RichText::new(position).size(11.5).color(tokens.text_dim));
                ui.separator();
                let mode = match session.mode {
                    EditMode::Edit => "edit",
                    EditMode::Command => "command",
                };
                ui.label(RichText::new(mode).size(11.5).color(tokens.text_dim));
                ui.separator();
                if let Some((id, note)) = stalled_cell_note(session) {
                    // The cell's own notice only helps when it is on screen; this one always is.
                    ui.label(RichText::new(note).size(11.5).color(tokens.error));
                    if ui
                        .add(egui::Button::new(RichText::new("Cancel cell").size(11.0)).small())
                        .on_hover_text("Stop waiting for this cell and ask the kernel to interrupt it")
                        .clicked()
                    {
                        actions.push(Action::CancelStalledCell(id));
                    }
                    ui.separator();
                }
                if session.heartbeat_misses > 0 {
                    // The warning is the moment the kernel is worth acting on, so the controls to
                    // interrupt or replace it sit next to it instead of behind the Kernel menu.
                    if let Some(note) = stall_note(session.heartbeat_misses) {
                        ui.label(RichText::new(note).size(11.5).color(tokens.error));
                        if ui
                            .add(egui::Button::new(RichText::new("Restart").size(11.0)).small())
                            .on_hover_text("Stop this kernel; the next run starts a fresh one")
                            .clicked()
                        {
                            actions.push(Action::RestartKernel);
                        }
                        if ui
                            .add(egui::Button::new(RichText::new("Interrupt").size(11.0)).small())
                            .on_hover_text("Ask the kernel to stop the running cell (Ctrl+.)")
                            .clicked()
                        {
                            actions.push(Action::InterruptKernel);
                        }
                        ui.separator();
                    }
                }
                ui.label(
                    RichText::new(session.kernel_state.label())
                        .size(11.5)
                        .color(if session.heartbeat_misses > 0 {
                            tokens.error
                        } else {
                            tokens.text_dim
                        }),
                );
            }
        });
    });
    actions
}

pub fn welcome(ui: &mut Ui, tokens: &Tokens) -> Vec<Action> {
    let mut actions = Vec::new();
    ui.add_space(40.0);
    ui.vertical_centered(|ui| {
        icons::inline(ui, "code", 40.0, tokens.accent);
        ui.add_space(8.0);
        ui.label(RichText::new("CellCraft").size(26.0).strong());
        ui.label(
            RichText::new("Native notebooks, compatible with Jupyter")
                .size(13.0)
                .color(tokens.text_dim),
        );
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            if ui.button("New notebook").clicked() {
                actions.push(Action::NewNotebook);
            }
            if ui.button("Open notebook…").clicked() {
                actions.push(Action::OpenNotebook);
            }
        });
        ui.add_space(14.0);
        ui.label(
            RichText::new("Shift+Enter runs a cell · A/B add cells · DD deletes · M/Y convert")
                .size(11.0)
                .color(tokens.text_dim),
        );
    });
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::notebook::Notebook;

    #[test]
    fn a_scrolled_away_stalled_cell_is_named_in_the_status_bar() {
        let mut notebook = Notebook::new(2);
        notebook.cells_mut().clear();
        let first = notebook.insert(crate::core::cell::CellKind::Code, 0);
        let second = notebook.insert(crate::core::cell::CellKind::Code, 1);
        let mut session = NotebookSession::new(notebook);
        assert_eq!(stalled_cell_note(&session), None);

        session.stalled.insert(first);
        let (id, note) = stalled_cell_note(&session).expect("a stalled cell is reported");
        assert_eq!(id, first);
        assert_eq!(note, "Cell 1 not responding");

        session.stalled.insert(second);
        let (_, note) = stalled_cell_note(&session).expect("stalled cells are reported");
        assert_eq!(note, "Cell 1 (+1 more) not responding");
    }

    #[test]
    fn a_stalled_kernel_is_visible_on_the_tab_and_in_the_status_bar() {
        let mut session = NotebookSession::new(Notebook::new(1));
        assert_eq!(tab_label(&session), "Untitled.ipynb");
        assert_eq!(stall_note(session.heartbeat_misses), None);

        session.mark_edited();
        session.heartbeat_misses = 1;
        assert_eq!(tab_label(&session), "Untitled.ipynb • ⚠");
        assert_eq!(
            stall_note(session.heartbeat_misses).as_deref(),
            Some("Kernel not responding (1/2)")
        );

        // The kernel answers again: both indicators go away.
        session.heartbeat_misses = 0;
        assert_eq!(tab_label(&session), "Untitled.ipynb •");
        assert_eq!(stall_note(0), None);
    }
}
