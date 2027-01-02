use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, SystemTime};

use anydiff_core::compare::compare;
use anydiff_core::content::decode;
use anydiff_core::{
    CompareOptions, Conflict, DiffOptions, Entry, LineEnding, Locator, NodeKind, Pair, Rev, Source,
    parse_sides, sides_of_one,
};
use egui::{Key, Ui};

use crate::commands::{Command, Context};
use crate::conflicts::{ConflictList, Resolution, Versions};
use crate::file_view::{Collapse, Display, FileView, ViewMode, count_text};
use crate::folder_view::{FolderAction, FolderView};
use crate::history_panel::{HistoryPanel, PanelAction};
use crate::instance::Open;
use crate::line_counts::{LineCounter, is_counted};
use crate::pane::{FileInput, raw_hash, read_file};
use crate::point_picker::{PickerAction, PointPicker};
use crate::search_panel::{FoundLine, SearchAction, SearchPanel};
use crate::settings::Settings;
use crate::start::{Recents, StartScreen};
use crate::theme;
use crate::tools::{ACCEPT_LABELS, Resolve, Tool, Tools};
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
    left: Arc<Source>,
    right: Arc<Source>,
    /// Counts the lines of the changed files. None until the folders are on the screen.
    counter: Option<LineCounter>,
    /// Counts the lines of the files that the user saved.
    recounts: Vec<LineCounter>,
    /// Counts the files with conflicts of the repository of the folders, if one is on disk.
    conflicts: Option<Receiver<usize>>,
}

impl Folders {
    fn new(view: FolderView, left: Source, right: Source) -> Folders {
        Folders {
            view,
            left: Arc::new(left),
            right: Arc::new(right),
            counter: None,
            recounts: Vec::new(),
            conflicts: None,
        }
    }

    /// Starts to count the lines, again if `options` changed, and shows the counts that are ready.
    fn count_lines(&mut self, options: DiffOptions, ctx: &egui::Context) {
        if let Some(job) = &self.conflicts
            && let Ok(count) = job.try_recv()
        {
            self.view.conflicts = count;
            self.conflicts = None;
        }
        if let Some(counter) = self.counter.as_mut().filter(|c| c.options == options) {
            // What was read after a save comes last.
            for counter in std::iter::once(counter).chain(&mut self.recounts) {
                for (index, counted) in counter.ready() {
                    self.view.set_counted(index, counted);
                }
            }
            self.recounts.retain(|counter| !counter.done());
            return;
        }
        self.recounts.clear();
        if self.counter.is_none()
            && let Some(path) = self.working_tree()
        {
            let (sender, receiver) = channel();
            let (path, ctx) = (path.to_path_buf(), ctx.clone());
            std::thread::spawn(move || {
                let found = anydiff_core::Repository::discover(&path);
                let conflicts = found.and_then(|(repo, _)| repo.conflicts());
                let _ = sender.send(conflicts.map_or(0, |conflicts| conflicts.len()));
                ctx.request_repaint();
            });
            self.conflicts = Some(receiver);
        }
        let pairs = self.view.comparison.pairs.iter().cloned().enumerate();
        // A file that was saved can have counts whatever its status is.
        let has_counts = |index| self.view.line_counts(index).is_some();
        let pairs = pairs.filter(|(index, pair)| is_counted(pair.status) || has_counts(*index));
        self.counter = Some(LineCounter::start(self.sides(), pairs, options, ctx));
    }

    /// The folder on disk of the comparison, the right one first.
    fn working_tree(&self) -> Option<&Path> {
        self.right.disk_path().or(self.left.disk_path())
    }

    fn sides(&self) -> [Arc<Source>; 2] {
        [Arc::clone(&self.left), Arc::clone(&self.right)]
    }

    /// Counts the lines of a pair again after the user saved a file of it.
    fn saved(&mut self, index: usize, options: DiffOptions, ctx: &egui::Context) {
        self.view.saved(index);
        let pair = self.view.comparison.pairs[index].clone();
        let pairs = std::iter::once((index, pair));
        let counter = LineCounter::start(self.sides(), pairs, options, ctx);
        self.recounts.push(counter);
    }
}

/// A file of a folder comparison or of a list of conflicts, in a tab of its group.
#[derive(Default)]
struct FileTab {
    /// The view, or None for the tab on the screen, whose view is in the screen.
    view: Option<Box<FileView>>,
    /// The path of the pair of the folders, or of the file with a conflict. None for a file that is
    /// neither, as from the history.
    path: Option<String>,
    /// The conflict that the tab shows.
    conflict: Option<Conflict>,
    sides: Option<[Locator; 2]>,
    texts: Texts,
}

enum Screen {
    /// Choose what to compare.
    Start(StartScreen),
    /// Without folders and a file, the tab shows its list of conflicts.
    Ready {
        folders: Option<Box<Folders>>,
        /// A file comparison shown over the folder view.
        file: Option<Box<FileView>>,
    },
}

/// A comparison to open.
#[derive(Debug, Clone)]
pub(crate) struct Request {
    /// Left and right, or left, base and right for a merge.
    sides: Vec<Locator>,
    /// The file to save a merge to. Without it the base is the result, if it is a file on disk.
    output: Option<PathBuf>,
    /// Files to show in a file tab of the group on the screen, which stays.
    in_group: bool,
    /// The conflict that the files are the versions of.
    conflict: Option<Conflict>,
    /// A file that does not exist is an empty side, as before a commit that added it.
    missing_ok: bool,
    /// Add the comparison to the recent list.
    remember: bool,
    /// Texts that replace the files of the left and right side, as pasted text.
    /// The locator of such a side only names it.
    texts: Texts,
    /// Compare the folders on the screen again, keeping the state of their view.
    refresh: bool,
    /// The options of a folder comparison.
    compare: CompareOptions,
    /// A merge of the recent list, whose output can have the result of the last time.
    from_list: bool,
}

impl Request {
    /// False for a merge that is saved to another file than its base. Without that output, the
    /// same merge would be saved over the base.
    fn saves_to_base(&self) -> bool {
        match (&self.output, self.sides.get(1)) {
            (Some(output), Some(base)) => {
                let absolute = |path: &Path| std::path::absolute(path).ok();
                base.rev.is_none() && absolute(output) == absolute(&base.path)
            }
            _ => true,
        }
    }
}

/// True if two commands started so close that Explorer started them for two selected files.
fn started_together(one: Option<SystemTime>, other: Option<SystemTime>) -> bool {
    let (Some(one), Some(other)) = (one, other) else {
        return false;
    };
    let apart = one.max(other).duration_since(one.min(other));
    apart.is_ok_and(|apart| apart < Duration::from_secs(2))
}

/// A side that came from another command after the left side was there.
pub(crate) struct LateSide {
    /// The left side that was there.
    pub left: String,
    pub side: Locator,
    pub started: Option<SystemTime>,
    /// The recent list did not have the comparison of the two.
    pub new_to_list: bool,
}

/// The paths of the left and right files that were viewed in a folder comparison.
type ViewedPaths = Vec<[Option<String>; 2]>;

/// Pasted texts of the left and right side of a file comparison.
type Texts = [Option<Arc<str>>; 2];

/// The name of a side that is pasted text.
pub(crate) const PASTED: &str = "Pasted text";

/// A comparison that loads on a background thread.
struct Load {
    receiver: Receiver<Result<Loaded, String>>,
    request: Request,
}

/// The value of an option now if it is not the one that was given, or else the saved one.
fn choose<T: PartialEq>(now: T, given: T, saved: T) -> T {
    if now == given { saved } else { now }
}

/// True if a file view has edits that are not saved. The merge of a conflict is not the file on disk
/// when it opens, but without a choice or an edit it has nothing to lose.
fn has_edits(view: &FileView, conflict: Option<&Conflict>) -> bool {
    view.is_dirty() && !(conflict.is_some() && view.is_untouched_merge())
}

/// True if a question or a dialog is above the rest of the window. The keys belong to it.
pub(crate) fn dialog_is_open(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.top_modal_layer().is_some())
}

/// An action that waits for an answer about unsaved edits.
#[derive(Debug, Clone)]
enum Pending {
    Close,
    /// Close this tab.
    CloseTab,
    /// Close a tab of a file in the group of a folder comparison. It is on the screen.
    CloseFileTab(usize),
    Open(Box<Request>),
    /// Open a pair of the folder view. With a step, it was the next file, or the previous one
    /// if false: the panel of files shows it, and the file view goes to its first or last change.
    OpenPair(usize, Option<bool>),
}

/// What a closed tab showed, to open it again.
pub(crate) enum ClosedTab {
    Comparison {
        request: Box<Request>,
        /// The files of the folders that were open in tabs, by their paths in the folders.
        files: Vec<String>,
        /// The file of `files` that was on the screen, if a file was.
        shown: Option<usize>,
    },
    /// The conflicts of the repository with this working tree.
    Conflicts(PathBuf),
}

/// The start of the line of a closed list of conflicts. The lines of comparisons have more fields.
const CONFLICTS_FIELD: &str = "conflicts";

/// The part of the window that the panel of files takes at most.
const MAX_PANEL_SHARE: f32 = 0.3;
const MIN_FILES_PANEL_WIDTH: f32 = 160.0;
/// A narrower panel of files has short counts, as `1/3`.
const SHORT_COUNTS_WIDTH: f32 = 250.0;

/// Separates the paths of the files of a closed tab in its line.
const PATH_SEPARATOR: char = '\u{1f}';

impl ClosedTab {
    /// The tab as one line, for the next session: the file of the folders, or nothing, a mark
    /// for files that may be missing, and the sides, all separated by tabs. None for a tab
    /// that cannot be opened again from its paths, such as pasted text or a merge to an output.
    pub(crate) fn to_line(&self) -> Option<String> {
        let (request, files, shown) = match self {
            ClosedTab::Comparison {
                request,
                files,
                shown,
            } => (request, files, shown),
            ClosedTab::Conflicts(root) => {
                let root = root.to_str().filter(|root| !root.contains(['\t', '\n']))?;
                return Some(format!("{CONFLICTS_FIELD}\t{root}"));
            }
        };
        if request.output.is_some() || request.texts.iter().any(Option::is_some) {
            return None;
        }
        // The file on the screen, then every file. One file on the screen is its path alone.
        let name = shown
            .and_then(|i| files.get(i))
            .cloned()
            .unwrap_or_default();
        let names = if files.len() == 1 && *shown == Some(0) {
            name
        } else if files.is_empty() {
            String::new()
        } else {
            std::iter::once(name)
                .chain(files.iter().cloned())
                .collect::<Vec<_>>()
                .join(&PATH_SEPARATOR.to_string())
        };
        if files.iter().any(|f| f.contains(PATH_SEPARATOR)) {
            return None;
        }
        // A mark for files that may be missing, then the options of a folder comparison.
        let mut flags = vec![if request.missing_ok { "missing" } else { "" }.to_string()];
        flags.extend(crate::instance::compare_words(&request.compare)?);
        let mut fields = vec![names, flags.join(&PATH_SEPARATOR.to_string())];
        // Absolute paths, so that the next session finds them from any folder.
        fields.extend(
            request
                .sides
                .iter()
                .map(|side| crate::start::absolute(side).to_string()),
        );
        (!fields.iter().any(|f| f.contains(['\t', '\n']))).then(|| fields.join("\t"))
    }

    /// Reads a line of `to_line`.
    pub(crate) fn from_line(line: &str) -> Option<ClosedTab> {
        if let Some((CONFLICTS_FIELD, root)) = line.split_once('\t')
            && !root.contains('\t')
        {
            return Some(ClosedTab::Conflicts(PathBuf::from(root)));
        }
        let mut fields = line.split('\t');
        let mut paths = fields.next()?.split(PATH_SEPARATOR);
        let shown = paths.next().unwrap_or_default();
        let mut files: Vec<String> = paths.map(str::to_string).collect();
        if files.is_empty() && !shown.is_empty() {
            files.push(shown.to_string());
        }
        let shown = files.iter().position(|f| !shown.is_empty() && f == shown);
        let mut flags = fields.next()?.split(PATH_SEPARATOR);
        let missing_ok = flags.next()? == "missing";
        let compare = crate::instance::compare_from_words(flags)?;
        let sides = parse_sides(fields);
        if !(2..=3).contains(&sides.len()) {
            return None;
        }
        Some(ClosedTab::Comparison {
            request: Box::new(Request {
                compare,
                sides,
                output: None,
                in_group: false,
                conflict: None,
                missing_ok,
                remember: false,
                texts: Texts::default(),
                refresh: false,
                from_list: false,
            }),
            files,
            shown,
        })
    }
}

/// The dialog that replaces one side of the comparison shown.
struct ChangeSide {
    /// 0 for the left side, 1 for the right side.
    side: usize,
    /// The locator of the new side.
    text: String,
    /// Pasted text for the new side, if `paste` is set.
    pasted: String,
    paste: bool,
    /// The locator of the other side, where the chooser of a Git point starts if `text` is empty.
    other: String,
    /// Open the chooser of a Git point on the next frame.
    open_picker: bool,
    /// The chooser was opened from a header: closing it closes the dialog too.
    only_picker: bool,
    picker: Option<Box<PointPicker>>,
}

/// A question before a conflict is marked as resolved.
struct ResolveQuestion {
    conflict: Conflict,
    text: String,
    action: ResolveAction,
}

/// What a question about a conflict asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolveAction {
    /// Add the file to the index.
    Mark,
    /// Delete the file, as a side of the conflict did.
    Delete,
    /// Take the version of ours, or of theirs if true.
    Take(bool),
}

pub struct Session {
    /// The side that arrived last for an older left side.
    late_side: Option<LateSide>,
    screen: Screen,
    /// A comparison that is loading. The screen stays until it is loaded.
    loading: Option<Load>,
    /// The tab of the group that was on the screen when the loading began.
    load_tab: Option<usize>,
    /// Error from opening a comparison, a side or a file of the folder view.
    message: Option<String>,
    pending: Option<Pending>,
    /// The user chose to close the window, after the question about unsaved edits of this tab.
    pub(crate) closing: bool,
    /// The window stays open: the user cancelled that question, or the edits were not saved.
    pub(crate) stay_open: bool,
    /// The user chose to close this tab. The tabs remove it.
    pub(crate) close_tab: bool,
    /// The tabs of the title bar and the index of the one on the screen, set by the tabs
    /// before each frame.
    pub(crate) strip: Vec<StripTab>,
    pub(crate) strip_index: usize,
    /// What a click on the tabs of the title bar asks for. The tabs take it.
    pub(crate) tab_event: Option<TabEvent>,
    /// A command that the title bar asks for, such as the sheet of keys. The tabs take it.
    pub(crate) command: Option<Command>,
    /// Two versions of a file to open in a new tab. The tabs take them.
    pub(crate) new_comparison: Option<[Locator; 2]>,
    /// The files with conflicts of a repository, if the tab lists them.
    conflicts: Option<Box<ConflictList>>,
    resolve_question: Option<ResolveQuestion>,
    /// The conflict to mark as resolved once the questions about saving its file are answered, and
    /// whether the user confirmed it.
    resolve_after_save: Option<(Conflict, bool)>,
    /// The conflict that Git resolves now with the version of a side.
    taking_side: Option<Conflict>,
    /// A path of a repository whose conflicts are to be listed in a new tab. The tabs take it.
    pub(crate) list_conflicts: Option<PathBuf>,
    /// The title of the window for this tab.
    pub(crate) window_title: String,
    /// Options of every file comparison that opens. They follow the toolbar of the file view.
    options: DiffOptions,
    /// The options that the command line gave, and the saved ones that they replaced.
    given_options: Option<[DiffOptions; 2]>,
    mode: ViewMode,
    collapse: Collapse,
    /// Whitespace marks, tab width, line wrap and scrolling together of the file views.
    display: Display,
    /// Set every frame to whether the merge succeeded, for the process that waits for the window.
    merge_outcome: Option<Arc<AtomicBool>>,
    recents: Rc<RefCell<Recents>>,
    /// The option to open the tabs of the last session at start, shared by the tabs.
    pub(crate) restore_tabs: Rc<std::cell::Cell<bool>>,
    /// The sides of the comparison on the screen. Empty if they are not known.
    sides: Vec<Locator>,
    /// The sides of the two files shown, if they are known and the view is not a merge.
    file_sides: Option<[Locator; 2]>,
    /// Pasted texts of the two files shown.
    file_texts: Texts,
    change: Option<ChangeSide>,
    /// A file dropped on a comparison, waiting for the side it replaces.
    dropped: Option<PathBuf>,
    /// A copy or delete of the folder view, waiting for confirmation, with its question.
    folder_action: Option<(FolderAction, String)>,
    /// The commits of a file, at the right of the window.
    history: Option<HistoryPanel>,
    /// Whether the last target of the history button is in a Git repository, as found once.
    in_repository: RefCell<Option<(Locator, bool)>>,
    /// Theme and zoom of the last frame, for the preferences.
    theme: egui::ThemePreference,
    zoom: f32,
    /// The request of the comparison on the screen, without the files opened over folders.
    shown_request: Option<Request>,
    /// The files to open in tabs once the folders of the comparison that loads are on the screen,
    /// by their paths, and the one to show.
    open_after_load: Option<(Vec<String>, Option<usize>)>,
    /// The files of the folder comparison open in tabs, in their order.
    file_tabs: Vec<FileTab>,
    /// The tab of `file_tabs` on the screen. None while the folders are on the screen.
    file_tab: Option<usize>,
    /// What a click in the list of files replaced in the tab on the screen, and when.
    /// A double click puts it back and opens the file in a new tab.
    replaced: Option<(f64, FileTab)>,
    /// Ask to confirm closing the folder comparison with its file tabs.
    confirm_close: bool,
    /// Show the list of files of the folder comparison at the left of a file, and its width.
    files_panel: bool,
    files_panel_width: f32,
    /// The lower part of the history, with the details of a commit, is open.
    history_details: bool,
    /// The search in the files of the folder comparison, and whether its panel is open.
    search: SearchPanel,
    search_open: bool,
    /// The swapped sides of the folders, and the files that were viewed in them.
    viewed_after_swap: Option<(Vec<Locator>, ViewedPaths)>,
    /// A line of a pair that was chosen in the search, until its file is on the screen.
    found_line: Option<(usize, FoundLine)>,
}

impl Session {
    /// The start screen, with an empty list of recent comparisons.
    pub fn start() -> Session {
        Session {
            screen: Screen::Start(StartScreen::default()),
            loading: None,
            load_tab: None,
            message: None,
            pending: None,
            closing: false,
            stay_open: false,
            close_tab: false,
            strip: Vec::new(),
            strip_index: 0,
            tab_event: None,
            command: None,
            new_comparison: None,
            conflicts: None,
            resolve_question: None,
            resolve_after_save: None,
            taking_side: None,
            list_conflicts: None,
            window_title: "anydiff".to_string(),
            options: DiffOptions::default(),
            given_options: None,
            mode: ViewMode::SideBySide,
            collapse: Collapse::default(),
            display: Display::default(),
            merge_outcome: None,
            late_side: None,
            recents: Rc::new(RefCell::new(Recents::default())),
            restore_tabs: Rc::new(std::cell::Cell::new(false)),
            sides: Vec::new(),
            file_sides: None,
            file_texts: Texts::default(),
            change: None,
            dropped: None,
            folder_action: None,
            history: None,
            in_repository: RefCell::new(None),
            theme: egui::ThemePreference::System,
            zoom: 1.0,
            shown_request: None,
            open_after_load: None,
            file_tabs: Vec::new(),
            file_tab: None,
            replaced: None,
            confirm_close: false,
            files_panel: true,
            files_panel_width: crate::settings::FILES_PANEL_WIDTH,
            history_details: true,
            search: SearchPanel::default(),
            search_open: false,
            viewed_after_swap: None,
            found_line: None,
        }
    }

    /// Starts loading both sides on a background thread.
    /// `compare` has the options of a folder comparison.
    pub fn new(
        left: Locator,
        right: Locator,
        options: DiffOptions,
        compare: CompareOptions,
        ctx: &egui::Context,
    ) -> Session {
        let mut app = Session::start().with_options(options);
        app.open(
            Request {
                compare,
                sides: vec![left, right],
                output: None,
                in_group: false,
                conflict: None,
                missing_ok: false,
                remember: true,
                texts: Texts::default(),
                refresh: false,
                from_list: false,
            },
            ctx,
        );
        app
    }

    /// Starts loading the three sides of a merge on a background thread.
    /// The result is saved to `output`.
    pub fn new_merge(
        sides: [Locator; 3],
        output: PathBuf,
        options: DiffOptions,
        ctx: &egui::Context,
    ) -> Session {
        let mut app = Session::start().with_options(options);
        app.open(
            Request {
                compare: CompareOptions::default(),
                sides: sides.to_vec(),
                output: Some(output),
                in_group: false,
                conflict: None,
                missing_ok: false,
                remember: true,
                texts: Texts::default(),
                refresh: false,
                from_list: false,
            },
            ctx,
        );
        app
    }

    /// An app with both sides already loaded.
    pub fn from_loaded(loaded: Loaded) -> Session {
        let mut app = Session::start();
        app.screen = screen_for(loaded, app.options, app.mode, app.collapse, app.display);
        app
    }

    /// Sets the options of the comparisons that open.
    pub fn with_options(mut self, options: DiffOptions) -> Session {
        self.options = options;
        self
    }

    /// Applies saved preferences: theme, view mode and zoom.
    /// The comparison options are given to the constructor, which may take them from the command line.
    pub fn with_settings(mut self, settings: &Settings, ctx: &egui::Context) -> Session {
        self.mode = settings.mode;
        self.collapse = settings.collapse;
        self.display = settings.display;
        crate::text::set_tab_width(settings.display.tab_width);
        self.theme = settings.theme;
        self.zoom = settings.zoom;
        self.files_panel = settings.files_panel;
        self.restore_tabs.set(settings.restore_tabs);
        self.files_panel_width = settings.files_panel_width;
        self.history_details = settings.history_details;
        ctx.set_theme(settings.theme);
        theme::set_zoom(ctx, self.zoom);
        self.given_options = Some([self.options, settings.options]);
        self.set_view_mode(settings.mode);
        self
    }

    /// The options for the next time. Those of the command line are for its comparison, except the
    /// ones that the user changed.
    fn saved_options(&self) -> DiffOptions {
        let (now, Some([given, saved])) = (self.options, self.given_options) else {
            return self.options;
        };
        DiffOptions {
            whitespace: choose(now.whitespace, given.whitespace, saved.whitespace),
            ignore_line_endings: choose(
                now.ignore_line_endings,
                given.ignore_line_endings,
                saved.ignore_line_endings,
            ),
            ignore_case: choose(now.ignore_case, given.ignore_case, saved.ignore_case),
            ignore_lines: choose(now.ignore_lines, given.ignore_lines, saved.ignore_lines),
        }
    }

    /// The preferences as they are now, except those of the whole window.
    pub fn settings(&self) -> Settings {
        Settings {
            theme: self.theme,
            options: self.saved_options(),
            mode: self.mode,
            collapse: self.collapse,
            display: self.display,
            zoom: self.zoom,
            files_panel: self.files_panel,
            files_panel_width: self.files_panel_width,
            history_details: self.history_details,
            restore_tabs: self.restore_tabs.get(),
            ..Settings::default()
        }
    }

    /// Changes how the text of every file of the tab is shown, where `new` is not as `old`.
    pub(crate) fn change_display(&mut self, old: Display, new: Display) {
        let change = |display: Display| Display {
            whitespace: choose(new.whitespace, old.whitespace, display.whitespace),
            tab_width: choose(new.tab_width, old.tab_width, display.tab_width),
            wrap: choose(new.wrap, old.wrap, display.wrap),
            sync_scroll: choose(new.sync_scroll, old.sync_scroll, display.sync_scroll),
            moved_lines: choose(new.moved_lines, old.moved_lines, display.moved_lines),
        };
        self.display = change(self.display);
        let shown = match &mut self.screen {
            Screen::Ready { file, .. } => file.as_mut(),
            Screen::Start(_) => None,
        };
        let parked = self
            .file_tabs
            .iter_mut()
            .filter_map(|tab| tab.view.as_mut());
        for view in shown.into_iter().chain(parked) {
            if new.wrap != old.wrap {
                view.stop_auto_wrap();
            }
            view.set_display(change(view.display()));
        }
    }

    /// Shares the recent comparisons with the other tabs.
    pub(crate) fn with_recents(mut self, recents: Rc<RefCell<Recents>>) -> Session {
        self.recents = recents;
        self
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

    /// The commands that are on, for the menu bar of macOS.
    #[cfg(target_os = "macos")]
    pub(crate) fn checked_commands(&mut self) -> Vec<Command> {
        let mut on = self
            .file_view()
            .map(|view| view.checked_commands())
            .unwrap_or_default();
        if self.shows_files_panel_button() && self.files_panel {
            on.push(Command::FilesPanel);
        }
        on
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

    /// The start screen, if it is shown.
    pub fn start_screen(&mut self) -> Option<&mut StartScreen> {
        match &mut self.screen {
            Screen::Start(start) => Some(start),
            _ => None,
        }
    }

    /// The chooser of a Git point, if it is open on the start screen or in the change side dialog.
    pub fn point_picker(&mut self) -> Option<&mut PointPicker> {
        if let Some(picker) = self.change.as_mut().and_then(|c| c.picker.as_mut()) {
            return Some(picker.as_mut());
        }
        match &mut self.screen {
            Screen::Start(start) => start.picker(),
            _ => None,
        }
    }

    /// True while a comparison loads.
    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// The error of the last comparison or side that did not open.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// True if a file view of the tab, on the screen or in a file tab, has edits that are
    /// not saved.
    pub fn has_unsaved_edits(&self) -> bool {
        self.shown_is_dirty() || (0..self.file_tabs.len()).any(|tab| self.tab_is_dirty(tab))
    }

    /// True if the file view on the screen has edits that are not saved.
    fn shown_is_dirty(&self) -> bool {
        let tab = self.file_tab.and_then(|tab| self.file_tabs.get(tab));
        let conflict = tab.and_then(|tab| tab.conflict.as_ref());
        matches!(&self.screen, Screen::Ready { file: Some(view), .. } if has_edits(view, conflict))
    }

    /// True while a file comparison is shown.
    pub fn shows_file(&self) -> bool {
        matches!(self.screen, Screen::Ready { file: Some(_), .. })
    }

    /// Opens a comparison, after asking about unsaved edits that it would close.
    /// Files over the folders replace only the file on the screen.
    fn request(&mut self, request: Request, ctx: &egui::Context) {
        let dirty = if request.in_group {
            self.shown_is_dirty()
        } else {
            self.has_unsaved_edits()
        };
        if dirty {
            self.pending = Some(Pending::Open(Box::new(request)));
        } else {
            self.open(request, ctx);
        }
    }

    /// Starts loading a comparison on a background thread.
    fn open(&mut self, request: Request, ctx: &egui::Context) {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        // Git compares every character of a conflict.
        let options = match request.conflict {
            Some(_) => DiffOptions::default(),
            None => self.options,
        };
        let job = request.clone();
        std::thread::spawn(move || {
            let result = match job.sides.as_slice() {
                [left, right] => load(left, right, job.missing_ok, &job.texts, &job.compare),
                [left, base, right] => load_merge(
                    &[left.clone(), base.clone(), right.clone()],
                    job.output,
                    &options,
                ),
                _ => Err("give two files or folders to compare, or three files to merge".into()),
            };
            let _ = sender.send(result);
            ctx.request_repaint();
        });
        self.loading = Some(Load { receiver, request });
        self.load_tab = self.file_tab;
    }

    /// Shows a comparison that finished loading, or its error.
    fn finish_loading(
        &mut self,
        request: Request,
        result: Result<Loaded, String>,
        ctx: &egui::Context,
    ) {
        let viewed = self.viewed_after_swap.take();
        let viewed = viewed.filter(|(sides, _)| *sides == request.sides);
        let loaded = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                match &mut self.screen {
                    Screen::Start(start) => start.error = Some(error),
                    Screen::Ready { .. } => self.message = Some(error),
                }
                // The file to open belonged to this comparison, not to the next one.
                self.open_after_load = None;
                return;
            }
        };
        if !request.refresh {
            // A question about files of the folders before these has no use.
            self.folder_action = None;
        }
        // A refresh keeps the message, such as the error of a copy that came before it.
        if !request.refresh {
            self.message = None;
        }
        if request.refresh
            && let Loaded::Folders(input) = loaded
        {
            if let Screen::Ready {
                folders: Some(folders),
                ..
            } = &mut self.screen
            {
                let FolderInput {
                    left,
                    right,
                    comparison,
                } = *input;
                let mut view = FolderView::new(
                    left.locator().to_string(),
                    right.locator().to_string(),
                    comparison,
                );
                view.adopt_state(&folders.view);
                // The pair that a question waits to open can have another place now.
                if let Some(Pending::OpenPair(index, step)) = self.pending {
                    let path = folders.view.comparison.pairs[index].path();
                    self.pending = view
                        .pair_with_path(path)
                        .map(|index| Pending::OpenPair(index, step));
                }
                view.writable = [on_disk(&left), on_disk(&right)];
                view.set_roots([left.disk_path(), right.disk_path()]);
                let shown = self
                    .file_tab
                    .and_then(|i| self.file_tabs[i].path.as_deref())
                    .and_then(|path| view.pair_with_path(path));
                if let Some(index) = shown {
                    view.select_pair(index, false);
                }
                view.rules = describe_rules(&request.compare.rules);
                view.path_rules = request.compare.rules;
                **folders = Folders::new(view, left, right);
            }
            return;
        }
        if let Some(conflict) = request.conflict {
            self.show_conflict(conflict, &request.sides, loaded, request.from_list, ctx);
            return;
        }
        let in_group = request.in_group && matches!(loaded, Loaded::Files(..)) && self.is_group();
        let file_sides = match request.sides.as_slice() {
            [left, right] if matches!(loaded, Loaded::Files(..)) => {
                Some([left.clone(), right.clone()])
            }
            _ => None,
        };
        // Folders that replace folders open again the files of their tabs.
        let folders = !in_group && self.conflicts.is_none();
        let reopen = (folders && matches!(loaded, Loaded::Folders(_)))
            .then(|| self.group_files())
            .filter(|(files, _)| !files.is_empty());
        if in_group {
            if let Loaded::Files(left, right) = loaded {
                // The files replace those of the tab that asked for them, also if another tab
                // shows now.
                if self.file_tab != self.load_tab {
                    self.select_file_tab(self.load_tab, ctx);
                }
                let view = self.file_view_for(left, right);
                if self.file_tab.is_none() {
                    self.file_tabs.push(FileTab::default());
                    self.file_tab = Some(self.file_tabs.len() - 1);
                }
                let swapped = match (&self.file_sides, request.sides.as_slice()) {
                    (Some([left, right]), sides) => sides == [right.clone(), left.clone()],
                    _ => false,
                };
                if let Some(tab) = self.file_tab.map(|tab| &mut self.file_tabs[tab])
                    && !(swapped && tab.conflict.is_some())
                {
                    // A file of the history is no pair of the folders.
                    tab.path = None;
                    tab.conflict = None;
                }
                self.replaced = None;
                if let Screen::Ready { file, folders } = &mut self.screen {
                    *file = Some(Box::new(view));
                    if let Some(folders) = folders {
                        folders.view.forget_opened();
                    }
                }
            }
        } else {
            self.file_tabs.clear();
            self.file_tab = None;
            self.replaced = None;
            self.conflicts = None;
            if reopen.is_some() && self.open_after_load.is_none() {
                self.open_after_load = reopen;
            }
            self.shown_request = Some(request.clone());
            self.screen = screen_for(loaded, self.options, self.mode, self.collapse, self.display);
            if request.from_list
                && let Screen::Ready {
                    file: Some(view), ..
                } = &mut self.screen
            {
                view.ask_before_replacing();
            }
            if request.remember && request.texts.iter().all(Option::is_none) {
                let output = request.output.as_deref();
                let mut recents = self.recents.borrow_mut();
                recents.add(&request.sides, output);
                for side in request.sides.iter().rev() {
                    if let Ok((repo, _)) = anydiff_core::Repository::discover(&side.path) {
                        recents.repos.add(repo.root());
                    }
                }
            }
            self.sides = request.sides;
            self.window_title = window_title(&self.sides);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.window_title.clone()));
        }
        self.file_texts = if file_sides.is_some() {
            request.texts
        } else {
            Texts::default()
        };
        self.file_sides = file_sides;
        if !in_group
            && let Screen::Ready {
                folders: Some(folders),
                ..
            } = &mut self.screen
        {
            folders.view.rules = describe_rules(&request.compare.rules);
            folders.view.path_rules = request.compare.rules;
            if let Some((_, viewed)) = viewed {
                folders.view.view_paths(&viewed);
            }
        }
        if let Some((files, shown)) = self.open_after_load.take() {
            self.open_files(&files, shown, ctx);
        }
    }

    /// Shows the versions of a file with a conflict in a new file tab.
    fn show_conflict(
        &mut self,
        conflict: Conflict,
        sides: &[Locator],
        loaded: Loaded,
        ask: bool,
        ctx: &egui::Context,
    ) {
        let options = match loaded {
            Loaded::Merge(_) => DiffOptions::default(),
            _ => self.options,
        };
        let screen = screen_for(loaded, options, self.mode, self.collapse, self.display);
        let Screen::Ready {
            file: Some(mut view),
            ..
        } = screen
        else {
            return;
        };
        if ask {
            view.ask_before_replacing();
        }
        if let (Some(list), [left, right]) = (&self.conflicts, sides)
            && [left, right].map(|side| side.rev.clone()) == [2, 3].map(|s| Some(Rev::Stage(s)))
        {
            let base = Locator {
                path: left.path.clone(),
                rev: Some(Rev::Stage(1)),
            };
            let base = Source::open(&base).and_then(|source| source.read()).ok();
            view.show_as_conflict(list.side_titles(), base);
        }
        let at = self.file_tab.map_or(self.file_tabs.len(), |tab| tab + 1);
        let sides = match sides {
            [left, right] => Some([left.clone(), right.clone()]),
            _ => None,
        };
        self.park();
        let tab = FileTab {
            view: Some(view),
            path: Some(conflict.path.clone()),
            conflict: Some(conflict),
            sides,
            texts: Texts::default(),
        };
        self.file_tabs.insert(at, tab);
        self.select_file_tab(Some(at), ctx);
    }

    /// Opens a file with a conflict in a file tab, or shows the tab that has it.
    fn open_conflict(&mut self, path: &str, ctx: &egui::Context) {
        let Some(list) = &mut self.conflicts else {
            return;
        };
        // Another program can have written the file since the list was read.
        list.reload();
        let Some(versions) = list.versions(path) else {
            return;
        };
        let Versions {
            conflict,
            sides,
            output,
            ask,
            marked,
        } = versions;
        let of_conflict = |tab: &FileTab| tab.conflict.as_ref() == Some(&conflict);
        let of_path = |tab: &FileTab| tab.path.as_deref() == Some(path);
        let tabs = &self.file_tabs;
        let same = tabs.iter().position(of_conflict);
        if let Some(tab) = same.or_else(|| tabs.iter().position(of_path)) {
            let dirty = self.tab_is_dirty(tab);
            let view = match self.file_tab == Some(tab) {
                true => self.shown_view(),
                false => self.file_tabs[tab].view.as_deref(),
            };
            // A merge that was saved is over if the file has conflict markers again.
            let over = marked && view.is_some_and(FileView::merge_succeeded);
            if same.is_some() && !over {
                // The conflict of an earlier rebase can be back.
                self.file_tabs[tab].path = Some(path.to_string());
                self.select_file_tab(Some(tab), ctx);
                return;
            }
            // The tab has another conflict of the file, as of an earlier commit of a rebase.
            if !dirty {
                self.remove_file_tab(tab, ctx);
            } else {
                self.file_tabs[tab].path = None;
            }
        }
        let request = Request {
            sides,
            output,
            in_group: true,
            conflict: Some(conflict),
            missing_ok: true,
            remember: false,
            texts: Texts::default(),
            refresh: false,
            compare: CompareOptions::default(),
            from_list: ask,
        };
        self.open(request, ctx);
    }

    /// The file view on the screen.
    fn shown_view(&self) -> Option<&FileView> {
        match &self.screen {
            Screen::Ready { file, .. } => file.as_deref(),
            Screen::Start(_) => None,
        }
    }

    /// Does what the list of conflicts asks for, and shows the result of `git add`.
    fn conflict_requests(&mut self, ctx: &egui::Context) {
        let Some(list) = &mut self.conflicts else {
            return;
        };
        let ended = list.poll();
        list.reload_if_old(ctx);
        let (open, resolve) = (list.open_request.take(), list.resolve_request.take());
        let (delete, side) = (list.deletion_request.take(), list.side_request.take());
        if let Some(result) = ended {
            let taken = self.taking_side.take();
            match result {
                // A merge has nothing to do with the version of a side.
                Ok(()) => taken
                    .iter()
                    .for_each(|conflict| self.close_merges(conflict, ctx)),
                Err(error) => self.message = Some(error),
            }
        }
        if let Some(path) = open {
            self.open_conflict(&path, ctx);
        }
        if let Some(path) = resolve {
            let list = self.conflicts.as_ref();
            let conflict = list.and_then(|list| list.unresolved(&path)).cloned();
            if let Some(conflict) = conflict {
                self.mark_resolved(&conflict, false, ctx);
            }
        }
        if let Some((path, theirs)) = side {
            let list = self.conflicts.as_ref();
            let conflict = list.and_then(|list| list.unresolved(&path)).cloned();
            if let Some(conflict) = conflict {
                self.accept_side(&conflict, theirs, false, ctx);
            }
        }
        if let Some(path) = delete {
            let list = self.conflicts.as_ref();
            let conflict = list.and_then(|list| list.unresolved(&path)).cloned();
            if let Some(conflict) = conflict {
                self.accept_deletion(&conflict, None, ctx);
            }
        }
    }

    /// The list of conflicts, read again, if it still has this conflict and runs no `git add`.
    fn current_conflict(&mut self, conflict: &Conflict) -> Option<&mut ConflictList> {
        self.message = None;
        let list = self.conflicts.as_mut().filter(|list| !list.is_adding())?;
        // Another program can have ended the merge, or started the next one of a rebase.
        list.reload();
        if list.unresolved(&conflict.path) != Some(conflict) {
            self.message = Some(format!("{}: the conflict has changed", conflict.path));
            return None;
        }
        Some(list)
    }

    /// Deletes the file of a conflict and adds its deletion to the index, for a file that a side
    /// deleted. Without `deletion`, asks first how to delete the file if it is on disk.
    fn accept_deletion(
        &mut self,
        conflict: &Conflict,
        deletion: Option<Deletion>,
        ctx: &egui::Context,
    ) {
        let Some(list) = self.current_conflict(conflict) else {
            return;
        };
        if !list.has_deletion(&conflict.path) {
            return;
        }
        if let Some(file) = list.on_disk(conflict) {
            let Some(deletion) = deletion else {
                let state = crate::conflicts::state_text(conflict);
                self.resolve_question = Some(ResolveQuestion {
                    conflict: conflict.clone(),
                    text: format!("{state}. The file in the working tree will be deleted."),
                    action: ResolveAction::Delete,
                });
                return;
            };
            if let Err(error) = delete(list.root(), &file, deletion) {
                self.message = Some(error);
                return;
            }
        }
        if let Some(list) = &mut self.conflicts {
            list.resolve(&conflict.path, Resolution::Add, ctx);
        }
    }

    /// Closes the tabs that merge a conflict, with their edits.
    fn close_merges(&mut self, conflict: &Conflict, ctx: &egui::Context) {
        for tab in (0..self.file_tabs.len()).rev() {
            let view = match self.file_tab == Some(tab) {
                true => self.shown_view(),
                false => self.file_tabs[tab].view.as_deref(),
            };
            let merges = view.is_some_and(FileView::is_merge);
            if merges && self.file_tabs[tab].conflict.as_ref() == Some(conflict) {
                self.remove_file_tab(tab, ctx);
            }
        }
    }

    /// Takes the version of ours or theirs for a conflict, and adds it to the index. Asks first if
    /// work on the file would be lost, unless `confirmed`.
    fn accept_side(
        &mut self,
        conflict: &Conflict,
        theirs: bool,
        confirmed: bool,
        ctx: &egui::Context,
    ) {
        let Some(list) = self.current_conflict(conflict) else {
            return;
        };
        if !list.has_sides(&conflict.path) {
            return;
        }
        let own_content = list.has_own_content(&conflict.path);
        let has_edits = (0..self.file_tabs.len()).any(|tab| {
            self.file_tabs[tab].conflict.as_ref() == Some(conflict) && self.tab_is_dirty(tab)
        });
        let question = match (own_content, has_edits) {
            (true, _) => Some("The file in the working tree will be replaced."),
            (_, true) => Some("The edits of the open merge will be lost."),
            _ => None,
        };
        if let Some(text) = question.filter(|_| !confirmed) {
            self.resolve_question = Some(ResolveQuestion {
                conflict: conflict.clone(),
                text: text.to_string(),
                action: ResolveAction::Take(theirs),
            });
            return;
        }
        if let Some(list) = &mut self.conflicts {
            list.resolve(&conflict.path, Resolution::Take(theirs), ctx);
            self.taking_side = Some(conflict.clone());
        }
    }

    /// Saves the merge of a conflict if it is open with edits, and adds the file to the index. Asks
    /// first if the conflict does not look resolved, unless `confirmed`.
    fn mark_resolved(&mut self, conflict: &Conflict, confirmed: bool, ctx: &egui::Context) {
        if self.current_conflict(conflict).is_none() {
            return;
        }
        let of_conflict = |tab: &FileTab| tab.conflict.as_ref() == Some(conflict);
        let shown = self
            .file_tab
            .filter(|&tab| of_conflict(&self.file_tabs[tab]));
        let tab = shown.or_else(|| self.file_tabs.iter().position(of_conflict));
        if let Some(tab) = tab.filter(|&tab| self.tab_is_dirty(tab)) {
            self.select_file_tab(Some(tab), ctx);
            let Screen::Ready {
                file: Some(view), ..
            } = &mut self.screen
            else {
                return;
            };
            let (unresolved, conflicts) = (view.unresolved(), view.conflicts());
            if unresolved > 0 && !confirmed {
                let text = match conflicts {
                    0 => {
                        let count = count_text(unresolved, "change", "changes");
                        format!("{count} to apply. The file will be staged with all changes.")
                    }
                    _ => {
                        let count =
                            count_text(conflicts, "unresolved conflict", "unresolved conflicts");
                        format!("{count}. The file will be staged with conflict markers.")
                    }
                };
                self.resolve_question = Some(ResolveQuestion {
                    conflict: conflict.clone(),
                    text,
                    action: ResolveAction::Mark,
                });
                return;
            }
            if !view.save_all() {
                self.resolve_after_save = Some((conflict.clone(), confirmed));
                return;
            }
        }
        let Some(list) = &mut self.conflicts else {
            return;
        };
        list.reload();
        match list.doubt(&conflict.path).filter(|_| !confirmed) {
            Some(text) => {
                self.resolve_question = Some(ResolveQuestion {
                    conflict: conflict.clone(),
                    text,
                    action: ResolveAction::Mark,
                });
            }
            None => list.resolve(&conflict.path, Resolution::Add, ctx),
        }
    }

    /// Marks a conflict as resolved after the questions about saving its file, if it was saved.
    fn resolve_after_save(&mut self, ctx: &egui::Context) {
        if self.shown_view().is_some_and(FileView::asks) {
            return;
        }
        if let Some((conflict, confirmed)) = self.resolve_after_save.take()
            && self.shown_conflict() == Some(&conflict)
            && self.shown_view().is_some_and(|view| !view.is_dirty())
        {
            self.mark_resolved(&conflict, confirmed, ctx);
        }
    }

    /// The conflict of the file on the screen.
    fn shown_conflict(&self) -> Option<&Conflict> {
        self.file_tabs.get(self.file_tab?)?.conflict.as_ref()
    }

    fn resolve_dialog(&mut self, ctx: &egui::Context) {
        let Some(question) = &self.resolve_question else {
            return;
        };
        let action = question.action;
        let verb = match action {
            ResolveAction::Mark => "Mark as resolved",
            ResolveAction::Delete => "Accept deletion",
            ResolveAction::Take(theirs) => ACCEPT_LABELS[usize::from(theirs)],
        };
        let (mut confirm, mut cancel, mut deletion) = (false, false, None);
        let modal = egui::Modal::new(egui::Id::unique("anydiff resolve dialog")).show(ctx, |ui| {
            ui.strong(format!("{verb}?"));
            ui.label(&question.conflict.path);
            ui.label(&question.text);
            ui.horizontal(|ui| {
                match action {
                    ResolveAction::Delete => deletion = deletion_buttons(ui),
                    _ => confirm = ui.button(verb).clicked(),
                }
                cancel = ui.button("Cancel").clicked();
            });
        });
        if confirm || deletion.is_some() {
            let conflict = question.conflict.clone();
            self.resolve_question = None;
            match action {
                ResolveAction::Mark => self.mark_resolved(&conflict, true, ctx),
                ResolveAction::Delete => self.accept_deletion(&conflict, deletion, ctx),
                ResolveAction::Take(theirs) => self.accept_side(&conflict, theirs, true, ctx),
            }
        } else if cancel || modal.should_close() {
            self.resolve_question = None;
        }
    }

    /// Opens files of the folders on the screen in tabs, by their paths, and shows the file
    /// `shown` of them, or the folders. Files that the folders do not have are left out.
    fn open_files(&mut self, files: &[String], shown: Option<usize>, ctx: &egui::Context) {
        let mut shown_tab = None;
        for (i, path) in files.iter().enumerate() {
            let Screen::Ready {
                folders: Some(folders),
                ..
            } = &self.screen
            else {
                return;
            };
            if let Some(index) = folders.view.pair_with_path(path) {
                self.open_pair_at(index, Some(true), true, ctx);
                if shown == Some(i) {
                    shown_tab = self.file_tab;
                }
            }
        }
        self.select_file_tab(shown_tab, ctx);
    }

    /// The paths of the files of the folders open in tabs, and the one on the screen.
    fn group_files(&self) -> (Vec<String>, Option<usize>) {
        let mut files = Vec::new();
        let mut shown = None;
        for (i, tab) in self.file_tabs.iter().enumerate() {
            if let Some(path) = &tab.path {
                if self.file_tab == Some(i) {
                    shown = Some(files.len());
                }
                files.push(path.clone());
            }
        }
        (files, shown)
    }

    fn file_view_for(&self, left: FileInput, right: FileInput) -> FileView {
        let mut view = FileView::new(left, right).with_options(self.options);
        view.mode = self.mode;
        view.set_collapse(self.collapse);
        view.set_display(self.display);
        view
    }

    /// The two sides that the swap button and the side headers change:
    /// those of the files shown, or of the folders if no file is shown.
    /// The flag is true for files over a folder comparison.
    fn shown_sides(&self) -> Option<([Locator; 2], bool)> {
        match &self.screen {
            // Ours stays at the left, as the buttons that take a side say.
            Screen::Ready { file: Some(_), .. } => self
                .file_sides
                .clone()
                .filter(|sides| {
                    !sides
                        .iter()
                        .all(|side| matches!(side.rev, Some(Rev::Stage(2 | 3))))
                })
                .map(|sides| (sides, self.is_group())),
            Screen::Ready {
                folders: Some(_),
                file: None,
            } => match self.sides.as_slice() {
                [left, right] => Some(([left.clone(), right.clone()], false)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The options of the folder comparison on the screen.
    fn compare_options(&self) -> CompareOptions {
        self.shown_request
            .as_ref()
            .map(|request| request.compare.clone())
            .unwrap_or_default()
    }

    /// Swaps the sides of a pair of the folders that has a link or a submodule. Returns false for
    /// anything else.
    fn swap_links(&mut self) -> bool {
        let Screen::Ready {
            folders: Some(folders),
            file: Some(_),
        } = &self.screen
        else {
            return false;
        };
        let path = self
            .file_tab
            .and_then(|tab| self.file_tabs[tab].path.as_deref());
        let Some(index) = path.and_then(|path| folders.view.pair_with_path(path)) else {
            return false;
        };
        let pair = &folders.view.comparison.pairs[index];
        let entries = [&pair.left, &pair.right].into_iter().flatten();
        if entries
            .into_iter()
            .all(|entry| entry.kind == NodeKind::File)
        {
            return false;
        }
        let Ok(([left, right], mut sides)) = pair_inputs(folders, index) else {
            return false;
        };
        // The view shows the pair as it is in the folders, or swapped already.
        let swapped = self.file_sides.as_ref() != Some(&sides);
        let view = if swapped {
            self.file_view_for(left, right)
        } else {
            sides.reverse();
            self.file_view_for(right, left)
        };
        self.file_sides = Some(sides);
        if let Screen::Ready { file, .. } = &mut self.screen {
            *file = Some(Box::new(view));
        }
        true
    }

    /// Opens the comparison shown with its sides swapped.
    fn swap(&mut self, ctx: &egui::Context) {
        // Loading the sides again would follow a link, and show the file that it points to.
        if self.swap_links() {
            return;
        }
        if let Some(([left, right], in_group)) = self.shown_sides() {
            let [left_text, right_text] = self.shown_texts();
            if let Screen::Ready {
                folders: Some(folders),
                ..
            } = &self.screen
                && !in_group
            {
                let mut viewed = folders.view.viewed_paths();
                viewed.iter_mut().for_each(|paths| paths.reverse());
                self.viewed_after_swap = Some((vec![right.clone(), left.clone()], viewed));
            }
            self.request(
                Request {
                    compare: match in_group {
                        // The folders stay as they are under the swapped files.
                        true => self.compare_options(),
                        false => swapped(self.compare_options()),
                    },
                    sides: vec![right, left],
                    output: None,
                    in_group,
                    conflict: None,
                    // The sides were shown: one that does not exist was shown empty, and stays so.
                    missing_ok: true,
                    remember: true,
                    texts: [right_text, left_text],
                    refresh: false,
                    from_list: false,
                },
                ctx,
            );
        }
    }

    /// Pasted texts of the two sides that [`App::shown_sides`] gives.
    fn shown_texts(&self) -> Texts {
        match &self.screen {
            Screen::Ready { file: Some(_), .. } => self.file_texts.clone(),
            _ => Texts::default(),
        }
    }

    /// Opens the comparison shown with one side replaced by a file or folder,
    /// or by pasted text.
    fn replace_side(
        &mut self,
        side: usize,
        locator: Locator,
        text: Option<Arc<str>>,
        ctx: &egui::Context,
    ) {
        if let Some((mut sides, in_group)) = self.shown_sides() {
            let mut texts = self.shown_texts();
            sides[side] = locator;
            texts[side] = text;
            // The side that stays can be one that was shown empty.
            let missing_ok = Source::open(&sides[1 - side]).is_err();
            self.request(
                Request {
                    compare: self.compare_options(),
                    sides: sides.to_vec(),
                    output: None,
                    in_group,
                    conflict: None,
                    missing_ok,
                    remember: true,
                    texts,
                    refresh: false,
                    from_list: false,
                },
                ctx,
            );
        }
    }

    /// Shows the comparison that loads once it is ready.
    fn poll_loading(&mut self, ctx: &egui::Context) {
        if let Some(load) = &self.loading
            && let Ok(result) = load.receiver.try_recv()
        {
            let request = self.loading.take().expect("a load").request;
            self.finish_loading(request, result, ctx);
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.poll_loading(&ctx);
        self.theme = ctx.options(|o| o.theme_preference);
        self.zoom_keys(&ctx);
        if let Screen::Ready {
            file: Some(view), ..
        } = &self.screen
        {
            if let Some(outcome) = &self.merge_outcome {
                outcome.store(view.merge_succeeded(), Ordering::Relaxed);
            }
            self.display = view.display();
            if !view.is_merge() {
                self.options = view.options();
                self.mode = view.mode;
                self.collapse = view.collapse;
            }
        }
        self.take_dropped_files(&ctx);
        let window = ui.max_rect();
        let action = self.title_bar(ui);
        match action {
            TitleAction::None => {}
            TitleAction::Start => self.tab_event = Some(TabEvent::New),
            // A tab of this group shows at once, so that this frame does not draw the old one.
            TitleAction::Tab(TabEvent::Select(target))
                if self.is_group()
                    && self
                        .strip
                        .get(self.strip_index)
                        .is_some_and(|tab| tab.target.session == target.session) =>
            {
                self.select_file_tab(target.file, &ctx);
            }
            TitleAction::Tab(event) => self.tab_event = Some(event),
            TitleAction::Command(command) => self.command = Some(command),
        }
        let question = dialog_is_open(&ctx);
        if self.shows_files_panel_button()
            && !question
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::B))
        {
            self.files_panel = !self.files_panel;
        }
        if self.shows_files_panel_button() && !question {
            let (next, previous) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::ALT, Key::ArrowDown),
                    i.consume_key(egui::Modifiers::ALT, Key::ArrowUp),
                )
            });
            if next || previous {
                self.step_file(next, &ctx);
            }
        }
        self.conflict_requests(&ctx);
        if self.has_folders()
            && !question
            && ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::F)
            })
        {
            self.open_search();
        }
        self.history_panel(ui, &ctx);
        self.files_panel(ui);
        self.search_panel(ui);
        let tools = self.tools();
        if let Screen::Ready { folders, file } = &mut self.screen {
            if let Some(view) = file {
                view.tools = tools;
                view.file_sides.clone_from(&self.file_sides);
            }
            if let Some(folders) = folders {
                folders.view.tools = tools;
                folders.count_lines(self.options, &ctx);
            }
        }
        let mut open = None;
        let mut change = None;
        let mut step_file = None;
        let mut refresh = false;
        let loading = self.loading.is_some();
        // A file comparison uses the width of the window: a thin margin around it.
        let mut frame = egui::Frame::central_panel(ui.style());
        if self.shows_file() && !loading {
            frame = frame.inner_margin(egui::Margin::same(4));
        }
        let (merge_tool, group) = (self.is_merge_tool(), self.is_group());
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            if loading {
                ui.centered_and_justified(|ui| ui.spinner());
                return;
            }
            match &mut self.screen {
                // The merge did not load, and another comparison is not what the tool waits for.
                Screen::Start(start) if merge_tool => {
                    let error = start
                        .error
                        .as_deref()
                        .unwrap_or("There is no merge to show");
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                Screen::Start(start) => {
                    open = start.show(ui, &mut self.recents.borrow_mut());
                    if std::mem::take(&mut start.about) {
                        self.command = Some(Command::About);
                    }
                }
                Screen::Ready { folders, file } => {
                    if let Some(text) = self.message.as_ref() {
                        ui.colored_label(ui.visuals().error_fg_color, text.as_str());
                    }
                    if let Some(view) = file {
                        view.show(ui);
                        change = view.change_request.take();
                        self.new_comparison = view.commit_request.take();
                        step_file = view.step_past_end.take().filter(|_| group);
                        return;
                    }
                    if let Some(folders) = folders {
                        folders.view.show(ui);
                    } else if let Some(conflicts) = &mut self.conflicts {
                        conflicts.show(ui);
                    }
                }
            }
        });
        let tool = match &mut self.screen {
            Screen::Ready { folders, file } => file
                .as_mut()
                .and_then(|view| view.tool_request.take())
                .or_else(|| folders.as_mut().and_then(|f| f.view.tool_request.take())),
            Screen::Start(_) => None,
        };
        match tool {
            Some(Tool::Swap) => self.swap(&ctx),
            Some(Tool::Files) => self.files_panel = !self.files_panel,
            Some(Tool::History) => self.toggle_history(&ctx),
            Some(Tool::Resolve) => {
                if let Some(conflict) = self.shown_conflict().cloned() {
                    self.mark_resolved(&conflict, false, &ctx);
                }
            }
            Some(Tool::Accept(theirs)) => {
                if let Some(conflict) = self.shown_conflict().cloned() {
                    self.accept_side(&conflict, theirs, false, &ctx);
                }
            }
            Some(Tool::AcceptDeletion) => {
                if let Some(conflict) = self.shown_conflict().cloned() {
                    self.accept_deletion(&conflict, None, &ctx);
                }
            }
            None => {}
        }
        self.note_saved(&ctx);
        self.resolve_after_save(&ctx);
        let (folder_change, folder_refresh) = self.folder_requests(&ctx);
        change = change.or(folder_change);
        refresh |= folder_refresh;
        if let Some(sides) = open {
            self.open_start_sides(&sides, &ctx);
        }
        if let Some((side, pick)) = change {
            self.open_change_dialog(side, pick);
        }
        if let Some(forward) = step_file {
            self.step_file(forward, &ctx);
        }
        if self.folder_action_dialog(&ctx) {
            refresh = true;
        }
        if refresh && let [left, right] = self.sides.as_slice() {
            let sides = vec![left.clone(), right.clone()];
            self.open(
                Request {
                    compare: self.compare_options(),
                    sides,
                    output: None,
                    in_group: false,
                    conflict: None,
                    // A folder that does not exist, as in the history, stays an empty folder.
                    missing_ok: self.shown_request.as_ref().is_some_and(|r| r.missing_ok),
                    remember: false,
                    texts: Texts::default(),
                    refresh: true,
                    from_list: false,
                },
                &ctx,
            );
        }
        self.change_side_dialog(&ctx);
        self.dropped_file_dialog(&ctx);
        self.confirm_close_dialog(&ctx);
        self.resolve_dialog(&ctx);
        self.ask_about_unsaved_edits(&ctx);
        self.show_found_line();
        self.paint_drop_hint(ui, window);
        window::resize_edges(ui, window);
    }

    /// The buttons of the headers that act on the comparison on the screen.
    fn tools(&self) -> Tools {
        // A window that a merge tool waits for stays on its merge.
        let free = self.merge_outcome.is_none() && self.loading.is_none();
        let can_list = free && (self.history.is_some() || self.history_listable());
        let resolve = self.resolve_state();
        let deletion = resolve == Some(Resolve::Unresolved)
            && self
                .conflicts
                .as_ref()
                .zip(self.shown_conflict())
                .is_some_and(|(list, conflict)| list.has_deletion(&conflict.path));
        let sides = self
            .conflicts
            .as_ref()
            .zip(self.shown_conflict())
            .filter(|(list, conflict)| list.has_sides(&conflict.path))
            .map(|_| resolve == Some(Resolve::Unresolved));
        Tools {
            swap: free && self.shown_sides().is_some(),
            files: self.shows_files_panel_button().then_some(self.files_panel),
            history: can_list.then_some(self.history.is_some()),
            resolve,
            deletion,
            sides,
        }
    }

    /// How far the conflict of the file on the screen is. None for a file without a conflict, and
    /// for one that has another conflict now.
    fn resolve_state(&self) -> Option<Resolve> {
        let (list, shown) = (self.conflicts.as_ref()?, self.shown_conflict()?);
        match list.unresolved(&shown.path) {
            None => Some(Resolve::Resolved),
            Some(now) if now != shown => None,
            Some(_) if list.is_adding() => Some(Resolve::Adding),
            Some(_) => Some(Resolve::Unresolved),
        }
    }

    /// The path of the file on the screen in the folders or in the list of conflicts.
    fn shown_path(&self) -> Option<String> {
        self.file_tabs.get(self.file_tab?)?.path.clone()
    }

    /// True if a file of a group is on the screen, which the panel of files goes with.
    fn shows_files_panel_button(&self) -> bool {
        self.loading.is_none() && self.shows_file() && self.is_group()
    }

    /// Counts the lines of the files of the folders that were saved.
    fn note_saved(&mut self, ctx: &egui::Context) {
        if let Some(list) = &mut self.conflicts {
            let shown = match &mut self.screen {
                Screen::Ready { file, .. } => file.as_deref_mut(),
                Screen::Start(_) => None,
            };
            let hidden = self.file_tabs.iter_mut();
            let hidden = hidden.filter_map(|tab| tab.view.as_deref_mut());
            let mut saved = false;
            for view in hidden.chain(shown) {
                saved |= std::mem::take(&mut view.saved);
            }
            if saved {
                list.reload();
                ctx.request_repaint();
            }
            return;
        }
        let Screen::Ready {
            folders: Some(folders),
            file,
        } = &mut self.screen
        else {
            return;
        };
        let shown = self.file_tab;
        for (index, tab) in self.file_tabs.iter_mut().enumerate() {
            let view = match shown == Some(index) {
                true => file.as_mut(),
                false => tab.view.as_mut(),
            };
            if view.is_some_and(|view| std::mem::take(&mut view.saved))
                && let Some(path) = &tab.path
                && let Some(pair) = folders.view.pair_with_path(path)
            {
                folders.saved(pair, self.options, ctx);
            }
        }
    }

    fn has_folders(&self) -> bool {
        let folders = matches!(
            self.screen,
            Screen::Ready {
                folders: Some(_),
                ..
            }
        );
        folders && self.loading.is_none()
    }

    /// Opens the search in the files, or gives it the keyboard.
    fn open_search(&mut self) {
        self.search_open = true;
        self.search.find.focus = true;
    }

    /// Draws the search in the files of the folder comparison, under the file or the folders.
    fn search_panel(&mut self, ui: &mut Ui) {
        let loading = self.loading.is_some();
        let Screen::Ready {
            folders: Some(folders),
            ..
        } = &mut self.screen
        else {
            return;
        };
        if !self.search_open || loading {
            return;
        }
        let action = egui::Panel::bottom("anydiff search")
            .resizable(true)
            .default_size(220.0)
            .size_range(90.0..=600.0)
            .show(ui, |ui| {
                let sides = [&folders.left, &folders.right];
                self.search.show(ui, &folders.view, sides, self.options)
            })
            .inner;
        match action {
            SearchAction::None => {}
            SearchAction::Close => self.search_open = false,
            SearchAction::Open(index, line) => {
                folders.view.open_request = Some((index, false));
                self.found_line = Some((index, line));
            }
        }
    }

    /// Goes to the line that was chosen in the search, once its file is on the screen.
    fn show_found_line(&mut self) {
        // A question about unsaved edits comes before the file.
        if self.pending.is_some() {
            return;
        }
        let Some((index, line)) = self.found_line.take() else {
            return;
        };
        if let Screen::Ready {
            folders: Some(folders),
            file: Some(view),
        } = &mut self.screen
            && folders.view.opened_pair() == Some(index)
        {
            view.show_match(line.side, line.line as usize, line.first, &self.search.find);
        }
    }

    /// Draws the files of the folder comparison at the left of the file on the screen.
    fn files_panel(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        // The panel stays while a file with a conflict loads beside it.
        let loads = self.conflicts.is_some() && self.shows_file();
        if !self.files_panel || !(loads || self.shows_files_panel_button()) {
            return;
        }
        let Screen::Ready { folders, .. } = &mut self.screen else {
            return;
        };
        let mut close = false;
        let mut step = None;
        // A narrow window makes the panel narrower. A wider one brings back its own width.
        let limit = (ui.available_width() * MAX_PANEL_SHARE).max(MIN_FILES_PANEL_WIDTH);
        let limited = self.files_panel_width > limit;
        let panel = match limited {
            true => egui::Panel::left("anydiff files narrow").exact_size(limit),
            false => egui::Panel::left("anydiff files")
                .resizable(true)
                .default_size(self.files_panel_width)
                .size_range(crate::settings::FILES_PANEL_WIDTHS),
        };
        let response = panel.show(ui, |ui| {
            let short = ui.available_width() < SHORT_COUNTS_WIDTH;
            let counts = |[done, total]: [usize; 2], name: &str| match short {
                true => format!("{done}/{total}"),
                false => format!("{done} of {total} {name}"),
            };
            ui.horizontal(|ui| {
                if let Some(folders) = folders {
                    ui.strong(format!("{}  Files", icon::TREE_VIEW));
                    let pairs = folders.view.comparison.pairs.iter();
                    let changed = pairs
                        .filter(|p| p.status != anydiff_core::Status::Equal)
                        .count();
                    ui.weak(match folders.view.viewed_counts() {
                        Some(viewed) => counts(viewed, "viewed"),
                        None if short => changed.to_string(),
                        None => format!("{changed} changed"),
                    });
                } else if let Some(conflicts) = &self.conflicts {
                    ui.strong(format!("{}  Conflicts", icon::GIT_MERGE));
                    ui.weak(counts(conflicts.counts(), "resolved"));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui
                        .add(egui::Button::new(icon::X).frame(false))
                        .on_hover_text(Command::FilesPanel.hint("Close"))
                        .clicked();
                    if let Some(folders) = folders
                        && ui
                            .add(egui::Button::new(icon::MAGNIFYING_GLASS).frame(false))
                            .on_hover_text(Command::FindInFiles.hint("Find in files"))
                            .clicked()
                    {
                        folders.view.search_request = true;
                    }
                    if ui
                        .add(egui::Button::new(icon::CARET_DOWN).frame(false))
                        .on_hover_text(Command::NextFile.hint("Next file"))
                        .clicked()
                    {
                        step = Some(true);
                    }
                    if ui
                        .add(egui::Button::new(icon::CARET_UP).frame(false))
                        .on_hover_text(Command::PreviousFile.hint("Previous file"))
                        .clicked()
                    {
                        step = Some(false);
                    }
                });
            });
            if let Some(folders) = folders {
                folders.view.show_compact(ui);
            } else if let Some(conflicts) = &mut self.conflicts {
                ui.add_space(4.0);
                conflicts.show_compact(ui);
            }
        });
        if !limited {
            self.files_panel_width = response.response.rect.width();
        }
        if close {
            self.files_panel = false;
        }
        if let Some(forward) = step {
            self.step_file(forward, ui.ctx());
        }
    }

    /// Does what the folder view asks for: open or expand a row, copy or delete files, change a side.
    /// Returns the side to change, and whether to compare the folders again.
    fn folder_requests(&mut self, ctx: &egui::Context) -> (Option<(usize, bool)>, bool) {
        let Screen::Ready {
            folders: Some(folders),
            file,
        } = &mut self.screen
        else {
            return (None, false);
        };
        let change = folders.view.change_request.take();
        let refresh = std::mem::take(&mut folders.view.refresh_request);
        if std::mem::take(&mut folders.view.conflicts_request) {
            self.list_conflicts = folders.working_tree().map(Path::to_path_buf);
        }
        if std::mem::take(&mut folders.view.search_request) {
            self.search_open = true;
            self.search.find.focus = true;
        }
        match folders.view.action_request.take() {
            Some(FolderAction::Open { side, path, reveal }) => {
                let root = [&folders.left, &folders.right][side].disk_path();
                if let Some(root) = root
                    && let Err(error) = crate::external::open(&root.join(&path), reveal)
                {
                    self.message = Some(error);
                }
            }
            Some(action) => {
                let question = describe_action(&action);
                self.folder_action = Some((action, question));
            }
            None => {}
        }
        if let Some(index) = folders.view.expand_request.take() {
            match equal_folder_files(folders, index) {
                Ok(files) => folders.view.expand_equal_folder(index, files),
                Err(error) => self.message = Some(error),
            }
        }
        let open = folders.view.open_request.take();
        let shown_dirty = file.as_ref().is_some_and(|view| view.is_dirty());
        if let Some((index, new_tab)) = open {
            if new_tab {
                self.put_back_replaced(index, ctx);
            }
            if new_tab || self.file_tab_of(index).is_some() || !shown_dirty {
                self.open_pair_at(index, None, new_tab, ctx);
            } else {
                self.pending = Some(Pending::OpenPair(index, None));
            }
        }
        (change, refresh)
    }

    /// Opens the next file of the group, or the previous one if not `forward`.
    fn step_file(&mut self, forward: bool, ctx: &egui::Context) {
        if let Some(list) = &self.conflicts {
            let mut next = list.neighbour(self.shown_path().as_deref(), forward);
            while let Some(path) = next.take_if(|path| !list.can_open(path)) {
                next = list.neighbour(Some(&path), forward);
            }
            if let Some(path) = next {
                self.open_conflict(&path, ctx);
            }
            return;
        }
        let Screen::Ready {
            folders: Some(folders),
            file: Some(view),
        } = &self.screen
        else {
            return;
        };
        let Some(index) = folders
            .view
            .neighbour_pair(folders.view.opened_pair(), forward)
        else {
            return;
        };
        if view.is_dirty() && self.file_tab_of(index).is_none() {
            self.pending = Some(Pending::OpenPair(index, Some(forward)));
        } else {
            self.open_pair_at(index, Some(forward), false, ctx);
        }
    }

    /// Opens a pair of the folder view in the tab of the file on the screen, or in a new tab
    /// after it with `new_tab`, or without a file on the screen. A pair that a tab shows
    /// already is shown in its tab. With a step, as for [`Pending::OpenPair`], the panel of
    /// files scrolls to it and the view goes to its first or last change.
    fn open_pair_at(
        &mut self,
        index: usize,
        step: Option<bool>,
        new_tab: bool,
        ctx: &egui::Context,
    ) {
        if let Some(tab) = self.file_tab_of(index) {
            self.select_file_tab(Some(tab), ctx);
            if let Some(view) = self.folder_view() {
                view.set_viewed(index, true);
            }
            if let (
                Some(forward),
                Screen::Ready {
                    file: Some(view), ..
                },
            ) = (step, &mut self.screen)
            {
                view.go_to_end_change(forward);
            }
            return;
        }
        let Screen::Ready {
            folders: Some(folders),
            ..
        } = &self.screen
        else {
            return;
        };
        let path = folders.view.comparison.pairs[index].path().to_string();
        let (mut view, sides) = match open_pair(folders, index, self.options) {
            Ok(opened) => opened,
            Err(error) => {
                self.message = Some(error);
                return;
            }
        };
        view.mode = self.mode;
        view.set_collapse(self.collapse);
        view.set_display(self.display);
        if let Some(forward) = step {
            view.go_to_end_change(forward);
        }
        let now = ctx.input(|i| i.time);
        match self.file_tab {
            Some(tab) if !new_tab => {
                let old = self.take_shown_file(tab);
                // A double click can put back what the click replaced, unless it had edits.
                self.replaced = old
                    .view
                    .as_ref()
                    .is_some_and(|view| !view.is_dirty())
                    .then_some((now, old));
                self.file_tabs[tab].path = Some(path);
            }
            shown => {
                self.park();
                let at = shown.map_or(self.file_tabs.len(), |tab| tab + 1);
                let tab = FileTab {
                    path: Some(path),
                    ..FileTab::default()
                };
                self.file_tabs.insert(at, tab);
                self.file_tab = Some(at);
                self.replaced = None;
            }
        }
        if let Screen::Ready {
            folders: Some(folders),
            file,
        } = &mut self.screen
        {
            *file = Some(Box::new(view));
            folders.view.select_pair(index, true);
            folders.view.set_viewed(index, true);
        }
        self.file_sides = Some(sides);
        self.file_texts = Texts::default();
        self.message = None;
        self.follow_history(ctx);
    }

    /// The file tab that shows a pair of the folders.
    fn file_tab_of(&self, index: usize) -> Option<usize> {
        let Screen::Ready {
            folders: Some(folders),
            ..
        } = &self.screen
        else {
            return None;
        };
        let path = folders.view.comparison.pairs.get(index)?.path();
        self.file_tabs
            .iter()
            .position(|tab| tab.path.as_deref() == Some(path))
    }

    /// Takes the file on the screen out of the screen, for the file tab `tab` that shows it.
    fn take_shown_file(&mut self, tab: usize) -> FileTab {
        let view = match &mut self.screen {
            Screen::Ready { file, .. } => file.take(),
            Screen::Start(_) => None,
        };
        FileTab {
            view,
            path: self.file_tabs[tab].path.clone(),
            conflict: self.file_tabs[tab].conflict.take(),
            sides: self.file_sides.take(),
            texts: std::mem::take(&mut self.file_texts),
        }
    }

    /// Keeps the file on the screen in its tab, and shows the folders.
    fn park(&mut self) {
        if let Some(tab) = self.file_tab.take() {
            self.file_tabs[tab] = self.take_shown_file(tab);
        }
        if let Screen::Ready {
            folders: Some(folders),
            ..
        } = &mut self.screen
        {
            folders.view.forget_opened();
        }
    }

    /// Shows a file tab of the group, or the folders for None.
    pub(crate) fn select_file_tab(&mut self, tab: Option<usize>, ctx: &egui::Context) {
        if tab == self.file_tab || tab.is_some_and(|tab| tab >= self.file_tabs.len()) {
            return;
        }
        self.park();
        self.replaced = None;
        if let Some(tab) = tab {
            let FileTab {
                view,
                path,
                sides,
                texts,
                ..
            } = &mut self.file_tabs[tab];
            if let Screen::Ready { file, .. } = &mut self.screen {
                *file = view.take();
            }
            if let Some(list) = &mut self.conflicts
                && let Some(path) = path
            {
                list.select(path);
            }
            if let Screen::Ready {
                folders: Some(folders),
                ..
            } = &mut self.screen
                && let Some(index) = path.as_deref().and_then(|p| folders.view.pair_with_path(p))
            {
                folders.view.select_pair(index, true);
            }
            self.file_sides = sides.take();
            self.file_texts = std::mem::take(texts);
            self.file_tab = Some(tab);
        }
        self.follow_history(ctx);
    }

    /// The file tab on the screen, in a group.
    pub(crate) fn file_tab(&self) -> Option<usize> {
        self.file_tab
    }

    /// True if the tab is a folder comparison or a list of conflicts, which have a group of tabs in
    /// the title bar.
    pub(crate) fn is_group(&self) -> bool {
        let folders = matches!(
            self.screen,
            Screen::Ready {
                folders: Some(_),
                ..
            }
        );
        folders || self.conflicts.is_some()
    }

    /// After a click replaced the file on the screen with the pair `index`, and the double
    /// click of that click opens the pair in a new tab, the replaced file comes back.
    fn put_back_replaced(&mut self, index: usize, ctx: &egui::Context) {
        let delay = ctx.options(|o| o.input_options.max_double_click_delay);
        let now = ctx.input(|i| i.time);
        let Some((time, old)) = self.replaced.take() else {
            return;
        };
        let Some(tab) = self
            .file_tab
            .filter(|&tab| self.file_tab_of(index) == Some(tab))
        else {
            return;
        };
        if now - time > delay {
            return;
        }
        let FileTab {
            view,
            path,
            sides,
            texts,
            ..
        } = old;
        if let Screen::Ready {
            folders: Some(folders),
            file,
        } = &mut self.screen
        {
            *file = view;
            match path.as_deref().and_then(|p| folders.view.pair_with_path(p)) {
                Some(index) => folders.view.select_pair(index, false),
                None => folders.view.forget_opened(),
            }
        }
        self.file_tabs[tab].path = path;
        self.file_sides = sides;
        self.file_texts = texts;
    }

    /// True if a file tab has edits that are not saved.
    fn tab_is_dirty(&self, tab: usize) -> bool {
        if self.file_tab == Some(tab) {
            return self.shown_is_dirty();
        }
        let FileTab { view, conflict, .. } = &self.file_tabs[tab];
        view.as_ref()
            .is_some_and(|view| has_edits(view, conflict.as_ref()))
    }

    /// Closes a file tab of the group, after asking about its unsaved edits.
    pub(crate) fn close_file_tab(&mut self, tab: usize, ctx: &egui::Context) {
        if tab >= self.file_tabs.len() {
            return;
        }
        let dirty = self.tab_is_dirty(tab);
        if dirty {
            self.select_file_tab(Some(tab), ctx);
            self.pending = Some(Pending::CloseFileTab(tab));
        } else {
            self.remove_file_tab(tab, ctx);
        }
    }

    /// Removes a file tab. If it was on the screen, the next tab shows, or the one before it,
    /// or the folders.
    fn remove_file_tab(&mut self, tab: usize, ctx: &egui::Context) {
        let shown = self.file_tab;
        if shown == Some(tab) {
            self.park();
        }
        self.file_tabs.remove(tab);
        self.load_tab = match self.load_tab {
            Some(loading) if loading == tab => None,
            Some(loading) if loading > tab => Some(loading - 1),
            loading => loading,
        };
        self.replaced = None;
        match shown {
            Some(shown) if shown == tab => {
                let next = (!self.file_tabs.is_empty()).then(|| tab.min(self.file_tabs.len() - 1));
                self.select_file_tab(next, ctx);
            }
            Some(shown) if shown > tab => self.file_tab = Some(shown - 1),
            _ => {}
        }
    }

    /// A history of a file follows the file on the screen. That of the folders stays.
    fn follow_history(&mut self, ctx: &egui::Context) {
        if self.history.as_ref().is_some_and(|panel| !panel.folder)
            && let Some([_, right]) = &self.file_sides
        {
            self.history = Some(HistoryPanel::load(right.clone(), false, ctx));
        }
    }

    /// Draws the history panel, and opens the commit that the user clicked.
    fn history_panel(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let Some(panel) = &mut self.history else {
            return;
        };
        panel.poll();
        let action = egui::Panel::right("anydiff history")
            .resizable(true)
            .default_size(340.0)
            .size_range(220.0..=800.0)
            .show(ui, |ui| panel.show(ui, &mut self.history_details))
            .inner;
        // A commit of a folder replaces the folders on the screen.
        let (sides, file) = match action {
            PanelAction::None => return,
            PanelAction::Close => {
                self.history = None;
                return;
            }
            PanelAction::Open(index) => (panel.sides(index), !panel.folder),
            PanelAction::OpenFile(sides) => (Some(sides), true),
        };
        let Some(sides) = sides else {
            return;
        };
        let in_group = file && self.is_group();
        self.request(
            Request {
                compare: self.compare_options(),
                sides: sides.to_vec(),
                output: None,
                in_group,
                conflict: None,
                missing_ok: true,
                remember: false,
                texts: Texts::default(),
                refresh: false,
                from_list: false,
            },
            ctx,
        );
    }

    /// The title of the tab: the file or folder names of the comparison.
    /// For a folder comparison, the names of the folders.
    pub(crate) fn tab_title(&self) -> String {
        if let Some(conflicts) = &self.conflicts {
            return conflicts.title();
        }
        let file_sides = self.file_sides.as_ref().filter(|_| !self.is_group());
        match (&self.screen, file_sides, self.sides.as_slice()) {
            (Screen::Start(_), ..) => "New comparison".to_string(),
            (_, Some([left, right]), _) => pair_title(left, right),
            (_, None, [_, base, _]) => format!("Merge {}", side_name(base)),
            (_, None, [left, right]) => pair_title(left, right),
            _ => "anydiff".to_string(),
        }
    }

    /// The tabs of this tab in the title bar: one, or the folders and their files for a
    /// folder comparison. `session` is the index of this tab, and `group` that of its group.
    pub(crate) fn strip_tabs(&self, session: usize, group: Option<usize>) -> Vec<StripTab> {
        let mut tabs = vec![StripTab {
            title: self.tab_title(),
            dirty: !self.is_group() && self.has_unsaved_edits(),
            target: TabTarget {
                session,
                file: None,
            },
            group,
            icon: match self.conflicts {
                Some(_) => egui_phosphor::regular::GIT_MERGE,
                None => egui_phosphor::regular::FOLDERS,
            },
        }];
        if !self.is_group() {
            return tabs;
        }
        for (index, tab) in self.file_tabs.iter().enumerate() {
            let shown = self.file_tab == Some(index);
            let (view, sides) = if shown {
                let view = match &self.screen {
                    Screen::Ready { file, .. } => file.as_deref(),
                    Screen::Start(_) => None,
                };
                (view, self.file_sides.as_ref())
            } else {
                (tab.view.as_deref(), tab.sides.as_ref())
            };
            tabs.push(StripTab {
                title: match (&tab.conflict, sides, view) {
                    (Some(conflict), ..) => conflict.name().to_string(),
                    (_, Some([left, right]), _) => pair_title(left, right),
                    (_, None, Some(view)) => view.title(),
                    (_, None, None) => "File".to_string(),
                },
                dirty: self.tab_is_dirty(index),
                target: TabTarget {
                    session,
                    file: Some(index),
                },
                group,
                icon: "",
            });
        }
        tabs
    }

    /// A new tab with the start screen, with the preferences of this one,
    /// and the fields set to the sides of this one.
    pub(crate) fn new_tab(&self) -> Session {
        // The start screen has no field for the output of a merge, and would save over the base.
        let own_output = self
            .shown_request
            .as_ref()
            .is_some_and(|request| !request.saves_to_base());
        let sides: Vec<String> = match own_output {
            true => Vec::new(),
            false => self.sides.iter().map(ToString::to_string).collect(),
        };
        let mut tab = Session::start();
        tab.screen = Screen::Start(StartScreen::with_sides(&sides));
        tab.options = self.options;
        tab.given_options = self.given_options;
        tab.mode = self.mode;
        tab.collapse = self.collapse;
        tab.display = self.display;
        tab.theme = self.theme;
        tab.zoom = self.zoom;
        tab.files_panel = self.files_panel;
        tab.files_panel_width = self.files_panel_width;
        tab.history_details = self.history_details;
        tab.recents = Rc::clone(&self.recents);
        tab.restore_tabs = Rc::clone(&self.restore_tabs);
        tab
    }

    /// A new tab with an empty start screen and the preferences of this one.
    pub(crate) fn new_start(&self) -> Session {
        let mut tab = self.new_tab();
        tab.screen = Screen::Start(StartScreen::default());
        tab
    }

    /// True if the tab shows the start screen of a comparison without a right side.
    pub(crate) fn waits_for_a_side(&self) -> bool {
        self.loading.is_none()
            && !self.is_merge_tool()
            && matches!(&self.screen, Screen::Start(start)
                if !start.merge && start.right.trim().is_empty())
    }

    /// Puts a side in the first empty field of the start screen, and compares the two sides
    /// once both are there. `started` is when the command of the side started.
    pub(crate) fn take_side(
        &mut self,
        side: &Locator,
        started: Option<SystemTime>,
        ctx: &egui::Context,
    ) {
        let Screen::Start(start) = &mut self.screen else {
            return;
        };
        let text = side.to_string();
        start.error = None;
        if start.left.trim().is_empty() {
            start.left = text;
            start.left_started = started;
        } else if start.left != text {
            // Explorer starts the commands of two selected files at the same time and they
            // arrive in any order, so these sides are in the order of their paths.
            if started_together(start.left_started, started) {
                if text.to_lowercase() < start.left.to_lowercase() {
                    start.right = std::mem::replace(&mut start.left, text);
                } else {
                    start.right = text;
                }
            } else {
                let old = crate::start::parse_locator(&start.left);
                let listed = self.recents.borrow().has(&[old, side.clone()]);
                self.late_side = Some(LateSide {
                    new_to_list: !listed,
                    left: start.left.clone(),
                    side: side.clone(),
                    started,
                });
                start.right = text;
            }
            let sides = start.sides();
            self.open_start_sides(&sides, ctx);
        }
    }

    /// The side that this tab compares with an older left side, if the command of another side
    /// started together with that of this side. Then the two are the files selected in Explorer.
    pub(crate) fn take_late_side(&mut self, started: Option<SystemTime>) -> Option<LateSide> {
        self.late_side
            .take_if(|late| started_together(late.started, started))
    }

    /// What this tab shows, to open it again after it is closed. None for the start screen.
    pub(crate) fn closed_tab(&self) -> Option<ClosedTab> {
        // A tab that still loads, as a tab of the last session that was never shown,
        // is what it loads.
        let loading = self
            .loading
            .as_ref()
            .filter(|load| !load.request.in_group && !load.request.refresh);
        if let Some(load) = loading {
            let (files, shown) = self.open_after_load.clone().unwrap_or_default();
            return Some(ClosedTab::Comparison {
                request: Box::new(load.request.clone()),
                files,
                shown,
            });
        }
        if let Some(list) = &self.conflicts {
            let root = || ClosedTab::Conflicts(list.root().to_path_buf());
            return list.has_unresolved().then(root);
        }
        let request = Box::new(self.shown_request.clone()?);
        let (files, shown) = self.group_files();
        Some(ClosedTab::Comparison {
            request,
            files,
            shown,
        })
    }

    /// A new tab that opens again what a closed tab showed.
    pub(crate) fn reopen(&self, closed: ClosedTab, ctx: &egui::Context) -> Session {
        let (request, files, shown) = match closed {
            ClosedTab::Comparison {
                request,
                files,
                shown,
            } => (*request, files, shown),
            ClosedTab::Conflicts(root) => return self.conflicts_tab(ConflictList::new(&root)),
        };
        let mut tab = self.new_tab();
        let sides: Vec<String> = match request.saves_to_base() {
            true => {
                let sides = request.sides.iter();
                sides.map(ToString::to_string).collect()
            }
            false => Vec::new(),
        };
        tab.screen = Screen::Start(StartScreen::with_sides(&sides));
        tab.open_after_load = Some((files, shown));
        let request = Request {
            remember: false,
            // The file can have the result of the merge that was closed.
            from_list: request.output.is_some(),
            ..request
        };
        tab.open(request, ctx);
        tab
    }

    /// A new tab with two versions of a file, which can be missing. It is not added to the recent
    /// list.
    pub(crate) fn comparison_tab(&self, sides: [Locator; 2], ctx: &egui::Context) -> Session {
        let mut tab = self.new_start();
        let request = Request {
            compare: CompareOptions::default(),
            sides: sides.to_vec(),
            output: None,
            in_group: false,
            conflict: None,
            missing_ok: true,
            remember: false,
            texts: Texts::default(),
            refresh: false,
            from_list: false,
        };
        tab.open(request, ctx);
        tab
    }

    /// Shows the list of conflicts, if this tab has that of the repository with the working tree
    /// `root`.
    pub(crate) fn show_conflicts_of(&mut self, root: &Path, ctx: &egui::Context) -> bool {
        let Some(list) = self.conflicts.as_mut().filter(|list| list.root() == root) else {
            return false;
        };
        list.reload();
        self.select_file_tab(None, ctx);
        true
    }

    /// A new tab with a list of conflicts.
    pub(crate) fn conflicts_tab(&self, list: ConflictList) -> Session {
        let mut tab = self.new_start();
        tab.screen = Screen::Ready {
            folders: None,
            file: None,
        };
        tab.window_title = format!("{} - anydiff", list.title());
        tab.conflicts = Some(Box::new(list));
        tab
    }

    /// A new tab that opens a comparison sent by another anydiff command,
    /// or the start screen if it has no sides.
    pub(crate) fn incoming(&self, open: Open, ctx: &egui::Context) -> Session {
        let mut tab = self.new_tab();
        let sides: Vec<String> = open.sides.iter().map(ToString::to_string).collect();
        tab.screen = Screen::Start(StartScreen::with_sides(&sides));
        if let Some(options) = open.options {
            tab.given_options = Some([options, self.settings().options]);
            tab.options = options;
        }
        if !open.sides.is_empty() {
            let request = Request {
                compare: open.compare.unwrap_or_default(),
                sides: open.sides,
                output: open.output,
                in_group: false,
                conflict: None,
                missing_ok: open.missing_ok,
                remember: true,
                texts: Texts::default(),
                refresh: false,
                from_list: false,
            };
            tab.open(request, ctx);
        }
        tab
    }

    /// Asks to close this tab, after the question about unsaved edits. A folder comparison
    /// with files open in tabs asks first to close them all.
    pub(crate) fn ask_to_close_tab(&mut self) {
        if !self.file_tabs.is_empty() {
            self.confirm_close = true;
        } else if self.has_unsaved_edits() {
            self.pending = Some(Pending::CloseTab);
        } else {
            self.close_tab = true;
        }
    }

    /// Asks about the unsaved edits of this tab before the window closes.
    pub(crate) fn ask_before_closing(&mut self) {
        self.pending = Some(Pending::Close);
    }

    /// Makes the window wait for the outcome of the merge of this tab.
    pub(crate) fn set_merge_outcome(&mut self, outcome: Arc<AtomicBool>) {
        self.merge_outcome = Some(outcome);
    }

    /// True if the tab shows the start screen with empty fields, and loads nothing.
    pub(crate) fn is_empty_start(&self) -> bool {
        self.loading.is_none()
            && matches!(&self.screen, Screen::Start(start)
                if start.sides().iter().all(String::is_empty))
    }

    /// True if the window is a merge tool that waits for this merge.
    pub(crate) fn is_merge_tool(&self) -> bool {
        self.merge_outcome.is_some()
    }

    /// The history panel, if it is open.
    pub fn history(&mut self) -> Option<&mut HistoryPanel> {
        self.history.as_mut()
    }

    /// Ctrl+Plus and Ctrl+Minus make the text larger and smaller, Ctrl+0 sets the normal size.
    fn zoom_keys(&mut self, ctx: &egui::Context) {
        use egui::Modifiers;
        let zoom = ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::Plus)
                || i.consume_key(Modifiers::COMMAND, Key::Equals)
            {
                Some(theme::zoom_step(self.zoom, 1))
            } else if i.consume_key(Modifiers::COMMAND, Key::Minus) {
                Some(theme::zoom_step(self.zoom, -1))
            } else if i.consume_key(Modifiers::COMMAND, Key::Num0) {
                Some(1.0)
            } else {
                None
            }
        });
        if let Some(zoom) = zoom {
            self.set_zoom(zoom, ctx);
        }
    }

    /// Takes the size of the text that another tab set.
    pub(crate) fn follow_zoom(&mut self, zoom: f32) {
        self.zoom = zoom;
    }

    pub(crate) fn set_zoom(&mut self, zoom: f32, ctx: &egui::Context) {
        if zoom != self.zoom {
            self.zoom = zoom;
            theme::set_zoom(ctx, zoom);
        }
    }

    /// Opens the dialog that replaces a side of the comparison shown: 0 left, 1 right.
    /// With `pick` the chooser of a Git point opens at once.
    fn open_change_dialog(&mut self, side: usize, pick: bool) {
        let Some((sides, _)) = self.shown_sides() else {
            return;
        };
        let pasted = self.shown_texts()[side].clone();
        self.change = Some(ChangeSide {
            side,
            text: if pasted.is_some() {
                String::new()
            } else {
                sides[side].to_string()
            },
            paste: pasted.is_some(),
            pasted: pasted.map(|t| t.to_string()).unwrap_or_default(),
            other: sides[1 - side].to_string(),
            open_picker: pick,
            only_picker: pick,
            picker: None,
        });
    }

    /// Shows the history of the right file of the comparison, or closes it.
    fn toggle_history(&mut self, ctx: &egui::Context) {
        let target = self.history_target().filter(|_| self.history_listable());
        self.history = match (&self.history, target) {
            (None, Some(right)) => {
                // Only folders on the screen: the history of the right folder.
                let folder = matches!(self.screen, Screen::Ready { file: None, .. });
                Some(HistoryPanel::load(right, folder, ctx))
            }
            _ => None,
        };
    }

    /// True if the history button has something to list: a target in a Git repository.
    /// The repository is looked for once for each target.
    fn history_listable(&self) -> bool {
        let Some(target) = self.history_target() else {
            return false;
        };
        if let Some((known, found)) = &*self.in_repository.borrow()
            && *known == target
        {
            return *found;
        }
        let found = target.rev.is_some() || {
            // A file that does not exist on disk is looked for from its folder.
            let folder = Locator {
                path: target
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default(),
                rev: None,
            };
            [&target, &folder]
                .into_iter()
                .find_map(|locator| Source::open(locator).ok())
                .and_then(|source| source.repository_root())
                .is_some()
        };
        *self.in_repository.borrow_mut() = Some((target, found));
        found
    }

    /// What the history button lists: the right file of the comparison shown, or the right
    /// folder when only folders are on the screen. None for pasted text.
    fn history_target(&self) -> Option<Locator> {
        match (&self.screen, &self.file_sides, self.sides.as_slice()) {
            (Screen::Ready { file: Some(_), .. }, Some([_, right]), _) => {
                self.file_texts[1].is_none().then(|| right.clone())
            }
            (
                Screen::Ready {
                    folders: Some(_),
                    file: None,
                },
                _,
                [_, right],
            ) => Some(right.clone()),
            _ => None,
        }
    }

    /// What is on the screen, for the commands that can run.
    pub(crate) fn context(&self) -> Context {
        let free = self.merge_outcome.is_none();
        let (folders, file) = match &self.screen {
            Screen::Ready { folders, file } => (folders.is_some(), file.as_deref()),
            Screen::Start(_) => (false, None),
        };
        let loading = self.loading.is_some();
        Context {
            merge_tool: !free,
            folders: folders && !loading,
            conflicts: self.conflicts.is_some() && !loading,
            file: file.is_some() && !loading,
            merge: file.is_some_and(FileView::is_merge),
            text: file.is_some_and(FileView::is_text),
            sides: !loading && self.shown_sides().is_some(),
            history: free && !loading && (self.history.is_some() || self.history_listable()),
            ..Context::default()
        }
    }

    /// Runs a command of the palette that belongs to this tab.
    pub(crate) fn run_command(&mut self, command: Command, ctx: &egui::Context) {
        use Command::*;
        match command {
            ZoomIn => self.set_zoom(theme::zoom_step(self.zoom, 1), ctx),
            ZoomOut => self.set_zoom(theme::zoom_step(self.zoom, -1), ctx),
            ZoomReset => self.set_zoom(1.0, ctx),
            Theme => ctx.set_theme(theme::next(ctx.options(|o| o.theme_preference))),
            SwapSides => self.swap(ctx),
            ChangeLeft => self.open_change_dialog(0, false),
            ChangeRight => self.open_change_dialog(1, false),
            History => self.toggle_history(ctx),
            FilesPanel => self.files_panel = !self.files_panel,
            FindInFiles => self.open_search(),
            NextFile => self.step_file(true, ctx),
            ShowFolders => self.select_file_tab(None, ctx),
            PreviousFile => self.step_file(false, ctx),
            RestoreTabs => self.restore_tabs.set(!self.restore_tabs.get()),
            _ => match &mut self.screen {
                Screen::Ready {
                    file: Some(view), ..
                } => view.run(command, ctx),
                Screen::Ready {
                    folders: Some(folders),
                    ..
                } => folders.view.run(command),
                _ if command == Refresh => {
                    if let Some(conflicts) = &mut self.conflicts {
                        conflicts.reload();
                    }
                }
                _ => {}
            },
        }
    }

    /// The zoom of the text: 1 is the normal size.
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Opens the sides that the start screen gives, with the file of the result after those of
    /// a merge of the recent list.
    fn open_start_sides(&mut self, texts: &[String], ctx: &egui::Context) {
        self.open_after_load = None;
        let (texts, output) = match texts {
            // A merge into the base is the same as one without an output.
            [sides @ .., output] if sides.len() == 3 => {
                (sides, (*output != sides[1]).then(|| PathBuf::from(output)))
            }
            _ => (texts, None),
        };
        let sides = parse_sides(texts.iter().map(|text| crate::start::unquoted(text)));
        if let Screen::Start(start) = &mut self.screen {
            start.error = None;
        }
        // A single path is compared with its last commit, which can be without the file. So can one of
        // two sides with the same path.
        let one_path = matches!(sides.as_slice(), [left, right]
            if left.path == right.path && (left.rev.is_some() || right.rev.is_some()));
        let mut missing_ok = one_path;
        let sides = match sides.as_slice() {
            [side] => {
                let outside = anydiff_core::Repository::discover(&side.path).is_err();
                if let Screen::Start(start) = &mut self.screen
                    && outside
                {
                    start.error = Some(format!(
                        "Enter a right side: {} is not in a Git repository",
                        side.path.display()
                    ));
                    return;
                }
                missing_ok = true;
                sides_of_one(&side.to_string()).to_vec()
            }
            _ => sides,
        };
        self.open(
            Request {
                compare: CompareOptions::default(),
                sides,
                from_list: output.is_some(),
                output,
                in_group: false,
                conflict: None,
                missing_ok,
                remember: true,
                texts: Texts::default(),
                refresh: false,
            },
            ctx,
        );
    }

    /// Puts dropped files on the start screen, opens two or three dropped files,
    /// or asks which side one dropped file replaces.
    fn take_dropped_files(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        // A window that a merge tool waits for keeps its merge.
        if paths.is_empty() || self.loading.is_some() || self.is_merge_tool() {
            return;
        }
        match &mut self.screen {
            Screen::Start(start) => start.drop_paths(&paths),
            Screen::Ready { .. } => match paths.as_slice() {
                [one] => {
                    if self.shown_sides().is_some() {
                        self.dropped = Some(one.clone());
                    } else {
                        self.message =
                            Some("Drop two files or folders to compare them".to_string());
                    }
                }
                _ => {
                    let sides = paths.iter().take(3).map(Locator::disk).collect();
                    self.request(
                        Request {
                            compare: CompareOptions::default(),
                            sides,
                            output: None,
                            in_group: false,
                            conflict: None,
                            missing_ok: false,
                            remember: true,
                            texts: Texts::default(),
                            refresh: false,
                            from_list: false,
                        },
                        ctx,
                    );
                }
            },
        }
    }

    /// Darkens the window and says what a drop does while files are dragged over it.
    fn paint_drop_hint(&self, ui: &Ui, window: egui::Rect) {
        let count = ui.input(|i| i.raw.hovered_files.len());
        if count == 0 || self.is_merge_tool() {
            return;
        }
        let text = match (&self.screen, count) {
            (Screen::Start(_), _) => "Drop to fill the fields",
            (_, 1) => "Drop to replace a side",
            _ => "Drop to compare",
        };
        let painter = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("anydiff drop hint"),
        ));
        painter.rect_filled(window, 0.0, egui::Color32::from_black_alpha(140));
        painter.text(
            window.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(22.0),
            egui::Color32::WHITE,
        );
    }

    /// Asks for the file or folder that replaces one side.
    fn change_side_dialog(&mut self, ctx: &egui::Context) {
        let Some(change) = &mut self.change else {
            return;
        };
        let (mut confirm, mut cancel) = (false, false);
        let name = ["left", "right"][change.side];
        let files =
            self.file_sides.is_some() && matches!(self.screen, Screen::Ready { file: Some(_), .. });
        // The chooser of a Git point replaces the dialog while it is open
        let dialog = change.picker.is_none() && !change.open_picker;
        let modal = egui::Modal::new(egui::Id::unique("anydiff change side"));
        dialog.then(|| {
            modal.show(ctx, |ui| {
                ui.set_width(640.0);
                ui.strong(format!("Change {name} side"));
                if files {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut change.paste, false, "File");
                        ui.selectable_value(&mut change.paste, true, PASTED);
                    });
                }
                ui.add_space(4.0);
                if change.paste && files {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut change.pasted)
                                    .id_salt("anydiff pasted text")
                                    .hint_text("Paste or enter text")
                                    .code_editor()
                                    .desired_rows(14)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                } else {
                    ui.weak("Path, or PATH@REV for a Git revision");
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let (enter, pick) =
                            crate::start::locator_field(ui, "change side", &mut change.text);
                        confirm |= enter;
                        change.open_picker |= pick;
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    confirm |= ui.button("Replace").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
                cancel |= ui.input(|i| i.key_pressed(Key::Escape));
            })
        });
        if std::mem::take(&mut change.open_picker) {
            let title = format!("Git revision: {name} side");
            let text = if change.paste {
                ""
            } else {
                change.text.as_str()
            };
            change.picker = Some(Box::new(PointPicker::new(title, text, &change.other, ctx)));
            change.paste = false;
        }
        if let Some(picker) = &mut change.picker {
            match picker.show(ctx, &mut self.recents.borrow_mut().repos) {
                PickerAction::None => {}
                PickerAction::Use(text) => {
                    change.text = text;
                    change.picker = None;
                    confirm = true;
                }
                PickerAction::Cancel => {
                    change.picker = None;
                    cancel = change.only_picker;
                }
            }
        }
        if confirm && change.paste && files {
            let side = change.side;
            let text: Arc<str> = std::mem::take(&mut change.pasted).into();
            self.change = None;
            self.replace_side(side, Locator::disk(PASTED), Some(text), ctx);
        } else if confirm && !change.text.trim().is_empty() {
            let side = change.side;
            let locator = crate::start::parse_locator(&change.text);
            self.change = None;
            self.replace_side(side, locator, None, ctx);
        } else if cancel {
            self.change = None;
        }
    }

    /// Asks to confirm a copy or delete of the folder view, and does it.
    /// Returns true if files changed, so that the folders are compared again.
    fn folder_action_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some((action, question)) = &self.folder_action else {
            return false;
        };
        let (mut copy, mut cancel, mut deletion) = (false, false, None);
        let copies = matches!(action, FolderAction::Copy { .. });
        egui::Modal::new(egui::Id::unique("anydiff folder action")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.strong(if copies { "Copy files" } else { "Delete files" });
            ui.label(question.as_str());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                match copies {
                    true => copy = ui.button("Copy").clicked(),
                    false => deletion = deletion_buttons(ui),
                }
                cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape));
            });
        });
        if cancel {
            self.folder_action = None;
            return false;
        }
        if !copy && deletion.is_none() {
            return false;
        }
        let (action, _) = self.folder_action.take().expect("an action");
        if let Screen::Ready {
            folders: Some(folders),
            ..
        } = &self.screen
            && let Err(error) = apply_action(folders, &action, deletion.unwrap_or(Deletion::Trash))
        {
            self.message = Some(error);
        }
        true
    }

    /// Asks which side a dropped file replaces.
    fn dropped_file_dialog(&mut self, ctx: &egui::Context) {
        let Some(path) = &self.dropped else {
            return;
        };
        let mut choice = None;
        let mut cancel = false;
        egui::Modal::new(egui::Id::unique("anydiff dropped file")).show(ctx, |ui| {
            ui.strong("Dropped file");
            ui.label(path.display().to_string());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Replace left side").clicked() {
                    choice = Some(0);
                }
                if ui.button("Replace right side").clicked() {
                    choice = Some(1);
                }
                cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape));
            });
        });
        if let Some(side) = choice {
            let locator = Locator::disk(path.clone());
            self.dropped = None;
            self.replace_side(side, locator, None, ctx);
        } else if cancel {
            self.dropped = None;
        }
    }

    /// Draws the title bar, which replaces the bar of the system: the logo, the way back to
    /// the folders, the title, the buttons for a new comparison, the swap and the theme,
    /// and the window buttons.
    fn title_bar(&mut self, ui: &mut Ui) -> TitleAction {
        use egui_phosphor::regular as icon;
        let mut action = TitleAction::None;
        let logo = window::logo(ui.ctx());
        // A window that a merge tool waits for stays on its merge.
        let free = self.merge_outcome.is_none();
        let on_start = !free || matches!(&self.screen, Screen::Start(_));
        egui::Panel::top("anydiff title bar")
            .exact_size(window::TITLE_BAR_HEIGHT)
            .frame(egui::Frame::new().fill(ui.visuals().panel_fill))
            .show(ui, |ui| {
                ui.style_mut().interaction.selectable_labels = false;
                let bar = ui.max_rect();
                window::drag_area(ui, bar);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if !window::SYSTEM_BUTTONS {
                        window::window_buttons(ui);
                    }
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add_space(4.0);
                    if ui
                        .button(icon::QUESTION)
                        .on_hover_text(Command::Shortcuts.hint("Keyboard shortcuts"))
                        .clicked()
                    {
                        action = TitleAction::Command(Command::Shortcuts);
                    }
                    if ui
                        .button(icon::GEAR)
                        .on_hover_text(Command::Settings.hint("Settings"))
                        .clicked()
                    {
                        action = TitleAction::Command(Command::Settings);
                    }
                    if !on_start
                        && ui
                            .button(icon::PLUS)
                            .on_hover_text(Command::NewTab.hint("New tab"))
                            .clicked()
                    {
                        action = TitleAction::Start;
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add_space(window::system_buttons_width(ui).max(10.0));
                        // On macOS the menu of the application opens the About window.
                        if let Some(logo) = &logo
                            && !window::SYSTEM_BUTTONS
                        {
                            let image =
                                egui::Image::new(logo).fit_to_exact_size(egui::vec2(18.0, 18.0));
                            let button = ui.add(egui::Button::image(image).frame(false));
                            button.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Button, true, "About anydiff")
                            });
                            if button.on_hover_text("About anydiff").clicked() {
                                action = TitleAction::Command(Command::About);
                            }
                        }
                        let title = match &self.screen {
                            Screen::Ready {
                                folders: Some(_),
                                file: Some(view),
                            } => egui::RichText::new(view.title()).strong(),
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
                        // A window that a merge tool waits for has no other tabs
                        if !self.is_merge_tool() && !self.strip.is_empty() {
                            // Tabs that do not fit scroll with the mouse wheel.
                            let width = ui.available_width();
                            let event = egui::ScrollArea::horizontal()
                                .id_salt("anydiff tabs")
                                .max_width(width)
                                .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        tab_strip(ui, &self.strip, self.strip_index, width)
                                    })
                                    .inner
                                })
                                .inner;
                            if let Some(event) = event {
                                action = TitleAction::Tab(event);
                            }
                        } else {
                            ui.add(egui::Label::new(title).truncate());
                        }
                    });
                });
            });
        action
    }

    /// Asks to confirm closing a folder comparison that has files open in tabs.
    fn confirm_close_dialog(&mut self, ctx: &egui::Context) {
        if !self.confirm_close {
            return;
        }
        let count = self.file_tabs.len();
        let (mut close, mut cancel) = (false, false);
        let modal =
            egui::Modal::new(egui::Id::unique("anydiff close group dialog")).show(ctx, |ui| {
                ui.strong(match self.conflicts {
                    Some(_) => "Close the list of conflicts?",
                    None => "Close the folder comparison?",
                });
                ui.label(if count == 1 {
                    "The open file tab will also be closed.".to_string()
                } else {
                    format!("{count} open file tabs will also be closed.")
                });
                ui.horizontal(|ui| {
                    close = ui.button("Close all").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if close {
            self.confirm_close = false;
            if self.has_unsaved_edits() {
                self.pending = Some(Pending::CloseTab);
            } else {
                self.close_tab = true;
            }
        } else if cancel || modal.should_close() {
            self.confirm_close = false;
        }
    }

    fn ask_about_unsaved_edits(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending.clone() else {
            return;
        };
        // The question is about the file on the screen, and about no other.
        if matches!(pending, Pending::CloseFileTab(tab) if self.file_tab != Some(tab)) {
            self.pending = None;
            return;
        }
        let (shown_has_edits, merge_tool) = (self.shown_is_dirty(), self.is_merge_tool());
        // These leave only the file on the screen. The others leave the whole tab.
        let only_shown = match &pending {
            Pending::OpenPair(..) | Pending::CloseFileTab(_) => true,
            Pending::Open(request) => request.in_group,
            Pending::Close | Pending::CloseTab => false,
        };
        let Screen::Ready { file, .. } = &mut self.screen else {
            self.pending = None;
            return;
        };
        // A conflict has the path of its file, as files of two folders can have the same name.
        let name = |view: &FileView, conflict: Option<&Conflict>| match conflict {
            Some(conflict) => conflict.path.clone(),
            None if view.is_merge() => side_name(&Locator::disk(view.title())),
            None => view.title(),
        };
        let mut names = Vec::new();
        let mut views: Vec<&mut FileView> = Vec::new();
        if let Some(view) = file.as_deref_mut().filter(|_| shown_has_edits) {
            let tab = self.file_tab.and_then(|tab| self.file_tabs.get(tab));
            names.push(name(view, tab.and_then(|tab| tab.conflict.as_ref())));
            views.push(view);
        }
        if !only_shown {
            for FileTab { view, conflict, .. } in &mut self.file_tabs {
                if let Some(view) = view.as_deref_mut()
                    && has_edits(view, conflict.as_ref())
                {
                    names.push(name(view, conflict.as_ref()));
                    views.push(view);
                }
            }
        }
        let (mut save, mut cancel) = (false, false);
        // Saved in the meantime, for example with Ctrl+S: nothing to ask.
        let mut discard = views.is_empty();
        let unresolved: usize = views.iter().map(|view| view.unresolved()).sum();
        let conflicts: usize = views.iter().map(|view| view.conflicts()).sum();
        let merge = views.first().is_some_and(|view| view.is_merge());
        egui::Modal::new(egui::Id::unique("anydiff unsaved dialog")).show(ctx, |ui| {
            if discard {
                return;
            }
            if merge && names.len() == 1 {
                ui.strong("Unsaved merge result");
                if unresolved > 0 {
                    let count = if unresolved == 1 {
                        "1 change".to_string()
                    } else {
                        format!("{unresolved} changes")
                    };
                    ui.label(format!("{count} unresolved. Save anyway?"));
                    ui.label(match conflicts {
                        0 => "All changes will be applied.",
                        _ if merge_tool => {
                            "The merge will be marked as not completed, and Git restores the file."
                        }
                        _ => "Conflicts will be saved with conflict markers.",
                    });
                } else {
                    ui.label("Save before closing?");
                }
            } else if names.len() > 1 {
                ui.strong("Unsaved edits");
                ui.label(format!(
                    "Unsaved edits in {} files: {}.",
                    names.len(),
                    names.join(", ")
                ));
                if unresolved > 0 {
                    let count = count_text(unresolved, "unresolved change", "unresolved changes");
                    ui.colored_label(ui.visuals().warn_fg_color, count);
                    if conflicts > 0 {
                        ui.label("Conflicts will be saved with conflict markers.");
                    }
                }
                ui.label("Save before closing?");
            } else {
                ui.strong("Unsaved edits");
                ui.label("Save before closing this comparison?");
            }
            ui.horizontal(|ui| {
                let label = if unresolved > 0 {
                    "Save anyway"
                } else {
                    "Save"
                };
                save = ui.button(label).clicked();
                discard |= ui.button("Discard").clicked();
                cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape));
            });
        });
        let proceed = (save && views.into_iter().all(FileView::save_all)) || discard;
        self.note_saved(ctx);
        if proceed {
            self.pending = None;
            match pending {
                Pending::Close => {
                    self.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Pending::CloseTab => self.close_tab = true,
                Pending::CloseFileTab(tab) => self.remove_file_tab(tab, ctx),
                Pending::Open(request) => self.open(*request, ctx),
                Pending::OpenPair(index, step) => self.open_pair_at(index, step, false, ctx),
            }
        } else if cancel || save {
            self.pending = None;
            self.viewed_after_swap = None;
            self.stay_open = matches!(pending, Pending::Close);
            // A file that did not save shows the reason, as a conflict with the disk.
            if save && !self.shown_is_dirty() {
                let dirty = (0..self.file_tabs.len()).find(|&tab| self.tab_is_dirty(tab));
                if dirty.is_some() {
                    self.select_file_tab(dirty, ctx);
                }
            }
        }
    }
}

/// What a click in the title bar asks for.
enum TitleAction {
    /// A command for the tabs, such as the sheet of keys.
    Command(Command),
    None,
    Start,
    Tab(TabEvent),
}

/// What a click on the tabs of the title bar, or a key, asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabEvent {
    /// Open again the tab closed last.
    Reopen,
    /// A new tab with the start screen.
    New,
    Select(TabTarget),
    Close(TabTarget),
}

/// A tab of the title bar: a tab of the window, or a file tab in the group of a folder
/// comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TabTarget {
    /// The index of the tab of the window.
    pub(crate) session: usize,
    /// The file tab of a group. None for the tab of the window itself, which is the first tab
    /// of a group.
    pub(crate) file: Option<usize>,
}

/// What the title bar shows for a tab.
#[derive(Debug, Clone)]
pub(crate) struct StripTab {
    pub(crate) title: String,
    /// The tab has unsaved edits.
    pub(crate) dirty: bool,
    pub(crate) target: TabTarget,
    /// The group that the tab is in, counted from the left.
    pub(crate) group: Option<usize>,
    /// The icon before the name of the first tab of a group.
    pub(crate) icon: &'static str,
}

/// The name of a side in a title.
fn side_name(locator: &Locator) -> String {
    locator
        .path
        .file_name()
        .map_or_else(|| locator.to_string(), |n| n.to_string_lossy().into_owned())
}

/// The title of a comparison of two sides: their names, or one name if they are the same.
fn pair_title(left: &Locator, right: &Locator) -> String {
    let (left, right) = (side_name(left), side_name(right));
    if left == right {
        left
    } else {
        format!(
            "{left}  {}  {right}",
            egui_phosphor::regular::ARROWS_LEFT_RIGHT
        )
    }
}

/// Space between the tabs of the title bar.
const TAB_GAP: f32 = 4.0;
/// Space around the file tabs of a group, inside its box.
const GROUP_INSET: f32 = 2.0;

/// Draws the tabs in the title bar, each with its close button inside it. A group is one box
/// as tall as a tab: the tab of the folders at the left, then a darker inset area with the
/// smaller tabs of its files.
/// `width` is the space of the strip: tabs that do not fit in it scroll.
fn tab_strip(ui: &mut Ui, tabs: &[StripTab], active: usize, width: f32) -> Option<TabEvent> {
    let mut event = None;
    ui.spacing_mut().item_spacing.x = TAB_GAP;
    let height = ui.spacing().interact_size.y + 2.0;
    let file_height = height - 4.0 * GROUP_INSET;
    let max_width = (width / tabs.len() as f32 - TAB_GAP).clamp(80.0, 240.0);
    // The tab on the screen scrolls into view when it changes. A new tab can take more than
    // one frame, as the strip knows its new width only after the frame that adds it.
    let shown_id = egui::Id::unique("anydiff shown tab");
    let reveal = ui.data(|d| d.get_temp::<usize>(shown_id)) != Some(active);
    let reveal_tab = |ui: &Ui, response: &egui::Response| {
        response.scroll_to_me(None);
        let clip = ui.clip_rect();
        let rect = response.rect;
        if rect.width() >= clip.width() || clip.expand(0.5).contains_rect(rect) {
            ui.data_mut(|d| d.insert_temp(shown_id, active));
        } else {
            ui.ctx().request_repaint();
        }
    };
    let visuals = ui.visuals().clone();
    let fill = |selected: bool, hovered: bool| {
        if selected {
            visuals.selection.bg_fill
        } else if hovered {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            visuals.widgets.inactive.weak_bg_fill
        }
    };
    let mut index = 0;
    while index < tabs.len() {
        let head = StripLabel::new(ui, &tabs[index], index, true);
        // The files of a group follow its first tab.
        let group = tabs[index].group;
        let end = if group.is_some() {
            tabs[index + 1..]
                .iter()
                .position(|tab| tab.group != group || tab.target.file.is_none())
                .map_or(tabs.len(), |n| index + 1 + n)
        } else {
            index + 1
        };
        let files: Vec<StripLabel> = (index + 1..end)
            .map(|i| StripLabel::new(ui, &tabs[i], i, false))
            .collect();
        let head_width = head.width(ui, max_width, height);
        let file_widths: Vec<f32> = files
            .iter()
            .map(|file| file.width(ui, max_width, file_height))
            .collect();
        let tray_width = if files.is_empty() {
            0.0
        } else {
            file_widths.iter().sum::<f32>() + GROUP_INSET * (files.len() + 2) as f32
        };
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(head_width + tray_width, height),
            egui::Sense::hover(),
        );
        let head_rect = egui::Rect::from_min_size(rect.min, egui::vec2(head_width, height));
        let (response, close) = head.interact(ui, head_rect, index == active);
        if reveal && index == active {
            reveal_tab(ui, &response);
        }
        let hovered = response.hovered() || close.hovered();
        ui.painter()
            .rect_filled(rect, 6.0, fill(index == active, hovered));
        head.paint(ui, head_rect, index == active, &close);
        event = event.or(head.event(&response, &close));
        if !files.is_empty() {
            let tray = egui::Rect::from_min_max(
                egui::pos2(head_rect.right(), rect.top() + GROUP_INSET),
                egui::pos2(rect.right() - GROUP_INSET, rect.bottom() - GROUP_INSET),
            );
            ui.painter().rect_filled(tray, 4.0, visuals.panel_fill);
            let mut left = tray.left() + GROUP_INSET;
            for (file, width) in files.iter().zip(file_widths) {
                let file_rect = egui::Rect::from_min_size(
                    egui::pos2(left, tray.center().y - file_height / 2.0),
                    egui::vec2(width, file_height),
                );
                left += width + GROUP_INSET;
                let selected = file.index == active;
                let (response, close) = file.interact(ui, file_rect, selected);
                if reveal && selected {
                    reveal_tab(ui, &response);
                }
                let hovered = response.hovered() || close.hovered();
                if selected || hovered {
                    ui.painter()
                        .rect_filled(file_rect, 4.0, fill(selected, hovered));
                }
                file.paint(ui, file_rect, selected, &close);
                event = event.or(file.event(&response, &close));
            }
        }
        index = end;
    }
    event
}

/// The text of a tab of the title bar, and how it is laid out.
struct StripLabel {
    /// The name of the tab, and a note of unsaved edits.
    label: String,
    /// The tab has unsaved edits, which a dot before the cross shows.
    dirty: bool,
    /// What the tab shows: the name, after an icon for the folders of a group.
    shown: String,
    target: TabTarget,
    /// The index of the tab in the title bar.
    index: usize,
    /// The first tab of a group, which closes the whole group.
    head: bool,
    font: egui::FontId,
}

impl StripLabel {
    /// Space at the left of the text.
    const PADDING: f32 = 10.0;
    /// Half the width of the cross that closes a tab.
    const ARM: f32 = 4.5;
    /// Width of the dot of unsaved edits, with its space.
    const DOT: f32 = 12.0;

    fn new(ui: &Ui, tab: &StripTab, index: usize, first: bool) -> StripLabel {
        let mut label = tab.title.clone();
        if tab.dirty {
            label.push_str(" (unsaved edits)");
        }
        let head = first && tab.group.is_some();
        let shown = if head {
            format!("{}  {}", tab.icon, tab.title)
        } else {
            tab.title.clone()
        };
        StripLabel {
            label,
            dirty: tab.dirty,
            shown,
            target: tab.target,
            index,
            head,
            font: egui::TextStyle::Button.resolve(ui.style()),
        }
    }

    /// The width of the tab with all its text, up to `max_width`.
    fn width(&self, ui: &Ui, max_width: f32, height: f32) -> f32 {
        let text = ui
            .painter()
            .layout_no_wrap(self.shown.clone(), self.font.clone(), egui::Color32::WHITE)
            .size()
            .x;
        let dot = if self.dirty { Self::DOT } else { 0.0 };
        (Self::PADDING + text + 6.0 + dot + Self::close_size(height) + 4.0).min(max_width)
    }

    /// The size of the round close button of a tab of this height.
    fn close_size(height: f32) -> f32 {
        (height - 6.0).min(20.0)
    }

    fn close_rect(rect: egui::Rect) -> egui::Rect {
        let size = Self::close_size(rect.height());
        egui::Rect::from_center_size(
            egui::pos2(rect.right() - 4.0 - size / 2.0, rect.center().y),
            egui::vec2(size, size),
        )
    }

    /// The tab and its close button, as widgets.
    fn interact(
        &self,
        ui: &Ui,
        rect: egui::Rect,
        selected: bool,
    ) -> (egui::Response, egui::Response) {
        let response = ui.interact(
            rect,
            ui.scope_id().with(("anydiff tab", self.index)),
            egui::Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Tab, true, selected, self.label.as_str())
        });
        let close = ui
            .interact(
                Self::close_rect(rect),
                ui.scope_id().with(("anydiff close tab", self.index)),
                egui::Sense::click(),
            )
            .on_hover_text(Command::CloseTab.hint(if self.head {
                "Close group"
            } else {
                "Close tab"
            }));
        close.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Close {}", self.label))
        });
        (response.on_hover_text(self.label.as_str()), close)
    }

    fn event(&self, response: &egui::Response, close: &egui::Response) -> Option<TabEvent> {
        if close.clicked() || response.middle_clicked() {
            Some(TabEvent::Close(self.target))
        } else if response.clicked() {
            Some(TabEvent::Select(self.target))
        } else {
            None
        }
    }

    /// Draws the name and the cross of the tab, over its background.
    fn paint(&self, ui: &Ui, rect: egui::Rect, selected: bool, close: &egui::Response) {
        use egui::emath::GuiRounding;
        let visuals = ui.visuals();
        let painter = ui.painter();
        let text_color = if selected {
            visuals.strong_text_color()
        } else {
            visuals.text_color()
        };
        let close_rect = Self::close_rect(rect);
        let dot = if self.dirty { Self::DOT } else { 0.0 };
        let text_width = close_rect.left() - 6.0 - dot - (rect.left() + Self::PADDING);
        // The dot is painted. The font of the system may not have ●.
        if self.dirty {
            let center = egui::pos2(close_rect.left() - Self::DOT / 2.0, rect.center().y);
            painter.circle_filled(center, 3.5, text_color);
        }
        let mut job = egui::text::LayoutJob::simple_singleline(
            self.shown.clone(),
            self.font.clone(),
            text_color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        let galley = painter.layout_job(job);
        // The middle of the capital letters, half the cap height of about 0.7 em above the
        // baseline, goes to the middle of the tab, where the cross is
        let baseline = galley.rows.first().map_or(galley.size().y, |row| {
            row.pos.y + row.glyphs.first().map_or(row.height(), |glyph| glyph.pos.y)
        });
        let top = rect.center().y - baseline + 0.35 * self.font.size;
        let pos = egui::pos2(rect.left() + Self::PADDING, top)
            .round_to_pixels(painter.pixels_per_point());
        painter.galley(pos, galley, text_color);
        if close.hovered() {
            painter.circle_filled(
                close_rect.center(),
                close_rect.width() / 2.0,
                visuals.widgets.hovered.bg_fill,
            );
        }
        let cross = if close.hovered() {
            visuals.strong_text_color()
        } else {
            text_color
        };
        let center = close_rect
            .center()
            .round_to_pixel_center(painter.pixels_per_point());
        let stroke = egui::Stroke::new(1.5, cross);
        for direction in [
            egui::vec2(Self::ARM, Self::ARM),
            egui::vec2(Self::ARM, -Self::ARM),
        ] {
            painter.line_segment([center - direction, center + direction], stroke);
        }
    }
}

/// True if a side is a folder on disk that can be changed.
fn on_disk(source: &Source) -> bool {
    source.disk_path().is_some() && source.is_writable()
}

const SIDE_NAMES: [&str; 2] = ["left", "right"];

/// The question that confirms a copy or delete of the folder view.
fn describe_action(action: &FolderAction) -> String {
    fn files(pairs: &[Pair], side: usize) -> Vec<&str> {
        pairs
            .iter()
            .filter_map(|pair| [&pair.left, &pair.right][side].as_ref())
            .map(|entry| entry.path.as_str())
            .collect()
    }
    let what = |names: &[&str]| match names {
        [one] => one.to_string(),
        _ => format!("{} files", names.len()),
    };
    match action {
        FolderAction::Copy { from, pairs } => {
            let names = files(pairs, *from);
            format!(
                "Copy {} from {} to {}? Existing files will be replaced.",
                what(&names),
                SIDE_NAMES[*from],
                SIDE_NAMES[1 - from]
            )
        }
        FolderAction::Delete {
            side,
            folder: Some(folder),
            ..
        } => format!(
            "Delete folder {folder}/ ({} side) and all its files?",
            SIDE_NAMES[*side]
        ),
        FolderAction::Delete { side, pairs, .. } => format!(
            "Delete {} ({} side)?",
            what(&files(pairs, *side)),
            SIDE_NAMES[*side]
        ),
        FolderAction::Open { path, .. } => path.clone(),
    }
}

/// The rules of a folder comparison, one line each, as the command line gives them.
fn describe_rules(rules: &anydiff_core::PathRules) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, list) in [("include", &rules.include), ("exclude", &rules.exclude)] {
        lines.extend(list.iter().map(|pattern| format!("--{name} {pattern}")));
    }
    for (name, list) in [("map", &rules.maps), ("pair", &rules.pairs)] {
        lines.extend(
            list.iter()
                .map(|(left, right)| format!("--{name} {left}={right}")),
        );
    }
    lines
}

/// The folder options for the same comparison with the sides swapped.
fn swapped(mut options: CompareOptions) -> CompareOptions {
    options.rules = options.rules.swapped();
    options
}

/// Compares two folders.
fn compare_folders(
    left: Source,
    right: Source,
    options: &CompareOptions,
) -> Result<Loaded, String> {
    let comparison = compare(&left, &right, options).map_err(|e| e.to_string())?;
    Ok(Loaded::Folders(Box::new(FolderInput {
        left,
        right,
        comparison,
    })))
}

/// Where a deleted file goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deletion {
    /// The Trash or Recycle Bin of the system.
    Trash,
    Permanent,
}

/// Deletes a file or a folder under `root`. A link is deleted without what it points to, and nothing
/// is deleted through a linked folder.
fn delete(root: &Path, path: &Path, deletion: Deletion) -> Result<(), String> {
    if let Some(link) = linked_folder(root, path) {
        return Err(format!(
            "{}: not deleted, the parent folder is a symbolic link",
            link.display()
        ));
    }
    if deletion == Deletion::Trash {
        return trash::delete(path)
            .map_err(|e| format!("Cannot move {} to Trash: {e}", path.display()));
    }
    let deleted = path
        .symlink_metadata()
        .and_then(|file| match file.is_dir() {
            true => std::fs::remove_dir_all(path),
            false => remove_link(path),
        });
    deleted.map_err(|e| format!("Cannot delete {}: {e}", path.display()))
}

/// The buttons of a question before files are deleted. Returns the one that was clicked.
fn deletion_buttons(ui: &mut Ui) -> Option<Deletion> {
    let trash = ui.button("Move to Trash").clicked();
    let text = egui::RichText::new("Delete permanently").color(ui.visuals().error_fg_color);
    let permanent = ui.button(text).clicked();
    match (trash, permanent) {
        (true, _) => Some(Deletion::Trash),
        (_, true) => Some(Deletion::Permanent),
        _ => None,
    }
}

/// Writes a copy of a file or of a symbolic link, whose `bytes` are the path it points to.
/// `original` is the file on disk that is copied, if it is on disk.
fn write_copy(
    entry: &Entry,
    bytes: &[u8],
    original: Option<&Path>,
    path: &Path,
) -> std::io::Result<()> {
    // Writing to a link changes the file it points to, so the link goes first.
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        remove_link(path)?;
    }
    if entry.kind == NodeKind::Symlink {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        return make_link(&String::from_utf8_lossy(bytes), path);
    }
    // A new file can be run if the original can. A file that is there keeps its permissions.
    let new = !path.exists();
    std::fs::write(path, bytes)?;
    if new && cfg!(unix) {
        if let Some(original) = original {
            std::fs::set_permissions(path, std::fs::metadata(original)?.permissions())?;
        } else if entry.executable {
            make_executable(path)?;
        }
    }
    Ok(())
}

/// Lets everyone run a file who can read it.
#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)?.permissions().mode();
    std::fs::set_permissions(path, PermissionsExt::from_mode(mode | (mode & 0o444) >> 2))
}

#[cfg(windows)]
fn make_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// The first folder of a path under `root` that is a link. A file under it is in another folder,
/// which takes no part in the comparison.
fn linked_folder(root: &Path, path: &Path) -> Option<PathBuf> {
    let mut folders: Vec<&Path> = path
        .ancestors()
        .skip(1)
        .take_while(|folder| *folder != root)
        .collect();
    folders.reverse();
    folders
        .into_iter()
        .find(|folder| std::fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_symlink()))
        .map(Path::to_path_buf)
}

#[cfg(unix)]
fn remove_link(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

/// Windows has two kinds of links, for files and for folders.
#[cfg(windows)]
fn remove_link(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))
}

#[cfg(unix)]
fn make_link(target: &str, path: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, path)
}

/// Without the right to make links, the copy is a file with the path, as Git writes it.
#[cfg(windows)]
fn make_link(target: &str, path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let native = target.replace('/', "\\");
    let folder = path
        .parent()
        .is_some_and(|parent| parent.join(&native).is_dir());
    let made = if folder {
        symlink_dir(&native, path)
    } else {
        symlink_file(&native, path)
    };
    made.or_else(|_| std::fs::write(path, target))
}

/// Copies files of the folder view on disk, or deletes them as `deletion` says.
fn apply_action(
    folders: &Folders,
    action: &FolderAction,
    deletion: Deletion,
) -> Result<(), String> {
    let sources = [&folders.left, &folders.right];
    let root = |side: usize| {
        sources[side]
            .disk_path()
            .filter(|_| sources[side].is_writable())
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("The {} side is read-only", SIDE_NAMES[side]))
    };
    let io = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    match action {
        FolderAction::Copy { from, pairs } => {
            let to_root = root(1 - from)?;
            let mut submodules = Vec::new();
            for pair in pairs {
                let entries = [&pair.left, &pair.right];
                let Some(entry) = entries[*from] else {
                    continue;
                };
                let target = match entries[1 - from] {
                    Some(there) => there.path.clone(),
                    None => folders.view.path_rules.other_path(&entry.path, *from == 0),
                };
                let bytes = sources[*from]
                    .reader()
                    .read(entry)
                    .map_err(|e| e.to_string())?;
                if entry.kind == NodeKind::Submodule {
                    submodules.push(entry.path.as_str());
                    continue;
                }
                let path = to_root.join(target);
                if let Some(link) = linked_folder(&to_root, &path) {
                    return Err(format!(
                        "{}: not copied, the parent folder is a symbolic link",
                        link.display()
                    ));
                }
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
                }
                let original = sources[*from]
                    .disk_path()
                    .map(|root| root.join(&entry.path));
                write_copy(entry, &bytes, original.as_deref(), &path).map_err(|e| io(&path, e))?;
            }
            if !submodules.is_empty() {
                return Err(format!(
                    "Submodules are not copied: {}",
                    submodules.join(", ")
                ));
            }
        }
        FolderAction::Delete {
            side,
            folder: Some(folder),
            ..
        } => {
            if folder.is_empty() {
                return Err("Cannot delete the compared folder".to_string());
            }
            let side_root = root(*side)?;
            delete(&side_root, &side_root.join(folder), deletion)?;
        }
        FolderAction::Delete { side, pairs, .. } => {
            let side_root = root(*side)?;
            for pair in pairs {
                if let Some(entry) = [&pair.left, &pair.right][*side] {
                    // It is a whole repository, and the question names a file.
                    if entry.kind == NodeKind::Submodule {
                        return Err(format!("Submodules are not deleted: {}", entry.path));
                    }
                    delete(&side_root, &side_root.join(&entry.path), deletion)?;
                }
            }
        }
        FolderAction::Open { .. } => {}
    }
    Ok(())
}

/// The title of the window for the sides of a comparison.
fn window_title(sides: &[Locator]) -> String {
    match sides {
        [left, base, right] => format!("{left}  +  {right}  from  {base}  - anydiff"),
        [left, right] => format!("{left}  vs  {right}  - anydiff"),
        _ => "anydiff".to_string(),
    }
}

fn screen_for(
    loaded: Loaded,
    options: DiffOptions,
    mode: ViewMode,
    collapse: Collapse,
    display: Display,
) -> Screen {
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
                file: Some(Box::new({
                    let mut view = FileView::new_merge(left, right, result, merge, options);
                    view.set_display(display);
                    view
                })),
            }
        }
        Loaded::Files(left, right) => {
            let mut view = FileView::new(left, right).with_options(options);
            view.mode = mode;
            view.set_collapse(collapse);
            view.set_display(display);
            Screen::Ready {
                folders: None,
                file: Some(Box::new(view)),
            }
        }
        Loaded::Folders(input) => {
            let FolderInput {
                left,
                right,
                comparison,
            } = *input;
            Screen::Ready {
                folders: Some(Box::new({
                    let mut view = FolderView::new(
                        left.locator().to_string(),
                        right.locator().to_string(),
                        comparison,
                    );
                    view.writable = [on_disk(&left), on_disk(&right)];
                    view.set_roots([left.disk_path(), right.disk_path()]);
                    Folders::new(view, left, right)
                })),
                file: None,
            }
        }
    }
}

/// Reads two files or compares two folders.
/// With `missing_ok` a file that does not exist is a side without content.
fn load(
    left: &Locator,
    right: &Locator,
    missing_ok: bool,
    texts: &Texts,
    compare: &CompareOptions,
) -> Result<Loaded, String> {
    if texts.iter().any(Option::is_some) {
        let other_path = |side: usize| [left, right][1 - side].path.clone();
        let input = |side: usize| -> Result<FileInput, String> {
            match &texts[side] {
                Some(text) => Ok(pasted_input(text, &other_path(side))),
                None => {
                    let locator = [left, right][side];
                    let source = Source::open(locator).map_err(|e| e.to_string())?;
                    if source.kind() == NodeKind::Dir {
                        return Err(format!("{locator} is a folder"));
                    }
                    file_input(&source)
                }
            }
        };
        return Ok(Loaded::Files(input(0)?, input(1)?));
    }
    let [left, right] =
        Source::open_pair(left, right, missing_ok).map_err(|error| error.to_string())?;
    match (left.kind(), right.kind()) {
        (NodeKind::Dir, NodeKind::Dir) => compare_folders(left, right, compare),
        (NodeKind::Dir, _) | (_, NodeKind::Dir) => Err(format!(
            "{} and {} are a folder and a file",
            left.locator(),
            right.locator()
        )),
        _ => Ok(Loaded::Files(file_input(&left)?, file_input(&right)?)),
    }
}

/// A side made of pasted text. Its name takes the extension of the file on the other side,
/// which selects the syntax colors.
fn pasted_input(text: &str, other: &Path) -> FileInput {
    let name = match other.extension() {
        Some(extension) => format!("{PASTED}.{}", extension.to_string_lossy()),
        None => PASTED.to_string(),
    };
    FileInput {
        label: PASTED.to_string(),
        path: PathBuf::from(name),
        revision: None,
        content: Some(decode(text.as_bytes().to_vec())),
        disk_path: None,
        disk_bytes: None,
        ..FileInput::default()
    }
}

/// The line break of a file on disk, if it has only one kind.
fn line_break_of(path: &Path) -> Option<&'static str> {
    match decode(read_file(path).ok()??) {
        anydiff_core::Content::Text { format, .. } => match format.line_ending {
            LineEnding::Lf => Some("\n"),
            LineEnding::CrLf => Some("\r\n"),
            _ => None,
        },
        anydiff_core::Content::Binary(_) => None,
    }
}

/// Gives the result of a merge the encoding and the BOM of the file on disk, or of a side if the
/// file on disk does not show them.
fn set_encoding(
    result: &mut Option<anydiff_core::Content>,
    [disk, ours, theirs]: [Option<&anydiff_core::Content>; 3],
) {
    use anydiff_core::Content::Text;
    let parts = |content: Option<&anydiff_core::Content>| match content {
        Some(Text { text, format, .. }) => Some((text.clone(), *format)),
        _ => None,
    };
    let sides: Vec<_> = [ours, theirs].into_iter().filter_map(parts).collect();
    // A text of ASCII without a BOM is the same in most encodings.
    let side = sides.iter().find(|(text, f)| f.bom || !text.is_ascii());
    let shown = match parts(disk) {
        // Git wrote a conflict marker before the BOM, which then is a character of the text.
        Some((text, _)) if text.contains('\u{feff}') => side.map(|(_, f)| (f.encoding, f.bom)),
        Some((text, f)) if f.bom || !text.is_ascii() => Some((f.encoding, f.bom)),
        Some((_, f)) => Some((side.map_or(f.encoding, |(_, side)| side.encoding), false)),
        None => side.map(|(_, f)| (f.encoding, f.bom)),
    };
    if let (Some((encoding, bom)), Some(Text { format, .. })) = (shown, result) {
        (format.encoding, format.bom) = (encoding, bom);
    }
}

/// Gives a version of Git the line breaks of the file on disk. Git can have others in the
/// repository than in the working tree.
fn set_line_breaks(input: &mut FileInput, line_break: &str) {
    if let Some(anydiff_core::Content::Text { text, format, .. }) = &mut input.content
        && format.line_ending != LineEnding::None
    {
        *text = crate::file_view::convert_line_breaks(text, line_break);
        format.line_ending = match line_break {
            "\r\n" => LineEnding::CrLf,
            _ => LineEnding::Lf,
        };
    }
}

/// Reads the three files of a merge and merges their texts.
/// Without `output` the result is saved to the base, which must be a file on disk.
fn load_merge(
    sides: &[Locator; 3],
    output: Option<PathBuf>,
    options: &DiffOptions,
) -> Result<Loaded, String> {
    let mut inputs = Vec::with_capacity(3);
    let mut texts = Vec::with_capacity(3);
    let mut output = output;
    let line_break = output.as_deref().and_then(line_break_of);
    for (index, locator) in sides.iter().enumerate() {
        let source = match Source::open(locator) {
            // Both sides added the file, and the base does not have it.
            Err(anydiff_core::Error::NotFound(_)) if locator.rev == Some(Rev::Stage(1)) => {
                inputs.push(FileInput {
                    label: locator.to_string(),
                    path: locator.path.clone(),
                    revision: None,
                    content: Some(decode(Vec::new())),
                    disk_path: None,
                    disk_bytes: None,
                    ..FileInput::default()
                });
                texts.push(String::new());
                continue;
            }
            source => source.map_err(|e| e.to_string())?,
        };
        if source.kind() == NodeKind::Dir {
            return Err(format!("{locator} is a folder: a merge needs three files"));
        }
        if index == 1 && output.is_none() {
            match source.disk_path().filter(|_| source.is_writable()) {
                Some(path) => output = Some(path.to_path_buf()),
                None => {
                    return Err(format!(
                        "{locator} is not a writable file on disk. The merge result is saved to the base."
                    ));
                }
            }
        }
        let mut input = file_input(&source)?;
        if matches!(locator.rev, Some(Rev::Stage(_)))
            && let Some(line_break) = line_break
        {
            set_line_breaks(&mut input, line_break);
        }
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
    let output = output.expect("an output file");
    let disk_bytes = read_file(&output).map_err(|e| format!("{}: {e}", output.display()))?;
    let mut content = base.content;
    if sides
        .iter()
        .any(|side| matches!(side.rev, Some(Rev::Stage(_))))
    {
        let disk = disk_bytes.clone().map(decode);
        let versions = [&disk, &left.content, &right.content];
        set_encoding(&mut content, versions.map(Option::as_ref));
    }
    let result = FileInput {
        label: output.display().to_string(),
        path: output.clone(),
        revision: None,
        content,
        disk_bytes,
        disk_path: Some(output),
        ..FileInput::default()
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
        Some(Rev::Stage(stage)) => {
            let name = ["base", "ours", "theirs"].get(usize::from(*stage) - 1);
            name.map(|name| name.to_string())
        }
        Some(Rev::Commit(spec)) => Some(match source.commit_id() {
            Some(id) if !id.to_string().starts_with(spec.as_str()) => {
                format!("{spec} · {}", &id.to_string()[..8])
            }
            _ => spec.clone(),
        }),
    }
}

fn file_input(source: &Source) -> Result<FileInput, String> {
    if source.is_missing() {
        return Ok(FileInput {
            label: source.locator().to_string(),
            path: source.locator().path.clone(),
            revision: source.locator().rev.as_ref().map(ToString::to_string),
            content: None,
            disk_path: None,
            disk_bytes: None,
            ..FileInput::default()
        });
    }
    let bytes = source.read().map_err(|e| e.to_string())?;
    let disk_path = source
        .disk_path()
        .filter(|_| source.is_writable())
        .map(Path::to_path_buf);
    Ok(FileInput {
        link: source.kind() == NodeKind::Symlink,
        label: source.locator().to_string(),
        path: source.locator().path.clone(),
        revision: revision(source),
        executable: source.is_executable(),
        raw_hash: raw_hash(&bytes),
        disk_bytes: disk_path.is_some().then(|| bytes.clone()),
        content: Some(decode(bytes)),
        disk_path,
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

/// Reads both files of a pair of the folder view. Returns the view and the locators of the files.
fn open_pair(
    folders: &Folders,
    index: usize,
    options: DiffOptions,
) -> Result<(FileView, [Locator; 2]), String> {
    let ([left, right], locators) = pair_inputs(folders, index)?;
    Ok((FileView::new(left, right).with_options(options), locators))
}

/// Reads both files of a pair of the folder view.
fn pair_inputs(folders: &Folders, index: usize) -> Result<([FileInput; 2], [Locator; 2]), String> {
    let pair = &folders.view.comparison.pairs[index];
    let input = |side: usize, source: &Source| {
        let entries = [&pair.left, &pair.right];
        let (entry, other) = (entries[side], entries[1 - side]);
        let path = match (entry, other) {
            (Some(entry), _) => entry.path.clone(),
            // The place where a missing file belongs
            (None, Some(other)) => folders.view.path_rules.other_path(&other.path, side == 1),
            (None, None) => String::new(),
        };
        // The path of an entry has `/` between folders: the separators of the system here.
        let path: PathBuf = Path::new(&path).components().collect();
        let locator = Locator {
            path: source.locator().path.join(&path),
            rev: source.locator().rev.clone(),
        };
        let bytes = match entry {
            Some(entry) => Some(source.reader().read(entry).map_err(|e| e.to_string())?),
            None => None,
        };
        // The text of a link is the path it points to. Saving it would change that file.
        let is_file = [entry, other]
            .into_iter()
            .flatten()
            .all(|entry| entry.kind == NodeKind::File);
        let disk_path = source
            .disk_path()
            .filter(|_| source.is_writable() && is_file)
            .map(|root| (root, root.join(&path)))
            .filter(|(root, path)| linked_folder(root, path).is_none())
            .map(|(_, path)| path);
        Ok::<_, String>((
            FileInput {
                link: entry
                    .as_ref()
                    .is_some_and(|entry| entry.kind == NodeKind::Symlink),
                label: locator.to_string(),
                path: locator.path.clone(),
                revision: revision(source),
                executable: Source::open(&locator)
                    .ok()
                    .filter(|_| entry.is_some())
                    .and_then(|source| source.is_executable()),
                raw_hash: bytes.as_deref().and_then(raw_hash),
                disk_bytes: bytes.clone().filter(|_| disk_path.is_some()),
                content: bytes.map(decode),
                disk_path,
            },
            locator,
        ))
    };
    let (left, left_locator) = input(0, &folders.left)?;
    let (right, right_locator) = input(1, &folders.right)?;
    Ok(([left, right], [left_locator, right_locator]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Side;
    use anydiff_testutil::TestRepo;

    /// A comparison of the folders `a` and `b` of a repository.
    fn folders(repo: &TestRepo) -> Session {
        let side = |name: &str| Source::open(&Locator::disk(repo.path().join(name))).unwrap();
        let loaded = compare_folders(side("a"), side("b"), &CompareOptions::default()).unwrap();
        Session::from_loaded(loaded)
    }

    #[test]
    fn files_that_load_go_to_the_tab_that_asked_for_them() {
        let repo = TestRepo::new();
        for name in ["one.txt", "two.txt"] {
            repo.write(&format!("a/{name}"), "left\n");
            repo.write(&format!("b/{name}"), "right\n");
        }
        let ctx = egui::Context::default();
        let mut session = folders(&repo);
        session.open_pair_at(0, None, true, &ctx);
        session.open_pair_at(1, None, true, &ctx);
        session.file_view().unwrap().transfer(0, Side::Right, false);
        assert!(session.shown_is_dirty());

        // The first tab asks for other files, and the second one shows when they are loaded.
        session.select_file_tab(Some(0), &ctx);
        session.load_tab = session.file_tab;
        session.select_file_tab(Some(1), &ctx);
        let file = |name: &str| Locator::disk(repo.path().join(name));
        let request = Request {
            sides: vec![file("a/two.txt"), file("a/one.txt")],
            output: None,
            in_group: true,
            conflict: None,
            missing_ok: false,
            remember: false,
            texts: Texts::default(),
            refresh: false,
            from_list: false,
            compare: CompareOptions::default(),
        };
        let open = |name: &str| file_input(&Source::open(&file(name)).unwrap()).unwrap();
        let loaded = Loaded::Files(open("a/two.txt"), open("a/one.txt"));
        session.finish_loading(request, Ok(loaded), &ctx);
        assert_eq!(session.file_tab, Some(0));
        session.select_file_tab(Some(1), &ctx);
        assert!(session.shown_is_dirty());
        assert_eq!(session.file_view().unwrap().text(Side::Right), "left\n");
    }
    #[derive(Debug)]
    struct Dropped(std::path::PathBuf);

    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &std::path::Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|e| e.to_string())
        }
    }

    #[test]
    fn a_window_of_a_merge_tool_takes_no_dropped_files() {
        let mut session = Session::start();
        session.set_merge_outcome(Arc::new(AtomicBool::new(false)));
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            dropped_files: vec![
                Arc::new(Dropped("a.txt".into())) as _,
                Arc::new(Dropped("b.txt".into())) as _,
            ],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| session.take_dropped_files(ui.ctx()));
        output.textures_delta.clear();
        assert!(session.start_screen().unwrap().left.is_empty());
    }
    #[test]
    fn a_copied_link_leaves_the_file_it_points_to() {
        let repo = TestRepo::new();
        repo.write("a/one.txt", "one\n")
            .write("a/two.txt", "two\n")
            .write("b/one.txt", "one\n")
            .write("b/two.txt", "two\n");
        let path = |name: &str| repo.path().join(name);
        make_link("one.txt", &path("a/link")).unwrap();
        make_link("two.txt", &path("b/link")).unwrap();
        make_link("one.txt", &path("a/new")).unwrap();
        // Windows makes links only in developer mode or for an administrator.
        if !path("a/link").is_symlink() {
            return;
        }
        let session = folders(&repo);
        let Screen::Ready {
            folders: Some(shown),
            ..
        } = &session.screen
        else {
            panic!("folders");
        };
        let action = FolderAction::Copy {
            from: 0,
            pairs: shown.view.comparison.pairs.clone(),
        };
        apply_action(shown, &action, Deletion::Trash).unwrap();
        for name in ["b/link", "b/new"] {
            assert_eq!(
                std::fs::read_link(path(name)).unwrap(),
                Path::new("one.txt")
            );
        }
        assert_eq!(repo.read("b/one.txt"), "one\n");
        assert_eq!(repo.read("b/two.txt"), "two\n");

        // The path of a link is shown, and not edited. Swapped sides show the paths too.
        let ctx = egui::Context::default();
        make_link("two.txt", &path("a/swapped")).unwrap();
        make_link("one.txt", &path("b/swapped")).unwrap();
        let mut session = folders(&repo);
        let index = session
            .folder_view()
            .unwrap()
            .pair_with_path("swapped")
            .unwrap();
        session.open_pair_at(index, None, true, &ctx);
        for sides in [["two.txt", "one.txt"], ["one.txt", "two.txt"]] {
            let view = session.file_view().unwrap();
            assert_eq!([view.text(Side::Left), view.text(Side::Right)], sides);
            assert!(!view.is_writable(Side::Left) && !view.is_writable(Side::Right));
            session.swap(&ctx);
            assert!(!session.is_loading());
        }
        let view = session.file_view().unwrap();
        assert_eq!(view.text(Side::Left), "two.txt");
    }

    #[test]
    fn nothing_is_copied_or_deleted_through_a_linked_folder() {
        let repo = TestRepo::new();
        repo.write("a/dir/x.txt", "from a\n")
            .write("b/one.txt", "one\n")
            .write("outside/x.txt", "outside\n");
        let path = |name: &str| repo.path().join(name);
        make_link(&path("outside").display().to_string(), &path("b/dir")).unwrap();
        // Windows makes links only in developer mode or for an administrator.
        if !path("b/dir").is_symlink() {
            return;
        }
        let mut session = folders(&repo);
        let view = session.folder_view().unwrap();
        let index = view.pair_with_path("dir/x.txt").unwrap();
        let action = FolderAction::Copy {
            from: 0,
            pairs: vec![view.comparison.pairs[index].clone()],
        };
        let Screen::Ready {
            folders: Some(folders),
            ..
        } = &session.screen
        else {
            panic!("folders");
        };
        let error = apply_action(folders, &action, Deletion::Trash).unwrap_err();
        assert!(error.contains("is a symbolic link"), "{error}");
        assert_eq!(repo.read("outside/x.txt"), "outside\n");
        // Nothing is deleted through the link. The link is deleted alone.
        let root = path("b");
        delete(&root, &root.join("dir/x.txt"), Deletion::Permanent).unwrap_err();
        delete(&root, &root.join("dir"), Deletion::Permanent).unwrap();
        assert!(!path("b/dir").is_symlink());
        assert_eq!(repo.read("outside/x.txt"), "outside\n");
        make_link(&path("outside").display().to_string(), &path("b/dir")).unwrap();
        // The missing side is not written through the link either.
        session.open_pair_at(index, None, true, &egui::Context::default());
        let view = session.file_view().unwrap();
        assert!(view.is_writable(Side::Left) && !view.is_writable(Side::Right));
    }
    #[test]
    fn swapped_files_leave_the_rules_of_the_folders() {
        let repo = TestRepo::new();
        repo.write("a/P/x.txt", "left\n")
            .write("b/S/x.txt", "right\n");
        let ctx = egui::Context::default();
        let mut session = folders(&repo);
        let rules = anydiff_core::PathRules {
            maps: vec![("P".to_string(), "S".to_string())],
            ..Default::default()
        };
        let options = CompareOptions {
            rules: rules.clone(),
            ..CompareOptions::default()
        };
        let side = |name: &str| Locator::disk(repo.path().join(name));
        let request = |sides: Vec<Locator>, in_group: bool| Request {
            sides,
            output: None,
            in_group,
            conflict: None,
            missing_ok: true,
            remember: false,
            texts: Texts::default(),
            refresh: false,
            from_list: false,
            compare: options.clone(),
        };
        let open = |name: &str| Source::open(&side(name)).unwrap();
        let loaded = compare_folders(open("a"), open("b"), &options);
        session.finish_loading(request(vec![side("a"), side("b")], false), loaded, &ctx);
        session.open_pair_at(0, None, true, &ctx);
        session.swap(&ctx);
        for _ in 0..500 {
            session.poll_loading(&ctx);
            if !session.is_loading() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(session.file_view().unwrap().text(Side::Left), "right\n");
        assert_eq!(session.folder_view().unwrap().path_rules, rules);
    }
}
