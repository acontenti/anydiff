//! The list of the files with conflicts of a repository, in the place of the start screen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anydiff_core::content::decode;
use anydiff_core::{Conflict, Content, Locator, ObjectId, Repository, Source};
use egui::{RichText, Ui};

/// Files larger than this are not read for conflict markers.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Git takes a file for binary if it has a NUL in this many bytes at its start.
const GIT_PROBE: usize = 8000;

/// Versions of a file to open in a new tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewTab {
    /// Left and right, or left, base and right for a merge. A missing one is empty.
    pub sides: Vec<Locator>,
    /// The file to save a merge to.
    pub output: Option<PathBuf>,
    /// The first save of the merge asks before it replaces the file.
    pub ask: bool,
    /// The blobs of the base, ours and theirs of a conflict.
    pub stages: [Option<ObjectId>; 3],
    /// The file on disk has conflict markers.
    pub marked: bool,
}

/// What the file on disk says about its conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marks {
    Present,
    Absent,
    /// Git writes no markers in a binary file, and leaves ours on disk.
    Binary,
    /// The file is not on disk, or cannot be read.
    Unknown,
}

/// What the two sides of a conflict are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sides {
    /// A side is not a text that can be merged.
    binary: bool,
    /// Git takes a side for binary, and writes no conflict markers.
    binary_for_git: bool,
}

impl Sides {
    fn read(path: &Path) -> Sides {
        let versions = [2, 3].map(|stage| {
            let locator = Locator::at_rev(path, &format!(":{stage}"));
            let bytes = Source::open(&locator).and_then(|source| source.read());
            bytes.unwrap_or_default()
        });
        Sides {
            binary_for_git: versions
                .iter()
                .any(|bytes| bytes[..bytes.len().min(GIT_PROBE)].contains(&0)),
            binary: versions
                .into_iter()
                .any(|bytes| matches!(decode(bytes), Content::Binary(_))),
        }
    }
}

struct Row {
    conflict: Conflict,
    marks: Marks,
    sides: Sides,
    /// The user or another program wrote the file after the merge. None if that is not known.
    edited: Option<bool>,
}

impl Row {
    fn new(root: &Path, repo: &Repository, sides: Sides, conflict: Conflict) -> Row {
        let path = disk_path(root, &conflict);
        Row {
            marks: match sides.binary_for_git {
                true => Marks::Binary,
                false => marks(&path),
            },
            sides,
            edited: repo.is_edited_since_conflict(&path),
            conflict,
        }
    }

    /// The file can be marked as resolved: it is a text without conflict markers that somebody
    /// wrote after the merge. Git leaves no markers in a file whose attributes say not to merge it.
    fn can_be_added(&self) -> bool {
        let conflict = &self.conflict;
        self.marks == Marks::Absent
            && self.edited == Some(true)
            && conflict.has_both_sides()
            && conflict.is_file
    }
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
        let found =
            Repository::discover(&self.path).and_then(|(repo, _)| Ok((repo.conflicts()?, repo)));
        match found {
            Ok((conflicts, repo)) => {
                let root = repo.root();
                // The sides are read once for each conflict.
                let mut known: HashMap<_, _> = self
                    .rows
                    .drain(..)
                    .map(|row| (row.conflict.stages, row.sides))
                    .collect();
                let row = |conflict: Conflict| {
                    let sides = known.entry(conflict.stages);
                    let sides = sides.or_insert_with(|| Sides::read(&disk_path(root, &conflict)));
                    Row::new(root, &repo, *sides, conflict)
                };
                self.rows = conflicts.into_iter().map(row).collect();
                self.root = root.to_path_buf();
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

    /// The versions that a click on a file opens: a merge of both sides, the two sides of a binary
    /// file, or the comparison of the base with the only side that has the file.
    fn versions(&self, row: &Row) -> NewTab {
        let path = disk_path(&self.root, &row.conflict);
        let stage = |stage: usize| Locator::at_rev(&path, &format!(":{stage}"));
        let stages = row.conflict.stages;
        let [base, ours, theirs] = stages.map(|stage| stage.is_some());
        let marked = row.marks == Marks::Present;
        if ours && theirs && !row.sides.binary {
            return NewTab {
                sides: vec![stage(2), stage(1), stage(3)],
                ask: row.edited != Some(false) && path.exists(),
                marked,
                output: Some(path),
                stages,
            };
        }
        let side = match (base, ours) {
            (_, true) => stage(2),
            (_, false) if theirs => stage(3),
            _ => stage(1),
        };
        let sides = match (base, ours, theirs) {
            (_, true, true) => vec![stage(2), stage(3)],
            (true, true, _) | (true, _, true) => vec![stage(1), side],
            _ => vec![side, Locator::disk(&path)],
        };
        NewTab {
            sides,
            output: None,
            ask: false,
            marked,
            stages,
        }
    }

    /// The command that marks the files without conflict markers as resolved.
    fn add_command(&self) -> Option<String> {
        let files: Vec<String> = self
            .rows
            .iter()
            .filter(|row| row.can_be_added())
            .map(|row| quoted(&row.conflict.path))
            .collect();
        let root = self.root.to_string_lossy();
        // The shells of Windows that are like `sh` take a backslash away.
        let root = match cfg!(windows) {
            true => quoted(&root.replace('\\', "/")),
            false => quoted(&root),
        };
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
                                let (text, color) = match row.marks {
                                    Marks::Absent => {
                                        ("No conflict markers", ui.visuals().text_color())
                                    }
                                    Marks::Present => {
                                        ("Conflict markers", ui.visuals().warn_fg_color)
                                    }
                                    Marks::Binary => ("Binary file", ui.visuals().warn_fg_color),
                                    Marks::Unknown => {
                                        ("Not in the working tree", ui.visuals().warn_fg_color)
                                    }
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

/// A word of a command line, in quotes if it has characters that a shell would change. All shells
/// know double quotes. `sh` and PowerShell change some characters inside them, and none inside
/// single quotes, which cmd does not know.
fn quoted(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+:".contains(c);
    if text.chars().all(plain) {
        return text.to_string();
    }
    match text.contains(['$', '`', '"', '!']) && !text.contains('\'') {
        true => format!("'{text}'"),
        false => format!("\"{}\"", text.replace('"', "\\\"")),
    }
}

/// Looks for a line that starts a conflict. A file can have longer markers than usual.
fn marks(path: &Path) -> Marks {
    if !path.metadata().is_ok_and(|file| file.len() <= MAX_BYTES) {
        return Marks::Unknown;
    }
    match std::fs::read(path).map(decode) {
        Ok(Content::Text { text, .. }) => {
            let is_marker = |line: &str| {
                let rest = line.trim_start_matches('<');
                line.len() - rest.len() >= 7 && (rest.is_empty() || rest.starts_with(' '))
            };
            match text.split(['\n', '\r']).any(is_marker) {
                true => Marks::Present,
                false => Marks::Absent,
            }
        }
        Ok(Content::Binary(_)) => Marks::Binary,
        Err(_) => Marks::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_of_a_command() {
        assert_eq!(quoted("src/a-b.txt"), "src/a-b.txt");
        assert_eq!(quoted("C:/work/repo"), "C:/work/repo");
        assert_eq!(quoted("a file.txt"), "\"a file.txt\"");
        assert_eq!(quoted("users.$id.tsx"), "'users.$id.tsx'");
        assert_eq!(quoted("it's.txt"), "\"it's.txt\"");
    }

    #[test]
    fn markers_in_a_file() {
        let repo = anydiff_testutil::TestRepo::new();
        let path = repo.path().join("a.txt");
        for (text, found) in [
            ("a\n<<<<<<< HEAD\n", Marks::Present),
            ("a\r\n<<<<<<<<<<<< HEAD\r\n", Marks::Present),
            ("<<<<<< a\nx <<<<<<< HEAD\n<<<<<<<b\n", Marks::Absent),
            ("a\0b", Marks::Binary),
        ] {
            repo.write("a.txt", text);
            assert_eq!(marks(&path), found, "{text:?}");
        }
        let utf16: Vec<u8> = "\u{feff}<<<<<<< HEAD\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&path, utf16).unwrap();
        assert_eq!(marks(&path), Marks::Present);
        assert_eq!(marks(&repo.path().join("none")), Marks::Unknown);
    }
}
