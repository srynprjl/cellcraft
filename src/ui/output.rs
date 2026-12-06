//! Rendering captured kernel outputs.
//!
//! Mime bundles are shown in the way JupyterLab shows them: images as images, `text/markdown`
//! rendered, `text/plain` and JSON in a monospace block. Rich HTML has no renderer here, so it
//! falls back to `text/plain` and says so rather than silently rendering nothing.

use std::hash::{Hash, Hasher};

use base64::Engine;
use egui::{Frame, Margin, RichText, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::core::cell::{Cell, MimeBundle, Output};
use crate::utils::strip_ansi;

use super::theme::Tokens;

/// Render every output of `cell` in order.
pub fn outputs(ui: &mut Ui, cell: &Cell, tokens: &Tokens, cache: &mut CommonMarkCache) {
    for output in &cell.outputs {
        output_view(ui, output, tokens, cache);
    }
}

fn output_view(ui: &mut Ui, output: &Output, tokens: &Tokens, cache: &mut CommonMarkCache) {
    match output {
        Output::Stream { name, text } => {
            let color = if name == "stderr" {
                tokens.error
            } else {
                tokens.text
            };
            block(ui, tokens.surface_lowest, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(strip_ansi(text.trim_end_matches('\n')))
                            .monospace()
                            .size(12.5)
                            .color(color),
                    )
                    .selectable(true)
                    .wrap(),
                );
            });
        }
        Output::Error { .. } => {
            block(ui, tokens.error_container, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(strip_ansi(&output.traceback_text()))
                            .monospace()
                            .size(12.5)
                            .color(tokens.on_error_container),
                    )
                    .selectable(true)
                    .wrap(),
                );
            });
        }
        Output::DisplayData { data, .. } | Output::ExecuteResult { data, .. } => {
            bundle(ui, data, tokens, cache);
        }
        Output::Unknown(value) => {
            block(ui, tokens.surface_lowest, |ui| {
                ui.label(
                    RichText::new(format!(
                        "Unsupported output ({}) kept for saving",
                        value
                            .get("output_type")
                            .and_then(|kind| kind.as_str())
                            .unwrap_or("unknown")
                    ))
                    .size(11.5)
                    .color(tokens.text_dim),
                );
            });
        }
    }
}

fn block(ui: &mut Ui, fill: egui::Color32, content: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(fill)
        .corner_radius(4)
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

fn bundle(ui: &mut Ui, data: &MimeBundle, tokens: &Tokens, cache: &mut CommonMarkCache) {
    if let Some(png) = data.get("image/png").and_then(text) {
        image(ui, &png, "png", tokens);
        return;
    }
    if let Some(jpeg) = data
        .get("image/jpeg")
        .or_else(|| data.get("image/jpg"))
        .and_then(text)
    {
        image(ui, &jpeg, "jpg", tokens);
        return;
    }
    if let Some(markdown) = data.get("text/markdown").and_then(text) {
        CommonMarkViewer::new()
            .max_image_width(Some(ui.available_width() as usize))
            .show(ui, cache, &markdown);
        return;
    }
    if let Some(json) = data.get("application/json") {
        let pretty = serde_json::to_string_pretty(json).unwrap_or_else(|_| json.to_string());
        block(ui, tokens.surface_lowest, |ui| {
            ui.add(mono(&pretty, tokens.text));
        });
        return;
    }
    if let Some(plain) = data.get("text/plain").and_then(text) {
        block(ui, tokens.surface_lowest, |ui| {
            if data.contains_key("text/html") {
                ui.label(
                    RichText::new("Rich HTML output shown as text")
                        .size(11.0)
                        .color(tokens.text_dim),
                );
            }
            ui.add(mono(&plain, tokens.text));
        });
        return;
    }
    let mut kinds: Vec<&str> = data.keys().map(String::as_str).collect();
    kinds.sort_unstable();
    block(ui, tokens.surface_lowest, |ui| {
        ui.label(
            RichText::new(format!(
                "No preview for {}",
                if kinds.is_empty() {
                    "an empty output".to_owned()
                } else {
                    kinds.join(", ")
                }
            ))
            .size(11.5)
            .color(tokens.text_dim),
        );
    });
}

fn mono(text: &str, color: egui::Color32) -> egui::Label {
    egui::Label::new(RichText::new(strip_ansi(text)).monospace().size(12.5).color(color))
        .selectable(true)
        .wrap()
}

fn text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Array(lines) => Some(
            lines
                .iter()
                .filter_map(|line| line.as_str())
                .collect::<Vec<_>>()
                .join(""),
        ),
        _ => None,
    }
}

fn image(ui: &mut Ui, encoded: &str, extension: &str, tokens: &Tokens) {
    let compact: String = encoded.chars().filter(|ch| !ch.is_whitespace()).collect();
    let decoded = base64::engine::general_purpose::STANDARD.decode(&compact);
    match decoded {
        Ok(bytes) => {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            compact.hash(&mut hasher);
            let uri = format!("bytes://cellcraft/output/{:016x}.{extension}", hasher.finish());
            ui.add(
                egui::Image::from_bytes(uri, bytes)
                    .max_width(ui.available_width())
                    .max_height(640.0),
            );
        }
        Err(error) => {
            block(ui, tokens.error_container, |ui| {
                ui.label(
                    RichText::new(format!("Could not decode the embedded image: {error}"))
                        .size(11.5)
                        .color(tokens.on_error_container),
                );
            });
        }
    }
}
