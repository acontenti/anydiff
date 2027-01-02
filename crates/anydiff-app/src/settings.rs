//! Preferences kept between runs of the window.

use anydiff_core::{DiffOptions, Whitespace};
use egui::ThemePreference;

use crate::file_view::{Collapse, Display, ViewMode};
use crate::text_font::TextFont;

/// Key of the preferences in the storage of eframe.
pub const STORAGE_KEY: &str = "anydiff settings";

/// Width of the panel of files at first, and its limits.
pub const FILES_PANEL_WIDTH: f32 = 280.0;
pub const FILES_PANEL_WIDTHS: std::ops::RangeInclusive<f32> = 160.0..=700.0;

/// Preferences kept between runs: the theme, the comparison options, the view and the zoom of the text.
/// The storage of eframe keeps the size and position of the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub theme: ThemePreference,
    pub options: DiffOptions,
    pub mode: ViewMode,
    pub collapse: Collapse,
    pub zoom: f32,
    /// Whitespace marks, tab width, line wrap and scrolling together of the file views.
    pub display: Display,
    /// Show the panel of files beside a file of a folder comparison, and its width.
    pub files_panel: bool,
    pub files_panel_width: f32,
    /// Show the details of the selected commit in the history.
    pub history_details: bool,
    /// Open the tabs of the last session when the window starts without files.
    pub restore_tabs: bool,
    /// The font of the text of the files. None for that of the system.
    pub text_font: Option<TextFont>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemePreference::System,
            options: DiffOptions::default(),
            mode: ViewMode::SideBySide,
            collapse: Collapse::default(),
            zoom: 1.0,
            display: Display::default(),
            files_panel: true,
            files_panel_width: FILES_PANEL_WIDTH,
            history_details: true,
            restore_tabs: false,
            text_font: None,
        }
    }
}

impl Settings {
    /// One `key=value` line for each preference.
    pub fn to_text(&self) -> String {
        let theme = match self.theme {
            ThemePreference::System => "system",
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
        };
        let whitespace = match self.options.whitespace {
            Whitespace::Exact => "exact",
            Whitespace::Trim => "trim",
            Whitespace::Ignore => "ignore",
        };
        let mode = match self.mode {
            ViewMode::SideBySide => "side-by-side",
            ViewMode::Unified => "unified",
        };
        format!(
            "theme={theme}\nwhitespace={whitespace}\nignore_line_endings={}\nview={mode}\ncollapse_unchanged={}\n\
             collapse_side_by_side={}\nzoom={}\n",
            self.options.ignore_line_endings,
            self.collapse.unified,
            self.collapse.side_by_side,
            self.zoom
        ) + &format!(
            "restore_tabs={}\nshow_whitespace={}\ntab_width={}\nwrap_lines={}\nsync_scroll={}\nmoved_lines={}\n\
             files_panel={}\nfiles_panel_width={}\nhistory_details={}\nignore_case={}\nignore_lines={}\n",
            self.restore_tabs,
            self.display.whitespace,
            self.display.tab_width,
            self.display.wrap,
            self.display.sync_scroll,
            self.display.moved_lines,
            self.files_panel,
            self.files_panel_width,
            self.history_details,
            self.options.ignore_case,
            self.options.ignore_lines.map_or("", |p| p.as_str())
        ) + &format!(
            "text_font={}\n",
            self.text_font
                .as_ref()
                .and_then(TextFont::to_text)
                .unwrap_or_default()
        )
    }

    /// Reads the lines of [`Settings::to_text`]. Unknown keys and values keep the defaults.
    pub fn from_text(text: &str) -> Settings {
        let mut settings = Settings::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            // The pattern is kept as it is, with its spaces.
            if key.trim() == "ignore_lines" {
                settings.options.ignore_lines = (!value.is_empty())
                    .then(|| anydiff_core::LinePattern::new(value).ok())
                    .flatten();
                continue;
            }
            match (key.trim(), value.trim()) {
                ("theme", "system") => settings.theme = ThemePreference::System,
                ("theme", "light") => settings.theme = ThemePreference::Light,
                ("theme", "dark") => settings.theme = ThemePreference::Dark,
                ("whitespace", "exact") => settings.options.whitespace = Whitespace::Exact,
                ("whitespace", "trim") => settings.options.whitespace = Whitespace::Trim,
                ("whitespace", "ignore") => settings.options.whitespace = Whitespace::Ignore,
                ("ignore_line_endings", value) => {
                    if let Ok(value) = value.parse() {
                        settings.options.ignore_line_endings = value;
                    }
                }
                ("view", "side-by-side") => settings.mode = ViewMode::SideBySide,
                ("view", "unified") => settings.mode = ViewMode::Unified,
                ("ignore_case", value) => {
                    if let Ok(value) = value.parse() {
                        settings.options.ignore_case = value;
                    }
                }
                ("collapse_unchanged", value) => {
                    if let Ok(value) = value.parse() {
                        settings.collapse.unified = value;
                    }
                }
                ("collapse_side_by_side", value) => {
                    if let Ok(value) = value.parse() {
                        settings.collapse.side_by_side = value;
                    }
                }
                ("text_font", value) => settings.text_font = TextFont::from_text(value),
                ("restore_tabs", value) => {
                    if let Ok(value) = value.parse() {
                        settings.restore_tabs = value;
                    }
                }
                ("show_whitespace", value) => {
                    if let Ok(value) = value.parse() {
                        settings.display.whitespace = value;
                    }
                }
                ("tab_width", value) => {
                    if let Ok(width) = value.parse::<usize>()
                        && crate::text::TAB_WIDTHS.contains(&width)
                    {
                        settings.display.tab_width = width;
                    }
                }
                ("wrap_lines", value) => {
                    if let Ok(value) = value.parse() {
                        settings.display.wrap = value;
                    }
                }
                ("sync_scroll", value) => {
                    if let Ok(value) = value.parse() {
                        settings.display.sync_scroll = value;
                    }
                }
                ("moved_lines", value) => {
                    if let Ok(value) = value.parse() {
                        settings.display.moved_lines = value;
                    }
                }
                ("files_panel", value) => {
                    if let Ok(value) = value.parse() {
                        settings.files_panel = value;
                    }
                }
                ("history_details", value) => {
                    if let Ok(value) = value.parse() {
                        settings.history_details = value;
                    }
                }
                ("files_panel_width", value) => {
                    if let Ok(width) = value.parse::<f32>()
                        && FILES_PANEL_WIDTHS.contains(&width)
                    {
                        settings.files_panel_width = width;
                    }
                }
                ("zoom", value) => {
                    if let Ok(zoom) = value.parse::<f32>()
                        && crate::theme::ZOOM_RANGE.contains(&zoom)
                    {
                        settings.zoom = zoom;
                    }
                }
                _ => {}
            }
        }
        settings
    }

    /// The preferences in the storage of eframe, or the defaults.
    pub fn load(storage: Option<&dyn eframe::Storage>) -> Settings {
        storage
            .and_then(|s| s.get_string(STORAGE_KEY))
            .map_or_else(Settings::default, |text| Settings::from_text(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let settings = Settings {
            theme: ThemePreference::Light,
            options: DiffOptions {
                whitespace: Whitespace::Trim,
                ignore_line_endings: false,
                ignore_case: true,
                ignore_lines: Some(anydiff_core::LinePattern::new(" ^\\s*// a=b").unwrap()),
            },
            mode: ViewMode::Unified,
            collapse: Collapse {
                side_by_side: true,
                unified: false,
            },
            zoom: 1.25,
            display: Display {
                whitespace: true,
                tab_width: 8,
                wrap: true,
                sync_scroll: false,
                moved_lines: false,
            },
            files_panel: false,
            files_panel_width: 333.5,
            history_details: false,
            restore_tabs: true,
            text_font: TextFont::from_text("2|/fonts/a b=c.ttc|Mono One"),
        };
        assert!(settings.text_font.is_some());
        assert_eq!(Settings::from_text(&settings.to_text()), settings);
    }

    #[test]
    fn unknown_values_keep_the_defaults() {
        let settings = Settings::from_text("theme=blue\nzoom=99\nview=x\nother=1\nnot a line");
        assert_eq!(settings, Settings::default());
    }
}
