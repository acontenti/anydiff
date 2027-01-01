//! The window with the preferences of every comparison.

use egui::{Key, Modifiers, RichText, ThemePreference, Ui};

use crate::file_view::Display;
use crate::theme;

/// The preferences that the window shows and changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Values {
    pub theme: ThemePreference,
    /// The size of the text, 1 for the normal one.
    pub zoom: f32,
    pub display: Display,
    pub restore_tabs: bool,
}

/// The settings window, while it is open.
#[derive(Default)]
pub struct SettingsWindow {
    /// The menu of Explorer has the item of anydiff. None until the registry is read.
    #[cfg(windows)]
    in_explorer: Option<bool>,
    #[cfg(windows)]
    error: Option<String>,
}

/// Takes Esc while the window is open. True if it closes the window.
pub fn take_keys(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
}

impl SettingsWindow {
    /// Draws the window and changes the values. Returns true if it is to close.
    pub fn show(&mut self, ctx: &egui::Context, values: &mut Values) -> bool {
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("anydiff settings")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                ui.heading("Settings");
                close = crate::about::close_button(ui);
            });
            // Without a smallest height the area stays lower than its content.
            let height = ctx.content_rect().height() * 0.75;
            egui::ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section(ui, "Appearance");
                    appearance(ui, values);
                    section(ui, "Text");
                    text(ui, &mut values.display);
                    section(ui, "Start");
                    ui.checkbox(
                        &mut values.restore_tabs,
                        "Open the tabs of the last session at start",
                    )
                    .on_hover_text(
                        "When anydiff starts without files to compare, \
                         it opens again the tabs that were open when it was closed",
                    );
                    #[cfg(windows)]
                    {
                        section(ui, "Windows");
                        self.explorer(ui);
                    }
                    ui.add_space(8.0);
                });
        });
        close || modal.should_close()
    }

    /// The option that adds anydiff to the menu of Explorer, and removes it.
    #[cfg(windows)]
    fn explorer(&mut self, ui: &mut Ui) {
        use crate::explorer;
        let on = self.in_explorer.get_or_insert_with(explorer::is_added);
        let label = format!("Show \"{}\" in the menu of Explorer", explorer::ITEM);
        let changed = ui
            .checkbox(on, label)
            .on_hover_text(
                "With two files or folders selected it compares them. \
                 With one it waits for the other one.",
            )
            .changed();
        ui.weak("On Windows 11 it is under \"Show more options\".");
        if changed {
            self.error = None;
            let result = match *on {
                true => explorer::add(),
                false => explorer::remove(),
            };
            if let Err(error) = result {
                self.error = Some(format!("Cannot change the menu of Explorer: {error}"));
                self.in_explorer = None;
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
}

fn section(ui: &mut Ui, name: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(name).strong());
    ui.add_space(2.0);
}

fn appearance(ui: &mut Ui, values: &mut Values) {
    use egui_phosphor::regular as icon;
    egui::Grid::new("anydiff settings appearance")
        .num_columns(2)
        .spacing([24.0, 8.0])
        .show(ui, |ui| {
            ui.label("Theme");
            ui.horizontal(|ui| {
                for (theme, name) in [
                    (ThemePreference::System, "System"),
                    (ThemePreference::Light, "Light"),
                    (ThemePreference::Dark, "Dark"),
                ] {
                    ui.selectable_value(&mut values.theme, theme, name);
                }
            });
            ui.end_row();
            ui.label("Text size");
            ui.horizontal(|ui| {
                let (smaller, larger) = (
                    theme::zoom_step(values.zoom, -1),
                    theme::zoom_step(values.zoom, 1),
                );
                let button = |ui: &mut Ui, on, text: &str, hint: &str| {
                    ui.add_enabled(on, egui::Button::new(text))
                        .on_hover_text(hint)
                        .clicked()
                };
                if button(ui, smaller < values.zoom, icon::MINUS, "Smaller text") {
                    values.zoom = smaller;
                }
                ui.label(format!("{:.0}%", values.zoom * 100.0));
                if button(ui, larger > values.zoom, icon::PLUS, "Larger text") {
                    values.zoom = larger;
                }
                if button(ui, values.zoom != 1.0, "Reset", "Normal size") {
                    values.zoom = 1.0;
                }
            });
            ui.end_row();
        });
}

fn text(ui: &mut Ui, display: &mut Display) {
    ui.checkbox(&mut display.whitespace, "Show spaces and tabs");
    ui.checkbox(&mut display.wrap, "Wrap long lines");
    ui.checkbox(&mut display.sync_scroll, "Scroll the sides together");
    ui.horizontal(|ui| {
        ui.label("Tab width");
        for width in crate::text::TAB_WIDTHS {
            ui.selectable_value(&mut display.tab_width, width, width.to_string());
        }
    });
}
