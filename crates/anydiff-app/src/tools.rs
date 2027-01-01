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
    /// True if the history is that of the folders.
    pub folder_history: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Swap,
    Files,
    History,
}

impl Tools {
    /// Draws the button of the list of files, if the comparison has one.
    pub fn files_button(&self, ui: &mut Ui) -> Option<Tool> {
        let shown = self.files?;
        toggle(ui, shown, icon::SIDEBAR_SIMPLE)
            .on_hover_text(Command::FilesPanel.hint("List of files at the left"))
            .clicked()
            .then_some(Tool::Files)
    }

    /// Draws the button of the history, if the comparison has one.
    pub fn history_button(&self, ui: &mut Ui) -> Option<Tool> {
        let shown = self.history?;
        let tip = if self.folder_history {
            "History of the right folder"
        } else {
            "History of the right file"
        };
        toggle(ui, shown, icon::CLOCK_COUNTER_CLOCKWISE)
            .on_hover_text(tip)
            .clicked()
            .then_some(Tool::History)
    }

    /// Draws the button that swaps the sides, if they can be swapped.
    pub fn swap_button(&self, ui: &mut Ui) -> Option<Tool> {
        if !self.swap {
            return None;
        }
        ui.button(icon::ARROWS_LEFT_RIGHT)
            .on_hover_text("Swap the left and right sides")
            .clicked()
            .then_some(Tool::Swap)
    }
}

/// A button that is filled while it is on.
fn toggle(ui: &mut Ui, on: bool, text: &str) -> egui::Response {
    ui.selectable_label(on, text)
}
