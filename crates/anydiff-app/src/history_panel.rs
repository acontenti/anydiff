//! The panel with the commits that changed a file or a folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use anydiff_core::{
    CommitDetails, CommitInfo, CompareOptions, HistoryOptions, Locator, ObjectId, Pair, Repository,
    Rev, Source,
};
use egui::text::{LayoutJob, TextFormat};
use egui::{RichText, Ui};

use crate::ref_names::RefNames;

/// Most commits listed.
const MAX_ENTRIES: usize = 1000;
/// Most files listed in the details of a commit.
const MAX_FILES: usize = 500;
/// Width of the names of the fields in the details of a commit.
const FIELD_WIDTH: f32 = 72.0;
/// Length of the commit ids in the locators of the comparisons, enough to be unique.
const SHORT_ID: usize = 12;
/// A history that was read faster than this is read again when the window gets the focus.
const QUICK: Duration = Duration::from_millis(700);

/// What a click in the panel asks for.
pub enum PanelAction {
    None,
    /// Compare the version of an entry with the one before it.
    Open(usize),
    /// Compare a file of the selected entry with its version before it.
    OpenFile([Locator; 2]),
    Close,
}

/// A point of the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Point {
    /// The files on disk, against the index.
    Unstaged,
    /// The index, against `HEAD`.
    Staged,
    /// A commit, against its first parent.
    Commit(CommitInfo),
}

pub struct PanelEntry {
    pub point: Point,
    /// Path of the file or folder at this point, relative to the working tree.
    path: String,
    /// Path before this point. None if it was not there.
    old_path: Option<String>,
    changes: Vec<Pair>,
    /// The history can end here too early, as `HistoryEntry::missing_content`.
    missing_content: bool,
}

struct Listed {
    entries: Vec<PanelEntry>,
    /// The working tree that the paths of the entries are relative to.
    root: PathBuf,
    folder: bool,
    repo: Arc<Repository>,
    names: RefNames,
    /// The changes that are not committed are looked for too.
    with_uncommitted: bool,
    took: Duration,
}

type Files = Result<Vec<Pair>, String>;

/// What the lower part of the panel shows about a commit.
struct Details {
    id: ObjectId,
    text: Result<CommitDetails, String>,
    loading: Option<Receiver<Files>>,
    files: Files,
}

pub struct HistoryPanel {
    /// The file or folder whose history this is.
    pub locator: Locator,
    /// The history is of a folder: an entry opens a comparison of folders.
    pub folder: bool,
    loading: Option<Receiver<Result<Listed, String>>>,
    listed: Option<Listed>,
    pub error: Option<String>,
    pub selected: Option<usize>,
    details: Option<Details>,
    /// The window had the focus in the frame before.
    focused: bool,
}

impl HistoryPanel {
    /// Starts listing the history of a file, or of a folder, on a background thread.
    pub fn load(locator: Locator, folder: bool, ctx: &egui::Context) -> HistoryPanel {
        let mut panel = HistoryPanel {
            locator,
            folder,
            loading: None,
            listed: None,
            error: None,
            selected: None,
            details: None,
            focused: true,
        };
        panel.reload(ctx);
        panel
    }

    /// Lists the history again. The old list stays until the new one is there.
    fn reload(&mut self, ctx: &egui::Context) {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        let job = self.locator.clone();
        std::thread::spawn(move || {
            let _ = sender.send(list(&job));
            ctx.request_repaint();
        });
        self.loading = Some(receiver);
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
            || self
                .details
                .as_ref()
                .is_some_and(|details| details.loading.is_some())
    }

    pub fn entries(&self) -> &[PanelEntry] {
        self.listed.as_ref().map_or(&[], |listed| &listed.entries)
    }

    /// Takes the lists when the background threads have them.
    pub fn poll(&mut self) {
        if let Some(receiver) = &self.loading
            && let Ok(result) = receiver.try_recv()
        {
            self.loading = None;
            match result {
                Ok(listed) => {
                    self.folder = listed.folder;
                    let selected = self
                        .selected
                        .and_then(|index| self.entries().get(index))
                        .map(|entry| entry.point.clone());
                    self.selected = selected
                        .and_then(|point| listed.entries.iter().position(|e| e.point == point));
                    self.listed = Some(listed);
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(details) = &mut self.details
            && let Some(receiver) = &details.loading
            && let Ok(files) = receiver.try_recv()
        {
            details.loading = None;
            details.files = files;
        }
    }

    /// The two versions that an entry compares: before and after it.
    /// The version before a commit that added the file does not exist.
    pub fn sides(&self, index: usize) -> Option<[Locator; 2]> {
        let entry = self.entries().get(index)?;
        let old_path = entry.old_path.as_deref().unwrap_or(&entry.path);
        self.versions(&entry.point, old_path, &entry.path)
    }

    fn versions(&self, point: &Point, old_path: &str, path: &str) -> Option<[Locator; 2]> {
        let root = &self.listed.as_ref()?.root;
        let (old, new) = (in_root(root, old_path), in_root(root, path));
        Some(match point {
            Point::Unstaged => [Locator::at_rev(old, "index"), Locator::disk(new)],
            Point::Staged => [Locator::at_rev(old, "HEAD"), Locator::at_rev(new, "index")],
            Point::Commit(commit) => commit_versions(root, commit, old_path, path),
        })
    }

    /// Draws the panel. `show_details` is whether the lower part with the details is open.
    /// Returns what a click asks for.
    pub fn show(&mut self, ui: &mut Ui, show_details: &mut bool) -> PanelAction {
        use egui_phosphor::regular as icon;
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(true));
        let quick = self.listed.as_ref().is_some_and(|l| l.took < QUICK);
        let mut reload = focused && !self.focused && quick;
        self.focused = focused;
        let mut action = PanelAction::None;
        ui.horizontal(|ui| {
            ui.strong(format!("{}  History", icon::CLOCK_COUNTER_CLOCKWISE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(icon::X).frame(false))
                    .on_hover_text("Close")
                    .clicked()
                {
                    action = PanelAction::Close;
                }
                reload |= ui
                    .add(egui::Button::new(icon::ARROW_CLOCKWISE).frame(false))
                    .on_hover_text("Refresh")
                    .clicked();
            });
        });
        if reload && self.loading.is_none() {
            self.reload(ui.ctx());
        }
        let name = self
            .locator
            .path
            .file_name()
            .map_or_else(|| self.locator.to_string(), |n| n.to_string_lossy().into());
        ui.weak(name).on_hover_text(self.locator.to_string());
        if let Some(error) = &self.error {
            ui.separator();
            ui.colored_label(ui.visuals().error_fg_color, error);
            return action;
        }
        if self.listed.is_none() {
            ui.separator();
            ui.spinner();
            return action;
        }
        if let Some(clicked) = self.details_panel(ui, show_details) {
            action = clicked;
        }
        ui.separator();
        if let Some(index) = self.list(ui) {
            self.select(index, ui.ctx());
            action = PanelAction::Open(index);
        }
        action
    }

    /// Draws the entries. Returns the one that was clicked.
    fn list(&self, ui: &mut Ui) -> Option<usize> {
        let listed = self.listed.as_ref()?;
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let uncommitted = listed
                    .entries
                    .iter()
                    .take_while(|entry| !matches!(entry.point, Point::Commit(_)))
                    .count();
                if uncommitted > 0 {
                    ui.weak(RichText::new("Uncommitted").small());
                } else if listed.with_uncommitted {
                    ui.weak(RichText::new("No uncommitted changes").small());
                }
                for (index, entry) in listed.entries.iter().enumerate() {
                    if index == uncommitted && listed.with_uncommitted {
                        ui.add_space(4.0);
                        ui.weak(RichText::new("Commits").small());
                    }
                    let selected = self.selected == Some(index);
                    let job = entry_text(ui, entry, listed, selected);
                    let response = ui.add(
                        egui::Button::selectable(selected, job)
                            .wrap_mode(egui::TextWrapMode::Wrap)
                            .min_size(egui::vec2(ui.available_width(), 0.0)),
                    );
                    if response.clicked() {
                        clicked = Some(index);
                    }
                }
                if listed.entries.iter().any(|entry| entry.missing_content) {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(
                        "Partial clone: history before a rename may be missing. Run git fetch --refetch --no-filter to get all files.",
                    ).small().weak()).wrap());
                }
                if listed.entries.len() == uncommitted {
                    ui.weak(if self.folder {
                        "No commits for this folder"
                    } else {
                        "No commits for this file"
                    });
                }
            });
        clicked
    }

    /// Selects an entry, and starts reading the details of its commit.
    fn select(&mut self, index: usize, ctx: &egui::Context) {
        self.selected = Some(index);
        let Some(listed) = &self.listed else {
            return;
        };
        let Some(Point::Commit(commit)) = listed.entries.get(index).map(|e| &e.point) else {
            return;
        };
        if self.details.as_ref().is_some_and(|d| d.id == commit.id) {
            return;
        }
        let (sender, receiver) = channel();
        let (repo, id, ctx) = (Arc::clone(&listed.repo), commit.id, ctx.clone());
        let text = repo.details(id).map_err(|e| e.to_string());
        std::thread::spawn(move || {
            let _ = sender.send(repo.changes(id).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        self.details = Some(Details {
            id,
            text,
            loading: Some(receiver),
            files: Ok(Vec::new()),
        });
    }

    /// Draws the lower part of the panel: a header that opens and closes it, and the details of
    /// the selected entry. Returns what a click in it asks for.
    fn details_panel(&mut self, ui: &mut Ui, open: &mut bool) -> Option<PanelAction> {
        use egui_phosphor::regular as icon;
        let height = ui.available_height();
        let panel = egui::Panel::bottom("anydiff history details").frame(
            egui::Frame::new().inner_margin(egui::Margin {
                top: 4,
                ..egui::Margin::ZERO
            }),
        );
        let panel = if *open {
            panel
                .resizable(true)
                .default_size(height * 0.5)
                .size_range(60.0..=(height - 80.0).max(60.0))
        } else {
            panel.resizable(false)
        };
        let mut jump = None;
        let action = panel
            .show(ui, |ui| {
                let caret = if *open {
                    icon::CARET_DOWN
                } else {
                    icon::CARET_RIGHT
                };
                let header = egui::Button::new(RichText::new(format!("{caret}  Details")).strong())
                    .frame(false)
                    .min_size(egui::vec2(ui.available_width(), 0.0));
                let tip = if *open {
                    "Hide commit details"
                } else {
                    "Show commit details"
                };
                if ui.add(header).on_hover_text(tip).clicked() {
                    *open = !*open;
                }
                if !*open {
                    return None;
                }
                egui::ScrollArea::vertical()
                    .id_salt("anydiff history details text")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.details_text(ui, &mut jump))
                    .inner
            })
            .inner;
        if let Some(index) = jump {
            self.select(index, ui.ctx());
            return Some(PanelAction::Open(index));
        }
        action
    }

    fn details_text(&self, ui: &mut Ui, jump: &mut Option<usize>) -> Option<PanelAction> {
        let listed = self.listed.as_ref()?;
        let Some(entry) = self.selected.and_then(|index| listed.entries.get(index)) else {
            ui.weak("No commit selected");
            return None;
        };
        let commit = match &entry.point {
            Point::Commit(commit) => commit,
            Point::Unstaged | Point::Staged => {
                ui.strong(uncommitted_name(&entry.point));
                ui.add(egui::Label::new(match entry.point {
                    Point::Unstaged => "Differences between the index and the working tree",
                    _ => "Differences between HEAD and the index",
                }));
                return self.files(ui, entry, &entry.changes);
            }
        };
        let details = self.details.as_ref().filter(|d| d.id == commit.id)?;
        let mut names = LayoutJob::default();
        listed.names.append_to(&mut names, ui, commit.id);
        if !names.is_empty() {
            ui.label(names);
        }
        let message = match &details.text {
            Ok(text) => text.message.as_str(),
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                commit.summary.as_str()
            }
        };
        let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
        ui.add(egui::Label::new(RichText::new(subject).strong()).wrap());
        let body = body.trim();
        if !body.is_empty() {
            ui.add_space(4.0);
            ui.add(egui::Label::new(body).wrap());
        }
        ui.add_space(6.0);
        // A column of names at the left of the values
        let field = |ui: &mut Ui, name: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal_top(|ui| {
                let size = egui::vec2(FIELD_WIDTH, ui.text_style_height(&egui::TextStyle::Body));
                ui.allocate_ui_with_layout(
                    size,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_size(size);
                        ui.weak(name);
                    },
                );
                ui.vertical(|ui| add(ui));
            });
        };
        field(ui, "Commit", &mut |ui| {
            let id = commit.id.to_string();
            ui.add(egui::Label::new(RichText::new(&id).monospace()).wrap());
            if ui
                .link(format!("{}  Copy hash", egui_phosphor::regular::COPY))
                .clicked()
            {
                ui.ctx().copy_text(id);
            }
        });
        let person = |ui: &mut Ui, name: &str, email: &str, date: &str| {
            ui.add(egui::Label::new(format!("{name} <{email}>")).wrap());
            ui.label(readable_date(date));
        };
        let authored = commit.date_time();
        field(ui, "Author", &mut |ui| {
            person(ui, &commit.author_name, &commit.author_email, &authored);
        });
        if let Ok(text) = &details.text
            && (&text.committer_name, &text.committer_email, &text.committed)
                != (&commit.author_name, &commit.author_email, &authored)
        {
            field(ui, "Committer", &mut |ui| {
                person(
                    ui,
                    &text.committer_name,
                    &text.committer_email,
                    &text.committed,
                );
            });
        }
        if !commit.parents.is_empty() {
            let name = if commit.parents.len() == 1 {
                "Parent"
            } else {
                "Parents"
            };
            field(ui, name, &mut |ui| {
                ui.horizontal_wrapped(|ui| {
                    for parent in &commit.parents {
                        let text = RichText::new(short(*parent)).monospace();
                        let index = listed.entries.iter().position(
                            |e| matches!(&e.point, Point::Commit(commit) if commit.id == *parent),
                        );
                        match index {
                            Some(index) => {
                                if ui.link(text).on_hover_text("Go to this commit").clicked() {
                                    *jump = Some(index);
                                }
                            }
                            None => {
                                ui.label(text);
                            }
                        }
                    }
                });
            });
        }
        ui.add_space(6.0);
        match (&details.loading, &details.files) {
            (Some(_), _) => {
                ui.spinner();
                None
            }
            (None, Ok(files)) => self.files(ui, entry, files),
            (None, Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                None
            }
        }
    }

    /// Draws the changed files of the selected entry. A click on one compares it.
    fn files(&self, ui: &mut Ui, entry: &PanelEntry, files: &[Pair]) -> Option<PanelAction> {
        let mut action = None;
        ui.weak(
            RichText::new(match files.len() {
                0 => "No files changed".to_string(),
                1 => "1 file changed".to_string(),
                count => format!("{count} files changed"),
            })
            .small(),
        );
        let dark = ui.visuals().dark_mode;
        for pair in files.iter().take(MAX_FILES) {
            let (code, color) = crate::folder_view::status_code(pair.status, pair.similarity, dark);
            let path = pair.path();
            let mut job = LayoutJob::default();
            let small = egui::TextStyle::Small.resolve(ui.style());
            job.append(&format!("{code}  "), 0.0, TextFormat::simple(small, color));
            let body = egui::TextStyle::Body.resolve(ui.style());
            let shown = path == entry.path;
            let color = if shown {
                ui.visuals().selection.stroke.color
            } else {
                ui.visuals().text_color()
            };
            job.append(path, 0.0, TextFormat::simple(body, color));
            let old = pair.left.as_ref().map_or(path, |left| left.path.as_str());
            let tip = if old == path {
                path.to_string()
            } else {
                format!("{old}\n{path}")
            };
            let button = egui::Button::selectable(shown, job)
                .wrap_mode(egui::TextWrapMode::Wrap)
                .min_size(egui::vec2(ui.available_width(), 0.0));
            if ui.add(button).on_hover_text(tip).clicked()
                && let Some(sides) = self.versions(&entry.point, old, path)
            {
                action = Some(PanelAction::OpenFile(sides));
            }
        }
        if files.len() > MAX_FILES {
            ui.weak(format!("and {} more", files.len() - MAX_FILES));
        }
        action
    }
}

fn uncommitted_name(point: &Point) -> &'static str {
    match point {
        Point::Unstaged => "Unstaged changes",
        _ => "Staged changes",
    }
}

/// The two lines of an entry: its names and title, then its id, date and author.
fn entry_text(ui: &Ui, entry: &PanelEntry, listed: &Listed, selected: bool) -> LayoutJob {
    use egui_phosphor::regular as icon;
    let visuals = ui.visuals();
    let body = egui::TextStyle::Body.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    let strong = TextFormat::simple(body, visuals.strong_text_color());
    let weak = if selected {
        visuals.selection.stroke.color
    } else {
        visuals.weak_text_color()
    };
    let weak = TextFormat::simple(small, weak);
    let mut job = LayoutJob::default();
    let detail = match &entry.point {
        Point::Commit(commit) => {
            listed.names.append_to(&mut job, ui, commit.id);
            job.append(&commit.summary, 0.0, strong);
            format!(
                "{}  {}  {}",
                &commit.id.to_string()[..8],
                &commit.date_time()[..10],
                commit.author_name
            )
        }
        point => {
            let glyph = match point {
                Point::Unstaged => icon::PENCIL_SIMPLE,
                _ => icon::STACK,
            };
            let title = format!("{glyph}  {}", uncommitted_name(point));
            job.append(&title, 0.0, strong);
            match (listed.folder, entry.changes.len()) {
                (false, _) if entry.old_path.is_none() => "New file".to_string(),
                (false, _) => "Modified".to_string(),
                (true, 1) => "1 file".to_string(),
                (true, count) => format!("{count} files"),
            }
        }
    };
    job.append(&format!("\n{detail}"), 0.0, weak);
    job
}

/// Lists the changes of a file or folder that are not committed, then its commits.
fn list(locator: &Locator) -> Result<Listed, String> {
    let start = Instant::now();
    let text = |e: anydiff_core::Error| e.to_string();
    let (repo, rel) = Repository::discover(&locator.path).map_err(text)?;
    let options = HistoryOptions {
        max_entries: Some(MAX_ENTRIES),
        ..HistoryOptions::default()
    };
    let source = Source::open(locator).map_err(text)?;
    let mut entries = Vec::new();
    let with_uncommitted = matches!(locator.rev, None | Some(Rev::Index));
    let mut from = Some(source);
    if locator.rev.is_none()
        && let Some(disk) = from.take()
    {
        let changes = anydiff_core::history::unstaged_changes(&disk, &CompareOptions::default())
            .map_err(text)?;
        let index = Source::open(&Locator::at_rev(&locator.path, "index")).ok();
        if !changes.is_empty() {
            entries.push(PanelEntry {
                point: Point::Unstaged,
                path: rel.clone(),
                old_path: index.is_some().then(|| rel.clone()),
                changes,
                missing_content: false,
            });
        }
        // A file that is not in the index can be in HEAD, as after git rm --cached.
        from = index.or_else(|| Source::open(&Locator::at_rev(&locator.path, "HEAD")).ok());
    }
    let folder = match &from {
        Some(source) => source.kind() == anydiff_core::NodeKind::Dir,
        None => locator.path.is_dir(),
    };
    if let Some(source) = from {
        let history = anydiff_core::history::history(&source, &options).map_err(text)?;
        entries.extend(history.into_iter().map(|entry| PanelEntry {
            point: entry.commit.map_or(Point::Staged, Point::Commit),
            path: entry.path,
            old_path: entry.old_path,
            changes: entry.changes,
            missing_content: entry.missing_content,
        }));
    }
    let names = RefNames::new(&repo, &repo.references().unwrap_or_default());
    Ok(Listed {
        entries,
        root: repo.root().to_path_buf(),
        folder,
        repo: Arc::new(repo),
        names,
        with_uncommitted,
        took: start.elapsed(),
    })
}

/// A path of a repository, which has `/` between folders, with the separators of the system.
fn in_root(root: &Path, path: &str) -> PathBuf {
    root.join(Path::new(path).components().collect::<PathBuf>())
}

/// A file in the first parent of a commit and in the commit. The version before a commit without
/// a parent does not exist.
pub(crate) fn commit_versions(
    root: &Path,
    commit: &CommitInfo,
    old_path: &str,
    path: &str,
) -> [Locator; 2] {
    let id = short(commit.id);
    let parent = match commit.parents.first() {
        Some(parent) => short(*parent),
        None => format!("{id}^"),
    };
    [
        Locator::at_rev(in_root(root, old_path), &parent),
        Locator::at_rev(in_root(root, path), &id),
    ]
}

pub(crate) fn short(id: ObjectId) -> String {
    let id = id.to_string();
    id[..SHORT_ID.min(id.len())].to_string()
}

/// `2026-01-31T14:05:09+01:00` as `2026-01-31 14:05:09 +01:00`.
pub(crate) fn readable_date(date: &str) -> String {
    match (date.get(..10), date.get(11..19), date.get(19..)) {
        (Some(day), Some(time), Some(zone)) => format!("{day} {time} {zone}"),
        _ => date.to_string(),
    }
}
