//! Layout regression: a code cell's editor must use the cell's width.
//!
//! The cell frame is built inside a horizontal row (gutter + cell). If the inner content does not
//! switch back to a vertical layout, the header consumes the whole row and the editor is laid out
//! in a few pixels, which makes the source unreadable and unclickable.

use cellcraft::core::cell::CellKind;
use cellcraft::core::notebook::Notebook;
use cellcraft::core::session::NotebookSession;
use cellcraft::ui::{editor, theme, workspace};
use egui_commonmark::CommonMarkCache;

fn input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        )),
        ..Default::default()
    }
}

#[test]
fn the_code_editor_spans_the_cell_width() {
    let ctx = egui::Context::default();
    let tokens = theme::install(&ctx, true);

    let mut notebook = Notebook::new(1);
    notebook.cells_mut().clear();
    let cell = notebook.insert(CellKind::Code, 0);
    notebook.cell_mut(0).expect("cell exists").source =
        "import pandas as pd\nprint(pd.__version__)\n".to_owned();
    let mut session = NotebookSession::new(notebook);
    let mut cache = CommonMarkCache::default();
    let collapsed = std::collections::HashSet::new();

    // Two frames: the first lays the widgets out, the second settles the sizes.
    for _ in 0..2 {
        let mut output = ctx.run_ui(input(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                workspace::cell_list(ui, &mut session, &tokens, 13.0, &collapsed, &mut cache);
            });
        });
        output.textures_delta.clear();
    }

    let response = ctx
        .read_response(editor::editor_id(cell))
        .expect("the cell editor was drawn");
    assert!(
        response.rect.width() > 600.0,
        "editor is only {} px wide",
        response.rect.width()
    );
    assert!(
        response.rect.height() >= 13.0,
        "editor is only {} px tall",
        response.rect.height()
    );
}
