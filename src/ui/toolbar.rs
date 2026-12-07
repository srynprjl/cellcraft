//! The toolbar above the notebook: run controls, kernel picker and state pill.

use egui::{Align, Frame, Layout, Margin, RichText, Ui};

use crate::core::session::{KernelState, NotebookSession};
use crate::extensions::Action;
use crate::kernel::KernelSpec;

use super::theme::Tokens;
use super::icons;

pub fn toolbar(
    ui: &mut Ui,
    tokens: &Tokens,
    session: &mut NotebookSession,
    specs: &[KernelSpec],
    sidebar_visible: bool,
) -> Vec<Action> {
    let mut actions = Vec::new();
    ui.horizontal(|ui| {
        if icons::button(
            ui,
            "sidebar",
            "Toggle sidebar (Ctrl+B)",
            tokens,
            sidebar_visible,
            false,
        )
        .clicked()
        {
            actions.push(Action::ToggleSidebar);
        }
        if icons::button(ui, "save", "Save notebook (Ctrl+S)", tokens, false, false).clicked() {
            actions.push(Action::Save);
        }
        ui.separator();
        if icons::button(
            ui,
            "play",
            "Run cell and select below (Shift+Enter)",
            tokens,
            false,
            true,
        )
        .clicked()
        {
            actions.push(Action::RunCellAndAdvance);
        }
        if icons::button(ui, "dots", "Run all cells", tokens, false, false).clicked() {
            actions.push(Action::RunAll);
        }
        ui.separator();
        // Colab puts the two cell buttons in the toolbar as well as between the cells.
        if ui
            .add(egui::Button::new(RichText::new("+ Code").size(12.0)).small())
            .on_hover_text("Insert a code cell below (B)")
            .clicked()
        {
            actions.push(Action::InsertBelow);
        }
        if ui
            .add(egui::Button::new(RichText::new("+ Text").size(12.0)).small())
            .on_hover_text("Insert a text cell below")
            .clicked()
        {
            actions.push(Action::InsertTextBelow);
        }
        ui.separator();
        if icons::button(ui, "stop", "Interrupt kernel", tokens, false, false).clicked() {
            actions.push(Action::InterruptKernel);
        }
        if icons::button(ui, "restart", "Restart kernel", tokens, false, false).clicked() {
            actions.push(Action::RestartKernel);
        }
        ui.separator();

        let selected_name = session.spec_name.clone();
        let selected_label = selected_name
            .as_deref()
            .and_then(|name| specs.iter().find(|spec| spec.name == name))
            .map(|spec| spec.display_name.clone())
            .unwrap_or_else(|| "Select kernel".to_owned());
        egui::ComboBox::from_id_salt("kernel-picker")
            .selected_text(RichText::new(selected_label).size(12.0))
            .width(200.0)
            .show_ui(ui, |ui| {
                if specs.is_empty() {
                    ui.label(RichText::new("No kernels found").size(12.0));
                }
                for spec in specs {
                    let selected = selected_name.as_deref() == Some(spec.name.as_str());
                    if ui
                        .selectable_label(selected, RichText::new(&spec.display_name).size(12.0))
                        .clicked()
                        && !selected
                    {
                        session.spec_name = Some(spec.name.clone());
                        session.notebook.set_kernelspec(
                            &spec.name,
                            &spec.display_name,
                            &spec.language,
                        );
                        session.notebook.mark_dirty();
                        actions.push(Action::RestartKernel);
                    }
                }
            });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            state_pill(ui, tokens, &session.kernel_state);
            if let Some(path) = session.notebook.path() {
                ui.label(
                    RichText::new(
                        path.parent()
                            .map(|parent| parent.display().to_string())
                            .unwrap_or_default(),
                    )
                    .size(11.0)
                    .color(tokens.text_dim),
                );
            }
        });
    });
    actions
}

fn state_pill(ui: &mut Ui, tokens: &Tokens, state: &KernelState) {
    let (label, fill, text) = match state {
        KernelState::NotStarted => ("No kernel", tokens.surface_high, tokens.text_dim),
        KernelState::Starting => ("Starting…", tokens.accent_container, tokens.on_accent_container),
        KernelState::Idle => ("Idle", tokens.surface_high, tokens.text),
        KernelState::Busy => ("Busy", tokens.accent, tokens.on_accent),
        KernelState::Dead(_) => ("Kernel dead", tokens.error_container, tokens.on_error_container),
    };
    Frame::new()
        .fill(fill)
        .corner_radius(10)
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(11.0).color(text));
        })
        .response
        .on_hover_text(match state {
            KernelState::Dead(detail) => detail.clone(),
            KernelState::Busy => "The kernel is executing".to_owned(),
            KernelState::Starting => "Waiting for the kernel to answer".to_owned(),
            _ => format!("Kernel state: {}", state.label()),
        });
}
