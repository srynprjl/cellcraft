//! Embedded SVG icon catalog and the icon-button helper built on `craft_ui::buttons::IconButton`.

use std::sync::OnceLock;

use craft_ui::buttons::{ButtonVisuals, IconButton, IconButtonStyle};
use craft_ui::icons::{SvgIconSet, SvgStyle};
use egui::{Color32, CornerRadius, Rect, Stroke, Ui, Vec2};

use super::theme::Tokens;

/// Every icon CellCraft embeds, compiled into the binary.
const ICON_FILES: &[(&str, &[u8])] = &[
    ("chevron-down", include_bytes!("../../assets/icons/chevron-down.svg")),
    ("chevron-up", include_bytes!("../../assets/icons/chevron-up.svg")),
    ("close", include_bytes!("../../assets/icons/close.svg")),
    ("code", include_bytes!("../../assets/icons/code.svg")),
    ("dots", include_bytes!("../../assets/icons/dots.svg")),
    ("file", include_bytes!("../../assets/icons/file.svg")),
    ("folder", include_bytes!("../../assets/icons/folder.svg")),
    ("markdown", include_bytes!("../../assets/icons/markdown.svg")),
    ("moon", include_bytes!("../../assets/icons/moon.svg")),
    ("play", include_bytes!("../../assets/icons/play.svg")),
    ("plus", include_bytes!("../../assets/icons/plus.svg")),
    ("restart", include_bytes!("../../assets/icons/restart.svg")),
    ("save", include_bytes!("../../assets/icons/save.svg")),
    ("sidebar", include_bytes!("../../assets/icons/sidebar.svg")),
    ("stop", include_bytes!("../../assets/icons/stop.svg")),
    ("sun", include_bytes!("../../assets/icons/sun.svg")),
    ("trash", include_bytes!("../../assets/icons/trash.svg")),
];

static CATALOG: OnceLock<SvgIconSet> = OnceLock::new();

fn catalog() -> &'static SvgIconSet {
    CATALOG.get_or_init(|| {
        SvgIconSet::new(
            ICON_FILES,
            SvgStyle {
                // Tinted at draw time by `Image::tint`.
                current_color: "white",
                stroke_width: None,
            },
            "bytes://cellcraft/icons/",
            "file",
        )
    })
}

/// Paint one icon centred in `rect` with `tint`.
pub fn paint(ui: &Ui, name: &str, rect: Rect, tint: Color32) {
    egui::Image::new(catalog().source(name))
        .tint(tint)
        .paint_at(ui, rect);
}

fn button_style(tokens: &Tokens, emphasized: bool) -> IconButtonStyle {
    let icon = if emphasized {
        tokens.accent
    } else {
        tokens.text_dim
    };
    let visuals = |fill: Color32, stroke: Stroke, icon: Color32| ButtonVisuals {
        fill,
        stroke,
        icon,
    };
    IconButtonStyle {
        normal: visuals(Color32::TRANSPARENT, Stroke::NONE, icon),
        hovered: visuals(tokens.surface_high, Stroke::NONE, tokens.text),
        pressed: Some(visuals(tokens.surface_high, Stroke::NONE, tokens.accent)),
        selected: visuals(
            tokens.accent_container,
            Stroke::NONE,
            tokens.on_accent_container,
        ),
        corner_radius: CornerRadius::same(6),
        focus_stroke: Stroke::new(1.0, tokens.accent),
    }
}

/// A 24×24 icon button. `selected` renders the accent container treatment.
pub fn button(
    ui: &mut Ui,
    name: &str,
    tooltip: &str,
    tokens: &Tokens,
    selected: bool,
    emphasized: bool,
) -> egui::Response {
    let style = button_style(tokens, emphasized);
    let response = IconButton::new(tooltip, Vec2::new(28.0, 26.0), &style)
        .selected(selected)
        .show(ui, |ui, rect, tint| {
            paint(
                ui,
                name,
                Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
                tint,
            );
        });
    if tooltip.is_empty() {
        response
    } else {
        response.on_hover_text(tooltip)
    }
}

/// A small inline icon for lists and labels.
pub fn inline(ui: &mut Ui, name: &str, size: f32, tint: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    paint(ui, name, rect, tint);
}
