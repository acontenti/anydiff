use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use anydiff_core::{Comparison, Pair, Status};
use egui::{Align2, Color32, Key, Sense, Ui, pos2, vec2};

use crate::commands::Command;
use crate::file_view::count_text;
use crate::line_counts::{Counted, LineCounts, is_counted};
use crate::toolbar::Rows;
use crate::tools::{Tool, Tools};

/// A node of the folder tree.
enum Node {
    Folder(BTreeMap<String, Node>),
    /// Index into `Comparison::pairs`.
    Pair(usize),
    /// Index into `Comparison::equal_folders`.
    EqualFolder(usize),
}

/// A visible line of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Folder {
        path: String,
        depth: usize,
        changed: usize,
    },
    Pair {
        index: usize,
        depth: usize,
    },
    EqualFolder {
        index: usize,
        depth: usize,
    },
}

/// A change of the files on disk that the user asked for in the menu of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderAction {
    /// Copy the files of pairs from side `from`, 0 for the left and 1 for the right, to the other side.
    /// A file replaces the file it is paired with, or goes to the same path.
    Copy { from: usize, pairs: Vec<Pair> },
    /// Delete the files of pairs on a side, or a whole folder on it.
    Delete {
        side: usize,
        pairs: Vec<Pair>,
        folder: Option<String>,
    },
    /// Open a file of a side with the default app of the system,
    /// or with `reveal`, show a file or folder in the file manager.
    Open {
        side: usize,
        path: String,
        reveal: bool,
    },
}

const SIDE_NAMES: [&str; 2] = ["left", "right"];

/// Which statuses are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filters {
    pub modified: bool,
    pub moved: bool,
    pub only_left: bool,
    pub only_right: bool,
    pub equal: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Filters {
            modified: true,
            moved: true,
            only_left: true,
            only_right: true,
            equal: false,
        }
    }
}

/// Patterns of the name filter, separated by spaces: a row is shown if any matches.
/// A pattern with `*` or `?` is a glob of the whole path or of the file name,
/// any other text is a part of the path. Letter case does not count.
#[derive(Debug, Clone, Default)]
pub struct NameFilter {
    patterns: Vec<regex::Regex>,
}

impl NameFilter {
    pub fn new(text: &str) -> NameFilter {
        let patterns = text
            .split_whitespace()
            .filter_map(|word| {
                let pattern = if word.contains(['*', '?']) {
                    let glob: String = word
                        .chars()
                        .map(|c| match c {
                            '*' => ".*".to_string(),
                            '?' => ".".to_string(),
                            c => regex::escape(&c.to_string()),
                        })
                        .collect();
                    format!("^(?:{glob})$")
                } else {
                    regex::escape(word)
                };
                regex::RegexBuilder::new(&pattern)
                    .case_insensitive(true)
                    .build()
                    .ok()
            })
            .collect();
        NameFilter { patterns }
    }

    /// True if a path, relative to the compared folders, is shown.
    pub fn matches(&self, path: &str) -> bool {
        if self.patterns.is_empty() {
            return true;
        }
        let name = path.rsplit('/').next().unwrap_or(path);
        self.patterns.iter().any(|pattern| {
            if pattern.as_str().starts_with('^') {
                pattern.is_match(path) || pattern.is_match(name)
            } else {
                pattern.is_match(path)
            }
        })
    }
}

impl Filters {
    fn shows(&self, status: Status) -> bool {
        match status {
            Status::Equal => self.equal,
            Status::Modified => self.modified,
            Status::Moved | Status::MovedModified => self.moved,
            Status::OnlyLeft => self.only_left,
            Status::OnlyRight => self.only_right,
        }
    }
}

/// The number of the next folder view.
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

pub struct FolderView {
    id: u64,
    pub left_label: String,
    pub right_label: String,
    pub comparison: Comparison,
    root: BTreeMap<String, Node>,
    pub filters: Filters,
    /// Shows only the files whose path matches. The text is edited in the toolbar.
    name_filter: NameFilter,
    name_text: String,
    /// Give the keyboard to the filter field in the next frame.
    focus_filter: bool,
    collapsed: HashSet<String>,
    /// Equal folders that were replaced with their files.
    expanded: HashSet<usize>,
    rows: Vec<Row>,
    selected: Option<usize>,
    /// A pair the user asked to open, and whether to open it in a new tab. The app takes it.
    pub open_request: Option<(usize, bool)>,
    /// An equal folder the user asked to expand. The app lists its files and calls `expand_equal_folder`.
    pub expand_request: Option<usize>,
    /// A side to change, 0 for the left and 1 for the right, and whether to open the chooser
    /// of a Git point at once. The app takes it.
    pub change_request: Option<(usize, bool)>,
    /// Buttons of the headers that act on the whole comparison. The app sets them.
    pub tools: Tools,
    /// The rules of the paths of the comparison, one line each. The app sets them.
    pub rules: Vec<String>,
    /// The same rules, for the place of a file that is missing on a side. The app sets them.
    pub path_rules: anydiff_core::PathRules,
    /// The button of `tools` that the user clicked. The app takes it.
    pub tool_request: Option<Tool>,
    /// The files with conflicts of the repository. The app sets it.
    pub conflicts: usize,
    /// The user asked for the list of the conflicts. The app takes it.
    pub conflicts_request: bool,
    /// The user asked for the search in the files. The app takes it.
    pub search_request: bool,
    /// The user asked to compare the folders again, with F5. The app takes it.
    pub refresh_request: bool,
    /// Which sides are folders on disk that can be changed: left and right.
    pub writable: [bool; 2],
    /// Which sides are folders on disk, whose files can be opened.
    pub on_disk: [bool; 2],
    /// The folders on disk of the sides, for the full paths of their files.
    roots: [Option<std::path::PathBuf>; 2],
    /// A copy or delete that the user asked for. The app asks to confirm it and does it.
    pub action_request: Option<FolderAction>,
    /// Scroll the panel of files to the selected row in the next frame.
    scroll_to_selected: bool,
    /// The scroll offset and the height of the list of the panel of files in the last frame.
    panel_view: (f32, f32),
    /// The same for the tree of the folders.
    tree_view: (f32, f32),
    /// The pair whose file is open over the view, for the next and previous file.
    opened: Option<usize>,
    /// The added and removed lines of each pair, as far as they are counted.
    line_counts: HashMap<usize, LineCounts>,
    /// The content of each pair, as [`Counted`] has it.
    contents: HashMap<usize, u64>,
    /// The pairs that the user viewed, with their content then, if it is known.
    viewed: HashMap<usize, Option<u64>>,
    /// How many times the user saved a file of the folders.
    pub(crate) saves: u64,
}

impl FolderView {
    pub fn new(left_label: String, right_label: String, comparison: Comparison) -> FolderView {
        let mut root = BTreeMap::new();
        for (index, pair) in comparison.pairs.iter().enumerate() {
            insert(&mut root, pair.path(), Node::Pair(index));
        }
        for (index, folder) in comparison.equal_folders.iter().enumerate() {
            insert(&mut root, &folder.path, Node::EqualFolder(index));
        }
        let mut view = FolderView {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            left_label,
            right_label,
            comparison,
            root,
            filters: Filters::default(),
            name_filter: NameFilter::default(),
            name_text: String::new(),
            focus_filter: false,
            collapsed: HashSet::new(),
            expanded: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            open_request: None,
            expand_request: None,
            change_request: None,
            tools: Tools::default(),
            tool_request: None,
            rules: Vec::new(),
            path_rules: anydiff_core::PathRules::default(),
            conflicts: 0,
            conflicts_request: false,
            search_request: false,
            refresh_request: false,
            writable: [false; 2],
            on_disk: [false; 2],
            roots: [None, None],
            action_request: None,
            scroll_to_selected: false,
            panel_view: (0.0, 0.0),
            tree_view: (0.0, 0.0),
            opened: None,
            line_counts: HashMap::new(),
            contents: HashMap::new(),
            viewed: HashMap::new(),
            saves: 0,
        };
        view.rebuild_rows();
        view
    }

    /// A number that no other folder view has.
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn name_filter_text(&self) -> &str {
        &self.name_text
    }

    /// The number of equal folders on the screen whose files are not listed.
    pub(crate) fn unlisted_folders(&self) -> usize {
        (0..self.comparison.equal_folders.len())
            .filter(|index| !self.expanded.contains(index) && self.equal_folder_shown(*index))
            .count()
    }

    /// The two folders, for a title.
    pub fn title(&self) -> String {
        format!("{}  vs  {}", self.left_label, self.right_label)
    }

    /// Paths of the visible rows, folders with a trailing `/`.
    pub fn visible_paths(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|row| match row {
                Row::Folder { path, .. } => format!("{path}/"),
                Row::Pair { index, .. } => self.comparison.pairs[*index].path().to_string(),
                Row::EqualFolder { index, .. } => {
                    format!("{}/", self.comparison.equal_folders[*index].path)
                }
            })
            .collect()
    }

    pub fn set_filters(&mut self, filters: Filters) {
        self.filters = filters;
        self.rebuild_rows();
    }

    /// Takes the filters, the collapsed folders and the selected row of the view of an earlier
    /// comparison of the same folders.
    pub fn adopt_state(&mut self, old: &FolderView) {
        self.filters = old.filters;
        self.name_text = old.name_text.clone();
        self.name_filter = old.name_filter.clone();
        self.collapsed = old.collapsed.clone();
        // The old counts stay until the lines are counted again.
        let places = old.places();
        for (index, pair) in self.comparison.pairs.iter().enumerate() {
            let Some(place) = places.get(&pair_paths(pair)) else {
                continue;
            };
            if let Some(counts) = old.line_counts.get(place)
                && is_counted(pair.status)
            {
                self.line_counts.insert(index, *counts);
            }
            // A file that has another content now loses its mark once it is read again.
            let same = old.comparison.pairs[*place].status == pair.status;
            if let Some(content) = old.viewed.get(place)
                && (same || content.is_some())
            {
                self.viewed.insert(index, *content);
            }
        }
        self.rebuild_rows();
        let selected = old
            .selected
            .and_then(|s| old.rows.get(s))
            .map(|row| old.row_place(row));
        self.selected = selected.and_then(|place| self.find_row(&place));
    }

    /// The index of each pair by its paths.
    fn places(&self) -> HashMap<[Option<&str>; 2], usize> {
        let pairs = self.comparison.pairs.iter().enumerate();
        pairs
            .map(|(index, pair)| (pair_paths(pair), index))
            .collect()
    }

    /// Takes the line counts and the content of a pair.
    pub fn set_counted(&mut self, index: usize, counted: Counted) {
        match counted.lines {
            Some(counts) => self.line_counts.insert(index, counts),
            None => self.line_counts.remove(&index),
        };
        self.contents.insert(index, counted.content);
        if let Some(content) = self.viewed.get_mut(&index)
            && *content.get_or_insert(counted.content) != counted.content
        {
            self.viewed.remove(&index);
        }
    }

    /// The user saved a file of a pair. What was viewed is what was saved.
    pub(crate) fn saved(&mut self, index: usize) {
        self.saves += 1;
        self.contents.remove(&index);
        if let Some(content) = self.viewed.get_mut(&index) {
            *content = None;
        }
    }

    /// The paths of the files of the viewed pairs.
    pub(crate) fn viewed_paths(&self) -> Vec<[Option<String>; 2]> {
        let paths = |index: &usize| {
            pair_paths(&self.comparison.pairs[*index]).map(|path| path.map(str::to_string))
        };
        self.viewed.keys().map(paths).collect()
    }

    /// Marks the pairs with these paths as viewed.
    pub(crate) fn view_paths(&mut self, viewed: &[[Option<String>; 2]]) {
        let places = self.places();
        let found: Vec<usize> = viewed
            .iter()
            .filter_map(|[left, right]| places.get(&[left.as_deref(), right.as_deref()]))
            .copied()
            .collect();
        for index in found {
            self.set_viewed(index, true);
        }
    }

    /// Marks a pair as viewed or not.
    pub fn set_viewed(&mut self, index: usize, viewed: bool) {
        if viewed {
            let content = self.contents.get(&index).copied();
            self.viewed.insert(index, content);
        } else {
            self.viewed.remove(&index);
        }
    }

    /// The count of viewed files among the changed ones, as `1 of 4 viewed`. None before the
    /// first one is viewed.
    pub fn viewed_text(&self) -> Option<String> {
        let [viewed, total] = self.viewed_counts()?;
        Some(format!("{viewed} of {total} viewed"))
    }

    /// How many of the changed files were viewed, and how many there are. None if none was.
    pub(crate) fn viewed_counts(&self) -> Option<[usize; 2]> {
        let changed = |index: &usize| self.comparison.pairs[*index].status != Status::Equal;
        let viewed = self.viewed.keys().filter(|index| changed(index)).count();
        let total = (0..self.comparison.pairs.len()).filter(changed).count();
        (viewed > 0).then_some([viewed, total])
    }

    /// The added and removed lines of a pair, if they are counted.
    pub fn line_counts(&self, index: usize) -> Option<LineCounts> {
        self.line_counts.get(&index).copied()
    }

    /// Draws the added and removed lines of a pair, as `+12 -3`, before `right`.
    /// Returns where they start.
    fn paint_line_counts(
        &self,
        ui: &Ui,
        painter: &egui::Painter,
        index: usize,
        right: egui::Pos2,
    ) -> f32 {
        let Some(counts) = self.line_counts(index) else {
            return right.x;
        };
        let colors = StatusColors::new(ui.visuals().dark_mode);
        let font = egui::TextStyle::Small.resolve(ui.style());
        let mut x = right.x;
        for (sign, lines, color) in [
            ("-", counts.removed, colors.deleted),
            ("+", counts.added, colors.added),
        ] {
            if lines > 0 {
                let text = format!("{sign}{lines}");
                let at = pos2(x, right.y);
                let drawn = painter.text(at, Align2::RIGHT_CENTER, text, font.clone(), color);
                x = drawn.left() - 6.0;
            }
        }
        x
    }

    /// The pairs that the filters show, in the order of the tree, also those under collapsed folders.
    pub fn pair_order(&self) -> Vec<usize> {
        let mut order = Vec::new();
        self.collect_pairs(&self.root, &mut order);
        order
    }

    fn collect_pairs(&self, nodes: &BTreeMap<String, Node>, order: &mut Vec<usize>) {
        let is_folder = |n: &Node| matches!(n, Node::Folder(_) | Node::EqualFolder(_));
        let folders = nodes.values().filter(|n| is_folder(n));
        let leaves = nodes.values().filter(|n| !is_folder(n));
        for node in folders.chain(leaves) {
            match node {
                Node::Folder(children) => self.collect_pairs(children, order),
                Node::Pair(index) if self.pair_shown(*index) => order.push(*index),
                _ => {}
            }
        }
    }

    /// The pair after `current` in the order of the tree, or before it if not `forward`.
    /// Without a current pair, or with one that the filters hide, the first or the last pair.
    pub fn neighbour_pair(&self, current: Option<usize>, forward: bool) -> Option<usize> {
        let order = self.pair_order();
        let position = current.and_then(|c| order.iter().position(|&p| p == c));
        match (position, forward) {
            (Some(i), true) => order.get(i + 1).copied(),
            (Some(i), false) => i.checked_sub(1).map(|i| order[i]),
            (None, true) => order.first().copied(),
            (None, false) => order.last().copied(),
        }
    }

    /// The pair of the selected row, if it is a file.
    pub fn selected_pair(&self) -> Option<usize> {
        match self.selected.and_then(|s| self.rows.get(s)) {
            Some(Row::Pair { index, .. }) => Some(*index),
            _ => None,
        }
    }

    /// Runs a command of the palette that belongs to the folder view.
    pub fn run(&mut self, command: Command) {
        match command {
            Command::Refresh => self.refresh_request = true,
            Command::FilterFiles => self.focus_filter = true,
            Command::ExpandFolders => {
                self.collapsed.clear();
                self.rebuild_rows();
            }
            Command::CollapseFolders => {
                let mut folders = Vec::new();
                collect_folders(&self.root, "", &mut folders);
                self.collapsed = folders.into_iter().collect();
                self.rebuild_rows();
            }
            _ => {}
        }
    }

    /// The folders on disk of the left and right side, where they are on disk.
    pub fn set_roots(&mut self, roots: [Option<&std::path::Path>; 2]) {
        self.on_disk = roots.map(|root| root.is_some());
        self.roots = roots.map(|root| root.map(std::path::Path::to_path_buf));
    }

    /// The pair with a file at `path` on the left or on the right.
    pub fn pair_with_path(&self, path: &str) -> Option<usize> {
        self.comparison.pairs.iter().position(|pair| {
            [&pair.left, &pair.right]
                .into_iter()
                .flatten()
                .any(|entry| entry.path == path)
        })
    }

    /// The pair whose file is open over the view, wherever its row is now.
    pub fn opened_pair(&self) -> Option<usize> {
        self.opened
    }

    /// A file that is not a pair is open over the view, as a commit of the history.
    pub fn forget_opened(&mut self) {
        self.opened = None;
    }

    /// Selects the row of a pair, opening the folders above it. With `reveal`, the panel of
    /// files scrolls to it.
    pub fn select_pair(&mut self, index: usize, reveal: bool) {
        let path = self.comparison.pairs[index].path().to_string();
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let mut folder = String::new();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            if !folder.is_empty() {
                folder.push('/');
            }
            folder.push_str(part);
            self.collapsed.remove(&folder);
        }
        self.rebuild_rows();
        self.selected = self
            .rows
            .iter()
            .position(|row| matches!(row, Row::Pair { index: i, .. } if *i == index));
        self.opened = Some(index);
        self.scroll_to_selected |= reveal;
    }

    /// Shows only the files whose path matches the patterns of `text`, as [`NameFilter`] reads them.
    pub fn set_name_filter(&mut self, text: &str) {
        self.name_text = text.to_string();
        self.name_filter = NameFilter::new(text);
        self.rebuild_rows();
    }

    /// True if a pair passes the status filters and the name filter.
    fn pair_shown(&self, index: usize) -> bool {
        let pair = &self.comparison.pairs[index];
        self.filters.shows(pair.status)
            && (self.name_filter.matches(pair.path())
                || pair
                    .left
                    .as_ref()
                    .is_some_and(|left| self.name_filter.matches(&left.path)))
    }

    /// True if an equal folder passes the filters. Its files are not listed,
    /// so a name filter shows it only if it matches its path.
    fn equal_folder_shown(&self, index: usize) -> bool {
        self.filters.equal
            && self
                .name_filter
                .matches(&self.comparison.equal_folders[index].path)
    }

    pub fn set_collapsed(&mut self, folder: &str, collapsed: bool) {
        if collapsed {
            self.collapsed.insert(folder.to_string());
        } else {
            self.collapsed.remove(folder);
        }
        self.rebuild_rows();
    }

    /// Replaces an equal folder with its files, as equal pairs.
    /// `files` are the files under the folder, with paths relative to the compared folders.
    pub fn expand_equal_folder(&mut self, index: usize, files: Vec<anydiff_core::Entry>) {
        if !self.expanded.insert(index) {
            return;
        }
        let folder = &mut self.comparison.equal_folders[index];
        // Its files are counted as pairs from now on.
        folder.files = 0;
        let path = folder.path.clone();
        remove(&mut self.root, &path);
        // An empty folder node, so the folder stays in the tree.
        if !path.is_empty() {
            insert(&mut self.root, &path, Node::Folder(BTreeMap::new()));
        }
        for file in files {
            let index = self.comparison.pairs.len();
            insert(&mut self.root, &file.path, Node::Pair(index));
            self.comparison.pairs.push(anydiff_core::Pair {
                left: Some(file.clone()),
                right: Some(file),
                status: Status::Equal,
                similarity: None,
                paired_by: Some(anydiff_core::PairedBy::Path),
            });
        }
        self.rebuild_rows();
    }

    /// Path of an equal folder, relative to the compared folders.
    pub fn equal_folder_path(&self, index: usize) -> &str {
        &self.comparison.equal_folders[index].path
    }

    fn rebuild_rows(&mut self) {
        // The selection follows its row, by path, where the rows change.
        let selected = self
            .selected
            .and_then(|s| self.rows.get(s))
            .map(|row| self.row_place(row));
        let mut rows = Vec::new();
        self.push_rows(&self.root, "", 0, &mut rows);
        self.rows = rows;
        self.selected = selected.and_then(|place| self.find_row(&place));
    }

    fn push_rows(
        &self,
        nodes: &BTreeMap<String, Node>,
        prefix: &str,
        depth: usize,
        rows: &mut Vec<Row>,
    ) {
        // Folders first, then files, each sorted by name.
        let is_folder = |n: &Node| matches!(n, Node::Folder(_) | Node::EqualFolder(_));
        let folders = nodes.iter().filter(|(_, n)| is_folder(n));
        let leaves = nodes.iter().filter(|(_, n)| !is_folder(n));
        for (name, node) in folders.chain(leaves) {
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            match node {
                Node::Folder(children) => {
                    let changed = self.count(children, false);
                    if self.count(children, true) == 0 {
                        continue;
                    }
                    let collapsed = self.collapsed.contains(&path);
                    rows.push(Row::Folder {
                        path: path.clone(),
                        depth,
                        changed,
                    });
                    if !collapsed {
                        self.push_rows(children, &path, depth + 1, rows);
                    }
                }
                Node::Pair(index) => {
                    if self.pair_shown(*index) {
                        rows.push(Row::Pair {
                            index: *index,
                            depth,
                        });
                    }
                }
                Node::EqualFolder(index) => {
                    if self.equal_folder_shown(*index) {
                        rows.push(Row::EqualFolder {
                            index: *index,
                            depth,
                        });
                    }
                }
            }
        }
    }

    /// Number of changed files under a folder, or of visible rows if `visible_only`.
    fn count(&self, nodes: &BTreeMap<String, Node>, visible_only: bool) -> usize {
        nodes
            .values()
            .map(|node| match node {
                Node::Folder(children) => self.count(children, visible_only),
                Node::Pair(index) => {
                    let status = self.comparison.pairs[*index].status;
                    let counted = if visible_only {
                        self.pair_shown(*index)
                    } else {
                        status != Status::Equal
                    };
                    usize::from(counted)
                }
                Node::EqualFolder(index) => {
                    usize::from(visible_only && self.equal_folder_shown(*index))
                }
            })
            .sum()
    }

    pub fn show(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        self.toolbar(ui);
        self.handle_keys(ui);

        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
        let dark = ui.visuals().dark_mode;
        if self.comparison.is_equal() {
            let colors = StatusColors::new(dark);
            match self.comparison.count(Status::Equal) {
                0 => crate::notice::bar(ui, icon::INFO, colors.modified, "No files"),
                _ => {
                    crate::notice::bar(ui, icon::CHECK_CIRCLE, colors.added, "All files are equal");
                }
            }
        }
        self.column_headers(ui, row_height);
        let mut toggle = None;
        let mut select = None;
        let mut open = None;
        let mut expand = None;
        let mut action = None;
        let mut viewed = None;
        // `show_rows` places the rows with the spacing of the ui it is given.
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = egui::ScrollArea::vertical().auto_shrink(false);
        if let Some(offset) = self.offset_to_selected(self.tree_view, row_height, false) {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let output = scroll.show_rows(ui, row_height, self.rows.len(), |ui, range| {
            for row_index in range {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                let row = &self.rows[row_index];
                let label = self.row_label(row);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::TreeItem,
                        true,
                        self.selected == Some(row_index),
                        &label,
                    )
                });
                self.paint_row(ui, rect, row, row_index, &response, dark);
                response.context_menu(|ui| {
                    if let Some(chosen) = self.row_menu(ui, row, &mut viewed) {
                        action = Some(chosen);
                        ui.close();
                    }
                });
                if response.clicked() {
                    select = Some(row_index);
                    match row {
                        Row::Folder { path, .. } => toggle = Some(path.clone()),
                        Row::EqualFolder { index, .. } => expand = Some(*index),
                        Row::Pair { .. } => {}
                    }
                }
                if response.double_clicked()
                    && let Row::Pair { index, .. } = row
                {
                    open = Some((*index, true));
                }
                if let Row::Pair { index, .. } = row {
                    let pair = &self.comparison.pairs[*index];
                    if let (Some(left), Some(right)) = (&pair.left, &pair.right)
                        && left.path != right.path
                    {
                        response.on_hover_text(format!(
                            "{}  {}  {}",
                            left.path,
                            egui_phosphor::regular::ARROW_RIGHT,
                            right.path
                        ));
                    }
                }
            }
        });
        self.tree_view = (output.state.clamped_offset().y, output.inner_rect.height());
        if let Some(row) = select {
            self.selected = Some(row);
        }
        if let Some(path) = toggle {
            let collapsed = self.collapsed.contains(&path);
            self.set_collapsed(&path, !collapsed);
        }
        if open.is_some() {
            self.open_request = open;
        }
        if expand.is_some() {
            self.expand_request = expand;
        }
        if action.is_some() {
            self.action_request = action;
        }
        if let Some((pairs, viewed)) = viewed {
            for index in pairs {
                self.set_viewed(index, viewed);
            }
        }
    }

    /// Where a list scrolls to show the selected row, once after the selection moved, as
    /// [`offset_to_row`] gives it.
    fn offset_to_selected(
        &mut self,
        view: (f32, f32),
        row_height: f32,
        centered: bool,
    ) -> Option<f32> {
        // The height is known after the first frame of the list.
        if view.1 <= 0.0 || !std::mem::take(&mut self.scroll_to_selected) {
            return None;
        }
        offset_to_row(view, self.selected?, self.rows.len(), row_height, centered)
    }

    /// The pairs that a row stands for: its pair, or the changed pairs under its folder.
    fn row_pairs(&self, row: &Row) -> Vec<usize> {
        match row {
            Row::Pair { index, .. } => vec![*index],
            Row::Folder { path, .. } => {
                let prefix = format!("{path}/");
                let under = |entry: &Option<anydiff_core::Entry>| {
                    entry.as_ref().is_some_and(|e| e.path.starts_with(&prefix))
                };
                (0..self.comparison.pairs.len())
                    .filter(|&i| {
                        let pair = &self.comparison.pairs[i];
                        pair.status != Status::Equal && (under(&pair.left) || under(&pair.right))
                    })
                    .collect()
            }
            Row::EqualFolder { .. } => Vec::new(),
        }
    }

    /// The menu of a row: copy its files to the other side, or delete them on one side.
    fn row_menu(
        &self,
        ui: &mut Ui,
        row: &Row,
        viewed: &mut Option<(Vec<usize>, bool)>,
    ) -> Option<FolderAction> {
        use egui_phosphor::regular as icon;
        let pairs = self.row_pairs(row);
        // The files themselves and not their places in the list, which a refresh changes while
        // the question about the action is open.
        let files = || -> Vec<Pair> {
            pairs
                .iter()
                .map(|&i| self.comparison.pairs[i].clone())
                .collect()
        };
        let has = |side: usize| {
            pairs.iter().any(|&i| {
                let pair = &self.comparison.pairs[i];
                [&pair.left, &pair.right][side].is_some()
            })
        };
        let folder = match row {
            Row::Folder { path, .. } => Some(path.clone()),
            Row::EqualFolder { index, .. } => {
                Some(self.comparison.equal_folders[*index].path.clone())
            }
            Row::Pair { .. } => None,
        };
        // A folder of the tree can have files on one side only. The files that are equal count too.
        let exists = |side: usize| match (row, &folder) {
            (Row::Folder { .. }, Some(folder)) => {
                let prefix = format!("{folder}/");
                self.comparison.pairs.iter().any(|pair| {
                    [&pair.left, &pair.right][side]
                        .as_ref()
                        .is_some_and(|entry| entry.path.starts_with(&prefix))
                })
            }
            (Row::EqualFolder { .. }, _) => true,
            _ => has(side),
        };
        let mut chosen = None;
        if !pairs.is_empty() {
            let all = pairs.iter().all(|index| self.viewed.contains_key(index));
            let label = match all {
                true => format!("{}  Mark as not viewed", icon::EYE_SLASH),
                false => format!("{}  Mark as viewed", icon::CHECK),
            };
            if ui.button(label).clicked() {
                *viewed = Some((pairs.clone(), !all));
                ui.close();
            }
            ui.separator();
        }
        for (from, label) in [
            (0, format!("{}  Copy to right", icon::ARROW_RIGHT)),
            (1, format!("{}  Copy to left", icon::ARROW_LEFT)),
        ] {
            let enabled = self.writable[1 - from] && has(from);
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                chosen = Some(FolderAction::Copy {
                    from,
                    pairs: files(),
                });
            }
        }
        ui.separator();
        for (side, label) in [
            (0, format!("{}  Delete (left)", icon::TRASH)),
            (1, format!("{}  Delete (right)", icon::TRASH)),
        ] {
            if ui
                .add_enabled(
                    self.writable[side] && exists(side),
                    egui::Button::new(label),
                )
                .clicked()
            {
                chosen = Some(FolderAction::Delete {
                    side,
                    pairs: files(),
                    folder: folder.clone(),
                });
            }
        }
        ui.separator();
        // The path of the row on a side, if it is there.
        let path_on = |side: usize| -> Option<String> {
            match row {
                Row::Pair { index, .. } => {
                    let pair = &self.comparison.pairs[*index];
                    [&pair.left, &pair.right][side]
                        .as_ref()
                        .map(|e| e.path.clone())
                }
                _ => folder.clone().filter(|_| exists(side)),
            }
        };
        // Copying a path: relative to the compared folders, or the full path on a side on disk.
        let relative = path_on(1).or_else(|| path_on(0));
        if let Some(relative) = relative.filter(|path| !path.is_empty()) {
            if ui
                .button(format!("{}  Copy relative path", icon::COPY))
                .clicked()
            {
                ui.ctx().copy_text(relative.clone());
                ui.close();
            }
            for (side, name) in SIDE_NAMES.into_iter().enumerate() {
                let full = self.roots[side]
                    .as_ref()
                    .zip(path_on(side))
                    .map(|(root, path)| {
                        // The separators of the system, also inside the relative path.
                        let path = path.replace('/', std::path::MAIN_SEPARATOR_STR);
                        root.join(path).display().to_string()
                    });
                if let Some(full) = full
                    && ui
                        .button(format!("{}  Copy {name} path", icon::COPY))
                        .on_hover_text(&full)
                        .clicked()
                {
                    ui.ctx().copy_text(full);
                    ui.close();
                }
            }
            ui.separator();
        }
        for (side, name) in SIDE_NAMES.into_iter().enumerate() {
            let path = path_on(side).filter(|_| self.on_disk[side]);
            if matches!(row, Row::Pair { .. })
                && ui
                    .add_enabled(
                        path.is_some(),
                        egui::Button::new(format!("{}  Open {name} file", icon::ARROW_SQUARE_OUT)),
                    )
                    .on_hover_text("Open with the default app")
                    .clicked()
            {
                chosen = path.clone().map(|path| FolderAction::Open {
                    side,
                    path,
                    reveal: false,
                });
            }
            if ui
                .add_enabled(
                    path.is_some(),
                    egui::Button::new(format!(
                        "{}  Show {name} side in {}",
                        icon::FOLDER_OPEN,
                        crate::external::FILE_MANAGER
                    )),
                )
                .clicked()
            {
                chosen = path.map(|path| FolderAction::Open {
                    side,
                    path,
                    reveal: true,
                });
            }
        }
        chosen
    }

    /// Text of a row for screen readers and tests.
    /// The row of a place. If a side of the pair is new or gone, the row with the same label.
    fn find_row(&self, place: &(String, [Option<String>; 2])) -> Option<usize> {
        let find = |matches: &dyn Fn(&Row) -> bool| self.rows.iter().position(matches);
        find(&|row| self.row_place(row) == *place)
            .or_else(|| find(&|row| self.row_label(row) == place.0))
    }

    /// The label of a row and the paths of its files, which two rows with one label differ in.
    fn row_place(&self, row: &Row) -> (String, [Option<String>; 2]) {
        let paths = match row {
            Row::Pair { index, .. } => {
                let pair = &self.comparison.pairs[*index];
                [&pair.left, &pair.right].map(|entry| entry.as_ref().map(|e| e.path.clone()))
            }
            _ => [None, None],
        };
        (self.row_label(row), paths)
    }

    fn row_label(&self, row: &Row) -> String {
        match row {
            Row::Folder { path, .. } => format!("{path}/"),
            Row::Pair { index, .. } => self.comparison.pairs[*index].path().to_string(),
            Row::EqualFolder { index, .. } => {
                format!("{}/", self.comparison.equal_folders[*index].path)
            }
        }
    }

    /// The names of the two folders above the columns, each with a button that replaces it.
    fn column_headers(&mut self, ui: &mut Ui, row_height: f32) {
        use egui_phosphor::regular as icon;
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::hover());
        let (left, _, right) = columns(rect);
        ui.painter()
            .rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
        let font = egui::TextStyle::Body.resolve(ui.style());
        let color = ui.visuals().strong_text_color();
        let button = row_height;
        for (side, column) in [left, right].into_iter().enumerate() {
            let text = [&self.left_label, &self.right_label][side];
            let target = egui::Rect::from_min_size(
                pos2(column.left() + 2.0, column.top()),
                vec2(button, row_height),
            );
            let response = ui
                .put(target, egui::Button::new(icon::FOLDER_OPEN).frame(false))
                .on_hover_text(format!("Change {} folder", ["left", "right"][side]));
            if response.clicked() {
                self.change_request = Some((side, false));
            }
            let git = target.translate(vec2(button, 0.0));
            let response = ui
                .put(git, egui::Button::new(icon::GIT_BRANCH).frame(false))
                .on_hover_text(format!(
                    "Select Git revision ({} side)",
                    ["left", "right"][side]
                ));
            if response.clicked() {
                self.change_request = Some((side, true));
            }
            let painter = ui.painter();
            let galley = painter.layout_no_wrap(text.clone(), font.clone(), color);
            let pos = pos2(git.right() + 2.0, column.center().y - galley.size().y / 2.0);
            painter.with_clip_rect(column).galley(pos, galley, color);
        }
    }

    fn paint_row(
        &self,
        ui: &Ui,
        rect: egui::Rect,
        row: &Row,
        row_index: usize,
        response: &egui::Response,
        dark: bool,
    ) {
        use egui_phosphor::regular as icon;
        let visuals = ui.visuals();
        let painter = ui.painter_at(rect);
        if self.selected == Some(row_index) {
            painter.rect_filled(rect, 0.0, visuals.selection.bg_fill);
        } else if response.hovered() {
            painter.rect_filled(rect, 0.0, visuals.widgets.hovered.weak_bg_fill);
        } else if row_index % 2 == 1 {
            painter.rect_filled(rect, 0.0, visuals.faint_bg_color);
        }
        let (left, middle, right) = columns(rect);
        let font = egui::TextStyle::Body.resolve(ui.style());
        let small = egui::TextStyle::Small.resolve(ui.style());
        let text_color = visuals.text_color();
        let weak = visuals.weak_text_color();
        let colors = StatusColors::new(dark);

        // Draws an icon and a name in a column, indented by depth. Returns where the name ends.
        let cell = |column: egui::Rect,
                    depth: usize,
                    marker: Option<&str>,
                    glyph: &str,
                    name: &str,
                    color: Color32| {
            let mut x = column.left() + 8.0 + 16.0 * depth as f32;
            let clip = painter.with_clip_rect(column);
            if let Some(marker) = marker {
                clip.text(
                    pos2(x, column.center().y),
                    Align2::LEFT_CENTER,
                    marker,
                    small.clone(),
                    weak,
                );
            }
            x += 16.0;
            clip.text(
                pos2(x, column.center().y),
                Align2::LEFT_CENTER,
                glyph,
                font.clone(),
                color,
            );
            x += 22.0;
            let galley = painter.layout_no_wrap(name.to_string(), font.clone(), color);
            let end = x + galley.size().x;
            clip.galley(
                pos2(x, column.center().y - galley.size().y / 2.0),
                galley,
                color,
            );
            end
        };

        match row {
            Row::Folder {
                path,
                depth,
                changed,
            } => {
                let open = !self.collapsed.contains(path);
                let marker = if open {
                    icon::CARET_DOWN
                } else {
                    icon::CARET_RIGHT
                };
                let glyph = if open {
                    icon::FOLDER_OPEN
                } else {
                    icon::FOLDER_SIMPLE
                };
                let name = path.rsplit('/').next().unwrap_or(path);
                cell(left, *depth, Some(marker), glyph, name, text_color);
                cell(right, *depth, Some(marker), glyph, name, text_color);
                if *changed > 0 {
                    painter.text(
                        middle.center(),
                        Align2::CENTER_CENTER,
                        changed.to_string(),
                        small.clone(),
                        weak,
                    );
                }
            }
            Row::Pair { index, depth } => {
                let pair = &self.comparison.pairs[*index];
                let (code, code_color) = status_code(pair.status, pair.similarity, dark);
                let viewed = self.viewed.contains_key(index).then_some(icon::CHECK);
                let name_color = colors.name(pair.status, text_color);
                let file_name = |entry: &anydiff_core::Entry| {
                    entry
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&entry.path)
                        .to_string()
                };
                if let Some(entry) = &pair.left {
                    let color = if pair.status == Status::OnlyLeft {
                        colors.deleted
                    } else {
                        name_color
                    };
                    let end = cell(
                        left,
                        *depth,
                        viewed,
                        icon::FILE_TEXT,
                        &file_name(entry),
                        color,
                    );
                    if let Some(right_entry) = &pair.right
                        && right_entry.path != entry.path
                    {
                        let folder = entry.path.rsplit_once('/').map_or("", |(dir, _)| dir);
                        if !folder.is_empty() {
                            painter.with_clip_rect(left).text(
                                pos2(end + 8.0, left.center().y),
                                Align2::LEFT_CENTER,
                                folder,
                                small.clone(),
                                weak,
                            );
                        }
                    }
                }
                let end = pos2(right.right() - 8.0, right.center().y);
                let counts = self.paint_line_counts(ui, &painter, *index, end);
                if let Some(entry) = &pair.right {
                    let color = if pair.status == Status::OnlyRight {
                        colors.added
                    } else {
                        name_color
                    };
                    cell(
                        right.with_max_x(counts),
                        *depth,
                        viewed,
                        icon::FILE_TEXT,
                        &file_name(entry),
                        color,
                    );
                }
                let badge =
                    egui::Rect::from_center_size(middle.center(), vec2(44.0, rect.height() - 8.0));
                painter.rect_filled(badge, 4.0, code_color.gamma_multiply(0.18));
                painter.text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    code,
                    small.clone(),
                    code_color,
                );
            }
            Row::EqualFolder { index, depth } => {
                let folder = &self.comparison.equal_folders[*index];
                let name = if folder.path.is_empty() {
                    "."
                } else {
                    folder.path.rsplit('/').next().unwrap_or(&folder.path)
                };
                let marker = Some(icon::CARET_RIGHT);
                let end_left = cell(left, *depth, marker, icon::FOLDER_SIMPLE, name, weak);
                let end_right = cell(right, *depth, marker, icon::FOLDER_SIMPLE, name, weak);
                let note = format!("{} equal files", folder.files);
                for (column, end) in [(left, end_left), (right, end_right)] {
                    painter.with_clip_rect(column).text(
                        pos2(end + 8.0, column.center().y),
                        Align2::LEFT_CENTER,
                        &note,
                        small.clone(),
                        weak,
                    );
                }
                painter.text(
                    middle.center(),
                    Align2::CENTER_CENTER,
                    "=",
                    small.clone(),
                    weak,
                );
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        let width = ui.available_width();
        let mut rows = Rows::new(ui, "anydiff folder toolbar", |ui| {
            if self.tools.history.is_some() {
                self.tool_request = self.tool_request.or(self.tools.history_button(ui));
                ui.separator();
            }
            self.search_request |= ui
                .button(icon::MAGNIFYING_GLASS)
                .on_hover_text(Command::FindInFiles.hint("Find in files"))
                .clicked();
            self.name_filter_field(ui, (width * 0.15).clamp(100.0, 220.0));
        });
        rows.group(ui, false, |ui| {
            self.tool_request = self.tool_request.or(self.tools.swap_button(ui));
        });
        self.status_chips(ui, &mut rows);
        rows.group(ui, true, |ui| self.list_buttons(ui));
        rows.group(ui, true, |ui| {
            if let Some(viewed) = self.viewed_text() {
                ui.weak(viewed);
            }
        });
        rows.group(ui, true, |ui| {
            if self.conflicts > 0 {
                let count = count_text(self.conflicts, "conflict", "conflicts");
                let text = egui::RichText::new(format!("{}  {count}", icon::GIT_MERGE));
                let button = ui.button(text.color(ui.visuals().warn_fg_color));
                let button = button.on_hover_text("Show merge conflicts");
                self.conflicts_request |= button.clicked();
            }
        });
        rows.group(ui, true, |ui| {
            if self.comparison.similarity_skipped {
                ui.weak("Too many files: modified moves not detected");
            }
        });
        rows.group(ui, true, |ui| {
            if self.comparison.missing_content {
                ui.weak("Partial clone: some modified moves may not be detected");
            }
        });
        rows.group(ui, true, |ui| self.rules_label(ui));
        rows.finish(ui);
    }

    /// The buttons that show or hide the files of a status.
    fn status_chips(&mut self, ui: &mut Ui, rows: &mut Rows) {
        let colors = StatusColors::new(ui.visuals().dark_mode);
        let c = &self.comparison;
        let counts = [
            c.count(Status::Modified),
            c.count(Status::Moved) + c.count(Status::MovedModified),
            c.count(Status::OnlyLeft),
            c.count(Status::OnlyRight),
            c.count(Status::Equal),
        ];
        let mut filters = self.filters;
        let chips = [
            (
                &mut filters.modified,
                "Modified",
                counts[0],
                colors.modified,
            ),
            (&mut filters.moved, "Moved", counts[1], colors.moved),
            (
                &mut filters.only_left,
                "Only left",
                counts[2],
                colors.deleted,
            ),
            (
                &mut filters.only_right,
                "Only right",
                counts[3],
                colors.added,
            ),
            (
                &mut filters.equal,
                "Equal",
                counts[4],
                ui.visuals().weak_text_color(),
            ),
        ];
        for (i, (value, name, count, color)) in chips.into_iter().enumerate() {
            rows.group(ui, i == 0, |ui| {
                let text = egui::RichText::new(format!(
                    "{}  {name}  {count}",
                    egui_phosphor::regular::CIRCLE
                ));
                let response = ui.selectable_label(
                    *value,
                    text.color(if *value {
                        color
                    } else {
                        ui.visuals().weak_text_color()
                    }),
                );
                if response
                    .on_hover_text(format!("Show or hide: {name}"))
                    .clicked()
                {
                    *value = !*value;
                }
            });
        }
        if filters != self.filters {
            self.set_filters(filters);
        }
    }

    /// The buttons that compare again, and that expand or collapse every folder.
    fn list_buttons(&mut self, ui: &mut Ui) {
        if ui
            .button(egui_phosphor::regular::ARROW_CLOCKWISE)
            .on_hover_text(Command::Refresh.hint("Refresh"))
            .clicked()
        {
            self.refresh_request = true;
        }
        if ui
            .button(egui_phosphor::regular::ARROWS_OUT_LINE_VERTICAL)
            .on_hover_text("Expand all folders")
            .clicked()
        {
            self.collapsed.clear();
            self.rebuild_rows();
        }
        if ui
            .button(egui_phosphor::regular::ROWS)
            .on_hover_text("Collapse all folders")
            .clicked()
        {
            let mut folders = Vec::new();
            collect_folders(&self.root, "", &mut folders);
            self.collapsed = folders.into_iter().collect();
            self.rebuild_rows();
        }
    }

    /// The count of the rules of the command line.
    fn rules_label(&self, ui: &mut Ui) {
        if !self.rules.is_empty() {
            let count = self.rules.len();
            let unused = &self.comparison.unused_rules;
            let mut tip = format!("Command-line rules:\n{}", self.rules.join("\n"));
            if !unused.is_empty() {
                tip.push_str(&format!("\n\nUnused rules:\n{}", unused.join("\n")));
            }
            let text = format!(
                "{}  {count} {}",
                egui_phosphor::regular::FUNNEL,
                if count == 1 { "rule" } else { "rules" }
            );
            let label = if unused.is_empty() {
                egui::RichText::new(text).weak()
            } else {
                egui::RichText::new(text).color(ui.visuals().warn_fg_color)
            };
            ui.label(label).on_hover_text(tip);
        }
    }

    /// The field of the name filter, with a button that clears it, laid out from the right.
    fn name_filter_field(&mut self, ui: &mut Ui, width: f32) {
        let mut text = self.name_text.clone();
        if !text.is_empty()
            && ui
                .add(egui::Button::new(egui_phosphor::regular::X).frame(false))
                .on_hover_text("Clear the filter")
                .clicked()
        {
            text.clear();
        }
        let edit = ui
            .add(
                egui::TextEdit::singleline(&mut text)
                    .id_salt("anydiff name filter")
                    .hint_text(format!(
                        "{}  Filter: name or *.rs",
                        egui_phosphor::regular::FUNNEL
                    ))
                    .desired_width(width),
            )
            .on_hover_text(
                Command::FilterFiles.hint(
                    "Filter by path text or pattern (* and ?). Separate patterns with spaces.",
                ),
            );
        if std::mem::take(&mut self.focus_filter) {
            edit.request_focus();
        }
        // Esc takes the focus from the field, and clears it. The key is taken,
        // so that it does not also close the file beside the panel of files.
        if edit.lost_focus() {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                text.clear();
            }
            // Enter only leaves the field: it does not also open the selected file.
            ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
        }
        if text != self.name_text {
            self.set_name_filter(&text);
        }
    }

    /// The tree in one column, for the panel of files beside a file comparison.
    /// A click on a file asks to open it, and its menu offers the actions of the folder view.
    pub fn show_compact(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let width = ui.available_width() - 8.0;
                self.name_filter_field(ui, width.max(40.0));
            });
        });
        ui.add_space(4.0);
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
        let dark = ui.visuals().dark_mode;
        let (mut toggle, mut select, mut open, mut expand, mut action) =
            (None, None, None, None, None);
        let mut viewed = None;
        let mut scroll = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("anydiff file panel");
        if let Some(offset) = self.offset_to_selected(self.panel_view, row_height, true) {
            scroll = scroll.vertical_scroll_offset(offset);
        }
        // `show_rows` places the rows with the spacing of the ui it is given.
        ui.spacing_mut().item_spacing.y = 0.0;
        let output = scroll.show_rows(ui, row_height, self.rows.len(), |ui, range| {
            for row_index in range {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                let row = &self.rows[row_index];
                let label = self.row_label(row);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::TreeItem,
                        true,
                        self.selected == Some(row_index),
                        &label,
                    )
                });
                self.paint_compact_row(ui, rect, row, row_index, &response, dark);
                response.context_menu(|ui| {
                    if let Some(chosen) = self.row_menu(ui, row, &mut viewed) {
                        action = Some(chosen);
                        ui.close();
                    }
                });
                if response.clicked() {
                    match row {
                        Row::Folder { path, .. } => toggle = Some(path.clone()),
                        Row::EqualFolder { index, .. } => expand = Some(*index),
                        Row::Pair { index, .. } => {
                            select = Some(row_index);
                            open = Some((*index, false));
                        }
                    }
                }
                if response.double_clicked()
                    && let Row::Pair { index, .. } = row
                {
                    open = Some((*index, true));
                }
                if let Row::Pair { index, .. } = row {
                    let pair = &self.comparison.pairs[*index];
                    response.on_hover_text(match (&pair.left, &pair.right) {
                        (Some(left), Some(right)) if left.path != right.path => format!(
                            "{}  {}  {}",
                            left.path,
                            egui_phosphor::regular::ARROW_RIGHT,
                            right.path
                        ),
                        _ => pair.path().to_string(),
                    });
                }
            }
        });
        self.panel_view = (output.state.clamped_offset().y, output.inner_rect.height());
        if let Some(row) = select {
            self.selected = Some(row);
        }
        if let Some(path) = toggle {
            let collapsed = self.collapsed.contains(&path);
            self.set_collapsed(&path, !collapsed);
        }
        if open.is_some() {
            self.open_request = open;
        }
        if expand.is_some() {
            self.expand_request = expand;
        }
        if action.is_some() {
            self.action_request = action;
        }
        if let Some((pairs, viewed)) = viewed {
            for index in pairs {
                self.set_viewed(index, viewed);
            }
        }
    }

    /// Draws a row of the panel of files: the name, indented by depth, and the status at the right.
    fn paint_compact_row(
        &self,
        ui: &Ui,
        rect: egui::Rect,
        row: &Row,
        row_index: usize,
        response: &egui::Response,
        dark: bool,
    ) {
        use egui_phosphor::regular as icon;
        let visuals = ui.visuals();
        let painter = ui.painter_at(rect);
        if self.selected == Some(row_index) {
            painter.rect_filled(rect, 0.0, visuals.selection.bg_fill);
        } else if response.hovered() {
            painter.rect_filled(rect, 0.0, visuals.widgets.hovered.weak_bg_fill);
        }
        let font = egui::TextStyle::Body.resolve(ui.style());
        let small = egui::TextStyle::Small.resolve(ui.style());
        let weak = visuals.weak_text_color();
        let colors = StatusColors::new(dark);
        let y = rect.center().y;
        let (depth, marker, glyph, name, color, code) = match row {
            Row::Folder { path, depth, .. } => {
                let open = !self.collapsed.contains(path);
                let name = path.rsplit('/').next().unwrap_or(path).to_string();
                let (marker, glyph) = if open {
                    (icon::CARET_DOWN, icon::FOLDER_OPEN)
                } else {
                    (icon::CARET_RIGHT, icon::FOLDER_SIMPLE)
                };
                (
                    *depth,
                    Some(marker),
                    glyph,
                    name,
                    visuals.text_color(),
                    None,
                )
            }
            Row::Pair { index, depth } => {
                let pair = &self.comparison.pairs[*index];
                let entry = pair.right.as_ref().or(pair.left.as_ref());
                let path = entry.map_or("", |e| e.path.as_str());
                let name = path.rsplit('/').next().unwrap_or(path).to_string();
                let color = match pair.status {
                    Status::OnlyLeft => colors.deleted,
                    Status::OnlyRight => colors.added,
                    status => colors.name(status, visuals.text_color()),
                };
                let code = status_code(pair.status, pair.similarity, dark);
                let viewed = self.viewed.contains_key(index).then_some(icon::CHECK);
                (*depth, viewed, icon::FILE_TEXT, name, color, Some(code))
            }
            Row::EqualFolder { index, depth } => {
                let folder = &self.comparison.equal_folders[*index];
                let name = if folder.path.is_empty() {
                    ".".to_string()
                } else {
                    folder
                        .path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&folder.path)
                        .to_string()
                };
                let code = ("=".to_string(), weak);
                (
                    *depth,
                    Some(icon::CARET_RIGHT),
                    icon::FOLDER_SIMPLE,
                    name,
                    weak,
                    Some(code),
                )
            }
        };
        let badge_width = if code.is_some() { 40.0 } else { 0.0 };
        let mut name_end = rect.right() - badge_width;
        if let Row::Pair { index, .. } = row {
            name_end = self.paint_line_counts(ui, &painter, *index, pos2(name_end - 4.0, y));
        }
        let text_clip = egui::Rect::from_min_max(rect.min, pos2(name_end, rect.bottom()));
        let clip = painter.with_clip_rect(text_clip);
        let mut x = rect.left() + 4.0 + 14.0 * depth as f32;
        if let Some(marker) = marker {
            clip.text(pos2(x, y), Align2::LEFT_CENTER, marker, small.clone(), weak);
        }
        x += 14.0;
        clip.text(pos2(x, y), Align2::LEFT_CENTER, glyph, font.clone(), color);
        x += 20.0;
        clip.text(pos2(x, y), Align2::LEFT_CENTER, name, font, color);
        if let Some((code, code_color)) = code {
            let badge = egui::Rect::from_center_size(
                pos2(rect.right() - badge_width / 2.0 - 2.0, y),
                vec2(badge_width - 6.0, rect.height() - 6.0),
            );
            painter.rect_filled(badge, 4.0, code_color.gamma_multiply(0.18));
            painter.text(
                badge.center(),
                Align2::CENTER_CENTER,
                code,
                small,
                code_color,
            );
        }
    }

    fn handle_keys(&mut self, ui: &Ui) {
        // The keys belong to the question or the dialog above the folders.
        if crate::app::dialog_is_open(ui.ctx()) {
            return;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
            self.focus_filter = true;
        }
        if ui.input(|i| i.key_pressed(Key::F5)) {
            self.refresh_request = true;
        }
        // The keys belong to a text field that has the focus, such as the filter.
        if self.rows.is_empty() || ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let last = self.rows.len() - 1;
        let (down, up, enter, left, right) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
            )
        });
        self.scroll_to_selected |= up || down;
        if down {
            self.selected = Some(self.selected.map_or(0, |s| (s + 1).min(last)));
        }
        if up {
            self.selected = Some(self.selected.map_or(0, |s| s.saturating_sub(1)));
        }
        let Some(selected) = self.selected else {
            return;
        };
        match &self.rows[selected] {
            Row::Pair { index, .. } if enter => self.open_request = Some((*index, true)),
            Row::EqualFolder { index, .. } if right || enter => self.expand_request = Some(*index),
            Row::Folder { path, .. } if left || right || enter => {
                let path = path.clone();
                let collapse = if enter {
                    !self.collapsed.contains(&path)
                } else {
                    left
                };
                self.set_collapsed(&path, collapse);
            }
            _ => {}
        }
    }
}

/// Where a list of `count` rows scrolls to show a row. None if the row is in full view. `view` is
/// the offset and the height of the list. The row goes to the middle if `centered`, and to the
/// nearest end of the view if not.
pub(crate) fn offset_to_row(
    view: (f32, f32),
    row: usize,
    count: usize,
    row_height: f32,
    centered: bool,
) -> Option<f32> {
    let (offset, height) = view;
    let top = row as f32 * row_height;
    if top >= offset && top + row_height <= offset + height {
        return None;
    }
    let target = if centered {
        top - (height - row_height) / 2.0
    } else if top < offset {
        top
    } else {
        top + row_height - height
    };
    // An offset past the ends of the list springs back.
    let end = (count as f32 * row_height - height).max(0.0);
    Some(target.clamp(0.0, end))
}

fn pair_paths(pair: &Pair) -> [Option<&str>; 2] {
    [&pair.left, &pair.right].map(|entry| entry.as_ref().map(|entry| entry.path.as_str()))
}

/// Moves a file or an equal folder out of the name `name`, if one is there. A folder can have the
/// name of a file of the other side, and with maps two files can have the same path. The one that
/// moves gets a name with a NUL at the end, which no file has, so it stays next to the other.
fn free_name(nodes: &mut BTreeMap<String, Node>, name: &str) {
    if matches!(nodes.get(name), None | Some(Node::Folder(_))) {
        return;
    }
    let mut other = format!("{name}\0");
    while nodes.contains_key(&other) {
        other.push('\0');
    }
    if let Some(node) = nodes.remove(name) {
        nodes.insert(other, node);
    }
}

fn insert(root: &mut BTreeMap<String, Node>, path: &str, leaf: Node) {
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let Some(name) = parts.pop() else {
        root.insert(String::new(), leaf);
        return;
    };
    let mut nodes = root;
    for part in parts {
        free_name(nodes, part);
        let node = nodes
            .entry(part.to_string())
            .or_insert_with(|| Node::Folder(BTreeMap::new()));
        let Node::Folder(children) = node else {
            unreachable!("the name is free or has a folder");
        };
        nodes = children;
    }
    // A folder keeps its name, and a file with the same name goes next to it.
    free_name(nodes, name);
    let mut name = name.to_string();
    while nodes.contains_key(&name) {
        name.push('\0');
    }
    nodes.insert(name, leaf);
}

/// Removes the node at `path`, and the folders that it leaves empty.
fn remove(root: &mut BTreeMap<String, Node>, path: &str) {
    fn go(nodes: &mut BTreeMap<String, Node>, parts: &[&str]) {
        match parts {
            [] => {}
            [name] => {
                nodes.remove(*name);
            }
            [name, rest @ ..] => {
                if let Some(Node::Folder(children)) = nodes.get_mut(*name) {
                    go(children, rest);
                    if children.is_empty() {
                        nodes.remove(*name);
                    }
                }
            }
        }
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        root.remove("");
    } else {
        go(root, &parts);
    }
}

fn collect_folders(nodes: &BTreeMap<String, Node>, prefix: &str, out: &mut Vec<String>) {
    for (name, node) in nodes {
        if let Node::Folder(children) = node {
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            collect_folders(children, &path, out);
            out.push(path);
        }
    }
}

/// Width of the status column between the two sides.
const STATUS_WIDTH: f32 = 56.0;

/// Splits a row into the left column, the status column and the right column.
fn columns(rect: egui::Rect) -> (egui::Rect, egui::Rect, egui::Rect) {
    let side = ((rect.width() - STATUS_WIDTH) / 2.0).max(0.0);
    let left = egui::Rect::from_min_size(rect.min, vec2(side, rect.height()));
    let middle = egui::Rect::from_min_size(left.right_top(), vec2(STATUS_WIDTH, rect.height()));
    let right = egui::Rect::from_min_max(middle.right_top(), rect.max);
    (left, middle, right)
}

/// Colors of file names and status badges.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StatusColors {
    pub modified: Color32,
    moved: Color32,
    pub added: Color32,
    pub deleted: Color32,
}

impl StatusColors {
    pub fn new(dark: bool) -> Self {
        if dark {
            StatusColors {
                modified: Color32::from_rgb(0x6c, 0x9e, 0xe0),
                moved: Color32::from_rgb(0x5c, 0xb8, 0xc8),
                added: Color32::from_rgb(0x6a, 0xc0, 0x6a),
                deleted: Color32::from_rgb(0xd0, 0x70, 0x70),
            }
        } else {
            StatusColors {
                modified: Color32::from_rgb(0x1f, 0x5f, 0xc0),
                moved: Color32::from_rgb(0x10, 0x7a, 0x8c),
                added: Color32::from_rgb(0x2a, 0x80, 0x2a),
                deleted: Color32::from_rgb(0xb0, 0x30, 0x30),
            }
        }
    }

    fn name(&self, status: Status, normal: Color32) -> Color32 {
        match status {
            Status::Equal => normal,
            Status::Modified => self.modified,
            Status::Moved | Status::MovedModified => self.moved,
            Status::OnlyLeft => self.deleted,
            Status::OnlyRight => self.added,
        }
    }
}

/// The status letters of the printed folder comparison and a color for them.
pub fn status_code(status: Status, similarity: Option<u8>, dark: bool) -> (String, Color32) {
    let colors = StatusColors::new(dark);
    match status {
        Status::Equal => ("=".to_string(), Color32::GRAY),
        Status::Modified => ("M".to_string(), colors.modified),
        Status::Moved => ("R100".to_string(), colors.moved),
        Status::MovedModified => (format!("R{:03}", similarity.unwrap_or(0)), colors.moved),
        Status::OnlyLeft => ("D".to_string(), colors.deleted),
        Status::OnlyRight => ("A".to_string(), colors.added),
    }
}

#[cfg(test)]
mod tests {
    use anydiff_core::{Entry, EqualFolder, NodeKind, Pair};

    use super::*;

    fn pair(status: Status, left: Option<&str>, right: Option<&str>) -> Pair {
        let entry = |p: &str| Entry {
            path: p.to_string(),
            kind: NodeKind::File,
            id: None,
            executable: false,
        };
        Pair {
            left: left.map(entry),
            right: right.map(entry),
            status,
            similarity: None,
            paired_by: None,
        }
    }

    fn view() -> FolderView {
        let comparison = Comparison {
            pairs: vec![
                pair(Status::OnlyRight, None, Some("README.md")),
                pair(Status::Modified, Some("src/a.rs"), Some("src/a.rs")),
                pair(Status::Equal, Some("src/b.rs"), Some("src/b.rs")),
                pair(Status::Moved, Some("old/c.rs"), Some("src/deep/c.rs")),
                pair(Status::OnlyLeft, Some("tests/t.rs"), None),
            ],
            equal_folders: vec![EqualFolder {
                path: "docs".to_string(),
                files: 3,
            }],
            similarity_skipped: false,
            missing_content: false,
            unused_rules: Vec::new(),
        };
        FolderView::new("a".to_string(), "b".to_string(), comparison)
    }

    #[test]
    fn a_file_and_a_folder_with_the_same_name_have_a_row_each() {
        let comparison = Comparison {
            pairs: vec![
                pair(Status::OnlyLeft, Some("config"), None),
                pair(Status::OnlyRight, None, Some("config/one.txt")),
                // With a map, two left files can pair at the same path.
                pair(Status::Modified, Some("P/x.txt"), Some("S/x.txt")),
                pair(Status::OnlyLeft, Some("S/x.txt"), None),
            ],
            equal_folders: Vec::new(),
            similarity_skipped: false,
            missing_content: false,
            unused_rules: Vec::new(),
        };
        let mut other = comparison.clone();
        other.pairs.reverse();
        for comparison in [comparison, other] {
            let view = FolderView::new("a".to_string(), "b".to_string(), comparison);
            assert_eq!(
                view.visible_paths(),
                [
                    "S/",
                    "S/x.txt",
                    "S/x.txt",
                    "config/",
                    "config/one.txt",
                    "config"
                ]
            );
            assert_eq!(view.pair_order().len(), 4);
        }
    }

    #[test]
    fn name_filter_keeps_matching_files_and_their_folders() {
        let mut view = view();
        view.set_name_filter("a.RS");
        assert_eq!(view.visible_paths(), ["src/", "src/a.rs"]);
        view.set_name_filter("*.md tests/");
        assert_eq!(view.visible_paths(), ["tests/", "tests/t.rs", "README.md"]);
        // A moved file matches also by its old path.
        view.set_name_filter("old/");
        assert_eq!(view.visible_paths(), ["src/", "src/deep/", "src/deep/c.rs"]);
        view.set_name_filter("src/*/c.?s");
        assert_eq!(view.visible_paths(), ["src/", "src/deep/", "src/deep/c.rs"]);
        view.set_name_filter("nothing");
        assert!(view.visible_paths().is_empty());
        view.set_name_filter("  ");
        assert_eq!(view.visible_paths().len(), 7);
    }

    #[test]
    fn rows_hide_equal_files_by_default() {
        assert_eq!(
            view().visible_paths(),
            [
                "src/",
                "src/deep/",
                "src/deep/c.rs",
                "src/a.rs",
                "tests/",
                "tests/t.rs",
                "README.md"
            ]
        );
    }

    #[test]
    fn equal_filter_shows_equal_files_and_folders() {
        let mut view = view();
        view.set_filters(Filters {
            equal: true,
            ..Filters::default()
        });
        assert_eq!(
            view.visible_paths(),
            [
                "docs/",
                "src/",
                "src/deep/",
                "src/deep/c.rs",
                "src/a.rs",
                "src/b.rs",
                "tests/",
                "tests/t.rs",
                "README.md"
            ]
        );
    }

    #[test]
    fn folders_without_visible_files_are_hidden() {
        let mut view = view();
        view.set_filters(Filters {
            modified: true,
            moved: false,
            only_left: false,
            only_right: false,
            equal: false,
        });
        assert_eq!(view.visible_paths(), ["src/", "src/a.rs"]);
    }

    #[test]
    fn collapsed_folders_hide_children() {
        let mut view = view();
        view.set_collapsed("src", true);
        assert_eq!(
            view.visible_paths(),
            ["src/", "tests/", "tests/t.rs", "README.md"]
        );
    }

    #[test]
    fn expanding_an_equal_folder_lists_its_files() {
        let mut view = view();
        view.set_filters(Filters {
            equal: true,
            ..Filters::default()
        });
        let equal_before = view.comparison.count(Status::Equal);
        let entry = |p: &str| Entry {
            path: p.to_string(),
            kind: NodeKind::File,
            id: None,
            executable: false,
        };
        view.expand_equal_folder(
            0,
            vec![
                entry("docs/a.md"),
                entry("docs/b.md"),
                entry("docs/img/c.png"),
            ],
        );
        assert_eq!(
            &view.visible_paths()[..5],
            [
                "docs/",
                "docs/img/",
                "docs/img/c.png",
                "docs/a.md",
                "docs/b.md"
            ]
        );
        assert!(matches!(view.rows[0], Row::Folder { .. }));
        assert_eq!(view.comparison.count(Status::Equal), equal_before);
        // Expanded again: nothing changes.
        view.expand_equal_folder(0, vec![entry("docs/a.md")]);
        assert_eq!(view.comparison.count(Status::Equal), equal_before);
    }

    #[test]
    fn expanding_the_root_equal_folder() {
        let comparison = Comparison {
            pairs: Vec::new(),
            equal_folders: vec![EqualFolder {
                path: String::new(),
                files: 2,
            }],
            similarity_skipped: false,
            missing_content: false,
            unused_rules: Vec::new(),
        };
        let mut view = FolderView::new("a".to_string(), "b".to_string(), comparison);
        view.set_filters(Filters {
            equal: true,
            ..Filters::default()
        });
        assert_eq!(view.visible_paths(), ["/"]);
        let entry = |p: &str| Entry {
            path: p.to_string(),
            kind: NodeKind::File,
            id: None,
            executable: false,
        };
        view.expand_equal_folder(0, vec![entry("x.txt"), entry("y/z.txt")]);
        assert_eq!(view.visible_paths(), ["y/", "y/z.txt", "x.txt"]);
    }

    #[test]
    fn changed_counts() {
        let view = view();
        assert_eq!(
            view.rows[0],
            Row::Folder {
                path: "src".to_string(),
                depth: 0,
                changed: 2
            }
        );
    }
}
