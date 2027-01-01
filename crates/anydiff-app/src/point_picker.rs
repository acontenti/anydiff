use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use anydiff_core::{CommitInfo, Locator, NodeKind, RefKind, Reference, Repository, Rev, Source};
use egui::{RichText, Ui};

use crate::ref_names::{RefNames, append_head, glyph};

/// Commits listed at a time in the Commits tab.
const COMMITS_PAGE: usize = 200;
/// Most repositories kept in the recent list.
const RECENT_LIMIT: usize = 12;
/// Most paths shown when browsing the paths of a point.
const PATHS_SHOWN: usize = 300;
/// Height of the dialog without its lists, with the margins around it.
const REST_HEIGHT: f32 = 482.0;
/// Rows of the lists at least.
const LIST_ROWS: f32 = 4.0;
/// Height of the title, the summary and the buttons of the dialog, with the margins around it.
const OUTSIDE_HEIGHT: f32 = 170.0;
/// Width of the column of labels on the left of the dialog.
const LABEL_WIDTH: f32 = 80.0;

type Job<T> = Option<Receiver<Result<T, String>>>;

/// What the picker asks for after a frame.
pub enum PickerAction {
    None,
    /// Use this locator for the side.
    Use(String),
    Cancel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Branches,
    Tags,
    Commits,
}

/// The revision of a branch or tag. The name `index` alone is the staged version.
fn rev_of(reference: &Reference) -> String {
    let folder = match reference.kind {
        _ if reference.name != "index" => return reference.name.clone(),
        RefKind::Branch => "heads",
        RefKind::Remote => "remotes",
        RefKind::Tag => "tags",
    };
    format!("refs/{folder}/{}", reference.name)
}

struct Opened {
    repo: Arc<Repository>,
    /// The branch of `HEAD` is the first.
    refs: Vec<Reference>,
    /// The branch of `HEAD`.
    branch: Option<String>,
    /// The commit of `HEAD`. None before the first commit.
    head: Option<CommitInfo>,
    names: RefNames,
}

/// A dialog that chooses a repository, a point in it and a path in that point.
pub struct PointPicker {
    title: String,
    opened: Option<Opened>,
    opening: Job<(Opened, String)>,
    /// Use the path relative to the working tree that the opened repository gives.
    take_path: bool,
    error: Option<String>,
    /// None for the working tree on disk.
    pub point: Option<Rev>,
    /// The branch that the point left: the version is the commit where they parted.
    pub parted_from: Option<String>,
    /// The branch offered for `parted_from`.
    base: String,
    /// Path relative to the working tree, with `/`. Empty for the whole repository.
    pub path: String,
    search: String,
    tab: Tab,
    /// The revision whose commits the Commits tab lists.
    commits_of: String,
    commits: Vec<CommitInfo>,
    commits_listed_for: Option<String>,
    commits_loading: Job<Vec<CommitInfo>>,
    more_commits: bool,
    /// A revision typed in the search field, and its commit if it names one.
    typed: Option<(String, Option<CommitInfo>)>,
    browsing: bool,
    paths: Option<(Option<Rev>, Vec<String>)>,
    paths_loading: Job<(Option<Rev>, Vec<String>)>,
    /// The point whose paths were listed last.
    paths_point: Option<Rev>,
}

impl PointPicker {
    /// A picker that starts from the locator in `text`, or from `other`, the other side,
    /// when `text` is empty. Both can be empty.
    pub fn new(title: impl Into<String>, text: &str, other: &str, ctx: &egui::Context) -> Self {
        let mut picker = PointPicker {
            title: title.into(),
            opened: None,
            opening: None,
            take_path: true,
            error: None,
            point: None,
            parted_from: None,
            base: String::new(),
            path: String::new(),
            search: String::new(),
            tab: Tab::Branches,
            commits_of: String::new(),
            commits: Vec::new(),
            commits_listed_for: None,
            commits_loading: None,
            more_commits: false,
            typed: None,
            browsing: false,
            paths: None,
            paths_loading: None,
            paths_point: None,
        };
        let start = if text.trim().is_empty() { other } else { text };
        if !start.trim().is_empty() {
            let locator = crate::start::parse_locator(start);
            picker.point = locator.rev.clone();
            if let Some(Rev::Commit(rev)) = &locator.rev {
                picker.choose(rev);
            }
            picker.open(&locator.path, true, ctx);
        }
        picker
    }

    /// Chooses a revision, or the commit where two parted for `A...B`.
    fn choose(&mut self, rev: &str) {
        let point = match rev.split_once("...") {
            Some((from, to)) => {
                let head = |name: &str| if name.is_empty() { "HEAD" } else { name }.to_string();
                self.parted_from = Some(head(from));
                self.base = head(from);
                head(to)
            }
            None => rev.to_string(),
        };
        self.point = Some(Rev::Commit(point));
    }

    /// Starts opening the repository that contains `path` on a background thread.
    fn open(&mut self, path: &Path, take_path: bool, ctx: &egui::Context) {
        let (sender, receiver) = channel();
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let (repo, rel) = Repository::discover(&path).map_err(|e| e.to_string())?;
                let mut refs = repo.references().map_err(|e| e.to_string())?;
                let branch = repo.head_branch();
                refs.sort_by_key(|r| r.kind != RefKind::Branch || Some(&r.name) != branch.as_ref());
                let opened = Opened {
                    names: RefNames::new(&repo, &refs),
                    head: repo.commit("HEAD").ok(),
                    repo: Arc::new(repo),
                    refs,
                    branch,
                };
                Ok((opened, rel))
            })();
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.opening = Some(receiver);
        self.take_path = take_path;
        self.error = None;
        self.forget_lists();
    }

    /// Drops what was listed or looked up in a repository, and what is being listed.
    fn forget_lists(&mut self) {
        self.commits_listed_for = None;
        self.commits_loading = None;
        self.commits.clear();
        self.paths = None;
        self.paths_loading = None;
        self.typed = None;
    }

    pub fn is_loading(&self) -> bool {
        self.opening.is_some() || self.commits_loading.is_some() || self.paths_loading.is_some()
    }

    /// The working tree of the opened repository.
    pub fn root(&self) -> Option<&Path> {
        self.opened.as_ref().map(|o| o.repo.root())
    }

    /// The locator that the picker chose. None until a repository is open.
    pub fn locator(&self) -> Option<Locator> {
        let root = self.root()?;
        let path = if self.path.is_empty() {
            root.to_path_buf()
        } else {
            self.path
                .split('/')
                .filter(|part| !part.is_empty())
                .fold(root.to_path_buf(), |path, part| path.join(part))
        };
        Some(Locator {
            path,
            rev: self.rev(),
        })
    }

    /// The chosen version: the point, or the commit where it left another branch.
    fn rev(&self) -> Option<Rev> {
        match (&self.point, &self.parted_from) {
            (Some(Rev::Commit(point)), Some(from)) if from != point => {
                Some(Rev::Commit(format!("{from}...{point}")))
            }
            (point, _) => point.clone(),
        }
    }

    /// Takes the results of the background threads.
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.opening
            && let Ok(result) = receiver.try_recv()
        {
            self.opening = None;
            match result {
                Ok((opened, rel)) => {
                    if self.take_path {
                        self.path = rel;
                    }
                    self.commits_of = match &self.point {
                        Some(Rev::Commit(rev)) => rev.clone(),
                        _ => "HEAD".to_string(),
                    };
                    // The tab that lists the point of the side
                    self.tab = match &self.point {
                        Some(Rev::Commit(rev)) if rev != "HEAD" => {
                            match opened.refs.iter().find(|r| r.name == *rev) {
                                Some(r) if r.kind == RefKind::Tag => Tab::Tags,
                                Some(_) => Tab::Branches,
                                None => Tab::Commits,
                            }
                        }
                        _ => Tab::Branches,
                    };
                    self.base = match &self.parted_from {
                        Some(from) => from.clone(),
                        None => main_branch(&opened.refs).unwrap_or_default(),
                    };
                    self.opened = Some(opened);
                    self.forget_lists();
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(receiver) = &self.commits_loading
            && let Ok(result) = receiver.try_recv()
        {
            self.commits_loading = None;
            match result {
                Ok(commits) => {
                    self.more_commits = commits.len() == COMMITS_PAGE;
                    self.commits.extend(commits);
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(receiver) = &self.paths_loading
            && let Ok(result) = receiver.try_recv()
        {
            self.paths_loading = None;
            match result {
                Ok(paths) => self.paths = Some(paths),
                Err(error) => {
                    self.error = Some(error);
                    // Nothing to list there, until another point is chosen.
                    self.paths = Some((self.paths_point.clone(), Vec::new()));
                }
            }
        }
        // The lists of the repository that is on the screen until the new one is open are of no use.
        if self.opening.is_some() {
            return;
        }
        if self.tab == Tab::Commits && self.commits_listed_for.as_deref() != Some(&self.commits_of)
        {
            self.commits.clear();
            self.list_commits(ctx);
        }
        if self.browsing
            && self.paths_loading.is_none()
            && self
                .paths
                .as_ref()
                .is_none_or(|(point, _)| *point != self.rev())
        {
            self.list_paths(ctx);
        }
    }

    /// Starts listing the next page of commits of `commits_of`.
    fn list_commits(&mut self, ctx: &egui::Context) {
        let Some(opened) = &self.opened else {
            return;
        };
        let (sender, receiver) = channel();
        let repo = Arc::clone(&opened.repo);
        let rev = self.commits_of.clone();
        let skip = self.commits.len();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = repo
                .commits(&rev, skip, COMMITS_PAGE)
                .map_err(|e| e.to_string());
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.commits_listed_for = Some(self.commits_of.clone());
        self.commits_loading = Some(receiver);
    }

    /// Starts listing the folders and files of the point.
    fn list_paths(&mut self, ctx: &egui::Context) {
        let Some(root) = self.root().map(Path::to_path_buf) else {
            return;
        };
        let (sender, receiver) = channel();
        let point = self.rev();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let locator = Locator {
                path: root,
                rev: point.clone(),
            };
            let result = Source::open(&locator)
                .and_then(|source| source.list())
                .map(|entries| (point, paths_with_folders(&entries)))
                .map_err(|e| e.to_string());
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.error = None;
        self.paths = None;
        self.paths_point = self.rev();
        self.paths_loading = Some(receiver);
    }

    /// Draws the dialog.
    pub fn show(&mut self, ctx: &egui::Context, repos: &mut RecentRepos) -> PickerAction {
        self.poll(ctx);
        let mut action = PickerAction::None;
        egui::Modal::new(egui::Id::unique("anydiff point picker")).show(ctx, |ui| {
            ui.set_width(760.0);
            ui.strong(&self.title);
            ui.add_space(8.0);
            let window = ui.ctx().content_rect().height();
            let small = window < REST_HEIGHT + LIST_ROWS * ui.spacing().interact_size.y;
            if small {
                // The buttons stay under the part that scrolls. Its height is that of the window,
                // as one that follows its content would move the dialog for a few frames.
                let room = (window - OUTSIDE_HEIGHT).max(80.0);
                fixed_height(ui, room, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("anydiff picker dialog")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.fields(ui, repos, &mut action));
                });
            } else {
                self.fields(ui, repos, &mut action);
            }
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            let locator = self.locator();
            if let Some(locator) = &locator {
                self.summary(ui, locator);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let use_it = ui
                    .add_enabled(locator.is_some(), egui::Button::new("Use"))
                    .clicked();
                if use_it {
                    action = PickerAction::Use(String::new());
                }
                if ui.button("Cancel").clicked() {
                    action = PickerAction::Cancel;
                }
                if self.is_loading() {
                    ui.spinner();
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                action = PickerAction::Cancel;
            }
        });
        if let PickerAction::Use(_) = action {
            return match self.locator() {
                Some(locator) => {
                    if let Some(root) = self.root() {
                        repos.add(root);
                    }
                    PickerAction::Use(locator.to_string())
                }
                None => PickerAction::None,
            };
        }
        action
    }

    /// Draws the repository, the versions and the path, with a column of labels.
    fn fields(&mut self, ui: &mut Ui, repos: &mut RecentRepos, action: &mut PickerAction) {
        // A Grid would keep each row at the height of the frame before, so the lists that scroll
        // would never grow.
        let row = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal_top(|ui| {
                ui.add_sized(
                    [LABEL_WIDTH, ui.spacing().interact_size.y],
                    egui::Label::new(label),
                );
                ui.vertical(|ui| add(ui));
            });
            ui.add_space(8.0);
        };
        row(ui, "Repository", &mut |ui| self.repository_row(ui, repos));
        row(ui, "Version", &mut |ui| {
            if self.opened.is_some() {
                if let Some(rev) = self.point_list(ui) {
                    *action = PickerAction::Use(rev);
                }
            } else {
                ui.weak("Choose a repository first.");
            }
        });
        row(ui, "Path", &mut |ui| self.path_row(ui));
    }

    fn repository_row(&mut self, ui: &mut Ui, repos: &mut RecentRepos) {
        use egui_phosphor::regular as icon;
        ui.horizontal(|ui| {
            let selected = match (self.root(), self.opening.is_some()) {
                (Some(root), _) => root.display().to_string(),
                (None, true) => "Opening...".to_string(),
                (None, false) => "Choose a repository".to_string(),
            };
            let mut chosen = None;
            egui::ComboBox::from_id_salt("anydiff picker repository")
                .width(560.0)
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    if repos.list.is_empty() {
                        ui.weak("No recent repositories");
                    }
                    for root in &repos.list {
                        let current = self.root() == Some(root.as_path());
                        if ui
                            .selectable_label(current, root.display().to_string())
                            .clicked()
                        {
                            chosen = Some(root.clone());
                        }
                    }
                })
                .response
                .widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Repository")
                });
            if ui
                .button(icon::FOLDER)
                .on_hover_text("Choose a folder in a repository")
                .clicked()
            {
                let mut dialog = rfd::FileDialog::new();
                if let Some(root) = self.root() {
                    dialog = dialog.set_directory(root);
                }
                chosen = dialog.pick_folder();
            }
            if let Some(path) = chosen
                && self.root() != Some(path.as_path())
            {
                // The path inside the repository stays when only the repository changes
                self.open(&path, self.opened.is_none(), ui.ctx());
            }
        });
    }

    /// What is chosen, in words, with its locator under it.
    fn summary(&self, ui: &mut Ui, locator: &Locator) {
        let path = match self.path.trim_matches('/') {
            "" => "The whole repository",
            path => path,
        };
        let version = match &self.point {
            None => "on disk".to_string(),
            Some(Rev::Index) => "staged".to_string(),
            Some(Rev::Commit(rev)) => match &self.parted_from {
                Some(from) if from != rev => {
                    format!("where {} left {}", short_rev(rev), short_rev(from))
                }
                _ => format!("at {}", short_rev(rev)),
            },
        };
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .corner_radius(4.0)
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.strong(path);
                    ui.label(version);
                });
                let rev = match &locator.rev {
                    Some(Rev::Commit(rev)) => Some(Rev::Commit(short_rev(rev).to_string())),
                    rev => rev.clone(),
                };
                let short = Locator {
                    path: locator.path.clone(),
                    rev,
                };
                ui.add(
                    egui::Label::new(RichText::new(short.to_string()).small().weak()).truncate(),
                )
                .on_hover_text(locator.to_string());
            });
    }

    /// The versions that every repository has: the files on disk, the staged ones and `HEAD`.
    /// Returns true after a double click on one.
    fn fixed_points(&mut self, ui: &mut Ui) -> bool {
        let head = self.opened.as_ref().and_then(|o| o.head.clone());
        let branch = self.opened.as_ref().and_then(|o| o.branch.clone());
        let mut points = vec![
            (None, "On disk", "the files as they are now".to_string()),
            (
                Some(Rev::Index),
                "Staged",
                "what git add has prepared for the next commit".to_string(),
            ),
        ];
        if let Some(head) = &head {
            let of = branch.map_or_else(
                || "the last commit".to_string(),
                |b| format!("the last commit of {b}"),
            );
            points.push((
                Some(Rev::Commit("HEAD".to_string())),
                "HEAD",
                format!("{of}:  {}  {}", short(head), head.summary),
            ));
        }
        let mut use_now = false;
        for (point, name, what) in points {
            let selected = self.point == point;
            let mut job = egui::text::LayoutJob::default();
            if name == "HEAD" {
                append_head(&mut job, ui);
            } else {
                append_text(
                    &mut job,
                    ui,
                    &format!("{name}    "),
                    ui.visuals().strong_text_color(),
                );
            }
            append_text(&mut job, ui, &what, ui.visuals().text_color());
            let response = choice_row(ui, selected, job);
            if response.clicked() || response.double_clicked() {
                if name == "HEAD" {
                    self.commits_of = name.to_string();
                }
                self.point = point;
                use_now |= response.double_clicked();
            }
        }
        use_now
    }

    /// Draws the versions to choose. Returns the locator to use at once after a double click.
    fn point_list(&mut self, ui: &mut Ui) -> Option<String> {
        use egui_phosphor::regular as icon;
        let mut use_now = self.fixed_points(ui);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.weak("Or one of the");
            crate::file_view::segmented(ui, |ui| {
                ui.selectable_value(&mut self.tab, Tab::Branches, "Branches");
                ui.selectable_value(&mut self.tab, Tab::Tags, "Tags");
                ui.selectable_value(&mut self.tab, Tab::Commits, "Commits");
            });
            if self.tab == Tab::Commits {
                self.commits_of_box(ui);
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .id_salt("anydiff picker search")
                .hint_text("Filter, or type a revision such as HEAD~3 or a hash")
                .desired_width(f32::INFINITY),
        );
        self.update_typed();
        let filter = self.search.trim().to_lowercase();
        let (points_height, _) = self.list_heights(ui);
        fixed_height(ui, points_height, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("anydiff picker points")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some((text, Some(commit))) = &self.typed {
                        let label = format!(
                            "{}  {text}  {}  {}",
                            icon::MAGNIFYING_GLASS,
                            short(commit),
                            commit.summary
                        );
                        let text = text.clone();
                        let selected = self.rev() == Some(Rev::Commit(text.clone()));
                        let mut job = egui::text::LayoutJob::default();
                        append_text(&mut job, ui, &label, ui.visuals().text_color());
                        let response = choice_row(ui, selected, job);
                        if response.clicked() || response.double_clicked() {
                            self.choose(&text);
                            use_now |= response.double_clicked();
                        }
                    }
                    match self.tab {
                        Tab::Branches | Tab::Tags => {
                            let kinds: &[RefKind] = if self.tab == Tab::Tags {
                                &[RefKind::Tag]
                            } else {
                                &[RefKind::Branch, RefKind::Remote]
                            };
                            let refs: &[Reference] =
                                self.opened.as_ref().map_or(&[], |o| o.refs.as_slice());
                            let branch = self.opened.as_ref().and_then(|o| o.branch.as_ref());
                            let mut chosen = None;
                            let mut shown = 0;
                            let mut remote = false;
                            for reference in refs.iter().filter(|r| kinds.contains(&r.kind)) {
                                if !matches_ref(reference, &filter) {
                                    continue;
                                }
                                shown += 1;
                                if reference.kind == RefKind::Remote && !remote {
                                    remote = true;
                                    ui.weak(RichText::new("Of the remotes").small());
                                }
                                let is_head = reference.kind == RefKind::Branch
                                    && Some(&reference.name) == branch;
                                let rev = Rev::Commit(rev_of(reference));
                                let selected = self.point.as_ref() == Some(&rev);
                                let response = point_row(
                                    ui,
                                    selected,
                                    &format!("{}  {}", glyph(reference.kind), reference.name),
                                    &reference.commit,
                                    |job, ui| {
                                        if is_head {
                                            append_head(job, ui);
                                        }
                                    },
                                );
                                if response.clicked() || response.double_clicked() {
                                    chosen = Some(rev_of(reference));
                                    use_now |= response.double_clicked();
                                }
                            }
                            if let Some(rev) = chosen {
                                self.point = Some(Rev::Commit(rev.clone()));
                                self.commits_of = rev;
                            }
                            if shown == 0 {
                                ui.weak(if self.tab == Tab::Tags {
                                    "No tags"
                                } else {
                                    "No branches"
                                });
                            }
                        }
                        Tab::Commits => {
                            let names = self.opened.as_ref().map(|o| &o.names);
                            for commit in self.commits.iter().filter(|c| matches_commit(c, &filter))
                            {
                                let id = commit.id.to_string();
                                let selected = self.point == Some(Rev::Commit(id.clone()));
                                let response = point_row(
                                    ui,
                                    selected,
                                    &format!("{}  {}", icon::GIT_COMMIT, &id[..8]),
                                    commit,
                                    |job, ui| {
                                        if let Some(names) = names {
                                            names.append_to(job, ui, commit.id);
                                        }
                                    },
                                );
                                if response.clicked() || response.double_clicked() {
                                    self.point = Some(Rev::Commit(id));
                                    use_now |= response.double_clicked();
                                }
                            }
                            if self.commits_loading.is_some() {
                                ui.spinner();
                            } else if self.more_commits
                                && ui.button(format!("Show {COMMITS_PAGE} more")).clicked()
                            {
                                self.list_commits(ui.ctx());
                            }
                        }
                    }
                });
        });
        self.parted_row(ui);
        if use_now {
            return self.locator().map(|l| l.to_string());
        }
        None
    }

    /// The choice of the commit where the point left another branch.
    fn parted_row(&mut self, ui: &mut Ui) {
        let Some(opened) = &self.opened else {
            return;
        };
        let commit = matches!(self.point, Some(Rev::Commit(_)));
        let branches: Vec<String> = opened
            .refs
            .iter()
            .filter(|r| r.kind != RefKind::Tag)
            .map(rev_of)
            .collect();
        ui.add_enabled_ui(commit && !branches.is_empty(), |ui| {
            ui.horizontal(|ui| {
                let mut on = self.parted_from.is_some();
                ui.checkbox(&mut on, "The commit where it left")
                    .on_hover_text(
                        "As the left side, with the same version as the right side, \
                         it shows only what the branch changed, as in a pull request",
                    );
                egui::ComboBox::from_id_salt("anydiff picker parted from")
                    .selected_text(short_rev(&self.base))
                    .show_ui(ui, |ui| {
                        for branch in branches {
                            let label = branch.clone();
                            if ui.selectable_value(&mut self.base, branch, label).clicked() {
                                on = true;
                            }
                        }
                    })
                    .response
                    .widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Branch that it left")
                    });
                self.parted_from = on.then(|| self.base.clone());
            });
        });
    }

    /// The branch or tag whose commits the list has.
    fn commits_of_box(&mut self, ui: &mut Ui) {
        ui.weak("of");
        let mut chosen = None;
        egui::ComboBox::from_id_salt("anydiff picker commits of")
            .selected_text(short_rev(&self.commits_of))
            .show_ui(ui, |ui| {
                let refs = self.opened.iter().flat_map(|o| &o.refs);
                let revs = std::iter::once("HEAD".to_string()).chain(refs.map(rev_of));
                for rev in revs {
                    if ui.selectable_label(rev == self.commits_of, &rev).clicked() {
                        chosen = Some(rev);
                    }
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Commits of"));
        if let Some(rev) = chosen {
            self.commits_of = rev;
        }
    }

    /// Heights of the list of points and of the list of paths. They depend only on the height
    /// of the window, so that the dialog keeps its place and fits in the window.
    fn list_heights(&self, ui: &Ui) -> (f32, f32) {
        let row = ui.spacing().interact_size.y;
        let room = (ui.ctx().content_rect().height() - REST_HEIGHT).max(LIST_ROWS * row);
        if self.browsing {
            let points = (room / 2.0).clamp(2.0 * row, 8.0 * row);
            (points, (room - points).clamp(2.0 * row, 8.0 * row))
        } else {
            (room.clamp(4.0 * row, 14.0 * row), 0.0)
        }
    }

    /// Looks up the text of the search field as a revision, once for each text.
    fn update_typed(&mut self) {
        let text = self.search.trim();
        if text.is_empty() {
            self.typed = None;
            return;
        }
        if self.typed.as_ref().is_some_and(|(typed, _)| typed == text) {
            return;
        }
        let commit = self.opened.as_ref().and_then(|o| o.repo.commit(text).ok());
        self.typed = Some((text.to_string(), commit));
    }

    fn path_row(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.path)
                    .id_salt("anydiff picker path")
                    .hint_text("The whole repository")
                    .desired_width(560.0),
            );
            let label = if self.browsing {
                format!("{}  Hide", icon::CARET_UP)
            } else {
                format!("{}  Browse", icon::LIST_MAGNIFYING_GLASS)
            };
            if ui
                .add_enabled(self.opened.is_some(), egui::Button::new(label))
                .on_hover_text("Choose a folder or file of this point")
                .clicked()
            {
                self.browsing = !self.browsing;
            }
        });
        if !self.browsing {
            return;
        }
        let Some((_, paths)) = &self.paths else {
            ui.spinner();
            return;
        };
        let filter = self.path.trim().trim_matches('/').to_lowercase();
        let mut chosen = None;
        let (_, paths_height) = self.list_heights(ui);
        fixed_height(ui, paths_height, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("anydiff picker paths")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if text_row(ui, self.path.is_empty(), &format!("{}  /", icon::FOLDER)).clicked()
                    {
                        chosen = Some(String::new());
                    }
                    for path in paths
                        .iter()
                        .filter(|p| p.to_lowercase().contains(&filter))
                        .take(PATHS_SHOWN)
                    {
                        let (glyph, name) = match path.strip_suffix('/') {
                            Some(folder) => (icon::FOLDER, folder),
                            None => (icon::FILE, path.as_str()),
                        };
                        if text_row(ui, self.path == name, &format!("{glyph}  {name}")).clicked() {
                            chosen = Some(name.to_string());
                        }
                    }
                });
        });
        if let Some(path) = chosen {
            self.path = path;
        }
    }
}

/// The branch that others leave: `main` or `master`, here or of a remote, or else the first one.
fn main_branch(refs: &[Reference]) -> Option<String> {
    let branches = || refs.iter().filter(|r| r.kind != RefKind::Tag);
    ["main", "master", "origin/main", "origin/master"]
        .into_iter()
        .find_map(|name| branches().find(|r| r.name == name))
        .or_else(|| branches().next())
        .map(rev_of)
}

/// Adds a part of a row with this color.
fn append_text(job: &mut egui::text::LayoutJob, ui: &Ui, text: &str, color: egui::Color32) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    job.append(text, 0.0, egui::text::TextFormat::simple(font, color));
}

/// A row that chooses a version: the circle tells whether it is the chosen one.
fn choice_row(ui: &mut Ui, selected: bool, text: egui::text::LayoutJob) -> egui::Response {
    use egui_phosphor::regular as icon;
    let circle = if selected {
        icon::RADIO_BUTTON
    } else {
        icon::CIRCLE
    };
    let mut job = egui::text::LayoutJob::default();
    append_text(
        &mut job,
        ui,
        &format!("{circle}  "),
        ui.visuals().text_color(),
    );
    for section in &text.sections {
        let part = &text.text[section.byte_range.start.0..section.byte_range.end.0];
        job.append(part, section.leading_space, section.format.clone());
    }
    list_row(ui, selected, job)
}

/// One row of a point: its name, its marks, the date, the message and the author of its commit.
fn point_row(
    ui: &mut Ui,
    selected: bool,
    name: &str,
    commit: &CommitInfo,
    marks: impl FnOnce(&mut egui::text::LayoutJob, &Ui),
) -> egui::Response {
    let date = commit.date_time();
    let strong = ui.visuals().strong_text_color();
    let normal = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let mut job = egui::text::LayoutJob::default();
    append_text(&mut job, ui, &format!("{name}    "), strong);
    marks(&mut job, ui);
    append_text(&mut job, ui, &format!("{}    ", &date[..10]), weak);
    append_text(&mut job, ui, &format!("{}    ", commit.summary), normal);
    append_text(&mut job, ui, &commit.author_name, weak);
    choice_row(ui, selected, job).on_hover_text(format!(
        "{}\n{}  {}\n{}",
        commit.id, date, commit.author_name, commit.summary
    ))
}

/// Runs `add` in an area of the whole width and exactly `height`.
/// A list that took the height left would make the dialog grow and move for a few frames.
fn fixed_height<R>(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = egui::vec2(ui.available_width(), height);
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_min_size(size);
        ui.set_max_size(size);
        add(ui)
    })
    .inner
}

/// A row of plain text in a list.
fn text_row(ui: &mut Ui, selected: bool, text: &str) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let color = ui.visuals().text_color();
    let job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    list_row(ui, selected, job)
}

/// A row of a list that takes the whole width, so that a click anywhere on it selects it.
fn list_row(ui: &mut Ui, selected: bool, mut job: egui::text::LayoutJob) -> egui::Response {
    let height = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let label = job.text.clone();
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &label)
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, 4.0, visuals.selection.bg_fill);
            // The marks keep the color that goes with their background.
            for section in &mut job.sections {
                if section.format.background == egui::Color32::TRANSPARENT {
                    section.format.color = visuals.selection.stroke.color;
                }
            }
        } else if response.hovered() {
            painter.rect_filled(rect, 4.0, visuals.widgets.hovered.weak_bg_fill);
        }
        let padding = ui.spacing().button_padding.x;
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 2.0 * padding);
        let galley = painter.layout_job(job);
        let pos = egui::pos2(
            rect.left() + padding,
            rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(pos, galley, visuals.text_color());
    }
    response
}

/// A revision to show in a label: a full commit id is cut to 8 characters.
fn short_rev(rev: &str) -> &str {
    let full_id = rev.len() >= 40 && rev.bytes().all(|b| b.is_ascii_hexdigit());
    if full_id { &rev[..8] } else { rev }
}

fn short(commit: &CommitInfo) -> String {
    commit.id.to_string()[..8].to_string()
}

fn matches_ref(reference: &Reference, filter: &str) -> bool {
    filter.is_empty()
        || reference.name.to_lowercase().contains(filter)
        || matches_commit(&reference.commit, filter)
}

fn matches_commit(commit: &CommitInfo, filter: &str) -> bool {
    filter.is_empty()
        || commit.summary.to_lowercase().contains(filter)
        || commit.author_name.to_lowercase().contains(filter)
        || commit.id.to_string().starts_with(filter)
}

/// The paths of the entries and of the folders above them. Folders end with `/`.
fn paths_with_folders(entries: &[anydiff_core::Entry]) -> Vec<String> {
    let mut paths = std::collections::BTreeSet::new();
    for entry in entries {
        let mut end = 0;
        while let Some(slash) = entry.path[end..].find('/') {
            end += slash + 1;
            paths.insert(entry.path[..end].to_string());
        }
        let suffix = if entry.kind == NodeKind::Dir { "/" } else { "" };
        paths.insert(format!("{}{suffix}", entry.path));
    }
    paths.into_iter().collect()
}

/// The repositories chosen last, newest first, kept in a file.
#[derive(Default)]
pub struct RecentRepos {
    pub list: Vec<PathBuf>,
    file: Option<PathBuf>,
}

impl RecentRepos {
    /// The list kept in the data folder of the user.
    pub fn of_user() -> RecentRepos {
        match dirs::data_dir() {
            Some(dir) => RecentRepos::load(dir.join("anydiff").join("repositories.txt")),
            None => RecentRepos::default(),
        }
    }

    /// The list kept in a file, one working tree a line.
    pub fn load(file: PathBuf) -> RecentRepos {
        let list = std::fs::read_to_string(&file)
            .map(|text| {
                text.lines()
                    .filter(|line| !line.trim().is_empty())
                    .map(PathBuf::from)
                    .take(RECENT_LIMIT)
                    .collect()
            })
            .unwrap_or_default();
        RecentRepos {
            list,
            file: Some(file),
        }
    }

    /// Puts a working tree first.
    pub fn add(&mut self, root: &Path) {
        if root.to_string_lossy().contains(['\n', '\r']) {
            return;
        }
        self.list.retain(|other| other != root);
        self.list.insert(0, root.to_path_buf());
        self.list.truncate(RECENT_LIMIT);
        let Some(file) = &self.file else {
            return;
        };
        let text: String = self
            .list
            .iter()
            .map(|root| format!("{}\n", root.display()))
            .collect();
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anydiff_core::Entry;

    #[test]
    fn folders_are_listed_above_their_files() {
        let entry = |path: &str| Entry {
            path: path.to_string(),
            kind: NodeKind::File,
            id: None,
            executable: false,
        };
        let paths = paths_with_folders(&[entry("a/b/c.txt"), entry("a/d.txt"), entry("e.txt")]);
        assert_eq!(paths, ["a/", "a/b/", "a/b/c.txt", "a/d.txt", "e.txt"]);
    }

    #[test]
    fn recent_repositories_are_kept_newest_first() {
        let dir = std::env::temp_dir().join(format!("anydiff-repos-{}", std::process::id()));
        let file = dir.join("repositories.txt");
        let _ = std::fs::remove_dir_all(&dir);
        let mut repos = RecentRepos::load(file.clone());
        repos.add(Path::new("/a"));
        repos.add(Path::new("/b"));
        repos.add(Path::new("/a"));
        assert_eq!(
            RecentRepos::load(file).list,
            [PathBuf::from("/a"), PathBuf::from("/b")]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn wait(picker: &mut PointPicker, ctx: &egui::Context) {
        for _ in 0..500 {
            picker.poll(ctx);
            if !picker.is_loading() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the picker did not load");
    }

    #[test]
    fn the_lists_are_those_of_the_repository_that_opened_last() {
        let repos: Vec<_> = ["one", "two"]
            .iter()
            .map(|name| {
                let repo = anydiff_testutil::TestRepo::new();
                repo.write(&format!("{name}.txt"), "text\n");
                repo.commit(name);
                repo
            })
            .collect();
        let ctx = egui::Context::default();
        let path = |i: usize| repos[i].path().display().to_string();
        let mut picker = PointPicker::new("Choose", &path(0), "", &ctx);
        picker.tab = Tab::Commits;
        wait(&mut picker, &ctx);
        picker.tab = Tab::Commits;
        picker.browsing = true;
        wait(&mut picker, &ctx);
        assert_eq!(picker.commits[0].summary, "one");

        // Frames that are drawn while the second repository opens
        picker.open(&repos[1].path(), true, &ctx);
        picker.tab = Tab::Commits;
        for _ in 0..3 {
            assert!(picker.commits_loading.is_none() || picker.opening.is_none());
            picker.poll(&ctx);
        }
        wait(&mut picker, &ctx);
        picker.tab = Tab::Commits;
        wait(&mut picker, &ctx);
        assert_eq!(picker.commits[0].summary, "two");
        assert_eq!(picker.paths.as_ref().unwrap().1, ["two.txt"]);

        // A point that the repository does not have is looked up once.
        picker.point = Some(Rev::Commit("missing".to_string()));
        wait(&mut picker, &ctx);
        picker.poll(&ctx);
        assert!(!picker.is_loading() && picker.error.is_some());
        picker.point = None;
        wait(&mut picker, &ctx);
        assert!(picker.error.is_none());
    }
}
