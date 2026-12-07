//! One notebook cell: gutter, header controls, editor or preview, and outputs.

use egui::{
    Align, Align2, Frame, Id, Layout, Margin, Pos2, Rect, Response, RichText, Sense, Stroke, Ui,
    pos2, vec2,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::core::cell::{Cell, CellId, CellKind};
use crate::core::execution::ExecState;
use crate::extensions::Action;

use super::theme::Tokens;
use super::{editor, icons, output};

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
        let gutter = gutter(ui, cell, params);
        if gutter.clicked() {
            out.clicked = true;
        }

        let border = if params.active {
            Stroke::new(1.5, params.tokens.accent)
        } else {
            Stroke::new(1.0, params.tokens.outline_variant)
        };
        let fill = if params.active {
            params.tokens.surface_low
        } else {
            params.tokens.surface_lowest
        };
        let inner = Frame::new()
            .fill(fill)
            .stroke(border)
            .corner_radius(6)
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                // The frame sits inside `ui.horizontal_top`, and a child `Ui` inherits its
                // parent's layout: without this vertical scope the header and the editor would be
                // laid out side by side, leaving the editor only a few pixels wide.
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    header(ui, cell, params, &mut out);
                    if params.stalled {
                        stalled_notice(ui, cell.id, params, &mut out);
                    }
                    ui.add_space(2.0);
                    body(ui, cell, params, cache, &mut out);
                    outputs_section(ui, cell, params, cache, &mut out);
                });
            });

        out.rect = inner.response.rect.expand2(vec2(2.0, 2.0));
        let background = inner.response.interact(Sense::click());
        if background.clicked() && !out.editor_focused {
            out.clicked = true;
        }
        if background.double_clicked() && cell.kind != CellKind::Code {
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

fn gutter(ui: &mut Ui, cell: &Cell, params: &CellParams<'_>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(50.0, 24.0), Sense::click());
    if !cell.is_code() {
        return response;
    }
    let (label, color) = if params.state.is_active() {
        ("In [*]:".to_owned(), params.tokens.accent)
    } else if let Some(count) = cell.execution_count {
        (format!("In [{count}]:"), params.tokens.text_dim)
    } else {
        ("In [ ]:".to_owned(), params.tokens.text_dim)
    };
    ui.painter().text(
        pos2(rect.right() - 8.0, rect.top() + 5.0),
        Align2::RIGHT_TOP,
        label,
        egui::FontId::monospace(11.0),
        color,
    );
    if params.state == ExecState::Error {
        ui.painter().circle_filled(
            Pos2::new(rect.left() + 8.0, rect.top() + 10.0),
            3.0,
            params.tokens.error,
        );
    }
    response
}

fn header(ui: &mut Ui, cell: &Cell, params: &CellParams<'_>, out: &mut CellUi) {
    let tokens = &params.tokens;
    ui.horizontal(|ui| {
        let mut kind = cell.kind;
        egui::ComboBox::from_id_salt(Id::new(("cell-kind", cell.id)))
            .selected_text(RichText::new(cell.kind.label()).size(11.5))
            .width(92.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut kind, CellKind::Code, "Code");
                ui.selectable_value(&mut kind, CellKind::Markdown, "Markdown");
                ui.selectable_value(&mut kind, CellKind::Raw, "Raw");
            });
        if kind != cell.kind {
            out.actions.push(match kind {
                CellKind::Code => Action::ToCode,
                CellKind::Markdown => Action::ToMarkdown,
                CellKind::Raw => Action::ToRaw,
            });
        }
        if cell.is_code() && !cell.outputs.is_empty() {
            let count = cell.outputs.len();
            if icons::button(
                ui,
                if params.collapsed {
                    "chevron-up"
                } else {
                    "chevron-down"
                },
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
                out.actions.push(Action::ToggleCellOutput);
            }
            ui.label(
                RichText::new(format!("{count} output{}", if count == 1 { "" } else { "s" }))
                    .size(11.0)
                    .color(tokens.text_dim),
            );
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::button(ui, "trash", "Delete cell (DD)", tokens, false, false).clicked() {
                out.actions.push(Action::DeleteCell);
            }
            if icons::button(ui, "chevron-down", "Move down (J)", tokens, false, false).clicked() {
                out.actions.push(Action::MoveCellDown);
            }
            if icons::button(ui, "chevron-up", "Move up (K)", tokens, false, false).clicked() {
                out.actions.push(Action::MoveCellUp);
            }
            if icons::button(
                ui,
                "play",
                "Run cell (Ctrl+Enter)",
                tokens,
                false,
                true,
            )
            .clicked()
            {
                out.actions.push(Action::RunCell);
            }
        });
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
            );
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
                );
                finish_editor(response, params, out);
            } else if cell.source.trim().is_empty() {
                ui.label(
                    RichText::new("Double-click to edit Markdown…")
                        .size(12.0)
                        .italics()
                        .color(params.tokens.text_dim),
                );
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
                );
                finish_editor(response, params, out);
            } else if cell.source.trim().is_empty() {
                ui.label(
                    RichText::new("Double-click to edit raw text…")
                        .size(12.0)
                        .italics()
                        .color(params.tokens.text_dim),
                );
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
