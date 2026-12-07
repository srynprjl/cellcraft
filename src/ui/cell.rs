//! One notebook cell, laid out the way Colab lays it out: a left gutter holding the run button and
//! the execution count, then the source (code editor, rendered Markdown or raw text) and outputs.
//!
//! The cell's own controls live in a slim row above the source rather than in a menu bar, so the
//! notebook reads as a document and every action is still one click away.

use egui::{
    Align, Color32, Frame, Layout, Margin, Rect, Response, RichText, Stroke, Ui, vec2,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::core::cell::{Cell, CellId, CellKind};
use crate::core::execution::ExecState;
use crate::extensions::Action;

use super::theme::Tokens;
use super::{editor, icons, output};

/// Width of the gutter left of every cell. The workspace's insert strips line up with it.
pub const GUTTER: f32 = 52.0;

/// Everything the cell renderer needs from the session.
pub struct CellParams<'a> {
    pub tokens: Tokens,
    /// Notebook language, passed to the highlighter.
    pub language: &'a str,
    pub font_size: f32,
    pub active: bool,
    pub editing: bool,
    pub want_focus: bool,
    pub collapsed: bool,
    pub state: ExecState,
    /// The kernel has gone quiet on this cell for too long.
    pub stalled: bool,
}

/// What the user did inside one cell this frame.
pub struct CellUi {
    pub actions: Vec<Action>,
    /// The cell should become the selection.
    pub clicked: bool,
    /// The user asked to edit a rendered markdown/raw cell.
    pub edit_requested: bool,
    pub changed: bool,
    pub editor_focused: bool,
    pub rect: Rect,
}

impl Default for CellUi {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            clicked: false,
            edit_requested: false,
            changed: false,
            editor_focused: false,
            rect: Rect::ZERO,
        }
    }
}

/// Draw a cell. Source edits write straight into `cell.source`; the caller marks the notebook
/// dirty when `CellUi::changed` is set.
pub fn cell_ui(
    ui: &mut Ui,
    cell: &mut Cell,
    params: &CellParams<'_>,
    cache: &mut CommonMarkCache,
) -> CellUi {
    let mut out = CellUi::default();
    ui.horizontal_top(|ui| {
        gutter(ui, cell, params, &mut out);

        let border = if params.active {
            Stroke::new(1.5, params.tokens.accent)
        } else {
            Stroke::new(1.0, params.tokens.outline_variant)
        };
        // Code is a surface of its own; Markdown is part of the page, the way Colab draws it.
        let fill = if !cell.is_code() {
            Color32::TRANSPARENT
        } else if params.active {
            params.tokens.surface_low
        } else {
            params.tokens.surface_lowest
        };
        let frame = if cell.is_code() || params.editing {
            Frame::new()
                .fill(fill)
                .stroke(border)
                .corner_radius(6)
                .inner_margin(Margin::symmetric(10, 6))
        } else {
            Frame::new()
                .fill(fill)
                .inner_margin(Margin::symmetric(2, 2))
        };

        let inner = frame.show(ui, |ui| {
            // The frame sits inside `ui.horizontal_top`, and a child `Ui` inherits its parent's
            // layout: without this vertical scope the toolbar and the editor would be laid out
            // side by side, leaving the editor only a few pixels wide.
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                toolbar_row(ui, cell, params, &mut out);
                if params.stalled {
                    stalled_notice(ui, cell.id, params, &mut out);
                }
                body(ui, cell, params, cache, &mut out);
                outputs_section(ui, cell, params, cache, &mut out);
                install_hint(ui, cell, params, &mut out);
            });
        });

        out.rect = inner.response.rect.expand2(vec2(2.0, 2.0));
        // Select the cell when its background is clicked, without registering an interactive
        // widget for the frame: an `interact()` added after the content would be on top of the
        // editor and of every button in the cell, and would swallow their clicks.
        let (clicked, double_clicked) = ui.ctx().input(|input| {
            (
                input.pointer.primary_clicked(),
                input
                    .pointer
                    .button_double_clicked(egui::PointerButton::Primary),
            )
        });
        let over_cell = ui
            .ctx()
            .pointer_interact_pos()
            .is_some_and(|pos| inner.response.rect.contains(pos));
        if over_cell && clicked && !out.editor_focused {
            out.clicked = true;
        }
        if over_cell && double_clicked && cell.kind != CellKind::Code {
            out.edit_requested = true;
        }
    });
    out
}

/// Shown on the cell whose reply has not arrived: waiting longer will not help, so the only useful
/// action is offered right here rather than in a menu.
fn stalled_notice(ui: &mut Ui, cell: CellId, params: &CellParams<'_>, out: &mut CellUi) {
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("No reply from the kernel — this cell may be stuck.")
                .size(11.0)
                .color(params.tokens.error),
        );
        if ui
            .add(egui::Button::new(RichText::new("Cancel cell").size(11.0)).small())
            .on_hover_text("Stop waiting for this cell and ask the kernel to interrupt it")
            .clicked()
        {
            out.actions.push(Action::CancelStalledCell(cell));
        }
    });
}

/// Left of every cell: the run button for code, and the execution count (`[ ]`, `[3]`, `[*]`).
fn gutter(ui: &mut Ui, cell: &Cell, params: &CellParams<'_>, out: &mut CellUi) {
    let tokens = params.tokens;
    ui.vertical(|ui| {
        ui.set_width(GUTTER);
        if cell.is_code()
            && icons::button(ui, "play", "Run cell (Ctrl+Enter)", &tokens, false, true).clicked()
        {
            // Cell actions work on the selected cell, so select this one first.
            out.clicked = true;
            out.actions.push(Action::RunCell);
        }
        let (label, color) = if params.state.is_active() {
            ("[*]".to_owned(), tokens.accent)
        } else if let Some(count) = cell.execution_count {
            (format!("[{count}]"), tokens.text_dim)
        } else {
            ("[ ]".to_owned(), tokens.text_dim)
        };
        ui.label(RichText::new(label).size(11.0).monospace().color(color));
    });
}

/// The cell's own controls: convert, move, collapse outputs and delete.
fn toolbar_row(ui: &mut Ui, cell: &Cell, params: &CellParams<'_>, out: &mut CellUi) {
    let tokens = &params.tokens;
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Every one of these actions applies to the selected cell, so using a cell's own
            // control selects that cell before the action runs.
            if icons::button(ui, "trash", "Delete cell (DD)", tokens, false, false).clicked() {
                out.clicked = true;
                out.actions.push(Action::DeleteCell);
            }
            if icons::button(ui, "chevron-down", "Move down (J)", tokens, false, false).clicked() {
                out.clicked = true;
                out.actions.push(Action::MoveCellDown);
            }
            if icons::button(ui, "chevron-up", "Move up (K)", tokens, false, false).clicked() {
                out.clicked = true;
                out.actions.push(Action::MoveCellUp);
            }
            if cell.is_code() {
                if icons::button(ui, "markdown", "Convert to text (M)", tokens, false, false)
                    .clicked()
                {
                    out.clicked = true;
                    out.actions.push(Action::ToMarkdown);
                }
            } else if icons::button(ui, "code", "Convert to code (Y)", tokens, false, false).clicked()
            {
                out.clicked = true;
                out.actions.push(Action::ToCode);
            }
            if !cell.outputs.is_empty() {
                if icons::button(
                    ui,
                    "dots",
                    if params.collapsed {
                        "Expand outputs (O)"
                    } else {
                        "Collapse outputs (O)"
                    },
                    tokens,
                    false,
                    false,
                )
                .clicked()
                {
                    out.clicked = true;
                    out.actions.push(Action::ToggleCellOutput);
                }
                let count = cell.outputs.len();
                ui.label(
                    RichText::new(format!("{count} output{}", if count == 1 { "" } else { "s" }))
                        .size(11.0)
                        .color(tokens.text_dim),
                );
            }
        });
    });
}

/// When a cell failed because a package is missing, offer to install it into the environment the
/// notebook runs in instead of making the user retype the failed cell after a manual install.
fn install_hint(ui: &mut Ui, cell: &Cell, params: &CellParams<'_>, out: &mut CellUi) {
    if params.state != ExecState::Error {
        return;
    }
    let Some(module) = cell.outputs.iter().find_map(|output| match output {
        crate::core::cell::Output::Error { .. } => {
            crate::utils::missing_module(&output.traceback_text())
        }
        _ => None,
    }) else {
        return;
    };
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("“{module}” is not installed here."))
                .size(11.0)
                .color(params.tokens.text_dim),
        );
        if ui
            .add(egui::Button::new(RichText::new(format!("Install {module}")).size(11.0)).small())
            .on_hover_text("pip install into the environment this notebook runs in")
            .clicked()
        {
            out.actions.push(Action::InstallPackage(module));
        }
    });
}

fn body(
    ui: &mut Ui,
    cell: &mut Cell,
    params: &CellParams<'_>,
    cache: &mut CommonMarkCache,
    out: &mut CellUi,
) {
    match cell.kind {
        CellKind::Code => {
            let response = editor::code_edit(
                ui,
                cell.id,
                &mut cell.source,
                params.language,
                params.font_size,
                &params.tokens,
                "Enter code",
            );
            // Clicking into the source puts the cell in edit mode, the way Colab does, so Escape
            // and the status bar follow the cursor.
            if response.clicked() {
                out.edit_requested = true;
            }
            finish_editor(response, params, out);
        }
        CellKind::Markdown => {
            if params.editing {
                let response = editor::code_edit(
                    ui,
                    cell.id,
                    &mut cell.source,
                    "markdown",
                    params.font_size,
                    &params.tokens,
                    "Enter text",
                );
                finish_editor(response, params, out);
            } else if cell.source.trim().is_empty() {
                let hint = ui.add(
                    egui::Label::new(
                        RichText::new("Double-click to add text…")
                            .size(12.5)
                            .italics()
                            .color(params.tokens.text_dim),
                    )
                    .selectable(false),
                );
                if hint.clicked() {
                    out.clicked = true;
                }
                if hint.double_clicked() {
                    out.edit_requested = true;
                }
            } else {
                let width = ui.available_width();
                let response = CommonMarkViewer::new()
                    .max_image_width(Some(width as usize))
                    .show(ui, cache, &cell.source)
                    .response;
                if response.clicked() {
                    out.clicked = true;
                }
                if response.double_clicked() {
                    out.edit_requested = true;
                }
            }
        }
        CellKind::Raw => {
            if params.editing {
                let response = editor::code_edit(
                    ui,
                    cell.id,
                    &mut cell.source,
                    "txt",
                    params.font_size,
                    &params.tokens,
                    "Enter raw text",
                );
                finish_editor(response, params, out);
            } else if cell.source.trim().is_empty() {
                let hint = ui.add(
                    egui::Label::new(
                        RichText::new("Double-click to add raw text…")
                            .size(12.5)
                            .italics()
                            .color(params.tokens.text_dim),
                    )
                    .selectable(false),
                );
                if hint.clicked() {
                    out.clicked = true;
                }
                if hint.double_clicked() {
                    out.edit_requested = true;
                }
            } else {
                let label = ui.add(
                    egui::Label::new(
                        RichText::new(&cell.source)
                            .monospace()
                            .size(params.font_size)
                            .color(params.tokens.text),
                    )
                    .selectable(true)
                    .wrap(),
                );
                if label.clicked() {
                    out.clicked = true;
                }
                if label.double_clicked() {
                    out.edit_requested = true;
                }
            }
        }
    }
}

fn finish_editor(response: Response, params: &CellParams<'_>, out: &mut CellUi) {
    if params.want_focus {
        response.request_focus();
    }
    if response.changed() {
        out.changed = true;
    }
    if response.has_focus() {
        out.editor_focused = true;
    }
    if response.clicked() {
        out.clicked = true;
    }
}

fn outputs_section(
    ui: &mut Ui,
    cell: &Cell,
    params: &CellParams<'_>,
    cache: &mut CommonMarkCache,
    out: &mut CellUi,
) {
    if cell.outputs.is_empty() {
        return;
    }
    ui.add_space(3.0);
    if !params.collapsed {
        output::outputs(ui, cell, &params.tokens, cache);
        ui.add_space(2.0);
        if ui
            .add(
                egui::Button::new(
                    RichText::new("Hide outputs")
                        .size(10.5)
                        .color(params.tokens.text_dim),
                )
                .frame(false),
            )
            .clicked()
        {
            out.actions.push(Action::ToggleCellOutput);
        }
    }
}
