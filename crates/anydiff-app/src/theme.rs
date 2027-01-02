use std::path::PathBuf;
use std::sync::Arc;

use crate::text_font::TextFont;
use egui::{FontData, FontDefinitions, FontFamily, FontId, TextStyle, ThemePreference, vec2};

/// Monospace fonts of the system, the first one that exists is used.
const MONOSPACE_FONTS: &[&str] = &[
    "%WINDIR%/Fonts/CascadiaMono.ttf",
    "%WINDIR%/Fonts/consola.ttf",
    "/System/Library/Fonts/SFNSMono.ttf",
    "/System/Library/Fonts/Menlo.ttc",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf",
];

/// Interface fonts of the system, the first one that exists is used.
const INTERFACE_FONTS: &[&str] = &[
    "%WINDIR%/Fonts/segoeui.ttf",
    "/System/Library/Fonts/SFNS.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
];

fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("%WINDIR%") {
        Some(rest) => {
            let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:/Windows".to_string());
            PathBuf::from(format!("{windir}{rest}"))
        }
        None => PathBuf::from(path),
    }
}

fn first_font(candidates: &[&str]) -> Option<Vec<u8>> {
    candidates
        .iter()
        .find_map(|path| std::fs::read(expand(path)).ok())
}

/// Puts a font before the built-in fonts of a family. The built-in fonts stay as fallback.
fn prefer(fonts: &mut FontDefinitions, family: FontFamily, name: &str, data: FontData) {
    fonts.font_data.insert(name.to_string(), Arc::new(data));
    fonts
        .families
        .entry(family)
        .or_default()
        .insert(0, name.to_string());
}

/// Sets the fonts of the system and the icon font. The text of the files has `text_font`, or the
/// font of the system without it, or if its file is gone.
pub fn set_fonts(ctx: &egui::Context, text_font: Option<&TextFont>) {
    let mut fonts = FontDefinitions::default();
    if let Some(bytes) = first_font(MONOSPACE_FONTS) {
        let data = FontData::from_owned(bytes);
        prefer(&mut fonts, FontFamily::Monospace, "system monospace", data);
    }
    if let Some((font, bytes)) = text_font.and_then(|font| Some((font, font.read()?))) {
        let data = FontData::from_blob(Arc::new(bytes), font.index);
        prefer(&mut fonts, FontFamily::Monospace, "text font", data);
    }
    if let Some(bytes) = first_font(INTERFACE_FONTS) {
        let data = FontData::from_owned(bytes);
        prefer(
            &mut fonts,
            FontFamily::Proportional,
            "system interface",
            data,
        );
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

/// Sets the fonts, the style and the zoom of the text.
pub fn setup(ctx: &egui::Context, zoom: f32, text_font: Option<&TextFont>) {
    set_fonts(ctx, text_font);

    // The zoom changes the size of the text, so that the window keeps its size in pixels.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    set_zoom(ctx, zoom);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(8.0, 4.0);
        style.spacing.interact_size.y = 26.0;
        let radius = egui::CornerRadius::same(5);
        let widgets = &mut style.visuals.widgets;
        for state in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
            &mut widgets.noninteractive,
        ] {
            state.corner_radius = radius;
        }
    });
}

/// Smallest and largest zoom of the text.
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.5..=3.0;

/// Sets the size of the text: 1 is the normal size.
pub fn set_zoom(ctx: &egui::Context, zoom: f32) {
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(18.0 * zoom)),
            (TextStyle::Body, FontId::proportional(14.0 * zoom)),
            (TextStyle::Button, FontId::proportional(14.0 * zoom)),
            (TextStyle::Monospace, FontId::monospace(13.0 * zoom)),
            (TextStyle::Small, FontId::proportional(12.0 * zoom)),
        ]
        .into();
    });
}

/// The zoom after a step in or out, in steps of 10 percent.
pub fn zoom_step(zoom: f32, steps: i32) -> f32 {
    let tenths = (zoom * 10.0).round() as i32 + steps;
    (tenths as f32 / 10.0).clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end())
}

/// The next theme of the theme button: system, light, dark.
pub fn next(preference: ThemePreference) -> ThemePreference {
    match preference {
        ThemePreference::System => ThemePreference::Light,
        ThemePreference::Light => ThemePreference::Dark,
        ThemePreference::Dark => ThemePreference::System,
    }
}

pub fn icon(preference: ThemePreference) -> &'static str {
    match preference {
        ThemePreference::System => egui_phosphor::regular::CIRCLE_HALF,
        ThemePreference::Light => egui_phosphor::regular::SUN,
        ThemePreference::Dark => egui_phosphor::regular::MOON,
    }
}

pub fn name(preference: ThemePreference) -> &'static str {
    match preference {
        ThemePreference::System => "Theme: system",
        ThemePreference::Light => "Theme: light",
        ThemePreference::Dark => "Theme: dark",
    }
}
