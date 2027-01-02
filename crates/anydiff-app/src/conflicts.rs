//! The files with conflicts of a repository. Each opens in a file tab of their group.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use anydiff_core::content::decode;
use anydiff_core::{Conflict, Content, Locator, Operation, Repository, Source};
use egui::{Align2, Color32, Key, Rect, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use crate::commands::Command;
use crate::folder_view::{StatusColors, offset_to_row};
use crate::toolbar::Rows;
use crate::tools::{ACCEPT_LABELS, accept_buttons};

/// Files larger than this are not read for conflict markers.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Git takes a file for binary if it has a NUL in this many bytes at its start.
const GIT_PROBE: usize = 8000;

/// The versions of a file with a conflict to open in a file tab.
#[derive(Debug, Clone)]
pub(crate) struct Versions {
    pub conflict: Conflict,
    /// Left and right, or left, base and right for a merge. A missing one is empty.
    pub sides: Vec<Locator>,
    /// The file to save a merge to.
    pub output: Option<PathBuf>,
    /// The first save of the merge asks before it replaces the file.
    pub ask: bool,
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

/// The files that merges of this process were saved to, and when.
static SAVED: LazyLock<Mutex<HashMap<PathBuf, SystemTime>>> = LazyLock::new(Mutex::default);

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|file| file.modified()).ok()
}

/// A merge was saved to a file.
pub(crate) fn note_saved(path: &Path) {
    if let (Some(time), Ok(mut saved)) = (modified(path), SAVED.lock()) {
        saved.insert(path.to_path_buf(), time);
    }
}

/// True if a merge of this process was the last to write a file. `time` is when it was written.
fn is_saved(path: &Path, time: Option<SystemTime>) -> bool {
    let saved = SAVED.lock().ok().and_then(|saved| saved.get(path).copied());
    saved.is_some() && saved == time
}

/// How far the conflict of a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Unresolved,
    /// The file on disk has the result of the merge. Git still lists the conflict.
    Merged,
    /// The file was added to the index.
    Resolved,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Unresolved => "Unresolved",
            State::Merged => "Merged",
            State::Resolved => "Resolved",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            State::Unresolved => icon::WARNING_CIRCLE,
            State::Merged => icon::CIRCLE,
            State::Resolved => icon::CHECK_CIRCLE,
        }
    }

    fn color(self, visuals: &egui::Visuals) -> Color32 {
        let colors = StatusColors::new(visuals.dark_mode);
        match self {
            State::Unresolved => visuals.warn_fg_color,
            State::Merged => colors.modified,
            State::Resolved => colors.added,
        }
    }
}

struct Row {
    conflict: Conflict,
    /// The index has no conflict of the file any more.
    resolved: bool,
    /// The file was written after it was added to the index.
    changed: bool,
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
            marks => marks,
        };
        Row {
            marks: known.map_or_else(marks, |old| old.marks),
            time,
            sides,
            edited: match is_saved(&path, time) {
                true => Some(true),
                false => repo.is_edited_since_conflict(&path),
            },
            resolved: false,
            changed: false,
            conflict,
        }
    }

    fn state(&self) -> State {
        let merged = match self.resolved {
            true if !self.changed => return State::Resolved,
            true => matches!(self.marks, Marks::Absent | Marks::Binary),
            false => self.is_merged(),
        };
        match merged {
            true => State::Merged,
            false => State::Unresolved,
        }
    }

    /// True if the conflict waits and one side deleted the file that the other changed.
    fn has_deletion(&self) -> bool {
        let [base, ours, theirs] = self.conflict.stages.map(|stage| stage.is_some());
        let deleted = base && ours != theirs && self.conflict.is_file;
        deleted && self.state() != State::Resolved
    }

    /// True if the conflict waits and both sides have the file.
    fn has_sides(&self) -> bool {
        let conflict = &self.conflict;
        conflict.has_both_sides() && conflict.is_file && !self.resolved
    }

    /// The row after the conflict left the index.
    fn into_resolved(self, root: &Path, repo: &Repository) -> Row {
        let path = disk_path(root, &self.conflict);
        let changed = !repo.is_staged(&self.conflict.path);
        let time = modified(&path);
        let marks = match changed {
            true => marks(&path),
            false => self.marks,
        };
        Row {
            resolved: true,
            changed,
            marks,
            time,
            ..self
        }
    }

    /// The file is a text without conflict markers that somebody wrote after the merge. Git leaves no markers in a file whose attributes say not to
    /// merge it.
    fn is_merged(&self) -> bool {
        let conflict = &self.conflict;
        self.marks == Marks::Absent
            && self.edited == Some(true)
            && conflict.has_both_sides()
            && conflict.is_file
    }
}

/// Width of the last column of the list.
const STATE_WIDTH: f32 = 130.0;

pub struct ConflictList {
    /// The path that the list was opened with.
    path: PathBuf,
    root: PathBuf,
    rows: Vec<Row>,
    /// The command that left the conflicts, if it still waits for the user.
    operation: Option<Operation>,
    /// The names of the commits of ours and theirs.
    names: [Option<String>; 2],
    error: Option<String>,
    /// The path of the selected file.
    selected: Option<String>,
    scroll_to_selected: bool,
    /// The offset and the height of the list and of the panel, as they were drawn last.
    views: [(f32, f32); 2],
    focused: bool,
    /// The last frame of the tab.
    frame: u64,
    /// The result of `git add`, while it runs.
    adding: Option<Receiver<Result<(), String>>>,
    /// The file that the user wants to open, and the one to mark as resolved. The app takes them.
    pub(crate) open_request: Option<String>,
    pub(crate) resolve_request: Option<String>,
    /// The file to delete, as a side did.
    pub(crate) deletion_request: Option<String>,
    /// The file to take from ours, or from theirs if true.
    pub(crate) side_request: Option<(String, bool)>,
}

/// What Git does to resolve a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resolution {
    /// Add the file on disk.
    Add,
    /// Take the version of ours, or of theirs if true.
    Take(bool),
}

impl ConflictList {
    /// The files with conflicts of the repository that has `path`.
    pub fn new(path: &Path) -> ConflictList {
        let mut list = ConflictList {
            path: path.to_path_buf(),
            root: path.to_path_buf(),
            rows: Vec::new(),
            operation: None,
            names: [None, None],
            error: None,
            selected: None,
            scroll_to_selected: false,
            views: [(0.0, 0.0); 2],
            focused: true,
            frame: 0,
            adding: None,
            open_request: None,
            resolve_request: None,
            deletion_request: None,
            side_request: None,
        };
        list.reload();
        list
    }

    /// The working tree of the repository.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn reload(&mut self) {
        let found =
            Repository::discover(&self.path).and_then(|(repo, _)| Ok((repo.conflicts()?, repo)));
        let (conflicts, repo) = match found {
            Ok(found) => found,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        let root = repo.root();
        let operation = repo.operation();
        let same = operation.is_some() && operation == self.operation;
        if !same {
            let names = operation
                .as_ref()
                .map(|operation| repo.side_names(operation));
            self.names = names.unwrap_or_default();
            self.operation = operation;
        }
        // What did not change is not read again.
        let old = std::mem::take(&mut self.rows);
        let known: HashMap<&Conflict, &Row> = old.iter().map(|row| (&row.conflict, row)).collect();
        let row = |conflict: Conflict| {
            let old = known.get(&conflict).copied();
            Row::new(root, &repo, old, conflict)
        };
        let mut rows: Vec<Row> = conflicts.into_iter().map(row).collect();
        // A conflict that left the index during the same merge was resolved.
        if same {
            let paths: HashSet<String> = rows.iter().map(|row| row.conflict.path.clone()).collect();
            let resolved = old
                .into_iter()
                .filter(|row| !paths.contains(&row.conflict.path));
            rows.extend(resolved.map(|row| row.into_resolved(root, &repo)));
            rows.sort_by(|a, b| a.conflict.path.cmp(&b.conflict.path));
        }
        self.rows = rows;
        self.root = root.to_path_buf();
        self.error = None;
        if self.selected_row().is_none() {
            self.selected = self.rows.first().map(|row| row.conflict.path.clone());
        }
    }

    /// Reads the list again if another tab or program can have changed the files.
    pub(crate) fn reload_if_old(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let frame = ctx.cumulative_frame_nr();
        if (focused && !self.focused) || frame > self.frame + 1 {
            self.reload();
        }
        (self.focused, self.frame) = (focused, frame);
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

    fn row(&self, path: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.conflict.path == path)
    }

    fn selected_row(&self) -> Option<usize> {
        let path = self.selected.as_ref()?;
        self.rows.iter().position(|row| row.conflict.path == *path)
    }

    pub(crate) fn select(&mut self, path: &str) {
        self.selected = Some(path.to_string());
        self.scroll_to_selected = true;
    }

    /// The file after the one with `path`, or before it if not `forward`.
    pub(crate) fn neighbour(&self, path: Option<&str>, forward: bool) -> Option<String> {
        let at = path.and_then(|path| self.rows.iter().position(|row| row.conflict.path == path));
        let next = match (at, forward) {
            (Some(at), true) => at + 1,
            (Some(at), false) => at.checked_sub(1)?,
            (None, _) => 0,
        };
        Some(self.rows.get(next)?.conflict.path.clone())
    }

    /// False for a symbolic link or a submodule.
    pub(crate) fn can_open(&self, path: &str) -> bool {
        self.row(path).is_some_and(|row| row.conflict.is_file)
    }

    /// The conflict of the file, if the index still has it or has an older result of it.
    pub(crate) fn unresolved(&self, path: &str) -> Option<&Conflict> {
        let row = self
            .row(path)
            .filter(|row| row.state() != State::Resolved)?;
        Some(&row.conflict)
    }

    /// True if the user can accept that a side deleted the file.
    pub(crate) fn has_deletion(&self, path: &str) -> bool {
        self.row(path).is_some_and(Row::has_deletion)
    }

    /// True if the user can take the version of a side.
    pub(crate) fn has_sides(&self, path: &str) -> bool {
        self.row(path).is_some_and(Row::has_sides)
    }

    /// True if the file on disk has work that would be lost with the version of a side. It is not
    /// what Git left, and no side has it.
    pub(crate) fn has_own_content(&self, path: &str) -> bool {
        let Some(row) = self.row(path) else {
            return false;
        };
        let path = disk_path(&self.root, &row.conflict);
        // A file that was copied there can be older than the merge, so its time says nothing alone.
        if row.edited == Some(false) && row.marks == Marks::Present {
            return false;
        }
        let Ok(disk) = std::fs::read(&path) else {
            return false;
        };
        let text = |bytes: Vec<u8>| match decode(bytes) {
            Content::Text { text, .. } => text.replace("\r\n", "\n").into_bytes(),
            Content::Binary(bytes) => bytes,
        };
        let disk = text(disk);
        ![2, 3].into_iter().any(|stage| {
            let side = Source::open(&Locator::at_rev(&path, &format!(":{stage}")));
            let side = side.and_then(|source| source.read());
            side.is_ok_and(|side| text(side) == disk)
        })
    }

    /// The names of ours, the base and theirs, with their branches.
    pub(crate) fn side_titles(&self) -> [String; 3] {
        let title = |name: &str, branch: &Option<String>| match branch {
            Some(branch) => format!("{name} ({branch})"),
            None => name.to_string(),
        };
        let [ours, theirs] = &self.names;
        [
            title("Ours", ours),
            "Base".to_string(),
            title("Theirs", theirs),
        ]
    }

    /// The file with a conflict on disk. None if it is not there.
    pub(crate) fn on_disk(&self, conflict: &Conflict) -> Option<PathBuf> {
        let path = disk_path(&self.root, conflict);
        path.symlink_metadata().is_ok().then_some(path)
    }

    /// True if the index has conflicts.
    pub(crate) fn has_unresolved(&self) -> bool {
        self.rows.iter().any(|row| !row.resolved)
    }

    /// How many conflicts are resolved, and how many there are.
    pub(crate) fn counts(&self) -> [usize; 2] {
        let resolved = self.rows.iter().map(Row::state);
        let resolved = resolved.filter(|&state| state == State::Resolved).count();
        [resolved, self.rows.len()]
    }

    /// The versions to open of a file: a merge of both sides, the two sides of a binary file, or
    /// the comparison of the base with the only side that has the file. A resolved file is
    /// compared with `HEAD`.
    pub(crate) fn versions(&self, path: &str) -> Option<Versions> {
        let row = self.row(path).filter(|row| row.conflict.is_file)?;
        let path = disk_path(&self.root, &row.conflict);
        let stage = |stage: usize| Locator::at_rev(&path, &format!(":{stage}"));
        let versions = |sides| Versions {
            conflict: row.conflict.clone(),
            sides,
            output: None,
            ask: false,
            marked: row.marks == Marks::Present && !row.resolved,
        };
        if row.resolved {
            return Some(versions(vec![
                Locator::at_rev(&path, "HEAD"),
                Locator::disk(&path),
            ]));
        }
        let [base, ours, theirs] = row.conflict.stages.map(|stage| stage.is_some());
        if ours && theirs && !row.sides.binary {
            return Some(Versions {
                ask: row.edited != Some(false) && path.exists(),
                output: Some(path.clone()),
                ..versions(vec![stage(2), stage(1), stage(3)])
            });
        }
        let side = match (base, ours) {
            (_, true) => stage(2),
            (_, false) if theirs => stage(3),
            _ => stage(1),
        };
        Some(versions(match (base, ours, theirs) {
            (_, true, true) => vec![stage(2), stage(3)],
            (true, true, _) | (true, _, true) => vec![stage(1), side],
            _ => vec![side, Locator::disk(&path)],
        }))
    }

    /// Why the file may not be ready to be marked as resolved, and what the index gets then. None
    /// if it is ready.
    pub(crate) fn doubt(&self, path: &str) -> Option<String> {
        let row = self.row(path)?;
        if row.state() != State::Unresolved {
            return None;
        }
        if self.on_disk(&row.conflict).is_none() {
            return Some("File not in the working tree. Its deletion will be staged.".to_string());
        }
        let reason = match row.marks {
            _ if !row.conflict.has_both_sides() => state_text(&row.conflict),
            _ if !row.conflict.is_file => "Not a regular file".to_string(),
            Marks::Present => "Conflict markers in the file".to_string(),
            Marks::Binary => "Binary file".to_string(),
            Marks::Absent if row.edited == Some(false) => "Not edited after the merge".to_string(),
            Marks::Absent => "No conflict markers in the file".to_string(),
            Marks::Unknown => "Conflict markers not checked".to_string(),
        };
        Some(format!(
            "{reason}. The file in the working tree will be staged."
        ))
    }

    /// Starts the Git command that resolves the conflict of a file.
    pub(crate) fn resolve(&mut self, path: &str, how: Resolution, ctx: &egui::Context) {
        if self.adding.is_some() {
            return;
        }
        let (sender, receiver) = channel();
        let (root, path, ctx) = (self.root.clone(), path.to_string(), ctx.clone());
        std::thread::spawn(move || {
            let result = match how {
                Resolution::Add => crate::external::git_add(&root, &path),
                Resolution::Take(theirs) => crate::external::git_take(&root, &path, theirs),
            };
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.adding = Some(receiver);
    }

    pub(crate) fn is_adding(&self) -> bool {
        self.adding.is_some()
    }

    /// Reads the list again once the Git command ended. Returns its result then.
    pub(crate) fn poll(&mut self) -> Option<Result<(), String>> {
        let result = self.adding.as_ref()?.try_recv().ok()?;
        self.adding = None;
        self.reload();
        Some(result)
    }

    /// Draws the list with its toolbar.
    pub(crate) fn show(&mut self, ui: &mut Ui) {
        self.keys(ui);
        self.toolbar(ui);
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return;
        }
        if self.rows.is_empty() {
            ui.centered_and_justified(|ui| ui.weak("No conflicts"));
            return;
        }
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
        self.column_headers(ui, row_height);
        self.show_rows(ui, row_height, false);
    }

    /// Draws the list for the panel at the left of a file.
    pub(crate) fn show_compact(&mut self, ui: &mut Ui) {
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
        self.show_rows(ui, row_height, true);
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let row = self.selected_row().map(|row| &self.rows[row]);
        let path = row.map(|row| row.conflict.path.clone());
        let unresolved = row.is_some_and(|row| row.state() != State::Resolved);
        let is_file = row.is_some_and(|row| row.conflict.is_file);
        let has_deletion = row.is_some_and(Row::has_deletion);
        let has_sides = row.is_some_and(Row::has_sides);
        let can_add = !self.is_adding();
        let mut rows = Rows::new(ui, "anydiff conflicts toolbar", |ui| {
            let resolve = egui::Button::new(format!("{}  Mark as resolved", icon::CHECK));
            if ui
                .add_enabled(unresolved && can_add, resolve)
                .on_hover_text("git add")
                .clicked()
            {
                self.resolve_request.clone_from(&path);
            }
            let open = egui::Button::new(format!("{}  Open", icon::GIT_MERGE));
            if ui.add_enabled(is_file, open).clicked() {
                self.open_request.clone_from(&path);
            }
        });
        rows.group(ui, false, |ui| {
            if ui
                .button(icon::ARROW_CLOCKWISE)
                .on_hover_text(Command::Refresh.hint("Refresh"))
                .clicked()
            {
                self.reload();
            }
        });
        rows.group(ui, true, |ui| {
            if let Some(operation) = &self.operation {
                ui.strong(operation.name);
            }
            let [count, total] = self.counts();
            let text = format!("{count} of {total} resolved");
            match total {
                0 => {}
                _ if count == total => {
                    ui.colored_label(State::Resolved.color(ui.visuals()), text);
                }
                _ => {
                    ui.label(text);
                }
            }
        });
        rows.group(ui, true, |ui| {
            if has_sides && let Some(theirs) = accept_buttons(ui, can_add) {
                self.side_request = path.clone().map(|path| (path, theirs));
            }
            let delete = egui::Button::new(format!("{}  Accept deletion", icon::TRASH));
            if has_deletion && ui.add_enabled(can_add, delete).clicked() {
                self.deletion_request.clone_from(&path);
            }
        });
        rows.rest(ui, |ui| {
            let root = self.root.display().to_string();
            ui.add(egui::Label::new(egui::RichText::new(root).weak()).truncate());
        });
        rows.finish(ui);
    }

    fn column_headers(&self, ui: &mut Ui, row_height: f32) {
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::hover());
        let visuals = ui.visuals();
        ui.painter().rect_filled(rect, 0.0, visuals.faint_bg_color);
        let font = egui::TextStyle::Body.resolve(ui.style());
        let [ours, theirs] = &self.names;
        let titles = [
            ("File", &None),
            ("Ours", ours),
            ("Theirs", theirs),
            ("Status", &None),
        ];
        for ((title, name), column) in titles.into_iter().zip(columns(rect)) {
            let painter = ui.painter().with_clip_rect(column);
            let pos = pos2(column.left() + 8.0, column.center().y);
            let color = visuals.strong_text_color();
            let drawn = painter.text(pos, Align2::LEFT_CENTER, title, font.clone(), color);
            if let Some(name) = name {
                let pos = pos2(drawn.right() + 8.0, column.center().y);
                let weak = visuals.weak_text_color();
                painter.text(pos, Align2::LEFT_CENTER, name, font.clone(), weak);
            }
        }
    }

    /// Draws the rows, as the panel at the left of a file if `compact`.
    fn show_rows(&mut self, ui: &mut Ui, row_height: f32, compact: bool) {
        // `show_rows` places the rows with the spacing of the ui it is given.
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt(("anydiff conflicts", compact));
        let view = self.views[usize::from(compact)];
        // The height is known after the first frame of the list.
        if view.1 > 0.0
            && std::mem::take(&mut self.scroll_to_selected)
            && let Some(row) = self.selected_row()
            && let Some(offset) = offset_to_row(view, row, self.rows.len(), row_height, compact)
        {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let selected = self.selected_row();
        let can_add = !self.is_adding();
        let (mut select, mut open, mut resolve, mut delete) = (None, None, None, None);
        let mut side = None;
        let output = scroll.show_rows(ui, row_height, self.rows.len(), |ui, range| {
            for index in range {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                let row = &self.rows[index];
                let conflict = &row.conflict;
                let is_selected = selected == Some(index);
                response.widget_info(|| {
                    let state = row.state().name();
                    let label = format!("{}, {}, {state}", conflict.path, conflict.state());
                    egui::WidgetInfo::selected(egui::Role::ListItem, true, is_selected, label)
                });
                let visuals = ui.visuals();
                let fill = if is_selected {
                    visuals.selection.bg_fill
                } else if response.hovered() {
                    visuals.widgets.hovered.weak_bg_fill
                } else if index % 2 == 1 && !compact {
                    visuals.faint_bg_color
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, 0.0, fill);
                match compact {
                    true => paint_compact_row(ui, rect, row, is_selected),
                    false => paint_row(ui, rect, row, is_selected),
                }
                response.context_menu(|ui| {
                    let button =
                        |text: &str, glyph: &str| egui::Button::new(format!("{glyph}  {text}"));
                    if ui
                        .add_enabled(conflict.is_file, button("Open", icon::GIT_MERGE))
                        .clicked()
                    {
                        open = Some(index);
                    }
                    let enabled = can_add && row.state() != State::Resolved;
                    if ui
                        .add_enabled(enabled, button("Mark as resolved", icon::CHECK))
                        .clicked()
                    {
                        resolve = Some(index);
                    }
                    if row.has_sides() {
                        let glyphs = [icon::ARROW_LEFT, icon::ARROW_RIGHT];
                        for (theirs, glyph) in glyphs.into_iter().enumerate() {
                            let button = button(ACCEPT_LABELS[theirs], glyph);
                            if ui.add_enabled(can_add, button).clicked() {
                                side = Some((index, theirs == 1));
                            }
                        }
                    }
                    if row.has_deletion()
                        && ui
                            .add_enabled(can_add, button("Accept deletion", icon::TRASH))
                            .clicked()
                    {
                        delete = Some(index);
                    }
                    ui.separator();
                    if ui.add(button("Copy relative path", icon::COPY)).clicked() {
                        ui.ctx().copy_text(conflict.path.clone());
                    }
                });
                if response.clicked() || response.secondary_clicked() {
                    select = Some(index);
                }
                let opens = match compact {
                    true => response.clicked(),
                    false => response.double_clicked(),
                };
                if opens && conflict.is_file {
                    open = Some(index);
                }
                let tip = match conflict.is_file {
                    true => conflict.path.clone(),
                    false => format!("{}\nNot a regular file", conflict.path),
                };
                response.on_hover_text(tip);
            }
        });
        let view = (output.state.clamped_offset().y, output.inner_rect.height());
        self.views[usize::from(compact)] = view;
        let path = |index: usize| self.rows[index].conflict.path.clone();
        let (select, open) = (select.map(path), open.map(path));
        let (resolve, delete) = (resolve.map(path), delete.map(path));
        let side = side.map(|(index, theirs)| (path(index), theirs));
        // The panel shows the file on the screen as the selected one.
        if let Some(path) = select.filter(|_| !compact) {
            self.selected = Some(path);
        }
        self.open_request = self.open_request.take().or(open);
        self.resolve_request = self.resolve_request.take().or(resolve);
        self.deletion_request = self.deletion_request.take().or(delete);
        self.side_request = self.side_request.take().or(side);
    }

    fn keys(&mut self, ui: &Ui) {
        // The keys belong to the question or the dialog above the list.
        if crate::app::dialog_is_open(ui.ctx()) {
            return;
        }
        if ui.input(|i| i.key_pressed(Key::F5)) {
            self.reload();
        }
        if self.rows.is_empty() || ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let (down, up, enter) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::Enter),
            )
        });
        if (down || up)
            && let Some(path) = self.neighbour(self.selected.as_deref(), down)
        {
            self.select(&path);
        }
        if enter {
            self.open_request.clone_from(&self.selected);
        }
    }
}

/// The columns of a row: the file, ours, theirs and the state.
fn columns(rect: Rect) -> [Rect; 4] {
    let side = (rect.width() * 0.18).clamp(80.0, 240.0);
    let file = (rect.width() - 2.0 * side - STATE_WIDTH).max(0.0);
    let mut left = rect.left();
    [file, side, side, STATE_WIDTH].map(|width| {
        let column = Rect::from_min_size(pos2(left, rect.top()), vec2(width, rect.height()));
        left += width;
        column.intersect(rect)
    })
}

/// Draws the icon and the name of a file, with its folder after it.
fn paint_name(ui: &Ui, rect: Rect, row: &Row, selected: bool) {
    let color = match row.state() == State::Resolved && !selected {
        true => ui.visuals().text_color(),
        false => ui.visuals().strong_text_color(),
    };
    let conflict = &row.conflict;
    let painter = ui.painter().with_clip_rect(rect);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let folder = conflict
        .path
        .rsplit_once('/')
        .map_or("", |(folder, _)| folder);
    let y = rect.center().y;
    let text = |x: f32, text: &str, font: egui::FontId, color: Color32| {
        painter.text(pos2(x, y), Align2::LEFT_CENTER, text, font, color)
    };
    text(rect.left() + 8.0, icon::FILE_TEXT, font.clone(), color);
    let name = text(rect.left() + 28.0, conflict.name(), font, color);
    let small = egui::TextStyle::Small.resolve(ui.style());
    let weak = ui.visuals().weak_text_color();
    text(name.right() + 8.0, folder, small, weak);
}

fn paint_row(ui: &Ui, rect: Rect, row: &Row, selected: bool) {
    let visuals = ui.visuals();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let colors = StatusColors::new(visuals.dark_mode);
    let [file, ours, theirs, state] = columns(rect);
    paint_name(ui, file, row, selected);
    let cell = |column: Rect, text: &str, color: Color32| {
        let pos = pos2(column.left() + 8.0, column.center().y);
        let painter = ui.painter().with_clip_rect(column);
        painter.text(pos, Align2::LEFT_CENTER, text, font.clone(), color);
    };
    let [base, left, right] = row.conflict.stages.map(|stage| stage.is_some());
    for (column, exists) in [(ours, left), (theirs, right)] {
        let (text, color) = match (base, exists) {
            (true, true) => ("Modified", colors.modified),
            (true, false) => ("Deleted", colors.deleted),
            (false, true) => ("Added", colors.added),
            (false, false) => continue,
        };
        // These colors are hard to read on a selected row.
        let color = match selected {
            true => visuals.strong_text_color(),
            false => color,
        };
        cell(column, text, color);
    }
    let now = row.state();
    let text = format!("{}  {}", now.glyph(), now.name());
    let color = match selected {
        true => visuals.strong_text_color(),
        false => now.color(visuals),
    };
    cell(state, &text, color);
}

fn paint_compact_row(ui: &Ui, rect: Rect, row: &Row, selected: bool) {
    let (name, state) = rect.split_left_right_at_x(rect.right() - 26.0);
    paint_name(ui, name, row, selected);
    let now = row.state();
    ui.painter().text(
        state.center(),
        Align2::CENTER_CENTER,
        now.glyph(),
        egui::TextStyle::Body.resolve(ui.style()),
        now.color(ui.visuals()),
    );
}

/// The state of a conflict as the start of a sentence.
pub(crate) fn state_text(conflict: &Conflict) -> String {
    let state = conflict.state();
    format!("{}{}", state[..1].to_uppercase(), &state[1..])
}

/// The path of a file on disk, with the separators of the system.
fn disk_path(root: &Path, conflict: &Conflict) -> PathBuf {
    root.join(Path::new(&conflict.path).components().collect::<PathBuf>())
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
