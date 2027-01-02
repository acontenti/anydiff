//! The panel that finds a text in the files of a folder comparison.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anydiff_core::content::decode;
use anydiff_core::diff::{line_changes, split_line_break, split_lines};
use anydiff_core::{Content, DiffOptions, Source};
use egui::text::{LayoutJob, TextFormat};
use egui::{Key, RichText, Sense, Ui, pos2, vec2};
use regex::Regex;

use crate::file_view::{MATCH_COLOR, count_text};
use crate::find::{FindBar, FindOptions, option_buttons};
use crate::folder_view::{Filters, FolderView};
use crate::pair_work::PairWork;

/// The search ends after this many lines.
const MAX_LINES: usize = 10_000;

/// Seconds without typing before the search starts.
const TYPING_PAUSE: f64 = 0.3;

/// Characters of a line that the panel shows, and those before the first match.
const SHOWN_CHARS: usize = 300;
const CHARS_BEFORE: usize = 60;

/// A line with matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundLine {
    /// 0 for the left file and 1 for the right one.
    pub side: usize,
    /// The line, from 0.
    pub line: u32,
    /// The bytes of the first match in the line.
    pub first: Range<usize>,
    /// The part of the line around the first match.
    text: String,
    /// The matches in `text`.
    marks: Vec<Range<usize>>,
    /// The number of matches in the line.
    count: usize,
}

/// What the results are of. Another one starts the search again.
#[derive(Clone, PartialEq)]
struct Scope {
    query: String,
    find: FindOptions,
    filters: Filters,
    name_filter: String,
    options: DiffOptions,
    /// The number of the folder view, another one after the folders are compared again.
    view: u64,
    /// An equal folder that is expanded adds files, and a save changes one.
    files: usize,
    saves: u64,
}

/// What the user chose in the panel.
pub enum SearchAction {
    None,
    Close,
    /// Show a line of a pair.
    Open(usize, FoundLine),
}

#[derive(Default)]
pub struct SearchPanel {
    pub find: FindBar,
    /// What the search on the screen is of, and what the fields ask for since when.
    searched: Option<Scope>,
    wanted: Option<(Scope, f64)>,
    work: Option<PairWork<Vec<FoundLine>>>,
    /// The lines of each pair, in the order of the tree.
    results: Vec<(usize, Vec<FoundLine>)>,
    /// The place of each pair in the tree.
    order: Vec<usize>,
    /// The rows of the list: a file, or a line of it.
    rows: Vec<(usize, Option<usize>)>,
    /// The search ended at `MAX_LINES`.
    cut: bool,
}

/// The first `limit` lines of two files that match. Lines that are equal on both sides count once,
/// as lines of the right file.
fn find_lines(
    left: Vec<u8>,
    right: Vec<u8>,
    regex: &Regex,
    options: &DiffOptions,
    limit: usize,
) -> Option<Vec<FoundLine>> {
    let equal = left == right;
    let text = |bytes| match decode(bytes) {
        Content::Text { text, .. } => text,
        Content::Binary(_) => String::new(),
    };
    let right = text(right);
    let left = if equal { right.clone() } else { text(left) };
    if !regex.is_match(&left) && !regex.is_match(&right) {
        return None;
    }
    let changes = match equal {
        true => Vec::new(),
        false => line_changes(&left, &right, options),
    };
    let sides = [split_lines(&left), split_lines(&right)];
    let mut found = Vec::new();
    let mut add = |side: usize, lines: Range<u32>| {
        for line in lines {
            if found.len() >= limit {
                return;
            }
            let (text, _) = split_line_break(sides[side][line as usize]);
            found.extend(find_in_line(side, line, text, regex));
        }
    };
    let mut right_line = 0;
    for (left, right) in changes {
        add(1, right_line..right.start);
        add(0, left);
        right_line = right.end;
        add(1, right);
    }
    add(1, right_line..sides[1].len() as u32);
    (!found.is_empty()).then_some(found)
}

fn find_in_line(side: usize, line: u32, text: &str, regex: &Regex) -> Option<FoundLine> {
    let mut matches = regex.find_iter(text).filter(|m| !m.is_empty());
    let first = matches.next()?.range();
    // The spaces at the start of the line are left out.
    let indent = text.len() - text.trim_start().len();
    let before = text[..first.start].char_indices().rev();
    let start = before.take(CHARS_BEFORE).last().map_or(0, |(at, _)| at);
    let start = start.max(indent.min(first.start));
    let shown = &text[start..];
    let end = shown.char_indices().nth(SHOWN_CHARS);
    let shown = &shown[..end.map_or(shown.len(), |(at, _)| at)];
    let mark = |range: Range<usize>| {
        let end = range.end.min(start + shown.len());
        (range.start < end).then(|| range.start - start..end - start)
    };
    let mut count = 1;
    let mut marks: Vec<_> = mark(first.clone()).into_iter().collect();
    for found in matches {
        count += 1;
        marks.extend(mark(found.range()));
    }
    Some(FoundLine {
        side,
        line,
        first,
        text: shown.to_string(),
        marks,
        count,
    })
}

impl SearchPanel {
    /// Starts the search when the fields changed a moment ago, and takes the results.
    fn search(
        &mut self,
        ctx: &egui::Context,
        view: &FolderView,
        sides: [&Arc<Source>; 2],
        options: DiffOptions,
        now: bool,
    ) {
        let scope = Scope {
            query: self.find.query.clone(),
            find: self.find.options,
            filters: view.filters,
            name_filter: view.name_filter_text().to_string(),
            options,
            view: view.id(),
            files: view.comparison.pairs.len(),
            saves: view.saves,
        };
        let time = ctx.input(|i| i.time);
        // The pairs have other places after the folders are compared again.
        if self.searched.as_ref().is_some_and(|s| s.view != scope.view) {
            self.searched = None;
            self.clear();
        }
        if self.searched.as_ref() == Some(&scope) {
            self.wanted = None;
        } else {
            let since = match &self.wanted {
                Some((wanted, since)) if *wanted == scope => *since,
                _ => time,
            };
            self.wanted = Some((scope.clone(), since));
            let left = since + TYPING_PAUSE - time;
            if now || left <= 0.0 {
                self.wanted = None;
                self.start(ctx, view, sides, options);
                self.searched = Some(scope);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
        }
        let Some(work) = &mut self.work else {
            return;
        };
        let ready = work.ready();
        if work.done() {
            self.work = None;
        }
        if ready.is_empty() {
            return;
        }
        self.results.extend(ready);
        self.results.sort_by_key(|(index, _)| self.order[*index]);
        let mut left = MAX_LINES;
        for (_, lines) in &mut self.results {
            self.cut |= lines.len() > left;
            lines.truncate(left);
            left -= lines.len();
        }
        self.results.retain(|(_, lines)| !lines.is_empty());
        self.rows.clear();
        for (file, (_, lines)) in self.results.iter().enumerate() {
            self.rows.push((file, None));
            self.rows
                .extend((0..lines.len()).map(|line| (file, Some(line))));
        }
        if self.cut {
            self.work = None;
        }
    }

    fn clear(&mut self) {
        self.work = None;
        self.results.clear();
        self.rows.clear();
        self.cut = false;
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        view: &FolderView,
        sides: [&Arc<Source>; 2],
        options: DiffOptions,
    ) {
        self.clear();
        let Some(Ok(regex)) = self.find.regex() else {
            return;
        };
        let pairs = view.pair_order();
        self.order = vec![0; view.comparison.pairs.len()];
        for (place, &index) in pairs.iter().enumerate() {
            self.order[index] = place;
        }
        let pairs = pairs.into_iter();
        let pairs = pairs.map(|index| (index, view.comparison.pairs[index].clone()));
        let found = Arc::new(AtomicUsize::new(0));
        self.work = Some(PairWork::start(
            sides.map(Arc::clone),
            pairs.collect(),
            ctx,
            move |left, right| {
                // One more line than the panel shows, to know that there are more.
                let limit = (MAX_LINES + 1).saturating_sub(found.load(Ordering::Relaxed));
                if limit == 0 {
                    return None;
                }
                let lines = find_lines(left, right, &regex, &options, limit)?;
                found.fetch_add(lines.len(), Ordering::Relaxed);
                Some(lines)
            },
            |_| None,
        ));
    }

    /// Draws the field and the results.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        view: &FolderView,
        sides: [&Arc<Source>; 2],
        options: DiffOptions,
    ) -> SearchAction {
        use egui_phosphor::regular as icon;
        let mut action = SearchAction::None;
        let mut now = false;
        ui.horizontal(|ui| {
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.find.query)
                    .id_salt("anydiff find in files")
                    .hint_text("Find in files")
                    .desired_width(280.0),
            );
            if std::mem::take(&mut self.find.focus) {
                edit.request_focus();
            }
            if edit.lost_focus() {
                // The key is taken, so that it does not also open the selected file.
                now = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                self.find.focus = now;
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                    action = SearchAction::Close;
                }
            }
            option_buttons(ui, &mut self.find.options);
            self.status(ui, view);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(icon::X).frame(false))
                    .on_hover_text("Close")
                    .clicked()
                {
                    action = SearchAction::Close;
                }
            });
        });
        self.search(ui.ctx(), view, sides, options, now);
        ui.add_space(2.0);
        if let Some((index, line)) = self.list(ui, view) {
            action = SearchAction::Open(index, line);
        }
        action
    }

    /// The count of the results, or why there are none.
    fn status(&self, ui: &mut Ui, view: &FolderView) {
        match self.find.regex() {
            None => return,
            Some(Err(error)) => {
                let color = ui.visuals().error_fg_color;
                ui.colored_label(color, "Invalid regular expression")
                    .on_hover_text(RichText::new(error).monospace());
                return;
            }
            Some(Ok(_)) => {}
        }
        let searching = self.work.is_some() || self.wanted.is_some();
        let lines = self.results.iter().flat_map(|(_, lines)| lines);
        let count: usize = lines.map(|line| line.count).sum();
        if count > 0 {
            ui.weak(format!(
                "{} in {}",
                count_text(count, "result", "results"),
                count_text(self.results.len(), "file", "files")
            ));
        } else if !searching {
            ui.weak("No results");
        }
        if searching {
            ui.weak("Searching…");
        }
        if self.cut {
            ui.colored_label(ui.visuals().warn_fg_color, "Too many results");
        }
        let folders = view.unlisted_folders();
        if folders > 0 {
            ui.weak(format!(
                "{} not searched",
                count_text(folders, "collapsed equal folder", "collapsed equal folders")
            ));
        }
    }

    /// The files and their lines. Returns the line that was clicked.
    fn list(&self, ui: &mut Ui, view: &FolderView) -> Option<(usize, FoundLine)> {
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 6.0;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt("anydiff search results")
            .show_rows(ui, row_height, self.rows.len(), |ui, range| {
                for &(file, line) in &self.rows[range] {
                    let (index, lines) = &self.results[file];
                    let size = vec2(ui.available_width(), row_height);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    let visuals = ui.visuals();
                    let painter = ui.painter_at(rect);
                    if response.hovered() || response.has_focus() {
                        let fill = visuals.widgets.hovered.weak_bg_fill;
                        painter.rect_filled(rect, 0.0, fill);
                    }
                    let y = rect.center().y;
                    let Some(line) = line.map(|line| &lines[line]) else {
                        let path = view.comparison.pairs[*index].path();
                        let font = egui::TextStyle::Body.resolve(ui.style());
                        let color = visuals.strong_text_color();
                        let at = pos2(rect.left() + 8.0, y);
                        let align = egui::Align2::LEFT_CENTER;
                        let drawn = painter.text(at, align, path, font, color);
                        let count: usize = lines.iter().map(|line| line.count).sum();
                        painter.text(
                            pos2(drawn.right() + 8.0, y),
                            align,
                            count,
                            egui::TextStyle::Small.resolve(ui.style()),
                            visuals.weak_text_color(),
                        );
                        if label(&response, path).clicked() {
                            chosen = Some((*index, lines[0].clone()));
                        }
                        continue;
                    };
                    let side = ["Left", "Right"][line.side];
                    let name = format!("{side} line {}: {}", line.line + 1, line.text);
                    if label(&response, &name).clicked() {
                        chosen = Some((*index, line.clone()));
                    }
                    self.paint_line(ui, &painter, rect, line);
                    response.on_hover_text(format!("{side} line {}", line.line + 1));
                }
            });
        chosen
    }

    fn paint_line(&self, ui: &Ui, painter: &egui::Painter, rect: egui::Rect, line: &FoundLine) {
        let palette = crate::colors::Palette::new(ui.visuals().dark_mode);
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let number = match line.side {
            0 => format!("-{}", line.line + 1),
            _ => (line.line + 1).to_string(),
        };
        let y = rect.center().y;
        let numbers = rect.left() + 72.0;
        painter.text(
            pos2(numbers, y),
            egui::Align2::RIGHT_CENTER,
            number,
            font.clone(),
            palette.line_number,
        );
        let mut job = LayoutJob::default();
        let plain = TextFormat::simple(font, palette.text);
        let marked = TextFormat {
            background: MATCH_COLOR,
            ..plain.clone()
        };
        let mut at = 0;
        // A tab is one space here.
        let text = line.text.replace('\t', " ");
        for mark in &line.marks {
            job.append(&text[at..mark.start], 0.0, plain.clone());
            job.append(&text[mark.clone()], 0.0, marked.clone());
            at = mark.end;
        }
        job.append(&text[at..], 0.0, plain);
        job.wrap.max_rows = 1;
        job.break_on_newline = false;
        let galley = painter.layout_job(job);
        let at = pos2(numbers + 12.0, y - galley.size().y / 2.0);
        painter.galley(at, galley, palette.text);
    }
}

/// Names a row for screen readers and tests.
fn label<'a>(response: &'a egui::Response, name: &str) -> &'a egui::Response {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(left: &str, right: &str, query: &str) -> Vec<(usize, u32)> {
        let regex = Regex::new(query).unwrap();
        let (left, right) = (left.as_bytes().to_vec(), right.as_bytes().to_vec());
        find_lines(left, right, &regex, &DiffOptions::default(), 100)
            .unwrap_or_default()
            .iter()
            .map(|found| (found.side, found.line))
            .collect()
    }

    #[test]
    fn equal_lines_count_once() {
        let left = "one x\ntwo x\nthree x\n";
        let right = "one x\nTWO x\nthree x\nfour\n";
        assert_eq!(lines(left, right, "x"), [(1, 0), (0, 1), (1, 1), (1, 2)]);
        assert_eq!(lines(left, left, "x"), [(1, 0), (1, 1), (1, 2)]);
        assert_eq!(lines(left, "", "two"), [(0, 1)]);
        assert!(lines(left, right, "five").is_empty());
        assert!(lines("a\0x", "", "x").is_empty());
        assert_eq!(lines(&"x\n".repeat(500), "", "x").len(), 100);
    }

    #[test]
    fn a_long_line_shows_the_part_around_the_match() {
        let text = format!("  {}needle{} needle", "è".repeat(500), "à".repeat(500));
        let found = find_in_line(1, 7, &text, &Regex::new("needle").unwrap()).unwrap();
        assert_eq!(&text[found.first.clone()], "needle");
        assert_eq!(found.count, 2);
        assert_eq!(found.marks.len(), 1);
        assert_eq!(&found.text[found.marks[0].clone()], "needle");
        assert_eq!(found.text.chars().count(), SHOWN_CHARS);
        let found = find_in_line(1, 7, "    x = 1", &Regex::new("x").unwrap()).unwrap();
        assert_eq!(found.text, "x = 1");
        let found = find_in_line(1, 7, "    x", &Regex::new(" +x").unwrap()).unwrap();
        assert_eq!(found.text, "    x");
    }
}
