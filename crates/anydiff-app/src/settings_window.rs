//! The window with the preferences of every comparison.

use std::sync::mpsc::{Receiver, channel};

use egui::{Key, Modifiers, RichText, ThemePreference, Ui};

use crate::file_view::Display;
use crate::text_font::{self, TextFont};
use crate::theme;

/// The preferences that the window shows and changes.
#[derive(Debug, Clone, PartialEq)]
pub struct Values {
    pub theme: ThemePreference,
    /// The size of the text, 1 for the normal one.
    pub zoom: f32,
    pub display: Display,
    pub restore_tabs: bool,
    pub text_font: Option<TextFont>,
}

/// The settings window, while it is open.
#[derive(Default)]
pub struct SettingsWindow {
    /// The fonts of the system, once the thread that lists them ends.
    fonts: Option<Vec<TextFont>>,
    fonts_job: Option<Receiver<Vec<TextFont>>>,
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
                    self.font(ui, &mut values.text_font);
                    text(ui, &mut values.display);
                    section(ui, "Startup");
                    ui.checkbox(&mut values.restore_tabs, "Reopen tabs on startup")
                        .on_hover_text("Applies when anydiff starts without arguments");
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

    /// The choice of the font of the text of the files.
    fn font(&mut self, ui: &mut Ui, font: &mut Option<TextFont>) {
        if self.fonts.is_none() {
            let ctx = ui.ctx().clone();
            let job = self.fonts_job.get_or_insert_with(|| {
                let (sender, receiver) = channel();
                std::thread::spawn(move || {
                    let _ = sender.send(text_font::list());
                    ctx.request_repaint();
                });
                receiver
            });
            self.fonts = job.try_recv().ok();
        }
        const DEFAULT: &str = "Default";
        let name = font.as_ref().map_or(DEFAULT, |font| font.name.as_str());
        let name = name.to_string();
        ui.horizontal(|ui| {
            ui.label("Font");
            if self.fonts.is_none() {
                ui.disable();
            }
            let list = egui::ComboBox::from_id_salt("anydiff text font")
                .width(240.0)
                .selected_text(&name)
                .show_ui(ui, |ui| {
                    ui.selectable_value(font, None, DEFAULT);
                    for listed in self.fonts.iter().flatten() {
                        ui.selectable_value(font, Some(listed.clone()), &listed.name);
                    }
                });
            let label = format!("Font: {name}");
            let loaded = self.fonts.is_some();
            list.response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, loaded, &label));
        });
    }

    /// The option that adds anydiff to the menu of Explorer, and removes it.
    #[cfg(windows)]
    fn explorer(&mut self, ui: &mut Ui) {
        use crate::explorer;
        let on = self.in_explorer.get_or_insert_with(explorer::is_added);
        let label = format!("Add \"{}\" to the Explorer context menu", explorer::ITEM);
        let changed = ui
            .checkbox(on, label)
            .on_hover_text("Select two files or folders to compare them")
            .changed();
        ui.weak("Windows 11: under \"Show more options\"");
        if changed {
            self.error = None;
            let result = match *on {
                true => explorer::add(),
                false => explorer::remove(),
            };
            if let Err(error) = result {
                self.error = Some(format!("Cannot change the Explorer context menu: {error}"));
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
                if button(ui, smaller < values.zoom, icon::MINUS, "Decrease") {
                    values.zoom = smaller;
                }
                ui.label(format!("{:.0}%", values.zoom * 100.0));
                if button(ui, larger > values.zoom, icon::PLUS, "Increase") {
                    values.zoom = larger;
                }
                if button(ui, values.zoom != 1.0, "Reset", "Reset to 100%") {
                    values.zoom = 1.0;
                }
            });
            ui.end_row();
        });
}

fn text(ui: &mut Ui, display: &mut Display) {
    ui.checkbox(&mut display.whitespace, "Show whitespace");
    ui.checkbox(&mut display.wrap, "Wrap lines");
    ui.checkbox(&mut display.sync_scroll, "Synchronize scrolling");
    ui.checkbox(&mut display.moved_lines, "Detect moved lines");
    ui.horizontal(|ui| {
        ui.label("Tab width");
        for width in crate::text::TAB_WIDTHS {
            ui.selectable_value(&mut display.tab_width, width, width.to_string());
        }
    });
}
