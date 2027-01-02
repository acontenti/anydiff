//! The list of the files with conflicts of a repository, in the place of the start screen.

use std::path::{Path, PathBuf};

use anydiff_core::{Conflict, Locator, Repository};
use egui::{RichText, Ui};

/// Files larger than this are not read for conflict markers.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Versions of a file to open in a new tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewTab {
    /// Left and right, or left, base and right for a merge. A missing one is empty.
    pub sides: Vec<Locator>,
    /// The file to save a merge to.
    pub output: Option<PathBuf>,
    /// The first save of the merge asks before it replaces the file.
    pub ask: bool,
}

struct Row {
    conflict: Conflict,
    /// The file on disk has conflict markers, or is not a text to look for them.
    marked: bool,
}

pub struct ConflictList {
    /// The path that the list was opened with.
    path: PathBuf,
    root: PathBuf,
    rows: Vec<Row>,
    error: Option<String>,
    focused: bool,
    /// The frame that showed the list last.
    frame: u64,
}

impl ConflictList {
    /// The files with conflicts of the repository that has `path`.
    pub fn new(path: &Path) -> ConflictList {
        let mut list = ConflictList {
            path: path.to_path_buf(),
            root: path.to_path_buf(),
            rows: Vec::new(),
            error: None,
            focused: true,
            frame: 0,
        };
        list.reload();
        list
    }

    fn reload(&mut self) {
        let found = Repository::discover(&self.path)
            .and_then(|(repo, _)| Ok((repo.conflicts()?, repo.root().to_path_buf())));
        match found {
            Ok((conflicts, root)) => {
                let row = |conflict: Conflict| Row {
                    marked: has_markers(&disk_path(&root, &conflict)),
                    conflict,
                };
                self.rows = conflicts.into_iter().map(row).collect();
                self.root = root;
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    /// The title of the tab.
    pub fn title(&self) -> String {
        let name = self.root.file_name();
        let name = name.map_or_else(
            || self.root.to_string_lossy(),
            |name| name.to_string_lossy(),
        );
        format!("Conflicts in {name}")
    }

    /// The paths of the files, and whether each has conflict markers.
    pub fn files(&self) -> Vec<(&str, bool)> {
        self.rows
            .iter()
            .map(|row| (row.conflict.path.as_str(), row.marked))
            .collect()
    }

    /// The versions that a click on a file opens: a merge of both sides, or the comparison of the
    /// base with the only side that has the file.
    fn versions(&self, row: &Row) -> NewTab {
        let path = disk_path(&self.root, &row.conflict);
        let stage = |stage: usize| Locator::at_rev(&path, &format!(":{stage}"));
        let [base, ours, theirs] = row.conflict.stages;
        if ours && theirs {
            return NewTab {
                sides: vec![stage(2), stage(1), stage(3)],
                ask: !row.marked && path.exists(),
                output: Some(path),
            };
        }
        let side = match (base, ours) {
            (_, true) => stage(2),
            (_, false) if theirs => stage(3),
            _ => stage(1),
        };
        let sides = match base && (ours || theirs) {
            true => vec![stage(1), side],
            false => vec![side, Locator::disk(&path)],
        };
        NewTab {
            sides,
            output: None,
            ask: false,
        }
    }

    /// The command that marks the files without conflict markers as resolved.
    fn add_command(&self) -> Option<String> {
        let files: Vec<String> = self
            .rows
            .iter()
            .filter(|row| !row.marked && row.conflict.has_both_sides())
            .map(|row| quoted(&row.conflict.path))
            .collect();
        let root = quoted(&self.root.to_string_lossy());
        (!files.is_empty()).then(|| format!("git -C {root} add -- {}", files.join(" ")))
    }

    /// Draws the list. Returns the versions of the file that was clicked.
    pub(crate) fn show(&mut self, ui: &mut Ui) -> Option<NewTab> {
        use egui_phosphor::regular as icon;
        // Another tab or program can have changed the files.
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(true));
        let frame = ui.ctx().cumulative_frame_nr();
        let mut reload = (focused && !self.focused) || frame > self.frame + 1;
        (self.focused, self.frame) = (focused, frame);
        let mut open = None;
        ui.horizontal(|ui| {
            ui.heading(RichText::new("Merge conflicts").strong());
            reload |= ui
                .button(icon::ARROW_CLOCKWISE)
                .on_hover_text("Refresh")
                .clicked();
        });
        ui.weak(self.root.display().to_string());
        ui.add_space(12.0);
        if reload {
            self.reload();
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return None;
        }
        if self.rows.is_empty() {
            ui.label("No conflicts");
            return None;
        }
        let height = ui.available_height() - 64.0;
        egui::ScrollArea::vertical()
            .max_height(height.max(80.0))
            .show(ui, |ui| {
                egui::Grid::new("anydiff conflicts")
                    .num_columns(3)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        for row in &self.rows {
                            let text = format!("{}  {}", icon::FILE_TEXT, row.conflict.path);
                            let button = egui::Button::new(text).frame(false);
                            let button = ui
                                .add_enabled(row.conflict.is_file, button)
                                .on_disabled_hover_text("Not a regular file");
                            if button.clicked() {
                                open = Some(self.versions(row));
                            }
                            ui.weak(row.conflict.state());
                            if row.conflict.has_both_sides() && row.conflict.is_file {
                                let (text, color) = match row.marked {
                                    true => ("Conflict markers", ui.visuals().warn_fg_color),
                                    false => ("No conflict markers", ui.visuals().text_color()),
                                };
                                ui.colored_label(color, text);
                            }
                            ui.end_row();
                        }
                    });
            });
        if let Some(command) = self.add_command() {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label("Mark as resolved:");
                if ui
                    .button(format!("{}  Copy git add command", icon::COPY))
                    .on_hover_text(&command)
                    .clicked()
                {
                    ui.ctx().copy_text(command.clone());
                }
            });
        }
        open
    }
}

/// The path of a file on disk, with the separators of the system.
fn disk_path(root: &Path, conflict: &Conflict) -> PathBuf {
    root.join(Path::new(&conflict.path).components().collect::<PathBuf>())
}

/// A word of a command line, in quotes if it has characters that a shell would change.
fn quoted(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/\\._-+:".contains(c);
    match text.chars().all(plain) {
        true => text.to_string(),
        false => format!("\"{}\"", text.replace('"', "\\\"")),
    }
}

/// True if a file has a line that starts a conflict, or cannot be read.
fn has_markers(path: &Path) -> bool {
    if !path.metadata().is_ok_and(|file| file.len() <= MAX_BYTES) {
        return true;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return true;
    };
    let marker = b"<<<<<<< ";
    bytes.starts_with(marker)
        || bytes
            .windows(marker.len() + 1)
            .any(|part| matches!(part[0], b'\n' | b'\r') && &part[1..] == marker)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_of_a_command() {
        assert_eq!(quoted("src/a-b.txt"), "src/a-b.txt");
        assert_eq!(quoted("C:\\work\\repo"), "C:\\work\\repo");
        assert_eq!(quoted("a file.txt"), "\"a file.txt\"");
        assert_eq!(quoted("a$b"), "\"a$b\"");
    }
}
