use std::collections::{BTreeMap, HashSet};

use anydiff_core::{Comparison, Status};
use egui::{Color32, Key, RichText, Ui};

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

pub struct FolderView {
    pub left_label: String,
    pub right_label: String,
    pub comparison: Comparison,
    root: BTreeMap<String, Node>,
    pub filters: Filters,
    collapsed: HashSet<String>,
    rows: Vec<Row>,
    selected: Option<usize>,
    /// A pair the user asked to open. The app takes it.
    pub open_request: Option<usize>,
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
            left_label,
            right_label,
            comparison,
            root,
            filters: Filters::default(),
            collapsed: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            open_request: None,
        };
        view.rebuild_rows();
        view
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

    pub fn set_collapsed(&mut self, folder: &str, collapsed: bool) {
        if collapsed {
            self.collapsed.insert(folder.to_string());
        } else {
            self.collapsed.remove(folder);
        }
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        let mut rows = Vec::new();
        self.push_rows(&self.root, "", 0, &mut rows);
        self.rows = rows;
        if self.selected.is_some_and(|s| s >= self.rows.len()) {
            self.selected = None;
        }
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
                    if self.filters.shows(self.comparison.pairs[*index].status) {
                        rows.push(Row::Pair {
                            index: *index,
                            depth,
                        });
                    }
                }
                Node::EqualFolder(index) => {
                    if self.filters.equal {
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
                        self.filters.shows(status)
                    } else {
                        status != Status::Equal
                    };
                    usize::from(counted)
                }
                Node::EqualFolder(_) => usize::from(visible_only && self.filters.equal),
            })
            .sum()
    }

    pub fn show(&mut self, ui: &mut Ui) {
        self.toolbar(ui);
        ui.separator();
        self.handle_keys(ui);

        let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
        let mut toggle = None;
        let mut select = None;
        let mut open = None;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            row_height,
            self.rows.len(),
            |ui, range| {
                for row_index in range {
                    let row = &self.rows[row_index];
                    let selected = self.selected == Some(row_index);
                    let response = ui
                        .horizontal(|ui| {
                            ui.set_min_height(row_height);
                            self.row_ui(ui, row, selected)
                        })
                        .inner;
                    if response.clicked() {
                        select = Some(row_index);
                        if let Row::Folder { path, .. } = row {
                            toggle = Some(path.clone());
                        }
                    }
                    if response.double_clicked()
                        && let Row::Pair { index, .. } = row
                    {
                        open = Some(*index);
                    }
                }
            },
        );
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
    }

    fn row_ui(&self, ui: &mut Ui, row: &Row, selected: bool) -> egui::Response {
        let indent = |depth: usize| 18.0 * depth as f32;
        match row {
            Row::Folder {
                path,
                depth,
                changed,
            } => {
                ui.add_space(indent(*depth));
                let marker = if self.collapsed.contains(path) {
                    "+"
                } else {
                    "-"
                };
                let name = path.rsplit('/').next().unwrap_or(path);
                let mut text = format!("{marker} {name}/");
                if *changed > 0 {
                    text.push_str(&format!("   {changed} changed"));
                }
                ui.selectable_label(selected, RichText::new(text).monospace())
            }
            Row::Pair { index, depth } => {
                ui.add_space(indent(*depth) + 14.0);
                let pair = &self.comparison.pairs[*index];
                let (code, color) =
                    status_code(pair.status, pair.similarity, ui.visuals().dark_mode);
                ui.label(RichText::new(format!("{code:<5}")).monospace().color(color));
                let name = pair.path().rsplit('/').next().unwrap_or(pair.path());
                let mut text = name.to_string();
                if let (Some(left), Some(right)) = (&pair.left, &pair.right)
                    && left.path != right.path
                {
                    text.push_str(&format!("   from {}", left.path));
                }
                ui.selectable_label(selected, RichText::new(text).monospace())
            }
            Row::EqualFolder { index, depth } => {
                ui.add_space(indent(*depth));
                let folder = &self.comparison.equal_folders[*index];
                let name = if folder.path.is_empty() {
                    "."
                } else {
                    folder.path.rsplit('/').next().unwrap_or(&folder.path)
                };
                let text = format!("= {name}/   {} equal files", folder.files);
                ui.selectable_label(selected, RichText::new(text).monospace().weak())
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.strong(&self.left_label);
            ui.label("vs");
            ui.strong(&self.right_label);
        });
        ui.horizontal(|ui| {
            let c = &self.comparison;
            let counts = [
                c.count(Status::Modified),
                c.count(Status::Moved) + c.count(Status::MovedModified),
                c.count(Status::OnlyLeft),
                c.count(Status::OnlyRight),
                c.count(Status::Equal),
            ];
            let similarity_skipped = c.similarity_skipped;
            let mut filters = self.filters;
            ui.checkbox(&mut filters.modified, format!("Modified ({})", counts[0]));
            ui.checkbox(&mut filters.moved, format!("Moved ({})", counts[1]));
            ui.checkbox(&mut filters.only_left, format!("Only left ({})", counts[2]));
            ui.checkbox(
                &mut filters.only_right,
                format!("Only right ({})", counts[3]),
            );
            ui.checkbox(&mut filters.equal, format!("Equal ({})", counts[4]));
            if filters != self.filters {
                self.set_filters(filters);
            }
            ui.separator();
            if ui.button("Expand all").clicked() {
                self.collapsed.clear();
                self.rebuild_rows();
            }
            if ui.button("Collapse all").clicked() {
                let mut folders = Vec::new();
                collect_folders(&self.root, "", &mut folders);
                self.collapsed = folders.into_iter().collect();
                self.rebuild_rows();
            }
            if similarity_skipped {
                ui.separator();
                ui.weak("Too many files to search for moved files with changes");
            }
        });
    }

    fn handle_keys(&mut self, ui: &Ui) {
        if self.rows.is_empty() {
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
            Row::Pair { index, .. } if enter => self.open_request = Some(*index),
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

fn insert(root: &mut BTreeMap<String, Node>, path: &str, leaf: Node) {
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let Some(name) = parts.pop() else {
        root.insert(String::new(), leaf);
        return;
    };
    let mut nodes = root;
    for part in parts {
        let node = nodes
            .entry(part.to_string())
            .or_insert_with(|| Node::Folder(BTreeMap::new()));
        if !matches!(node, Node::Folder(_)) {
            *node = Node::Folder(BTreeMap::new());
        }
        let Node::Folder(children) = node else {
            unreachable!("set to a folder above");
        };
        nodes = children;
    }
    nodes.insert(name.to_string(), leaf);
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

/// The status letters of the printed folder comparison and a color for them.
pub fn status_code(status: Status, similarity: Option<u8>, dark: bool) -> (String, Color32) {
    let (green, red, yellow, cyan) = if dark {
        (
            Color32::from_rgb(0x6a, 0xc0, 0x6a),
            Color32::from_rgb(0xe0, 0x6c, 0x6c),
            Color32::from_rgb(0xd0, 0xb0, 0x50),
            Color32::from_rgb(0x5c, 0xb0, 0xd0),
        )
    } else {
        (
            Color32::from_rgb(0x2a, 0x80, 0x2a),
            Color32::from_rgb(0xb0, 0x30, 0x30),
            Color32::from_rgb(0x90, 0x70, 0x00),
            Color32::from_rgb(0x20, 0x70, 0x90),
        )
    };
    match status {
        Status::Equal => ("=".to_string(), Color32::GRAY),
        Status::Modified => ("M".to_string(), yellow),
        Status::Moved => ("R100".to_string(), cyan),
        Status::MovedModified => (format!("R{:03}", similarity.unwrap_or(0)), cyan),
        Status::OnlyLeft => ("D".to_string(), red),
        Status::OnlyRight => ("A".to_string(), green),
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
        };
        Pair {
            left: left.map(entry),
            right: right.map(entry),
            status,
            similarity: None,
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
        };
        FolderView::new("a".to_string(), "b".to_string(), comparison)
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
