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
    pub fn resolve_button(&self, ui: &mut Ui) -> Option<Tool> {
        let state = self.resolve?;
        let text = match state {
            Resolve::Resolved => format!("{}  Resolved", icon::CHECK_CIRCLE),
            _ => format!("{}  Mark as resolved", icon::CHECK),
        };
        ui.add_enabled(state == Resolve::Unresolved, egui::Button::new(text))
            .on_hover_text("git add")
            .clicked()
            .then_some(Tool::Resolve)
    }

    /// Draws the button that deletes a file with a conflict, if a side deleted it.
    pub fn deletion_button(&self, ui: &mut Ui) -> Option<Tool> {
        if !self.deletion {
            return None;
        }
        ui.button(format!("{}  Accept deletion", icon::TRASH))
            .clicked()
            .then_some(Tool::AcceptDeletion)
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

/// A button that is filled while it is on.
fn toggle(ui: &mut Ui, on: bool, text: &str) -> egui::Response {
    ui.selectable_label(on, text)
}
