//! The list of the files with conflicts of a repository, in the place of the start screen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use anydiff_core::content::decode;
use anydiff_core::diff::line_changes;
use anydiff_core::{
    ChunkKind, Conflict, Content, DiffOptions, Locator, ObjectId, Repository, Source, merge,
};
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
    /// Without markers, but a change of a side is in no version of the file.
    Unresolved,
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

/// The files that merges of this process were saved to: when, and how many changes were left.
static SAVED: LazyLock<Mutex<HashMap<PathBuf, (SystemTime, usize)>>> =
    LazyLock::new(Mutex::default);

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|file| file.modified()).ok()
}

/// A merge was saved to a file with this many changes that were not resolved.
pub(crate) fn note_saved(path: &Path, unresolved: usize) {
    if let (Some(time), Ok(mut saved)) = (modified(path), SAVED.lock()) {
        saved.insert(path.to_path_buf(), (time, unresolved));
    }
}

/// True if a file without conflict markers still has the base where a side changed it, as after a
/// merge that was saved before every change was resolved. `time` is when the file was written.
fn is_unresolved(path: &Path, time: Option<SystemTime>) -> bool {
    let saved = SAVED.lock().ok().and_then(|saved| saved.get(path).copied());
    if let Some((_, unresolved)) = saved.filter(|(saved, _)| Some(*saved) == time) {
        return unresolved > 0;
    }
    let text = |bytes: Vec<u8>| match decode(bytes) {
        Content::Text { text, .. } => text,
        Content::Binary(_) => String::new(),
    };
    // Both sides can have added the file, which then has no base.
    let [base, ours, theirs] = [1, 2, 3].map(|stage| {
        let source = Source::open(&Locator::at_rev(path, &format!(":{stage}")));
        source
            .and_then(|source| source.read())
            .map(text)
            .unwrap_or_default()
    });
    let Ok(disk) = std::fs::read(path).map(text) else {
        return true;
    };
    let options = DiffOptions::default();
    // As after `git checkout --ours` or `--theirs`
    let is_side = |side: &String| line_changes(side, &disk, &options).is_empty();
    if is_side(&ours) || is_side(&theirs) {
        return false;
    }
    let changes = line_changes(&base, &disk, &options);
    let chunks = merge::merge(&ours, &base, &theirs, &options).chunks;
    chunks
        .iter()
        .filter(|chunk| chunk.kind != ChunkKind::Equal)
        .any(|chunk| {
            let lines = &chunk.base;
            !changes
                .iter()
                .any(|(old, _)| match old.is_empty() || lines.is_empty() {
                    true => old.start <= lines.end && lines.start <= old.end,
                    false => old.start < lines.end && lines.start < old.end,
                })
        })
}

struct Row {
    conflict: Conflict,
    marks: Marks,
    /// When the file was written.
    time: Option<SystemTime>,
    sides: Sides,
    /// The user or another program wrote the file after the merge. None if that is not known.
    edited: Option<bool>,
}

impl Row {
    /// `old` is the row of the same conflict, from the last time that the list was read.
    fn new(root: &Path, repo: &Repository, old: Option<&Row>, conflict: Conflict) -> Row {
        let path = disk_path(root, &conflict);
        let time = modified(&path);
        let sides = old.map_or_else(|| Sides::read(&path), |old| old.sides);
        let known = old.filter(|old| old.time == time && time.is_some());
        let marks = || match marks(&path) {
            _ if sides.binary_for_git => Marks::Binary,
            Marks::Absent if conflict.has_both_sides() && is_unresolved(&path, time) => {
                Marks::Unresolved
            }
            marks => marks,
        };
        Row {
            marks: known.map_or_else(marks, |old| old.marks),
            time,
            sides,
            edited: repo.is_edited_since_conflict(&path),
            conflict,
        }
    }

    /// The file can be marked as resolved: it is a text without conflict markers, with every change
    /// of both sides resolved, that somebody wrote after the merge. Git leaves no markers in a file
    /// whose attributes say not to merge it.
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
                // What did not change is not read again.
                let old: HashMap<Conflict, Row> = self
                    .rows
                    .drain(..)
                    .map(|row| (row.conflict.clone(), row))
                    .collect();
                let row = |conflict| Row::new(root, &repo, old.get(&conflict), conflict);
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
        let mut clicked = None;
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
                                clicked = Some(row.conflict.clone());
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
                                    Marks::Unresolved => {
                                        ("Unresolved changes", ui.visuals().warn_fg_color)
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
        // Another program can have written the file since the list was read.
        let clicked = clicked?;
        self.reload();
        let row = self.rows.iter().find(|row| row.conflict == clicked)?;
        Some(self.versions(row))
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
