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

fn frame(
    ctx: &egui::Context,
    session: &mut NotebookSession,
    tokens: &cellcraft::ui::theme::Tokens,
    cache: &mut CommonMarkCache,
    events: Vec<egui::Event>,
) {
    let mut input = input();
    input.events = events;
    let mut output = ctx.run_ui(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            workspace::cell_list(
                ui,
                session,
                tokens,
                13.0,
                &std::collections::HashSet::new(),
                cache,
            );
        });
    });
    output.textures_delta.clear();
}

#[test]
fn clicking_a_code_cell_edits_it() {
    use cellcraft::core::session::EditMode;

    let ctx = egui::Context::default();
    let tokens = theme::install(&ctx, true);
    let mut notebook = Notebook::new(1);
    notebook.cells_mut().clear();
    let cell = notebook.insert(CellKind::Code, 0);
    notebook.cell_mut(0).expect("cell").source = "print(1)".to_owned();
    let mut session = NotebookSession::new(notebook);
    let mut cache = CommonMarkCache::default();

    frame(&ctx, &mut session, &tokens, &mut cache, Vec::new());
    frame(&ctx, &mut session, &tokens, &mut cache, Vec::new());
    let rect = ctx
        .read_response(editor::editor_id(cell))
        .expect("the editor was drawn")
        .rect;
    let pos = rect.center();
    frame(
        &ctx,
        &mut session,
        &tokens,
        &mut cache,
        vec![egui::Event::PointerMoved(pos)],
    );
    frame(
        &ctx,
        &mut session,
        &tokens,
        &mut cache,
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
        ],
    );
    frame(
        &ctx,
        &mut session,
        &tokens,
        &mut cache,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }],
    );
    assert_eq!(session.mode, EditMode::Edit, "clicking the source enters edit mode");
    assert_eq!(session.active, Some(cell));

    frame(
        &ctx,
        &mut session,
        &tokens,
        &mut cache,
        vec![egui::Event::Text("x".to_owned())],
    );
    let source = session
        .notebook
        .cell_by_id(cell)
        .expect("cell")
        .source
        .clone();
    assert!(source.contains('x'), "typed text reached the cell: {source:?}");
}
