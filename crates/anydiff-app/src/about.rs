use egui::{Key, Modifiers, RichText};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const COPYRIGHT: &str = "Copyright (c) 2026 Alessandro Contenti";
const DESCRIPTION: &str = "Compare and merge files and folders, on disk and in Git.";
const LICENSE: &str = include_str!("../../../LICENSE");
const THIRD_PARTY_LICENSES: &str = include_str!("../../../assets/third-party-licenses.txt");

/// The repository address without `https://`, for a link.
pub fn repository_name() -> &'static str {
    REPOSITORY.trim_start_matches("https://")
}

/// Opens the repository in the browser.
pub fn open_repository() {
    // Without a browser the link does nothing.
    let _ = opener::open_browser(REPOSITORY);
}

/// A link to the repository.
pub fn repository_link(ui: &mut egui::Ui) {
    if ui
        .link(repository_name())
        .on_hover_text("Open the repository in the browser")
        .clicked()
    {
        open_repository();
    }
}

/// One line with the version, the repository and a link to the About window.
/// Returns true if the link to the About window is clicked.
pub fn footer(ui: &mut egui::Ui) -> bool {
    ui.horizontal(|ui| {
        ui.weak(format!("anydiff {VERSION}"));
        ui.weak("\u{b7}");
        repository_link(ui);
        ui.weak("\u{b7}");
        ui.link("About anydiff").clicked()
    })
    .inner
}

/// The About window: the name, version, copyright and links, or the texts of the licenses.
#[derive(Default)]
pub struct About {
    licenses: bool,
    /// The lines of the licenses, made when they are first shown.
    lines: Vec<&'static str>,
}

impl About {
    /// Takes Esc while the window is open. True if it closes the window.
    /// On the licenses Esc goes back to the first page.
    pub fn take_keys(&mut self, ctx: &egui::Context) -> bool {
        if !ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            return false;
        }
        if self.licenses {
            self.licenses = false;
            return false;
        }
        true
    }

    /// Draws the window. Returns true if it is to close.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        use egui_phosphor::regular as icon;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("anydiff about")).show(ctx, |ui| {
            if self.licenses {
                ui.set_width(620.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(icon::ARROW_LEFT).frame(false))
                        .on_hover_text("Back (Esc)")
                        .clicked()
                    {
                        self.licenses = false;
                    }
                    ui.heading("Licenses");
                    close = close_button(ui);
                });
                ui.add_space(6.0);
                self.license_text(ui);
                return;
            }
            ui.set_width(360.0);
            ui.horizontal(|ui| close = close_button(ui));
            ui.vertical_centered(|ui| {
                if let Some(logo) = crate::window::logo(ui.ctx()) {
                    ui.add(egui::Image::new(&logo).fit_to_exact_size(egui::vec2(64.0, 64.0)));
                }
                ui.add_space(4.0);
                ui.heading(RichText::new("anydiff").strong());
                ui.weak(format!("Version {VERSION}"));
                ui.add_space(12.0);
                ui.label(DESCRIPTION);
                ui.add_space(12.0);
                ui.label(COPYRIGHT);
                ui.label("Released under the MIT License");
                ui.add_space(12.0);
                repository_link(ui);
                ui.add_space(8.0);
                if ui
                    .button("Licenses")
                    .on_hover_text("The license of anydiff and of the crates it uses")
                    .clicked()
                {
                    self.licenses = true;
                }
                ui.add_space(8.0);
            });
        });
        close || modal.should_close()
    }

    /// The license of anydiff, then those of the crates it uses, one row per line.
    fn license_text(&mut self, ui: &mut egui::Ui) {
        if self.lines.is_empty() {
            self.lines = LICENSE
                .lines()
                .chain(["", ""])
                .chain(THIRD_PARTY_LICENSES.lines())
                .collect();
        }
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let height = ui.fonts_mut(|f| f.row_height(&font));
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::both()
            .max_height(ui.ctx().content_rect().height() * 0.7)
            .auto_shrink([false, true])
            .show_rows(ui, height, self.lines.len(), |ui, rows| {
                for line in &self.lines[rows] {
                    ui.add(egui::Label::new(RichText::new(*line).font(font.clone())).extend());
                }
            });
    }
}

/// The X at the right of the header of the window. Returns true when clicked.
fn close_button(ui: &mut egui::Ui) -> bool {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add(egui::Button::new(egui_phosphor::regular::X).frame(false))
            .on_hover_text("Close (Esc)")
            .clicked()
    })
    .inner
}
