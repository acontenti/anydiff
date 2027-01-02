//! The screen that chooses what to compare, and the list of recent comparisons.

use std::path::{Path, PathBuf};

use anydiff_core::Locator;
use egui::{RichText, Ui};

use crate::point_picker::{PickerAction, PointPicker, RecentRepos};

/// Most comparisons kept in the recent list.
const RECENT_LIMIT: usize = 12;
/// Most repositories on the start screen.
const REPOSITORIES_SHOWN: usize = 5;

/// Space above the line at the bottom of the start screen.
const FOOTER_SPACE: f32 = 20.0;
/// The lists of the start screen are not lower than this.
const MIN_LISTS_HEIGHT: f32 = 96.0;

/// The fields of the start screen.
#[derive(Default)]
pub struct StartScreen {
    pub left: String,
    pub right: String,
    /// The base of a three-way merge.
    pub base: String,
    pub merge: bool,
    pub error: Option<String>,
    /// The chooser of a Git point, and the field it fills: 0 left, 1 base, 2 right.
    picker: Option<(usize, Box<PointPicker>)>,
    /// The link to the About window was clicked.
    pub about: bool,
    /// When the command started that gave the left side.
    pub(crate) left_started: Option<std::time::SystemTime>,
}

impl StartScreen {
    /// A screen with the fields set from the sides of a comparison: two, or three for a merge.
    pub fn with_sides(sides: &[String]) -> StartScreen {
        let get = |i: usize| sides.get(i).cloned().unwrap_or_default();
        match sides.len() {
            3 => StartScreen {
                left: get(0),
                base: get(1),
                right: get(2),
                merge: true,
                ..StartScreen::default()
            },
            _ => StartScreen {
                left: get(0),
                right: get(1),
                ..StartScreen::default()
            },
        }
    }

    /// The sides to open: the two fields, or the left one alone if the right one is empty.
    fn given(&self) -> Option<Vec<String>> {
        let empty = |text: &String| text.trim().is_empty();
        match self.sides() {
            sides if !sides.iter().any(empty) => Some(sides),
            _ if !self.merge && !empty(&self.left) => Some(vec![self.left.clone()]),
            _ => None,
        }
    }

    /// The texts of the fields in the order of the command line: left and right,
    /// or left, base and right for a merge.
    pub fn sides(&self) -> Vec<String> {
        if self.merge {
            vec![self.left.clone(), self.base.clone(), self.right.clone()]
        } else {
            vec![self.left.clone(), self.right.clone()]
        }
    }

    /// Puts dropped paths in the fields: several paths fill the fields in order,
    /// one path goes to the first empty field, or to the right side if none is empty.
    pub fn drop_paths(&mut self, paths: &[PathBuf]) {
        let text = |p: &PathBuf| p.display().to_string();
        match paths {
            [] => {}
            [one] => {
                let field = if self.left.trim().is_empty() {
                    &mut self.left
                } else if self.merge && self.base.trim().is_empty() {
                    &mut self.base
                } else {
                    &mut self.right
                };
                *field = text(one);
            }
            [left, right] => {
                self.left = text(left);
                self.right = text(right);
                if self.merge {
                    self.base.clear();
                }
            }
            [left, base, right, ..] => {
                self.left = text(left);
                self.base = text(base);
                self.right = text(right);
                self.merge = true;
            }
        }
        self.error = None;
    }

    /// Draws the screen. Returns the sides to open, in the order of [`StartScreen::sides`].
    /// A merge of the recent list has the file of the result after them.
    pub fn show(&mut self, ui: &mut Ui, recents: &mut Recents) -> Option<Vec<String>> {
        use egui_phosphor::regular as icon;
        let mut open = None;
        let width = ui.available_width().min(720.0);
        let margin = (ui.available_width() - width) / 2.0;
        let height = ui.available_height();
        // The lists scroll alone. The whole page scrolls only in a window too low for the fields.
        egui::ScrollArea::vertical().show(ui, |ui| {
            let top = ui.cursor().top();
            ui.add_space(48.0);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        if let Some(logo) = crate::window::logo(ui.ctx()) {
                            ui.add(
                                egui::Image::new(&logo).fit_to_exact_size(egui::vec2(32.0, 32.0)),
                            );
                        }
                        ui.label(RichText::new("anydiff").size(24.0).strong());
                    });
                    ui.add_space(20.0);
                    ui.heading(RichText::new("Compare files and folders").strong());
                    ui.weak(
                        "Enter a path, or PATH@REV for a Git revision (src/main.rs@HEAD~1, docs@index). Leave the right side empty to see uncommitted changes. You can also drop files here.",
                    );
                    ui.add_space(16.0);
                    let mut submit = false;
                    let mut pick = None;
                    egui::Grid::new("anydiff start fields")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .min_col_width(48.0)
                        .show(ui, |ui| {
                            let fields = [
                                ("Left", 0, &mut self.left),
                                ("Base", 1, &mut self.base),
                                ("Right", 2, &mut self.right),
                            ];
                            for (label, index, text) in fields {
                                if index == 1 && !self.merge {
                                    continue;
                                }
                                let (enter, picked) = field(ui, label, text);
                                submit |= enter;
                                if picked {
                                    pick = Some(index);
                                }
                                ui.end_row();
                            }
                        });
                    if let Some(index) = pick {
                        let name = ["left", "base", "right"][index];
                        let other = match index {
                            0 => &self.right,
                            _ => &self.left,
                        };
                        let picker = PointPicker::new(
                            format!("Git revision: {name} side"),
                            self.field(index),
                            other,
                            ui.ctx(),
                        );
                        self.picker = Some((index, Box::new(picker)));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.merge, "Three-way merge")
                            .on_hover_text(
                                "Merge the changes of Left and Right from a common Base",
                            );
                        if self.merge && self.error.is_none() {
                            ui.weak("The result is saved to the Base file.");
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let given = self.given();
                            let label = if self.merge { "Merge" } else { "Compare" };
                            let button = ui.add_enabled(
                                given.is_some(),
                                egui::Button::new(
                                    RichText::new(format!("{}  {label}", icon::ARROWS_LEFT_RIGHT))
                                        .strong(),
                                ),
                            );
                            if button.clicked() || submit {
                                open = given;
                            }
                            if let Some(error) = &self.error {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(error).color(ui.visuals().error_fg_color),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                    });
                    ui.add_space(20.0);
                    let footer = FOOTER_SPACE
                        + ui.spacing().interact_size.y
                        + 3.0 * ui.spacing().item_spacing.y;
                    let left = height - (ui.cursor().top() - top) - footer;
                    let left = left.max(MIN_LISTS_HEIGHT);
                    let lists = egui::ScrollArea::vertical()
                        .id_salt("anydiff recent")
                        .min_scrolled_height(left)
                        .max_height(left);
                    lists.show(ui, |ui| {
                        ui.set_width(width);
                        if !recents.list.is_empty() {
                            ui.strong("Recent");
                            ui.add_space(4.0);
                            let mut remove = None;
                            for (index, sides) in recents.list.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let removed = ui
                                        .add(egui::Button::new(icon::X).frame(false))
                                        .on_hover_text("Remove")
                                        .clicked();
                                    if removed {
                                        remove = Some(index);
                                    }
                                    let text = describe(sides);
                                    let hint = match sides.len() {
                                        3 => format!("{}\nClick to fill in the fields", sides.join("\n")),
                                        _ => sides.join("\n"),
                                    };
                                    let row = ui
                                        .add(egui::Button::new(text.clone()).frame(false).truncate())
                                        .on_hover_text(hint);
                                    if row.clicked() {
                                        *self = match sides.as_slice() {
                                            // The fields have no place for another output.
                                            [_, base, _, output] if output != base => {
                                                StartScreen::default()
                                            }
                                            [left, base, right, _] => StartScreen::with_sides(
                                                &[left, base, right].map(String::clone),
                                            ),
                                            _ => StartScreen::with_sides(sides),
                                        };
                                        // A merge without its output can be one that was saved to
                                        // another file than the base. The fields say where the
                                        // result goes, and the user starts it.
                                        if sides.len() != 3 {
                                            open = Some(sides.clone());
                                        }
                                    }
                                });
                            }
                            if let Some(index) = remove {
                                recents.remove(index);
                            }
                        }
                        let repos = &recents.repos.list;
                        if !repos.is_empty() {
                            ui.add_space(20.0);
                            ui.strong("Uncommitted changes");
                            ui.add_space(4.0);
                            for root in repos.iter().take(REPOSITORIES_SHOWN) {
                                let text = root.display().to_string();
                                let row = ui
                                    .add(
                                        egui::Button::new(format!("{}  {text}", icon::GIT_BRANCH))
                                            .frame(false)
                                            .truncate(),
                                    )
                                    .on_hover_text("Compare HEAD with the working tree");
                                if row.clicked() {
                                    open = Some(vec![text]);
                                }
                            }
                        }
                    });
                    ui.add_space(FOOTER_SPACE);
                    self.about |= crate::about::footer(ui);
                });
            });
        });
        if let Some((index, picker)) = &mut self.picker {
            let index = *index;
            match picker.show(ui.ctx(), &mut recents.repos) {
                PickerAction::None => {}
                PickerAction::Use(text) => {
                    *self.field_mut(index) = text;
                    self.picker = None;
                    self.error = None;
                }
                PickerAction::Cancel => self.picker = None,
            }
        }
        open
    }

    /// The text of a field: 0 left, 1 base, 2 right.
    fn field(&self, index: usize) -> &str {
        [&self.left, &self.base, &self.right][index]
    }

    fn field_mut(&mut self, index: usize) -> &mut String {
        match index {
            0 => &mut self.left,
            1 => &mut self.base,
            _ => &mut self.right,
        }
    }

    /// The chooser of a Git point, if it is open.
    pub fn picker(&mut self) -> Option<&mut PointPicker> {
        self.picker.as_mut().map(|(_, picker)| picker.as_mut())
    }
}

/// A label, a text field for a locator and buttons to browse for a file, a folder or a Git point.
/// Returns whether Enter was pressed in the field, and whether to choose a Git point.
fn field(ui: &mut Ui, label: &str, text: &mut String) -> (bool, bool) {
    ui.label(label);
    ui.horizontal(|ui| locator_field(ui, label, text)).inner
}

/// A text field for a locator with buttons to browse for a file, a folder or a Git point,
/// filling the width.
/// Returns whether Enter was pressed in the field, and whether to choose a Git point.
pub fn locator_field(ui: &mut Ui, id: &str, text: &mut String) -> (bool, bool) {
    use egui_phosphor::regular as icon;
    ui.spacing_mut().item_spacing.x = 4.0;
    let buttons = 3.0 * (ui.spacing().interact_size.y + 8.0) + 8.0;
    let edit = ui.add(
        egui::TextEdit::singleline(text)
            .id_salt(("anydiff locator", id))
            .hint_text("path, or path@revision")
            .desired_width((ui.available_width() - buttons).max(120.0)),
    );
    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    if ui
        .button(icon::FILE)
        .on_hover_text("Select a file")
        .clicked()
        && let Some(path) = browse(text, false)
    {
        *text = path.display().to_string();
    }
    if ui
        .button(icon::FOLDER)
        .on_hover_text("Select a folder")
        .clicked()
        && let Some(path) = browse(text, true)
    {
        *text = path.display().to_string();
    }
    let pick = ui
        .button(icon::GIT_BRANCH)
        .on_hover_text("Select a Git revision")
        .clicked();
    (enter, pick)
}

/// Opens the file dialog of the system, in the folder of the path in `text` if there is one.
fn browse(text: &str, folder: bool) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new();
    if let Some(dir) = start_folder(text) {
        dialog = dialog.set_directory(dir);
    }
    if folder {
        dialog.pick_folder()
    } else {
        dialog.pick_file()
    }
}

/// The folder that a locator names or is in, if it exists on disk.
fn start_folder(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let path = Locator::parse(text).path;
    let path = std::path::absolute(&path).unwrap_or(path);
    path.ancestors().find(|p| p.is_dir()).map(Path::to_path_buf)
}

/// Reads a locator from a field, without spaces and quotes around it, as pasted from a shell.
pub fn parse_locator(text: &str) -> Locator {
    Locator::parse(unquoted(text))
}

pub fn unquoted(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .or_else(|| text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
        .unwrap_or(text)
}

/// A locator with an absolute path, so that it means the same from any folder.
pub fn absolute(locator: &Locator) -> Locator {
    Locator {
        path: std::path::absolute(&locator.path).unwrap_or_else(|_| locator.path.clone()),
        rev: locator.rev.clone(),
    }
}

fn same_file(path: &Path, text: &str) -> bool {
    let (one, other) = (path.canonicalize(), Path::new(text).canonicalize());
    matches!((one, other), (Ok(one), Ok(other)) if one == other)
}

/// One line for a comparison of the recent list.
fn describe(sides: &[String]) -> String {
    match sides {
        [left, base, right, output] if output != base => {
            format!("{left}  +  {right}  from  {base}  into  {output}")
        }
        [left, base, right] | [left, base, right, _] => {
            format!("{left}  +  {right}  from  {base}")
        }
        _ => sides.join("  vs  "),
    }
}

/// The comparisons opened last, newest first, kept in a file, and the repositories chosen last.
#[derive(Default)]
pub struct Recents {
    /// Left and right, or left, base, right and the file of the result for a merge. The merges
    /// that versions before 0.2 wrote do not have the last one.
    pub list: Vec<Vec<String>>,
    file: Option<PathBuf>,
    pub repos: RecentRepos,
}

impl Recents {
    /// The list kept in the data folder of the user.
    pub fn of_user() -> Recents {
        match dirs::data_dir() {
            Some(dir) => Recents {
                repos: RecentRepos::of_user(),
                ..Recents::load(dir.join("anydiff").join("recent.txt"))
            },
            None => Recents::default(),
        }
    }

    /// The list kept in a file: one comparison a line, with tabs between the sides.
    pub fn load(file: PathBuf) -> Recents {
        let list = std::fs::read_to_string(&file)
            .map(|text| {
                text.lines()
                    .map(|line| line.split('\t').map(str::to_string).collect::<Vec<_>>())
                    .filter(|sides| (2..=4).contains(&sides.len()))
                    .take(RECENT_LIMIT)
                    .collect()
            })
            .unwrap_or_default();
        Recents {
            list,
            file: Some(file),
            repos: RecentRepos::default(),
        }
    }

    /// Puts a comparison first. `output` is the file of the result of a merge, if it is not the
    /// base.
    pub fn add(&mut self, sides: &[Locator], output: Option<&Path>) {
        let mut sides: Vec<String> = sides.iter().map(|s| absolute(s).to_string()).collect();
        if sides.len() == 3 {
            let output = match output {
                // The same file can be written in two ways.
                Some(output) if !same_file(output, &sides[1]) => {
                    absolute(&Locator::disk(output)).to_string()
                }
                _ => sides[1].clone(),
            };
            sides.push(output);
        }
        if sides.iter().any(|s| s.contains(['\t', '\n', '\r'])) {
            return;
        }
        self.list.retain(|other| {
            *other != sides && (other.len() != 3 || other[..] != sides[..3.min(sides.len())])
        });
        self.list.insert(0, sides);
        self.list.truncate(RECENT_LIMIT);
        self.save();
    }

    /// True if the list has the comparison of two sides.
    pub(crate) fn has(&self, sides: &[Locator; 2]) -> bool {
        let sides = sides.each_ref().map(|s| absolute(s).to_string());
        self.list.iter().any(|other| *other == sides)
    }

    /// Removes the comparison of two sides.
    pub(crate) fn forget(&mut self, sides: &[Locator; 2]) {
        let sides = sides.each_ref().map(|s| absolute(s).to_string());
        if let Some(index) = self.list.iter().position(|other| *other == sides) {
            self.remove(index);
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.list.len() {
            self.list.remove(index);
            self.save();
        }
    }

    /// Writes the list. A list that cannot be written is only kept in memory.
    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let text: String = self
            .list
            .iter()
            .map(|sides| sides.join("\t") + "\n")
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

    #[test]
    fn recents_are_kept_newest_first_without_repeats() {
        let dir = std::env::temp_dir().join(format!("anydiff-recents-{}", std::process::id()));
        let file = dir.join("recent.txt");
        let _ = std::fs::remove_dir_all(&dir);
        let mut recents = Recents::load(file.clone());
        assert!(recents.list.is_empty());
        let a = Locator::disk(dir.join("a"));
        let b = Locator::disk(dir.join("b"));
        let c = Locator::at_rev(dir.join("c"), "HEAD~1");
        recents.add(&[a.clone(), b.clone()], None);
        recents.add(&[b.clone(), c.clone()], None);
        recents.add(&[a.clone(), b.clone()], None);
        let again = Recents::load(file);
        assert_eq!(again.list.len(), 2);
        assert_eq!(again.list[0], vec![a.to_string(), b.to_string()]);
        assert_eq!(again.list[1], vec![b.to_string(), c.to_string()]);
        recents.remove(0);
        assert_eq!(recents.list.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropped_paths_fill_the_fields() {
        let mut screen = StartScreen::default();
        screen.drop_paths(&[PathBuf::from("a")]);
        screen.drop_paths(&[PathBuf::from("b")]);
        assert_eq!(screen.sides(), ["a", "b"]);
        screen.drop_paths(&[PathBuf::from("c")]);
        assert_eq!(screen.sides(), ["a", "c"]);
        screen.drop_paths(&[PathBuf::from("x"), PathBuf::from("y"), PathBuf::from("z")]);
        assert!(screen.merge);
        assert_eq!(screen.sides(), ["x", "y", "z"]);
        screen.drop_paths(&[PathBuf::from("l"), PathBuf::from("r")]);
        assert_eq!(screen.sides(), ["l", "", "r"]);
    }

    #[test]
    fn quotes_around_a_pasted_path_are_removed() {
        assert_eq!(
            parse_locator(" \"a b.txt\" ").path,
            PathBuf::from("a b.txt")
        );
        assert_eq!(parse_locator("'x.rs'").path, PathBuf::from("x.rs"));
        assert_eq!(
            parse_locator("src/x.rs@HEAD").rev,
            Some(anydiff_core::Rev::Commit("HEAD".into()))
        );
    }
}
