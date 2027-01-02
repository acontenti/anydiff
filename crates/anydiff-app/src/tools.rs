use crate::commands::Command;
use egui::Ui;
use egui_phosphor::regular as icon;

/// Buttons of the headers that act on the whole comparison.
/// The session sets them before each frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tools {
    /// True if the sides can be swapped.
    pub swap: bool,
    /// Whether the list of files is shown, if the comparison has one.
    pub files: Option<bool>,
    /// Whether the history is shown, if the comparison has one.
    pub history: Option<bool>,
    /// How far the conflict of the file is, if it has one.
    pub resolve: Option<Resolve>,
    /// A side deleted the file, and the conflict waits.
    pub deletion: bool,
    /// For a conflict that waits and that both sides have, whether a side can be taken now.
    pub sides: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolve {
    Unresolved,
    /// `git add` runs.
    Adding,
    Resolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Swap,
    Files,
    History,
    Resolve,
    AcceptDeletion,
    /// Take the version of ours, or of theirs if true.
    Accept(bool),
}

impl Tools {
    /// Draws the button of the list of files, if the comparison has one.
    pub fn files_button(&self, ui: &mut Ui) -> Option<Tool> {
        let shown = self.files?;
        toggle(ui, shown, icon::SIDEBAR_SIMPLE)
            .on_hover_text(Command::FilesPanel.hint("File list"))
            .clicked()
            .then_some(Tool::Files)
    }

    /// Draws the button of the history, if the comparison has one.
    pub fn history_button(&self, ui: &mut Ui) -> Option<Tool> {
        let shown = self.history?;
        toggle(ui, shown, icon::CLOCK_COUNTER_CLOCKWISE)
            .on_hover_text("History")
            .clicked()
            .then_some(Tool::History)
    }

    /// Draws the button that marks a file with a conflict as resolved.
    pub fn resolve_button(&self, ui: &mut Ui, narrow: bool) -> Option<Tool> {
        let state = self.resolve?;
        let (glyph, name) = match state {
            Resolve::Resolved => (icon::CHECK_CIRCLE, "Resolved"),
            _ => (icon::CHECK, "Mark as resolved"),
        };
        let text = button_text(glyph, name, narrow);
        ui.add_enabled(state == Resolve::Unresolved, egui::Button::new(text))
            .on_hover_text(if narrow { name } else { "git add" })
            .clicked()
            .then_some(Tool::Resolve)
    }

    /// Draws the buttons that take the version of a side for a conflict.
    pub fn side_buttons(&self, ui: &mut Ui) -> Option<Tool> {
        let enabled = self.sides?;
        accept_buttons(ui, enabled).map(Tool::Accept)
    }

    /// Draws the button that deletes a file with a conflict, if a side deleted it.
    pub fn deletion_button(&self, ui: &mut Ui, narrow: bool) -> Option<Tool> {
        if !self.deletion {
            return None;
        }
        let name = "Accept deletion";
        let mut button = ui.button(button_text(icon::TRASH, name, narrow));
        if narrow {
            button = button.on_hover_text(name);
        }
        button.clicked().then_some(Tool::AcceptDeletion)
    }

    /// Draws the button that swaps the sides, if they can be swapped.
    pub fn swap_button(&self, ui: &mut Ui) -> Option<Tool> {
        if !self.swap {
            return None;
        }
        ui.button(icon::ARROWS_LEFT_RIGHT)
            .on_hover_text("Swap sides")
            .clicked()
            .then_some(Tool::Swap)
    }
}

/// What the two buttons say that take a side of a conflict.
pub const ACCEPT_LABELS: [&str; 2] = ["Accept ours", "Accept theirs"];

/// The icons of the two buttons. As in a merge, a side goes to the middle.
pub const ACCEPT_ICONS: [&str; 2] = [icon::ARROW_RIGHT, icon::ARROW_LEFT];

/// Draws the buttons that take a side of a conflict. Returns true for theirs.
pub fn accept_buttons(ui: &mut Ui, enabled: bool) -> Option<bool> {
    let [ours, theirs] = [0, 1].map(|side| {
        let text = button_text(ACCEPT_ICONS[side], ACCEPT_LABELS[side], false);
        let button = egui::Button::new(text);
        ui.add_enabled(enabled, button).clicked()
    });
    (ours || theirs).then_some(theirs)
}

/// A toolbar with less space has buttons without text.
pub const NARROW_TOOLBAR: f32 = 640.0;

pub fn button_text(glyph: &str, name: &str, narrow: bool) -> String {
    match narrow {
        true => glyph.to_string(),
        false => format!("{glyph}  {name}"),
    }
}

/// A button that is filled while it is on.
fn toggle(ui: &mut Ui, on: bool, text: &str) -> egui::Response {
    ui.selectable_label(on, text)
}
