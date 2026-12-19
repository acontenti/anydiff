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
                    .hint_text("Type the name of a command")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus) {
                edit.request_focus();
            }
            if edit.changed() {
                self.selected = 0;
            }
            ui.add_space(4.0);
            let found = self.found(context);
            if found.is_empty() {
                ui.weak("No command found");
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
                        if selected {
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

/// Draws the sheet of keyboard shortcuts. Returns true if it is to close.
pub fn show_sheet(ctx: &egui::Context) -> bool {
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("anydiff keyboard shortcuts")).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.horizontal(|ui| {
            ui.heading("Keyboard shortcuts");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.button("Close").clicked();
            });
        });
        ui.weak(format!(
            "{} finds every command by name, also those without keys.",
            crate::commands::system_keys("Ctrl+Shift+P")
        ));
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .max_height(ctx.content_rect().height() * 0.7)
            .show(ui, |ui| {
                let mut groups: Vec<&str> = Vec::new();
                for command in Command::ALL {
                    if command.keys().is_some() && !groups.contains(&command.group()) {
                        groups.push(command.group());
                    }
                }
                // One grid, so that the keys of every group are in one column.
                egui::Grid::new("anydiff keys")
                    .num_columns(2)
                    .spacing([24.0, 4.0])
                    .show(ui, |ui| {
                        // A group name with some space above it, in the first column.
                        let heading = |ui: &mut egui::Ui, name: &str| {
                            ui.vertical(|ui| {
                                ui.add_space(6.0);
                                ui.strong(name);
                            });
                            ui.end_row();
                        };
                        for group in groups {
                            heading(ui, group);
                            for command in Command::ALL.iter().filter(|c| c.group() == group) {
                                if let Some(keys) = command.keys() {
                                    ui.label(RichText::new(keys).monospace());
                                    ui.label(command.name());
                                    ui.end_row();
                                }
                            }
                        }
                        heading(ui, "Editing");
                        for (keys, what) in TEXT_KEYS {
                            let keys = crate::commands::system_keys(keys);
                            ui.label(RichText::new(keys).monospace());
                            ui.label(what);
                            ui.end_row();
                        }
                    });
            });
    });
    close || modal.should_close()
}
