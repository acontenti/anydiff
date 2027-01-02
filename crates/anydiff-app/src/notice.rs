//! The bar above two files without a visible change, which says if they are identical.

use anydiff_core::{IgnoredDifferences, LineEnding};
use egui::{Color32, RichText, Ui};
use egui_phosphor::regular as icon;

use crate::folder_view::StatusColors;
use crate::pane::Pane;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    /// The files have the same content, mode and type.
    identical: bool,
    pub text: String,
}

impl Notice {
    /// For two texts without a visible change, which differ in what `ignored` says.
    pub fn of_texts(left: &Pane, right: &Pane, ignored: IgnoredDifferences) -> Option<Notice> {
        match (left.is_missing(), right.is_missing()) {
            (true, true) => return None,
            (true, _) => {
                return Some(Notice::other(
                    "No file on the left. Empty file on the right",
                ));
            }
            (_, true) => {
                return Some(Notice::other(
                    "Empty file on the left. No file on the right",
                ));
            }
            _ => {}
        }
        let mut parts = Vec::new();
        if ignored.line_endings {
            let [left, right] = [left, right].map(line_ending_name);
            parts.push(match left == right {
                true => "line endings".to_string(),
                false => format!("line endings ({left} / {right})"),
            });
        }
        if ignored.whitespace {
            parts.push("whitespace".to_string());
        }
        if ignored.case {
            parts.push("upper and lower case".to_string());
        }
        if ignored.lines {
            parts.push("ignored lines".to_string());
        }
        // A pasted text has no encoding of its own.
        let pasted = [left, right]
            .iter()
            .any(|pane| pane.label == crate::app::PASTED);
        let encodings = [left, right].map(Pane::encoding_name);
        if !pasted && encodings[0] != encodings[1] {
            parts.push(format!("encoding ({} / {})", encodings[0], encodings[1]));
        }
        let bytes = match left.lossless && right.lossless {
            true => Some(true),
            false => Pane::same_bytes(left, right),
        };
        let content = match (parts.as_slice(), bytes) {
            ([], Some(true)) => "Contents are identical".to_string(),
            ([], Some(false)) => "Contents differ only in invalid bytes".to_string(),
            ([], None) => "No visible differences".to_string(),
            ([parts @ .., last], _) if !parts.is_empty() => {
                format!("Contents differ only in {} and {last}", parts.join(", "))
            }
            (parts, _) => format!("Contents differ only in {}", parts.concat()),
        };
        let identical = parts.is_empty() && bytes == Some(true);
        Some(Notice::with_type(left, right, identical, content))
    }

    /// For two binary files with the same bytes.
    pub fn of_same_bytes(left: &Pane, right: &Pane) -> Notice {
        Notice::with_type(left, right, true, "Contents are identical".to_string())
    }

    /// Adds the type and the mode of the files if they differ.
    fn with_type(left: &Pane, right: &Pane, identical: bool, mut text: String) -> Notice {
        let modes = [left, right].map(|pane| match (pane.link, pane.executable) {
            (true, _) => Some("120000"),
            (_, Some(true)) => Some("100755"),
            (_, Some(false)) => Some("100644"),
            _ => None,
        });
        let differs = match modes {
            [Some(left), Some(right)] if left != right => {
                text.push_str(&format!(". File modes differ ({left} / {right})"));
                true
            }
            _ if left.link != right.link => {
                text.push_str(". Only one side is a symbolic link");
                true
            }
            _ => false,
        };
        Notice {
            identical: identical && !differs,
            text,
        }
    }

    fn other(text: &str) -> Notice {
        Notice {
            identical: false,
            text: text.to_string(),
        }
    }

    pub fn show(&self, ui: &mut Ui) {
        let colors = StatusColors::new(ui.visuals().dark_mode);
        match self.identical {
            true => bar(ui, icon::CHECK_CIRCLE, colors.added, &self.text),
            false => bar(ui, icon::INFO, colors.modified, &self.text),
        }
    }
}

/// Draws a bar with a text, as wide as the window.
pub(crate) fn bar(ui: &mut Ui, glyph: &str, color: Color32, text: &str) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.18))
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.colored_label(color, glyph);
                ui.label(RichText::new(text).color(ui.visuals().strong_text_color()));
            });
        });
}

fn line_ending_name(pane: &Pane) -> &'static str {
    match anydiff_core::content::line_ending(pane.editor.text()) {
        LineEnding::None => "none",
        LineEnding::Lf => "LF",
        LineEnding::CrLf => "CRLF",
        LineEnding::Cr => "CR",
        LineEnding::Mixed => "mixed",
    }
}
