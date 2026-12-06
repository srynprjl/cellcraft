//! Application theme: Material 3 roles from `craft_ui::theme::aphrody` turned into egui visuals.
//!
//! [`Tokens`] is the only place colour is chosen. Widgets read it by field, so a cell, a toolbar
//! and a dialog cannot drift to slightly different shades of the same surface.

use craft_ui::theme::aphrody::{Palette, Role};
use craft_ui::theme::WidgetPalette;
use egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Visuals,
};

/// Colours used by CellCraft's own widgets.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    pub dark: bool,
    pub surface: Color32,
    pub surface_lowest: Color32,
    pub surface_low: Color32,
    pub surface_high: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub accent_container: Color32,
    pub on_accent_container: Color32,
    pub error: Color32,
    pub on_error: Color32,
    pub error_container: Color32,
    pub on_error_container: Color32,
    pub ok: Color32,
    /// Background of editor and output blocks.
    pub code_bg: Color32,
    pub selected: Color32,
}

impl Tokens {
    pub fn new(dark: bool) -> Self {
        let palette = Palette::get(dark, false);
        let color = |role| palette.color(role);
        Self {
            dark,
            surface: color(Role::Surface),
            surface_lowest: color(Role::SurfaceContainerLowest),
            surface_low: color(Role::SurfaceContainerLow),
            surface_high: color(Role::SurfaceContainerHigh),
            outline: color(Role::Outline),
            outline_variant: color(Role::OutlineVariant),
            text: color(Role::OnSurface),
            text_dim: color(Role::OnSurfaceVariant),
            accent: color(Role::Primary),
            on_accent: color(Role::OnPrimary),
            accent_container: color(Role::PrimaryContainer),
            on_accent_container: color(Role::OnPrimaryContainer),
            error: color(Role::Error),
            on_error: color(Role::OnError),
            error_container: color(Role::ErrorContainer),
            on_error_container: color(Role::OnErrorContainer),
            ok: color(Role::Tertiary),
            code_bg: color(Role::SurfaceContainerHighest),
            selected: color(Role::SecondaryContainer),
        }
    }

    fn visuals(&self) -> Visuals {
        let mut visuals = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        visuals.panel_fill = self.surface;
        visuals.window_fill = self.surface_low;
        visuals.extreme_bg_color = self.code_bg;
        visuals.faint_bg_color = self.surface_low;
        visuals.code_bg_color = self.code_bg;
        visuals.override_text_color = Some(self.text);
        visuals.hyperlink_color = self.accent;
        visuals.error_fg_color = self.error;
        visuals.warn_fg_color = self.ok;
        visuals.selection.bg_fill = self.selected;
        visuals.selection.stroke = Stroke::new(1.0, self.accent);
        visuals.window_stroke = Stroke::new(1.0, self.outline_variant);
        visuals.window_corner_radius = CornerRadius::same(10);
        visuals.menu_corner_radius = CornerRadius::same(8);

        let palette = WidgetPalette {
            noninteractive: Color32::TRANSPARENT,
            inactive: self.surface_low,
            hovered: self.surface_high,
            active: self.surface_high,
            open: self.surface_high,
        };
        palette.apply_to(
            &mut visuals.widgets,
            CornerRadius::same(6),
            Stroke::new(1.0, self.text),
        );
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.outline_variant);
        visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        visuals
    }
}

/// Install the visual style for the given light/dark decision and return its tokens.
pub fn install(ctx: &Context, dark: bool) -> Tokens {
    for (theme, dark_mode) in [(egui::Theme::Dark, true), (egui::Theme::Light, false)] {
        let tokens = Tokens::new(dark_mode);
        let mut style = (*ctx.style_of(theme)).clone();
        style.visuals = tokens.visuals();
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(20.0)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Small, FontId::proportional(11.5)),
            (
                TextStyle::Monospace,
                FontId::new(13.0, FontFamily::Monospace),
            ),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.interact_size = egui::vec2(26.0, 24.0);
        style.spacing.menu_margin = Margin::same(6);
        ctx.set_style_of(theme, style);
    }
    ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    Tokens::new(dark)
}
