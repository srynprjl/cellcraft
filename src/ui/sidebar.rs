//! Sidebar: notebook file browser, kernel list and the kernel installer.

use std::path::PathBuf;

use egui::{RichText, ScrollArea, Ui};

use crate::core::session::NotebookSession;
use crate::extensions::Action;
use crate::kernel::KernelSpec;

use super::theme::Tokens;
use super::icons;

/// A directory listing refreshed on demand, never on every frame.
pub struct Browser {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub error: Option<String>,
}

pub struct Entry {
    pub path: PathBuf,
    pub is_dir: bool,
}

impl Browser {
    pub fn new(dir: PathBuf) -> Self {
        let mut browser = Self {
            dir,
            entries: Vec::new(),
            error: None,
        };
        browser.refresh();
        browser
    }

    pub fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;
        match std::fs::read_dir(&self.dir) {
            Ok(read) => {
                for entry in read.flatten() {
                    let path = entry.path();
                    let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
                    let is_notebook = path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .map(|ext| ext.eq_ignore_ascii_case("ipynb"))
                        .unwrap_or(false);
                    if is_dir {
                        // Skip hidden directories such as `.git` and the virtualenv.
                        if path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| !name.starts_with('.'))
                        {
                            self.entries.push(Entry { path, is_dir });
                        }
                    } else if is_notebook {
                        self.entries.push(Entry { path, is_dir });
                    }
                }
                self.entries.sort_by(|a, b| {
                    b.is_dir
                        .cmp(&a.is_dir)
                        .then_with(|| a.path.file_name().cmp(&b.path.file_name()))
                });
                self.entries.truncate(500);
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub fn up(&mut self) {
        if let Some(parent) = self.dir.parent() {
            self.dir = parent.to_path_buf();
            self.refresh();
        }
    }
}

/// Draw the sidebar and return the actions it produced.
pub fn sidebar(
    ui: &mut Ui,
    tokens: &Tokens,
    browser: &mut Browser,
    session: &mut NotebookSession,
    specs: &[KernelSpec],
    discovery_notes: &[String],
    install_status: Option<&str>,
) -> Vec<Action> {
    let mut actions = Vec::new();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("EXPLORER")
                .size(10.5)
                .strong()
                .color(tokens.text_dim),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::button(ui, "restart", "Refresh file list", tokens, false, false).clicked() {
                browser.refresh();
            }
            if icons::button(ui, "folder", "Parent folder", tokens, false, false).clicked() {
                browser.up();
            }
        });
    });

    ui.label(
        RichText::new(
            browser
                .dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| browser.dir.display().to_string()),
        )
        .size(11.5)
        .color(tokens.text_dim),
    );

    ScrollArea::vertical()
        .max_height(ui.available_height() * 0.5)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if let Some(error) = &browser.error {
                ui.label(RichText::new(error).size(11.0).color(tokens.error));
            }
            for entry in &browser.entries {
                let name = entry
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let icon = if entry.is_dir { "folder" } else { "file" };
                // The row itself has to be the clickable widget: the response of a layout scope
                // only senses hover, so nothing inside it would ever report a click.
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 22.0),
                    egui::Sense::click(),
                );
                if response.hovered() {
                    ui.painter()
                        .rect_filled(rect, egui::CornerRadius::same(4), tokens.surface_high);
                }
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink2(egui::vec2(6.0, 0.0)))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                icons::inline(&mut row, icon, 13.0, tokens.text_dim);
                row.label(RichText::new(name).size(12.0).color(tokens.text));
                if response.clicked() {
                    if entry.is_dir {
                        browser.dir = entry.path.clone();
                        browser.refresh();
                        break;
                    }
                    actions.push(Action::OpenPath(entry.path.clone()));
                }
            }
            if browser.entries.is_empty() && browser.error.is_none() {
                ui.label(
                    RichText::new("No notebooks here")
                        .size(11.0)
                        .color(tokens.text_dim),
                );
            }
        });

    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        RichText::new("KERNELS")
            .size(10.5)
            .strong()
            .color(tokens.text_dim),
    );

    ScrollArea::vertical()
        .id_salt("kernel-list")
        .max_height(ui.available_height() * 0.4)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for spec in specs {
                let selected = session.spec_name.as_deref() == Some(spec.name.as_str());
                let label = ui
                    .selectable_label(
                        selected,
                        RichText::new(&spec.display_name).size(12.0),
                    )
                    .on_hover_text(format!(
                        "{} · {}{}",
                        spec.name,
                        spec.language,
                        if spec.managed { " · managed by CellCraft" } else { "" }
                    ));
                if label.clicked() && !selected {
                    session.spec_name = Some(spec.name.clone());
                    session
                        .notebook
                        .set_kernelspec(&spec.name, &spec.display_name, &spec.language);
                    session.notebook.mark_dirty();
                }
            }
            if specs.is_empty() {
                for note in discovery_notes {
                    ui.label(RichText::new(note).size(11.0).color(tokens.text_dim));
                }
            }
        });

    // Once a Python kernel is discoverable there is nothing to install, so the button goes away
    // rather than sitting there as a no-op.
    let has_python_kernel = specs.iter().any(|spec| spec.matches_language("python"));
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        ui.add_space(6.0);
        if !has_python_kernel
            && ui
                .add(
                    egui::Button::new(
                        RichText::new("Install Python kernel").size(12.0),
                    )
                    .fill(tokens.accent_container),
                )
                .on_hover_text(
                    "Creates a private virtualenv with ipykernel in CellCraft's data folder",
                )
                .clicked()
        {
            actions.push(Action::InstallKernel);
        }
        if ui
            .add(
                egui::Button::new(RichText::new("Install packages…").size(12.0)).frame(false),
            )
            .on_hover_text("pip install into CellCraft's virtualenv")
            .clicked()
        {
            actions.push(Action::InstallPackages);
        }
        if let Some(status) = install_status {
            ui.label(RichText::new(status).size(10.5).color(tokens.text_dim));
        }
    });

    actions
}

