use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use anydiff_core::compare::compare;
use anydiff_core::content::decode;
use anydiff_core::{CompareOptions, DiffOptions, Entry, Locator, NodeKind, Rev, Source};
use egui::{Key, Ui};

use crate::file_view::{FileView, ViewMode};
use crate::folder_view::FolderView;
use crate::pane::FileInput;
use crate::theme;
use crate::window;

/// What the background thread loaded.
/// A value moves once from the loading thread, so its size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Loaded {
    Files(FileInput, FileInput),
    Folders(Box<FolderInput>),
    Merge(Box<MergeInput>),
}

/// The left and right sides of a merge, the result file and the merge of their texts.
pub struct MergeInput {
    pub left: FileInput,
    pub right: FileInput,
    /// The file to save the result to. Its content is the base, for the encoding and line breaks.
    pub result: FileInput,
    pub merge: anydiff_core::Merge,
}

/// Two folders and their comparison.
pub struct FolderInput {
    pub left: Source,
    pub right: Source,
    pub comparison: anydiff_core::Comparison,
}

struct Folders {
    view: FolderView,
    left: Source,
    right: Source,
}

enum Screen {
    Loading(Receiver<Result<Loaded, String>>),
    Error(String),
    Ready {
        folders: Option<Box<Folders>>,
        /// A file comparison shown over the folder view.
        file: Option<Box<FileView>>,
    },
}

/// An action that waits for an answer about unsaved edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Back,
    Close,
}

pub struct App {
    screen: Screen,
    /// Error from opening a file of the folder view.
    message: Option<String>,
    pending: Option<Pending>,
    /// The user chose to close the window.
    closing: bool,
    /// Fonts and style are set.
    styled: bool,
    logo: Option<egui::TextureHandle>,
    /// Options of every file comparison that opens.
    options: DiffOptions,
    /// Set every frame to whether the merge succeeded, for the process that waits for the window.
    merge_outcome: Option<Arc<AtomicBool>>,
}

impl App {
    /// Starts loading both sides on a background thread.
    pub fn new(left: Locator, right: Locator, options: DiffOptions, ctx: &egui::Context) -> App {
        App::loading(options, ctx, move || load(&left, &right))
    }

    /// Starts loading the three sides of a merge on a background thread.
    /// The result is saved to `output`.
    pub fn new_merge(
        sides: [Locator; 3],
        output: PathBuf,
        options: DiffOptions,
        ctx: &egui::Context,
    ) -> App {
        App::loading(options, ctx, move || load_merge(&sides, output, &options))
    }

    fn loading(
        options: DiffOptions,
        ctx: &egui::Context,
        load: impl FnOnce() -> Result<Loaded, String> + Send + 'static,
    ) -> App {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(load());
            ctx.request_repaint();
        });
        App {
            screen: Screen::Loading(receiver),
            message: None,
            pending: None,
            closing: false,
            styled: false,
            logo: None,
            options,
            merge_outcome: None,
        }
    }

    /// An app with both sides already loaded.
    pub fn from_loaded(loaded: Loaded) -> App {
        App {
            screen: screen_for(loaded, DiffOptions::default()),
            message: None,
            pending: None,
            closing: false,
            styled: false,
            logo: None,
            options: DiffOptions::default(),
            merge_outcome: None,
        }
    }

    /// Sets the view mode of the file view, if a file view is open.
    pub fn set_view_mode(&mut self, mode: ViewMode) {
        if let Screen::Ready {
            file: Some(view), ..
        } = &mut self.screen
        {
            view.mode = mode;
        }
    }

    /// The folder view, if both sides are folders.
    pub fn folder_view(&mut self) -> Option<&mut FolderView> {
        match &mut self.screen {
            Screen::Ready {
                folders: Some(folders),
                ..
            } => Some(&mut folders.view),
            _ => None,
        }
    }

    /// The file view, if one is shown.
    pub fn file_view(&mut self) -> Option<&mut FileView> {
        match &mut self.screen {
            Screen::Ready {
                file: Some(view), ..
            } => Some(view),
            _ => None,
        }
    }

    /// True if the file view has edits that are not saved.
    pub fn has_unsaved_edits(&self) -> bool {
        matches!(&self.screen, Screen::Ready { file: Some(view), .. } if view.is_dirty())
    }

    /// True while a file comparison is shown.
    pub fn shows_file(&self) -> bool {
        matches!(self.screen, Screen::Ready { file: Some(_), .. })
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if let Screen::Loading(receiver) = &self.screen
            && let Ok(result) = receiver.try_recv()
        {
            self.screen = match result {
                Ok(loaded) => screen_for(loaded, self.options),
                Err(message) => Screen::Error(message),
            };
        }
        let ctx = ui.ctx().clone();
        if !self.styled {
            theme::setup(&ctx);
            self.styled = true;
        }
        if ctx.input(|i| i.viewport().close_requested())
            && !self.closing
            && self.has_unsaved_edits()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        if let (
            Some(outcome),
            Screen::Ready {
                file: Some(view), ..
            },
        ) = (&self.merge_outcome, &self.screen)
        {
            outcome.store(view.merge_succeeded(), Ordering::Relaxed);
        }
        let window = ui.max_rect();
        let back = self.title_bar(ui);
        let message = &mut self.message;
        let pending = &mut self.pending;
        let options = self.options;
        egui::CentralPanel::default().show(ui, |ui| match &mut self.screen {
            Screen::Loading(_) => {
                ui.centered_and_justified(|ui| ui.spinner());
            }
            Screen::Error(text) => {
                ui.centered_and_justified(|ui| {
                    ui.colored_label(ui.visuals().error_fg_color, text.as_str())
                });
            }
            Screen::Ready { folders, file } => {
                if let Some(view) = file {
                    let back = folders.is_some()
                        && (back
                            || (!view.uses_escape() && ui.input(|i| i.key_pressed(Key::Escape))));
                    if back && view.is_dirty() {
                        *pending = Some(Pending::Back);
                    } else if back {
                        *file = None;
                    } else {
                        view.show(ui);
                    }
                    return;
                }
                if let Some(folders) = folders {
                    if let Some(text) = message.as_ref() {
                        ui.colored_label(ui.visuals().error_fg_color, text.as_str());
                    }
                    folders.view.show(ui);
                    if let Some(index) = folders.view.expand_request.take() {
                        match equal_folder_files(folders, index) {
                            Ok(files) => folders.view.expand_equal_folder(index, files),
                            Err(error) => *message = Some(error),
                        }
                    }
                    if let Some(index) = folders.view.open_request.take() {
                        match open_pair(folders, index, options) {
                            Ok(view) => {
                                *file = Some(Box::new(view));
                                *message = None;
                            }
                            Err(error) => *message = Some(error),
                        }
                    }
                }
            }
        });
        self.ask_about_unsaved_edits(&ctx);
        window::resize_edges(ui, window);
    }

    /// Draws the title bar, which replaces the bar of the system: the logo, the way back to
    /// the folders, the title, the theme button and the window buttons.
    /// Returns true if the back button was clicked.
    fn title_bar(&mut self, ui: &mut Ui) -> bool {
        use egui_phosphor::regular as icon;
        let mut back = false;
        let logo = window::logo(ui.ctx(), &mut self.logo);
        egui::Panel::top("anydiff title bar")
            .exact_size(window::TITLE_BAR_HEIGHT)
            .frame(egui::Frame::new().fill(ui.visuals().panel_fill))
            .show(ui, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                let bar = ui.max_rect();
                window::drag_area(ui, bar);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    window::window_buttons(ui);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add_space(4.0);
                    let preference = ui.ctx().options(|o| o.theme_preference);
                    if ui
                        .button(theme::icon(preference))
                        .on_hover_text(theme::name(preference))
                        .clicked()
                    {
                        ui.ctx().set_theme(theme::next(preference));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add_space(10.0);
                        if let Some(logo) = &logo {
                            ui.add(
                                egui::Image::new(logo).fit_to_exact_size(egui::vec2(18.0, 18.0)),
                            );
                        }
                        let title = match &self.screen {
                            Screen::Ready {
                                folders: Some(folders),
                                file: Some(view),
                            } => {
                                back = ui
                                    .button(format!("{}  Folders", icon::ARROW_LEFT))
                                    .on_hover_text(format!(
                                        "Back to the folder comparison (Esc)\n{}",
                                        folders.view.title()
                                    ))
                                    .clicked();
                                egui::RichText::new(view.title()).strong()
                            }
                            Screen::Ready {
                                folders: Some(folders),
                                file: None,
                            } => egui::RichText::new(folders.view.title()),
                            Screen::Ready {
                                folders: None,
                                file: Some(view),
                            } => egui::RichText::new(view.labels()),
                            _ => egui::RichText::new("anydiff"),
                        };
                        ui.add(egui::Label::new(title).truncate());
                    });
                });
            });
        back
    }

    fn ask_about_unsaved_edits(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending else {
            return;
        };
        let Screen::Ready {
            file: Some(view), ..
        } = &mut self.screen
        else {
            self.pending = None;
            return;
        };
        let (mut save, mut cancel) = (false, false);
        // Saved in the meantime, for example with Ctrl+S: nothing to ask.
        let mut discard = !view.is_dirty();
        let conflicts = view.conflicts();
        egui::Modal::new(egui::Id::unique("anydiff unsaved dialog")).show(ctx, |ui| {
            if discard {
                return;
            }
            if view.is_merge() {
                ui.strong("The merge result is not saved");
                if conflicts > 0 {
                    let count = if conflicts == 1 {
                        "1 conflict is".to_string()
                    } else {
                        format!("{conflicts} conflicts are")
                    };
                    ui.label(format!(
                        "{count} not resolved. Save the result as it is? The merge then does not count as done."
                    ));
                } else {
                    ui.label("Save the result before closing?");
                }
            } else {
                ui.strong("Unsaved edits");
                ui.label("Save the edits before leaving this comparison?");
            }
            ui.horizontal(|ui| {
                let label = if conflicts > 0 { "Save anyway" } else { "Save" };
                save = ui.button(label).clicked();
                discard |= ui.button("Discard").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        let proceed = (save && view.save_all()) || discard;
        if proceed {
            self.pending = None;
            match pending {
                Pending::Back => {
                    if let Screen::Ready { file, .. } = &mut self.screen {
                        *file = None;
                    }
                }
                Pending::Close => {
                    self.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        } else if cancel || save {
            self.pending = None;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

fn screen_for(loaded: Loaded, options: DiffOptions) -> Screen {
    match loaded {
        Loaded::Merge(input) => {
            let MergeInput {
                left,
                right,
                result,
                merge,
            } = *input;
            Screen::Ready {
                folders: None,
                file: Some(Box::new(FileView::new_merge(
                    left, right, result, merge, options,
                ))),
            }
        }
        Loaded::Files(left, right) => Screen::Ready {
            folders: None,
            file: Some(Box::new(FileView::new(left, right).with_options(options))),
        },
        Loaded::Folders(input) => {
            let FolderInput {
                left,
                right,
                comparison,
            } = *input;
            Screen::Ready {
                folders: Some(Box::new(Folders {
                    view: FolderView::new(
                        left.locator().to_string(),
                        right.locator().to_string(),
                        comparison,
                    ),
                    left,
                    right,
                })),
                file: None,
            }
        }
    }
}

fn load(left: &Locator, right: &Locator) -> Result<Loaded, String> {
    let left = Source::open(left).map_err(|e| e.to_string())?;
    let right = Source::open(right).map_err(|e| e.to_string())?;
    match (left.kind(), right.kind()) {
        (NodeKind::Dir, NodeKind::Dir) => {
            let comparison =
                compare(&left, &right, &CompareOptions::default()).map_err(|e| e.to_string())?;
            Ok(Loaded::Folders(Box::new(FolderInput {
                left,
                right,
                comparison,
            })))
        }
        (NodeKind::Dir, _) | (_, NodeKind::Dir) => Err(format!(
            "{} and {} are a folder and a file",
            left.locator(),
            right.locator()
        )),
        _ => Ok(Loaded::Files(file_input(&left)?, file_input(&right)?)),
    }
}

/// Reads the three files of a merge and merges their texts.
fn load_merge(
    sides: &[Locator; 3],
    output: PathBuf,
    options: &DiffOptions,
) -> Result<Loaded, String> {
    let mut inputs = Vec::with_capacity(3);
    let mut texts = Vec::with_capacity(3);
    for locator in sides {
        let source = Source::open(locator).map_err(|e| e.to_string())?;
        if source.kind() == NodeKind::Dir {
            return Err(format!("{locator} is a folder: a merge needs three files"));
        }
        let input = file_input(&source)?;
        match &input.content {
            Some(anydiff_core::Content::Text { text, .. }) => texts.push(text.clone()),
            _ => return Err(format!("{locator} is not a text file")),
        }
        inputs.push(input);
    }
    let merge = anydiff_core::merge::merge(&texts[0], &texts[1], &texts[2], options);
    let mut inputs = inputs.into_iter();
    let (left, base, right) = (
        inputs.next().expect("three inputs"),
        inputs.next().expect("three inputs"),
        inputs.next().expect("three inputs"),
    );
    let result = FileInput {
        label: output.display().to_string(),
        path: output.clone(),
        revision: None,
        content: base.content,
        disk_path: Some(output),
    };
    Ok(Loaded::Merge(Box::new(MergeInput {
        left,
        right,
        result,
        merge,
    })))
}

/// The revision of a source from Git with the start of its commit id, as `HEAD~3 · 4791624e`.
fn revision(source: &Source) -> Option<String> {
    match &source.locator().rev {
        None => None,
        Some(Rev::Index) => Some("staged".to_string()),
        Some(Rev::Commit(spec)) => Some(match source.commit_id() {
            Some(id) if !id.to_string().starts_with(spec.as_str()) => {
                format!("{spec} · {}", &id.to_string()[..8])
            }
            _ => spec.clone(),
        }),
    }
}

fn file_input(source: &Source) -> Result<FileInput, String> {
    Ok(FileInput {
        label: source.locator().to_string(),
        path: source.locator().path.clone(),
        revision: revision(source),
        content: Some(source.read_content().map_err(|e| e.to_string())?),
        disk_path: source
            .disk_path()
            .filter(|_| source.is_writable())
            .map(Path::to_path_buf),
    })
}

/// The files under an equal folder of the folder view, with paths relative to the compared folders.
/// The folder has the same content on both sides, so the left side gives them.
fn equal_folder_files(folders: &Folders, index: usize) -> Result<Vec<Entry>, String> {
    let path = folders.view.equal_folder_path(index).to_string();
    let locator = Locator {
        path: folders.left.locator().path.join(&path),
        rev: folders.left.locator().rev.clone(),
    };
    let source = Source::open(&locator).map_err(|e| e.to_string())?;
    let mut files = source.list().map_err(|e| e.to_string())?;
    for file in &mut files {
        if !path.is_empty() {
            file.path = format!("{path}/{}", file.path);
        }
    }
    Ok(files)
}

/// Reads both files of a pair of the folder view.
fn open_pair(folders: &Folders, index: usize, options: DiffOptions) -> Result<FileView, String> {
    let pair = &folders.view.comparison.pairs[index];
    let input = |source: &Source, entry: &Option<Entry>, other: &Option<Entry>| {
        let path = entry
            .as_ref()
            .or(other.as_ref())
            .map_or("", |e| e.path.as_str());
        let locator = Locator {
            path: source.locator().path.join(path),
            rev: source.locator().rev.clone(),
        };
        let content = match entry {
            Some(entry) => Some(decode(
                source.reader().read(entry).map_err(|e| e.to_string())?,
            )),
            None => None,
        };
        let disk_path = source
            .disk_path()
            .filter(|_| source.is_writable())
            .map(|root| root.join(path));
        Ok::<_, String>(FileInput {
            label: locator.to_string(),
            path: locator.path,
            revision: revision(source),
            content,
            disk_path,
        })
    };
    Ok(FileView::new(
        input(&folders.left, &pair.left, &pair.right)?,
        input(&folders.right, &pair.right, &pair.left)?,
    )
    .with_options(options))
}

/// Opens the window and blocks until it is closed.
pub fn run(left: Locator, right: Locator, options: DiffOptions) -> Result<(), String> {
    let title = format!("{left}  vs  {right}  - anydiff");
    eframe::run_native(
        "anydiff",
        native_options(title),
        Box::new(move |cc| Ok(Box::new(App::new(left, right, options, &cc.egui_ctx)))),
    )
    .map_err(|e| e.to_string())
}

/// Opens a merge window and blocks until it is closed.
/// Returns true if the result was saved without unresolved conflicts and not edited after.
pub fn run_merge(
    sides: [Locator; 3],
    output: PathBuf,
    options: DiffOptions,
) -> Result<bool, String> {
    let title = format!("Merge into {}  - anydiff", output.display());
    let outcome = Arc::new(AtomicBool::new(false));
    let shared = Arc::clone(&outcome);
    eframe::run_native(
        "anydiff",
        native_options(title),
        Box::new(move |cc| {
            let mut app = App::new_merge(sides, output, options, &cc.egui_ctx);
            app.merge_outcome = Some(shared);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())?;
    Ok(outcome.load(Ordering::Relaxed))
}

fn native_options(title: String) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: {
            let builder = egui::ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([1400.0, 900.0])
                .with_min_inner_size([640.0, 360.0])
                .with_decorations(false);
            match window::icon() {
                Some(icon) => builder.with_icon(icon),
                None => builder,
            }
        },
        ..Default::default()
    }
}
