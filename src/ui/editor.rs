//! Code editing: a multiline `TextEdit` laid out by egui_extras' syntect highlighter.

use std::sync::Arc;

use egui::{FontId, Galley, Id, TextEdit, Ui};
use egui_extras::syntax_highlighting::{highlight, CodeTheme};

use super::theme::Tokens;

/// Stable widget id for a cell's editor, so focus survives reordering.
pub fn editor_id(cell: crate::core::cell::CellId) -> Id {
    Id::new(("cellcraft-editor", cell))
}

/// Draw a syntax-highlighted multiline editor.
///
/// The highlighter runs inside the layouter, which egui only calls when the text, wrap width or
/// style actually changed, so typing does not re-highlight the whole notebook every frame.
pub fn code_edit(
    ui: &mut Ui,
    cell_id: crate::core::cell::CellId,
    text: &mut String,
    language: &str,
    font_size: f32,
    tokens: &Tokens,
) -> egui::Response {
    let code_theme = if tokens.dark {
        CodeTheme::dark(font_size)
    } else {
        CodeTheme::light(font_size)
    };
    let mut layouter = |ui: &Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| -> Arc<Galley> {
        let mut job = highlight(ui.ctx(), ui.style(), &code_theme, buffer.as_str(), language);
        job.wrap.max_width = wrap_width;
        ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
    };

    ui.add(
        TextEdit::multiline(text)
            .id(editor_id(cell_id))
            .font(FontId::monospace(font_size))
            .desired_rows(1)
            .desired_width(f32::INFINITY)
            .frame(egui::Frame::new())
            .layouter(&mut layouter),
    )
}
