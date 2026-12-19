//! The panel with the commits that changed a file or a folder.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use anydiff_core::{HistoryEntry, HistoryOptions, Locator, Source};
use egui::Ui;

/// Most commits listed.
const MAX_ENTRIES: usize = 1000;

/// Length of the commit ids in the locators of the comparisons, enough to be unique.
const SHORT_ID: usize = 12;

type Listed = Result<(Vec<HistoryEntry>, PathBuf, bool), String>;

/// What a click in the panel asks for.
pub enum PanelAction {
    None,
    /// Compare the commit of an entry with its parent.
    Open(usize),
    Close,
}

pub struct HistoryPanel {
    /// The file or folder whose history this is.
    pub locator: Locator,
    /// The history is of a folder: an entry opens a comparison of folders.
    pub folder: bool,
    loading: Option<Receiver<Listed>>,
    pub entries: Vec<HistoryEntry>,
    /// The working tree that the paths of the entries are relative to.
    root: PathBuf,
    pub error: Option<String>,
    pub selected: Option<usize>,
}

impl HistoryPanel {
    /// Starts listing the history of a file, or of a folder, on a background thread.
    pub fn load(locator: Locator, folder: bool, ctx: &egui::Context) -> HistoryPanel {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        let job = locator.clone();
        std::thread::spawn(move || {
            let _ = sender.send(list(&job));
            ctx.request_repaint();
        });
        HistoryPanel {
            locator,
            folder,
            loading: Some(receiver),
            entries: Vec::new(),
            root: PathBuf::new(),
            error: None,
            selected: None,
        }
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Takes the list when the background thread has it.
    pub fn poll(&mut self) {
        if let Some(receiver) = &self.loading
            && let Ok(result) = receiver.try_recv()
        {
            self.loading = None;
            match result {
                Ok((entries, root, folder)) => {
                    self.entries = entries;
                    self.root = root;
                    self.folder = folder;
                }
                Err(error) => self.error = Some(error),
            }
        }
    }

    /// The two versions of the file that an entry compares: before and after its commit,
    /// or `HEAD` and the index for the staged changes.
    /// The version before a commit that added the file does not exist.
    pub fn sides(&self, index: usize) -> Option<[Locator; 2]> {
        let entry = self.entries.get(index)?;
        // The paths of the entries have `/` between folders: the separators of the system here.
        let native = |path: &str| -> PathBuf {
            self.root
                .join(std::path::Path::new(path).components().collect::<PathBuf>())
        };
        let path = native(&entry.path);
        // Before a rename: the old path of the file, or the path of the folder in the entry
        // before it in time.
        let old_path = if self.folder {
            self.entries
                .get(index + 1)
                .map_or_else(|| path.clone(), |older| native(&older.path))
        } else {
            entry
                .changes
                .first()
                .and_then(|change| change.left.as_ref())
                .map_or_else(|| path.clone(), |old| native(&old.path))
        };
        Some(match &entry.commit {
            Some(commit) => {
                let id = short(&commit.id.to_string());
                let parent = match commit.parents.first() {
                    Some(parent) => short(&parent.to_string()),
                    None => format!("{id}^"),
                };
                [
                    Locator::at_rev(old_path, &parent),
                    Locator::at_rev(path, &id),
                ]
            }
            None => [
                Locator::at_rev(old_path, "HEAD"),
                Locator::at_rev(path, "index"),
            ],
        })
    }

    /// Draws the panel. Returns what a click asks for.
    pub fn show(&mut self, ui: &mut Ui) -> PanelAction {
        use egui_phosphor::regular as icon;
        let mut action = PanelAction::None;
        ui.horizontal(|ui| {
            ui.strong(format!("{}  History", icon::CLOCK_COUNTER_CLOCKWISE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(icon::X).frame(false))
                    .on_hover_text("Close the history")
                    .clicked()
                {
                    action = PanelAction::Close;
                }
            });
        });
        let name = self
            .locator
            .path
            .file_name()
            .map_or_else(|| self.locator.to_string(), |n| n.to_string_lossy().into());
        ui.weak(name).on_hover_text(self.locator.to_string());
        ui.separator();
        if self.loading.is_some() {
            ui.spinner();
            return action;
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            return action;
        }
        if self.entries.is_empty() {
            ui.weak(if self.folder {
                "No commit changed this folder."
            } else {
                "No commit changed this file."
            });
            return action;
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, entry) in self.entries.iter().enumerate() {
                    let (title, detail) = match &entry.commit {
                        Some(commit) => (
                            commit.summary.clone(),
                            format!(
                                "{}  {}  {}",
                                &commit.id.to_string()[..8],
                                &commit.date_time()[..10],
                                commit.author_name
                            ),
                        ),
                        None => ("Staged changes".to_string(), "index".to_string()),
                    };
                    let selected = self.selected == Some(index);
                    let mut job = egui::text::LayoutJob::default();
                    let visuals = ui.visuals();
                    job.append(
                        &title,
                        0.0,
                        egui::TextFormat::simple(
                            egui::TextStyle::Body.resolve(ui.style()),
                            visuals.strong_text_color(),
                        ),
                    );
                    job.append(
                        &format!("\n{detail}"),
                        0.0,
                        egui::TextFormat::simple(
                            egui::TextStyle::Small.resolve(ui.style()),
                            visuals.weak_text_color(),
                        ),
                    );
                    let response = ui
                        .add(
                            egui::Button::selectable(selected, job)
                                .wrap_mode(egui::TextWrapMode::Wrap)
                                .min_size(egui::vec2(ui.available_width(), 0.0)),
                        )
                        .on_hover_text(entry_tip(entry));
                    if response.clicked() {
                        self.selected = Some(index);
                        action = PanelAction::Open(index);
                    }
                }
            });
        action
    }
}

/// Lists the history of a file, with the root of its working tree.
fn list(locator: &Locator) -> Listed {
    let source = Source::open(locator).map_err(|e| e.to_string())?;
    let options = HistoryOptions {
        max_entries: Some(MAX_ENTRIES),
        ..HistoryOptions::default()
    };
    let entries = anydiff_core::history::history(&source, &options).map_err(|e| e.to_string())?;
    let root = source
        .repository_root()
        .ok_or_else(|| format!("{locator} is not in a Git repository"))?;
    Ok((entries, root, source.kind() == anydiff_core::NodeKind::Dir))
}

fn short(id: &str) -> String {
    id[..SHORT_ID.min(id.len())].to_string()
}

/// The full commit id, date, author and path of an entry.
fn entry_tip(entry: &HistoryEntry) -> String {
    match &entry.commit {
        Some(commit) => format!(
            "{}\n{}\n{} <{}>\n{}",
            commit.id,
            commit.date_time(),
            commit.author_name,
            commit.author_email,
            entry.path
        ),
        None => format!("Staged changes\n{}", entry.path),
    }
}
