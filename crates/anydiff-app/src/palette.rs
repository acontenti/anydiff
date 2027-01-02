//! The command palette (Ctrl+Shift+P) and the sheet of keyboard shortcuts (F1).

use egui::{Key, Modifiers, RichText};

use crate::commands::{Command, Context, TEXT_KEYS};

/// The command palette: a field that finds commands by name, and the list of them.
#[derive(Default)]
pub struct Palette {
    query: String,
    /// The command that Enter runs, as an index into the commands found.
    selected: usize,
    /// Give the keyboard to the field in the next frame.
    focus: bool,
    /// Scroll to the selected command once, after the selection moved.
    reveal: bool,
}

/// What the palette asks for after a frame.
pub enum Outcome {
    Stay,
    Close,
    Run(Command),
}

impl Palette {
    pub fn new() -> Palette {
        Palette {
            focus: true,
            ..Palette::default()
        }
    }

    /// The commands that the text of the field finds and that can run now.
    fn found(&self, context: &Context) -> Vec<Command> {
        Command::ALL
            .into_iter()
            .filter(|c| *c != Command::Palette && c.available(context) && c.matches(&self.query))
            .collect()
    }

    /// Takes the keys of the palette before the rest of the window sees them:
    /// Up and Down choose a command, Enter runs it and Esc closes the palette.
    pub fn take_keys(&mut self, ctx: &egui::Context, context: &Context) -> Outcome {
        let found = self.found(context);
        let (up, down, enter, escape) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if escape {
            return Outcome::Close;
        }
        self.reveal |= up || down;
        if down {
            self.selected = (self.selected + 1).min(found.len().saturating_sub(1));
        }
        if up {
            self.selected = self.selected.saturating_sub(1);
        }
        match found.get(self.selected) {
            Some(command) if enter => Outcome::Run(*command),
            _ => Outcome::Stay,
        }
    }

    /// Draws the palette. A click on a command runs it, and a click outside closes the palette.
    pub fn show(&mut self, ctx: &egui::Context, context: &Context) -> Outcome {
        let mut outcome = Outcome::Stay;
        let modal = egui::Modal::new(egui::Id::unique("anydiff command palette")).show(ctx, |ui| {
            ui.set_width(480.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .id_salt("anydiff command query")
                    .hint_text("Search commands")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus) {
                edit.request_focus();
            }
            if edit.changed() {
                self.selected = 0;
                self.reveal = true;
            }
            let reveal = std::mem::take(&mut self.reveal);
            ui.add_space(4.0);
            let found = self.found(context);
            if found.is_empty() {
                ui.weak("No matching commands");
            }
            self.selected = self.selected.min(found.len().saturating_sub(1));
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    for (i, command) in found.iter().enumerate() {
                        let selected = i == self.selected;
                        let response = ui
                            .horizontal(|ui| {
                                let row = ui.selectable_label(selected, command.name());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if let Some(keys) = command.keys() {
                                            ui.weak(keys);
                                        }
                                    },
                                );
                                row
                            })
                            .inner;
                        if selected && reveal {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            outcome = Outcome::Run(*command);
                        }
                    }
                });
        });
        if modal.should_close() && matches!(outcome, Outcome::Stay) {
            outcome = Outcome::Close;
        }
        outcome
    }
}

/// Takes Esc and F1 while the sheet of shortcuts is open. True if they close it.
pub fn take_sheet_keys(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| {
        i.consume_key(Modifiers::NONE, Key::Escape) | i.consume_key(Modifiers::NONE, Key::F1)
    })
}

/// What the sheet of keyboard shortcuts asks for after a frame.
pub enum Sheet {
    Stay,
    Close,
    About,
}

/// Draws the sheet of keyboard shortcuts.
pub fn show_sheet(ctx: &egui::Context) -> Sheet {
    // The groups of keys: those of the commands, then those of the text.
    let mut groups: Vec<(&str, Vec<(String, &str)>)> = Vec::new();
    for command in Command::ALL {
        let Some(keys) = command.keys() else {
            continue;
        };
        let group = command.group();
        if !groups.iter().any(|(name, _)| *name == group) {
            groups.push((group, Vec::new()));
        }
        if let Some((_, rows)) = groups.iter_mut().find(|(name, _)| *name == group) {
            rows.push((keys, command.name()));
        }
    }
    groups.push((
        "Editing",
        TEXT_KEYS
            .iter()
            .map(|(keys, what)| (crate::commands::system_keys(keys), *what))
            .collect(),
    ));
    // The groups go in two columns of about the same height, in their order.
    let rows: usize = groups.iter().map(|(_, rows)| rows.len() + 1).sum();
    let mut split = 0;
    let mut first = 0;
    while split < groups.len() && first + groups[split].1.len().div_ceil(2) <= rows / 2 {
        first += groups[split].1.len() + 1;
        split += 1;
    }
    let mut close = false;
    let mut about = false;
    // The sheet is as wide as its keys were in the last frame.
    let width_id = egui::Id::unique("anydiff keyboard shortcuts width");
    let width = ctx.data(|d| d.get_temp::<f32>(width_id)).unwrap_or(600.0);
    let modal = egui::Modal::new(egui::Id::unique("anydiff keyboard shortcuts")).show(ctx, |ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            ui.heading("Keyboard shortcuts");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui
                    .add(egui::Button::new(egui_phosphor::regular::X).frame(false))
                    .on_hover_text("Close (Esc)")
                    .clicked();
            });
        });
        ui.weak(format!(
            "{} opens the command palette.",
            crate::commands::system_keys("Ctrl+Shift+P")
        ));
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .max_height(ctx.content_rect().height() * 0.7)
            .show(ui, |ui| {
                let keys = ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 48.0;
                    for (column, part) in
                        [&groups[..split], &groups[split..]].into_iter().enumerate()
                    {
                        // One grid for each column, so that its keys are in one column.
                        egui::Grid::new(("anydiff keys", column))
                            .num_columns(2)
                            .spacing([24.0, 4.0])
                            .show(ui, |ui| {
                                for (name, rows) in part {
                                    ui.vertical(|ui| {
                                        ui.add_space(6.0);
                                        ui.strong(*name);
                                    });
                                    ui.end_row();
                                    for (keys, what) in rows {
                                        ui.label(RichText::new(keys.as_str()).monospace());
                                        ui.label(*what);
                                        ui.end_row();
                                    }
                                }
                            });
                    }
                });
                let measured = keys.response.rect.width();
                ui.ctx().data_mut(|d| d.insert_temp(width_id, measured));
            });
        ui.separator();
        about = crate::about::footer(ui);
    });
    if close || modal.should_close() {
        Sheet::Close
    } else if about {
        Sheet::About
    } else {
        Sheet::Stay
    }
}
