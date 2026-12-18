use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use anydiff_core::diff::diff;
use anydiff_core::{DiffOptions, TextDiff, TextFormat, Whitespace};
use egui::epaint::text::cursor::CCursor;
use egui::text::Galley;
use egui::{
    Align2, Color32, Event, EventFilter, FontId, Key, Modifiers, Rect, Sense, Shape, Stroke, Ui,
    pos2, vec2,
};
use regex::{Regex, RegexBuilder};

use crate::colors::Palette;
use crate::editor::{Motion, Selection};
use crate::highlight::LineStyles;
use crate::layout::{Blocks, Side, clamp_offset, follow_offset};
use crate::pane::{FileInput, Pane, SaveError, SaveOptions};
use crate::text::{byte_at_expanded, expanded_index, line_job};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    SideBySide,
    Unified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Context,
    Removed,
    Added,
}

/// A line of the unified view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    kind: RowKind,
    left: Option<u32>,
    right: Option<u32>,
}

/// A question shown in a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialog {
    Conflict(Side),
    Lossy(Side),
}

/// Width of the strip with change markers at the right edge.
const OVERVIEW_WIDTH: f32 = 14.0;
/// Height of the horizontal scroll bars.
const SCROLL_BAR_HEIGHT: f32 = 10.0;
/// Width of the band between the two panes.
const MIDDLE_WIDTH: f32 = 64.0;
/// Width of the straight part of each band next to each pane, which holds the copy buttons.
/// Blocks of one side never overlap, so no other band crosses a button there.
const BAND_FLAT: f32 = 20.0;
/// Space between the line numbers and the text.
const GUTTER_PADDING: f32 = 8.0;
const FONT_SIZE: f32 = 13.0;
/// Texts up to this size together are compared again at once after an edit.
/// Larger texts are compared on a background thread.
const SYNC_DIFF_BYTES: usize = 256 * 1024;

/// Geometry of the side by side view in the current frame.
struct Geometry {
    panes: [Rect; 2],
    texts: [Rect; 2],
    /// Line number columns: at the right edge of the left pane and at the left edge of the right pane.
    gutters: [Rect; 2],
    middle: Rect,
    /// Vertical scroll bars with change markers: left of the left pane, right of the right pane.
    overviews: [Rect; 2],
    /// Horizontal scroll bars under the text of each pane.
    horizontal_bars: [Rect; 2],
    line_height: f32,
    digit_width: f32,
    visible: f32,
}

struct FindBar {
    query: String,
    match_case: bool,
    focus: bool,
}

pub struct FileView {
    panes: [Pane; 2],
    options: DiffOptions,
    diff: TextDiff,
    blocks: Blocks,
    rows: Vec<Row>,
    /// Row of the unified view where each hunk starts.
    hunk_rows: Vec<usize>,
    pub mode: ViewMode,
    /// First visible line of each pane, as a fraction.
    offsets: [f32; 2],
    unified_offset: f32,
    horizontal: f32,
    current: Option<usize>,
    /// A change to scroll to in the next frame.
    pending_jump: Option<usize>,
    /// The pane that gets the keyboard.
    active: Side,
    /// Scroll the active pane to its cursor in the next frame.
    reveal_cursor: bool,
    /// Editor versions of the two panes that `diff` was computed for.
    diff_versions: [u64; 2],
    diff_job: Option<Receiver<([u64; 2], TextDiff)>>,
    find: Option<FindBar>,
    dialog: Option<Dialog>,
    pub message: Option<String>,
    /// Side and position of the cursor in the last frame, and when it got there.
    /// The cursor is shown without blinking for a moment after it moves.
    cursor_seen: (Side, usize, f64),
}

impl FileView {
    pub fn new(left: FileInput, right: FileInput) -> FileView {
        let format_of = |input: &FileInput| -> Option<TextFormat> {
            match &input.content {
                Some(anydiff_core::Content::Text { format, .. }) => Some(*format),
                _ => None,
            }
        };
        let (left_format, right_format) = (format_of(&left), format_of(&right));
        let panes = [Pane::new(left, right_format), Pane::new(right, left_format)];
        let active = if panes[1].writable() || !panes[0].writable() {
            Side::Right
        } else {
            Side::Left
        };
        let mut view = FileView {
            panes,
            options: DiffOptions::default(),
            diff: TextDiff {
                hunks: Vec::new(),
                line_endings_differ: false,
            },
            blocks: Blocks {
                left_len: 0,
                right_len: 0,
                hunks: Vec::new(),
            },
            rows: Vec::new(),
            hunk_rows: Vec::new(),
            mode: ViewMode::SideBySide,
            offsets: [0.0; 2],
            unified_offset: 0.0,
            horizontal: 0.0,
            current: None,
            pending_jump: None,
            active,
            reveal_cursor: false,
            diff_versions: [u64::MAX; 2],
            diff_job: None,
            find: None,
            dialog: None,
            message: None,
            cursor_seen: (Side::Right, 0, 0.0),
        };
        view.recompute_now();
        view
    }

    /// Sets the comparison options and compares again.
    pub fn with_options(mut self, options: DiffOptions) -> FileView {
        self.options = options;
        self.recompute_now();
        self
    }

    /// The file name of the right side, or of the left side if the right side has no file.
    pub fn title(&self) -> String {
        let pane = if self.panes[1].note.is_some() {
            &self.panes[0]
        } else {
            &self.panes[1]
        };
        pane.label.clone()
    }

    /// The labels of the two sides, for a title.
    pub fn labels(&self) -> String {
        format!("{}  vs  {}", self.panes[0].label, self.panes[1].label)
    }

    /// Index of the current change, the one that F7 moved to or that contains the cursor.
    pub fn current_change(&self) -> Option<usize> {
        self.current
    }

    /// Number of changed blocks.
    pub fn change_count(&self) -> usize {
        self.diff.hunks.len()
    }

    /// True if a pane has edits that are not saved.
    pub fn is_dirty(&self) -> bool {
        self.panes.iter().any(Pane::is_dirty)
    }

    /// The text of a side.
    pub fn text(&self, side: Side) -> &str {
        self.panes[index(side)].editor.text()
    }

    /// True while the find bar or a dialog is open, which use the Escape key.
    pub fn uses_escape(&self) -> bool {
        self.find.is_some() || self.dialog.is_some()
    }

    /// The selected text of a side.
    pub fn selected_text(&self, side: Side) -> &str {
        self.panes[index(side)].editor.selected_text()
    }

    pub fn is_writable(&self, side: Side) -> bool {
        self.panes[index(side)].writable()
    }

    /// Saves every pane with unsaved edits. Stops at the first pane that needs a question.
    pub fn save_all(&mut self) -> bool {
        for side in [Side::Left, Side::Right] {
            if self.panes[index(side)].is_dirty() && !self.save(side, SaveOptions::default()) {
                return false;
            }
        }
        true
    }

    /// Copies a changed block to the other side. With `append`, the block goes after the target block.
    pub fn transfer(&mut self, hunk: usize, to: Side, append: bool) {
        let (left, right) = self.blocks.hunks[hunk].clone();
        let (from_range, to_range) = match to {
            Side::Right => (left, right),
            Side::Left => (right, left),
        };
        let target_break = self.panes[index(to)].editor.line_break();
        let source = self.panes[index(to.other())].editor.lines_text(from_range);
        let mut text = convert_line_breaks(source, target_break);
        let target = &mut self.panes[index(to)].editor;
        let at = if append { to_range.end } else { to_range.start };
        let lines_after = (to_range.end as usize) < target.lines().len();
        if !text.is_empty() && !text.ends_with(['\n', '\r']) && (lines_after || append) {
            text.push_str(target_break);
        }
        let target_text = target.text();
        if at as usize >= target.lines().len()
            && !target_text.is_empty()
            && !target_text.ends_with(['\n', '\r'])
        {
            text.insert_str(0, target_break);
        }
        if append {
            target.replace_lines(at..at, &text);
        } else {
            target.replace_lines(to_range, &text);
        }
        self.recompute_now();
    }

    fn recompute_now(&mut self) {
        let [left, right] = &self.panes;
        let result = diff(left.editor.text(), right.editor.text(), &self.options);
        self.diff_job = None;
        self.apply_diff([left.editor.version(), right.editor.version()], result);
    }

    /// Compares the texts again if they changed since the last comparison.
    /// Large texts are compared on a background thread, and the old result is shown until it ends.
    fn refresh_diff(&mut self, ctx: &egui::Context) {
        let versions = [
            self.panes[0].editor.version(),
            self.panes[1].editor.version(),
        ];
        if let Some(job) = &self.diff_job
            && let Ok((done, result)) = job.try_recv()
        {
            self.diff_job = None;
            self.apply_diff(done, result);
        }
        if versions == self.diff_versions || self.diff_job.is_some() {
            return;
        }
        let size = self.panes[0].editor.text().len() + self.panes[1].editor.text().len();
        if size <= SYNC_DIFF_BYTES {
            self.recompute_now();
            return;
        }
        let (sender, receiver) = channel();
        let texts = [
            self.panes[0].editor.text().to_string(),
            self.panes[1].editor.text().to_string(),
        ];
        let options = self.options;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = diff(&texts[0], &texts[1], &options);
            let _ = sender.send((versions, result));
            ctx.request_repaint();
        });
        self.diff_job = Some(receiver);
    }

    fn apply_diff(&mut self, versions: [u64; 2], result: TextDiff) {
        self.diff_versions = versions;
        self.diff = result;
        let [left, right] = &mut self.panes;
        self.blocks = Blocks::new(
            &self.diff,
            left.editor.lines().len() as u32,
            right.editor.lines().len() as u32,
        );
        left.words.clear();
        right.words.clear();
        for hunk in &self.diff.hunks {
            for span in &hunk.left_spans {
                left.words
                    .entry(span.line)
                    .or_default()
                    .push(span.bytes.clone());
            }
            for span in &hunk.right_spans {
                right
                    .words
                    .entry(span.line)
                    .or_default()
                    .push(span.bytes.clone());
            }
        }
        self.rows.clear();
        self.hunk_rows.clear();
        let (mut i, mut j) = (0, 0);
        let context = |i: u32, j: u32| Row {
            kind: RowKind::Context,
            left: Some(i),
            right: Some(j),
        };
        for (left_range, right_range) in &self.blocks.hunks {
            while i < left_range.start {
                self.rows.push(context(i, j));
                i += 1;
                j += 1;
            }
            self.hunk_rows.push(self.rows.len());
            self.rows.extend(left_range.clone().map(|l| Row {
                kind: RowKind::Removed,
                left: Some(l),
                right: None,
            }));
            self.rows.extend(right_range.clone().map(|r| Row {
                kind: RowKind::Added,
                left: None,
                right: Some(r),
            }));
            i = left_range.end;
            j = right_range.end;
        }
        while i < self.blocks.left_len {
            self.rows.push(context(i, j));
            i += 1;
            j += 1;
        }
        if self.current.is_some_and(|c| c >= self.diff.hunks.len()) {
            self.current = None;
        }
    }

    /// Saves one pane. On a conflict or lossy text it opens a dialog and returns false.
    fn save(&mut self, side: Side, options: SaveOptions) -> bool {
        match self.panes[index(side)].save(options) {
            Ok(()) => {
                self.message = None;
                true
            }
            Err(SaveError::Conflict) => {
                self.dialog = Some(Dialog::Conflict(side));
                false
            }
            Err(SaveError::Lossy) => {
                self.dialog = Some(Dialog::Lossy(side));
                false
            }
            Err(SaveError::Io(error)) => {
                self.message = Some(format!("Cannot save: {error}"));
                false
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        for pane in &mut self.panes {
            pane.check_disk(&ctx);
        }
        self.refresh_diff(&ctx);
        self.toolbar(ui);
        for side in [Side::Left, Side::Right] {
            if self.panes[index(side)].changed_on_disk {
                let mut reload = false;
                let mut keep = false;
                ui.horizontal(|ui| {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("{} changed on disk.", self.panes[index(side)].label),
                    );
                    reload = ui.button("Load the disk version").clicked();
                    keep = ui.button("Keep my edits").clicked();
                });
                if reload {
                    self.panes[index(side)].reload();
                }
                if keep {
                    self.panes[index(side)].changed_on_disk = false;
                }
            }
        }
        egui::Panel::bottom("anydiff file status").show(ui, |ui| self.status_bar(ui));
        match self.mode {
            ViewMode::SideBySide => self.side_by_side(ui),
            ViewMode::Unified => self.unified(ui),
        }
        self.show_dialog(&ctx);
    }

    fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog else {
            return;
        };
        let (side, text, action) = match dialog {
            Dialog::Conflict(side) => (
                side,
                "The file changed on disk after it was loaded.",
                "Overwrite the disk version",
            ),
            Dialog::Lossy(side) => (
                side,
                "Some bytes of this file could not be decoded. Saving will change them.",
                "Save anyway",
            ),
        };
        let mut close = false;
        let mut confirm = false;
        egui::Modal::new(egui::Id::unique("anydiff save dialog")).show(ctx, |ui| {
            ui.strong(&self.panes[index(side)].label);
            ui.label(text);
            ui.horizontal(|ui| {
                confirm = ui.button(action).clicked();
                close = ui.button("Cancel").clicked();
            });
        });
        if confirm {
            self.dialog = None;
            let options = match dialog {
                Dialog::Conflict(_) => SaveOptions {
                    overwrite_changes: true,
                    allow_lossy: false,
                },
                Dialog::Lossy(_) => SaveOptions {
                    overwrite_changes: false,
                    allow_lossy: true,
                },
            };
            self.save(side, options);
        } else if close {
            self.dialog = None;
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.panes.iter().any(Pane::writable) {
                    let dirty = self.is_dirty();
                    if ui
                        .add_enabled(
                            dirty,
                            egui::Button::new(format!("{}  Save", icon::FLOPPY_DISK)),
                        )
                        .on_hover_text("Save the edited side (Ctrl+S)")
                        .clicked()
                    {
                        self.save_all();
                    }
                }
                let finding = self.find.is_some();
                if ui
                    .selectable_label(finding, icon::MAGNIFYING_GLASS)
                    .on_hover_text("Find (Ctrl+F)")
                    .clicked()
                {
                    self.toggle_find();
                }
                ui.separator();
                ui.with_layout(
                    egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                    |ui| self.toolbar_left(ui),
                );
            });
        });
        if let Some(find) = &mut self.find {
            let mut close = false;
            let mut search = None;
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut find.query)
                        .hint_text("Find")
                        .desired_width(240.0),
                );
                if find.focus {
                    edit.request_focus();
                    find.focus = false;
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    let back = ui.input(|i| i.modifiers.shift);
                    search = Some(!back);
                    find.focus = true;
                }
                if edit.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
                ui.checkbox(&mut find.match_case, "Match case");
                if ui.button("Previous").on_hover_text("Shift+Enter").clicked() {
                    search = Some(false);
                }
                if ui.button("Next").on_hover_text("Enter, F3").clicked() {
                    search = Some(true);
                }
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
            if close {
                self.find = None;
            } else if let Some(forward) = search {
                self.find_next(forward);
            }
        }
    }

    fn toolbar_left(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        if ui
            .button(icon::ARROW_UP)
            .on_hover_text("Previous change (Shift+F7)")
            .clicked()
        {
            self.step(false);
        }
        if ui
            .button(icon::ARROW_DOWN)
            .on_hover_text("Next change (F7)")
            .clicked()
        {
            self.step(true);
        }
        let count = self.change_count();
        let status = match (count, self.current) {
            (0, _) => "No differences".to_string(),
            (n, Some(i)) => format!("Change {} of {n}", i + 1),
            (1, None) => "1 change".to_string(),
            (n, None) => format!("{n} changes"),
        };
        ui.label(status);
        ui.separator();

        let before = self.options;
        ui.weak("Whitespace");
        segmented(ui, |ui| {
            let w = &mut self.options.whitespace;
            ui.selectable_value(w, Whitespace::Exact, "Compare")
                .on_hover_text("Compare all whitespace");
            ui.selectable_value(w, Whitespace::Trim, "Trim")
                .on_hover_text("Ignore whitespace at the start and end of lines");
            ui.selectable_value(w, Whitespace::Ignore, "Ignore")
                .on_hover_text("Ignore all whitespace inside lines");
        });
        ui.checkbox(&mut self.options.ignore_line_endings, "Ignore line endings")
            .on_hover_text("Compare CRLF, CR and LF as equal");
        if self.options != before {
            self.recompute_now();
        }
        ui.separator();
        segmented(ui, |ui| {
            ui.selectable_value(&mut self.mode, ViewMode::SideBySide, icon::COLUMNS)
                .on_hover_text("Side by side");
            ui.selectable_value(&mut self.mode, ViewMode::Unified, icon::ROWS)
                .on_hover_text("Unified");
        });
        if self.diff.line_endings_differ && self.options.ignore_line_endings {
            ui.separator();
            ui.weak("Line endings differ");
        }
    }

    /// Opens the find bar with the selected text, or closes it.
    fn toggle_find(&mut self) {
        if self.find.is_some() {
            self.find = None;
            return;
        }
        let editor = &self.panes[index(self.active)].editor;
        let query = if editor.selection.is_empty() || editor.selected_text().contains('\n') {
            String::new()
        } else {
            editor.selected_text().to_string()
        };
        self.find = Some(FindBar {
            query,
            match_case: false,
            focus: true,
        });
    }

    fn find_regex(&self) -> Option<Regex> {
        let find = self.find.as_ref()?;
        if find.query.is_empty() {
            return None;
        }
        RegexBuilder::new(&regex::escape(&find.query))
            .case_insensitive(!find.match_case)
            .build()
            .ok()
    }

    /// Selects the next or previous match in the active pane, wrapping at the ends.
    fn find_next(&mut self, forward: bool) {
        let Some(regex) = self.find_regex() else {
            return;
        };
        let editor = &mut self.panes[index(self.active)].editor;
        let text = editor.text();
        let range = editor.selection.range();
        let found = if forward {
            regex
                .find_at(text, range.end)
                .or_else(|| regex.find(text))
                .map(|m| m.range())
        } else {
            let before: Vec<_> = regex.find_iter(text).map(|m| m.range()).collect();
            before
                .iter()
                .rev()
                .find(|m| m.start < range.start)
                .or(before.last())
                .cloned()
        };
        match found {
            Some(found) => {
                editor.selection = Selection {
                    anchor: found.start,
                    head: found.end,
                };
                self.reveal_cursor = true;
                self.message = None;
            }
            None => self.message = Some("No match".to_string()),
        }
    }

    /// Moves to the next or previous change.
    fn step(&mut self, forward: bool) {
        let count = self.change_count();
        if count == 0 {
            return;
        }
        let target = match (self.current, forward) {
            (Some(i), true) => (i + 1).min(count - 1),
            (Some(i), false) => i.saturating_sub(1),
            (None, true) => self
                .blocks
                .next(Side::Left, self.offsets[0].max(0.0) as u32)
                .unwrap_or(count - 1),
            (None, false) => self
                .blocks
                .previous(Side::Left, self.offsets[0].max(0.0) as u32)
                .unwrap_or(0),
        };
        self.current = Some(target);
        self.pending_jump = Some(target);
    }

    fn geometry(&self, ui: &Ui, rect: Rect) -> Geometry {
        let font = FontId::monospace(FONT_SIZE);
        let line_height = ui.fonts_mut(|f| f.row_height(&font));
        let digit_width = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let header_height = line_height + 14.0;
        let body = Rect::from_min_max(
            pos2(rect.left(), rect.top() + header_height),
            pos2(rect.right(), rect.bottom() - SCROLL_BAR_HEIGHT),
        );
        let pane_width = ((body.width() - 2.0 * OVERVIEW_WIDTH - MIDDLE_WIDTH) / 2.0).max(0.0);
        let left_overview = Rect::from_min_size(body.min, vec2(OVERVIEW_WIDTH, body.height()));
        let left = Rect::from_min_size(left_overview.right_top(), vec2(pane_width, body.height()));
        let middle = Rect::from_min_size(left.right_top(), vec2(MIDDLE_WIDTH, body.height()));
        let right = Rect::from_min_size(middle.right_top(), vec2(pane_width, body.height()));
        let right_overview =
            Rect::from_min_size(right.right_top(), vec2(OVERVIEW_WIDTH, body.height()));
        let gutter_width = |pane: &Pane| {
            let digits = pane.editor.lines().len().max(1).to_string().len() as f32;
            digits * digit_width + 2.0 * GUTTER_PADDING
        };
        let (left_width, right_width) =
            (gutter_width(&self.panes[0]), gutter_width(&self.panes[1]));
        let gutters = [
            Rect::from_min_max(pos2(left.right() - left_width, left.top()), left.max),
            Rect::from_min_max(right.min, pos2(right.left() + right_width, right.bottom())),
        ];
        let texts = [
            Rect::from_min_max(
                pos2(left.left() + GUTTER_PADDING, left.top()),
                pos2(gutters[0].left() - GUTTER_PADDING, left.bottom()),
            ),
            Rect::from_min_max(
                pos2(gutters[1].right() + GUTTER_PADDING, right.top()),
                right.max,
            ),
        ];
        let bar = |text: Rect| {
            Rect::from_min_max(
                pos2(text.left(), text.bottom()),
                pos2(text.right(), text.bottom() + SCROLL_BAR_HEIGHT),
            )
        };
        Geometry {
            panes: [left, right],
            gutters,
            horizontal_bars: [bar(texts[0]), bar(texts[1])],
            texts,
            middle,
            overviews: [left_overview, right_overview],
            line_height,
            digit_width,
            visible: body.height() / line_height,
        }
    }

    fn side_by_side(&mut self, ui: &mut Ui) {
        let font = FontId::monospace(FONT_SIZE);
        let palette = Palette::new(ui.visuals().dark_mode);
        let dark = ui.visuals().dark_mode;
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let geometry = self.geometry(ui, rect);
        if response.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: false,
                    },
                )
            });
        }

        let styles = [
            self.panes[0].styles(ui.ctx(), dark),
            self.panes[1].styles(ui.ctx(), dark),
        ];
        self.handle_mouse(ui, &response, &geometry, &font);
        self.handle_scroll(ui, &response, &geometry);
        let edited = if response.has_focus() {
            self.handle_keys(ui, &geometry)
        } else {
            let (f7, shift) = ui.input(|i| (i.key_pressed(Key::F7), i.modifiers.shift));
            if f7 {
                self.step(!shift);
            }
            false
        };
        if edited {
            self.refresh_diff(ui.ctx());
        }
        self.apply_scroll(&geometry);
        let editor = &self.panes[index(self.active)].editor;
        let head = editor.selection.head;
        if (self.cursor_seen.0, self.cursor_seen.1) != (self.active, head) {
            self.cursor_seen = (self.active, head, ui.input(|i| i.time));
            let line = editor.line_col(head).0 as u32;
            if let Some(hunk) = self.blocks.at(self.active, line) {
                self.current = Some(hunk);
            }
        }

        let painter = ui.painter_at(rect);
        let header_height = geometry.panes[0].top() - rect.top();
        let regex = self.find_regex();
        for side in [Side::Left, Side::Right] {
            let i = index(side);
            let pane_rect = geometry.panes[i];
            let header = Rect::from_min_size(
                pos2(pane_rect.left(), rect.top()),
                vec2(pane_rect.width(), header_height),
            );
            ui.painter().rect_filled(header, 0.0, palette.gutter);
            let mut header_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(header.shrink2(vec2(8.0, 0.0)))
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            self.header(&mut header_ui, side);
            let focused = response.has_focus() && self.active == side;
            self.draw_pane(
                ui,
                side,
                &geometry,
                &font,
                &palette,
                styles[i].as_deref(),
                focused,
                regex.as_ref(),
            );
        }
        self.draw_connectors(&painter, &geometry, &palette);
        self.draw_current_outline(&painter, &geometry, &palette);
        self.draw_transfer_buttons(ui, &geometry);
        for side in [Side::Left, Side::Right] {
            self.draw_overview(
                &painter,
                &geometry,
                side,
                &palette,
                ui.visuals().text_color(),
            );
        }
        self.draw_horizontal_bars(&painter, &geometry, ui.visuals().text_color());

        if response.has_focus() {
            let pane = &self.panes[index(self.active)];
            if pane.writable()
                && let Some(cursor) = self.cursor_rect(ui, self.active, &geometry, &font)
            {
                ui.ctx().output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        purpose: egui::IMEPurpose::Normal,
                        rect: geometry.texts[index(self.active)],
                        cursor_rect: cursor,
                        should_interrupt_composition: false,
                    })
                });
            }
        }
    }

    /// File name, folder, revision and state of one side, laid out right to left.
    fn header(&self, ui: &mut Ui, side: Side) {
        use egui::RichText;
        use egui_phosphor::regular as icon;
        let pane = &self.panes[index(side)];
        ui.weak(RichText::new(pane.info()).small());
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let (state, tip) = if pane.note.is_some() {
                (icon::FILE, "No text to edit")
            } else if pane.is_new_file() {
                (icon::FILE_PLUS, "New file: saving creates it")
            } else if pane.writable() {
                (icon::PENCIL_SIMPLE, "Editable: a file on disk")
            } else {
                (icon::LOCK_SIMPLE, "Read-only")
            };
            ui.label(state).on_hover_text(tip);
            let name = pane
                .path
                .file_name()
                .map_or_else(|| pane.label.clone(), |n| n.to_string_lossy().into_owned());
            ui.label(RichText::new(name).strong())
                .on_hover_text(&pane.label);
            if pane.is_dirty() {
                ui.label(RichText::new(icon::CIRCLE).color(ui.visuals().warn_fg_color))
                    .on_hover_text("Unsaved edits");
            }
            if let Some(revision) = &pane.revision {
                egui::Frame::new()
                    .fill(ui.visuals().widgets.inactive.bg_fill)
                    .corner_radius(4)
                    .inner_margin(egui::Margin::symmetric(6, 1))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{}  {revision}", icon::GIT_COMMIT)).small(),
                        );
                    });
            }
            if let Some(parent) = pane.path.parent().filter(|p| !p.as_os_str().is_empty()) {
                ui.add(
                    egui::Label::new(RichText::new(parent.display().to_string()).weak().small())
                        .truncate(),
                )
                .on_hover_text(&pane.label);
            }
        });
    }

    /// Byte under a point of a pane, as a position in the editor text.
    fn hit(
        &self,
        ui: &Ui,
        side: Side,
        geometry: &Geometry,
        font: &FontId,
        point: egui::Pos2,
    ) -> usize {
        let pane = &self.panes[index(side)];
        let editor = &pane.editor;
        if editor.lines().is_empty() {
            return 0;
        }
        let text_rect = geometry.texts[index(side)];
        let line = ((point.y - text_rect.top()) / geometry.line_height + self.offsets[index(side)])
            .floor()
            .max(0.0) as usize;
        if line >= editor.lines().len() {
            return editor.text().len();
        }
        let galley = self.line_galley(ui, side, line, font);
        let x = point.x - text_rect.left() + self.horizontal;
        let index = galley.cursor_from_pos(vec2(x, 0.0)).index.0;
        editor.pos(line, byte_at_expanded(editor.line(line), index))
    }

    fn line_galley(&self, ui: &Ui, side: Side, line: usize, font: &FontId) -> Arc<Galley> {
        let text = self.panes[index(side)].editor.line(line);
        let job = line_job(text, &[], &[], Color32::TRANSPARENT, Color32::WHITE, font);
        ui.fonts_mut(|f| f.layout_job(job))
    }

    /// Screen rect of the cursor of a pane, if it is in view.
    fn cursor_rect(&self, ui: &Ui, side: Side, geometry: &Geometry, font: &FontId) -> Option<Rect> {
        let editor = &self.panes[index(side)].editor;
        let (line, col) = editor.line_col(editor.selection.head);
        let text_rect = geometry.texts[index(side)];
        let y = text_rect.top() + (line as f32 - self.offsets[index(side)]) * geometry.line_height;
        let x = if editor.lines().is_empty() {
            0.0
        } else {
            let galley = self.line_galley(ui, side, line, font);
            galley
                .pos_from_cursor(CCursor::new(expanded_index(editor.line(line), col)))
                .min
                .x
        };
        let rect = Rect::from_min_size(
            pos2(text_rect.left() + x - self.horizontal, y),
            vec2(2.0, geometry.line_height),
        );
        text_rect.intersects(rect).then_some(rect)
    }

    fn handle_mouse(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        geometry: &Geometry,
        font: &FontId,
    ) {
        let Some(point) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        let side = [Side::Left, Side::Right]
            .into_iter()
            .find(|s| geometry.panes[index(*s)].contains(point));
        if response.is_pointer_button_down_on() {
            for side in [Side::Left, Side::Right] {
                let i = index(side);
                let bar = geometry.overviews[i];
                if bar.contains(point) {
                    let total = [self.blocks.left_len, self.blocks.right_len][i] as f32;
                    let fraction = (point.y - bar.top()) / bar.height();
                    self.offsets[i] = fraction * total - geometry.visible / 2.0;
                    self.sync(side, geometry.visible);
                    return;
                }
                let bar = geometry.horizontal_bars[i];
                if bar.contains(point) {
                    let content = self.content_width(geometry);
                    let fraction = (point.x - bar.left()) / bar.width();
                    let max = (content - geometry.texts[i].width()).max(0.0);
                    self.horizontal =
                        (fraction * content - geometry.texts[i].width() / 2.0).clamp(0.0, max);
                    return;
                }
            }
        }
        let Some(side) = side else {
            return;
        };
        let shift = ui.input(|i| i.modifiers.shift);
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        if response.triple_clicked() {
            let pos = self.hit(ui, side, geometry, font, point);
            let editor = &mut self.panes[index(side)].editor;
            let line = editor.line_of(pos);
            editor.select_line(line);
            self.active = side;
        } else if response.double_clicked() {
            let pos = self.hit(ui, side, geometry, font, point);
            self.panes[index(side)].editor.select_word_at(pos);
            self.active = side;
        } else if ui.input(|i| i.pointer.primary_pressed()) && response.hovered() {
            let pos = self.hit(ui, side, geometry, font, point);
            self.active = side;
            self.panes[index(side)].editor.click(pos, shift);
        } else if response.dragged() && self.active == side {
            let pos = self.hit(ui, side, geometry, font, point);
            self.panes[index(side)].editor.click(pos, true);
        }
    }

    fn handle_scroll(&mut self, ui: &Ui, response: &egui::Response, geometry: &Geometry) {
        if !response.hovered() {
            return;
        }
        let delta = ui.input(|i| i.smooth_scroll_delta);
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let side = match pointer {
            Some(p) if p.x >= geometry.middle.center().x => Side::Right,
            _ => Side::Left,
        };
        if delta.y != 0.0 {
            self.offsets[index(side)] -= delta.y / geometry.line_height;
            self.sync(side, geometry.visible);
        }
        if delta.x != 0.0 {
            let max = (self.content_width(geometry)
                - geometry.texts[0].width().min(geometry.texts[1].width()))
            .max(0.0);
            self.horizontal = (self.horizontal - delta.x).clamp(0.0, max);
        }
    }

    /// Handles keys while the view has the focus. Returns true if a text changed.
    fn handle_keys(&mut self, ui: &Ui, geometry: &Geometry) -> bool {
        let events = ui.input(|i| i.events.clone());
        let page = (geometry.visible - 1.0).max(1.0) as usize;
        let active = index(self.active);
        let writable = self.panes[active].writable();
        let before = self.panes[active].editor.version();
        for event in events {
            let editor = &mut self.panes[active].editor;
            match event {
                Event::Text(text) | Event::Ime(egui::ImeEvent::Commit(text)) if writable => {
                    let text: String = text
                        .chars()
                        .filter(|c| !c.is_control() || *c == '\t')
                        .collect();
                    if !text.is_empty() {
                        editor.insert(&text);
                        self.reveal_cursor = true;
                    }
                }
                Event::Paste(text) if writable => {
                    editor.insert(&text);
                    self.reveal_cursor = true;
                }
                Event::Copy => {
                    if !editor.selection.is_empty() {
                        ui.ctx().copy_text(editor.selected_text().to_string());
                    }
                }
                Event::Cut => {
                    if !editor.selection.is_empty() {
                        ui.ctx().copy_text(editor.selected_text().to_string());
                        if writable {
                            editor.backspace(false);
                            self.reveal_cursor = true;
                        }
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => self.key(key, modifiers, page, writable),
                _ => {}
            }
        }
        self.panes[active].editor.version() != before
    }

    fn key(&mut self, key: Key, modifiers: Modifiers, page: usize, writable: bool) {
        let command = modifiers.command;
        let shift = modifiers.shift;
        let editor = &mut self.panes[index(self.active)].editor;
        let motion = match key {
            Key::ArrowLeft if command => Some(Motion::WordLeft),
            Key::ArrowRight if command => Some(Motion::WordRight),
            Key::ArrowLeft => Some(Motion::Left),
            Key::ArrowRight => Some(Motion::Right),
            Key::ArrowUp if !modifiers.alt => Some(Motion::Up),
            Key::ArrowDown if !modifiers.alt => Some(Motion::Down),
            Key::Home if command => Some(Motion::DocStart),
            Key::End if command => Some(Motion::DocEnd),
            Key::Home => Some(Motion::LineStart),
            Key::End => Some(Motion::LineEnd),
            Key::PageUp => Some(Motion::PageUp(page)),
            Key::PageDown => Some(Motion::PageDown(page)),
            _ => None,
        };
        if let Some(motion) = motion {
            editor.move_cursor(motion, shift);
            self.reveal_cursor = true;
            return;
        }
        match key {
            Key::Backspace if writable => editor.backspace(command),
            Key::Delete if writable => editor.delete(command),
            Key::Enter if writable => editor.newline(),
            Key::A if command => editor.select_all(),
            Key::Z if command && shift => {
                editor.redo();
            }
            Key::Z if command => {
                editor.undo();
            }
            Key::Y if command => {
                editor.redo();
            }
            Key::S if command => {
                self.save_all();
                return;
            }
            Key::F if command => {
                let query = if editor.selection.is_empty() || editor.selected_text().contains('\n')
                {
                    self.find
                        .as_ref()
                        .map(|f| f.query.clone())
                        .unwrap_or_default()
                } else {
                    editor.selected_text().to_string()
                };
                let match_case = self.find.as_ref().is_some_and(|f| f.match_case);
                self.find = Some(FindBar {
                    query,
                    match_case,
                    focus: true,
                });
                return;
            }
            Key::F3 => {
                self.find_next(!shift);
                return;
            }
            Key::F7 => {
                self.step(!shift);
                return;
            }
            _ => return,
        }
        self.reveal_cursor = true;
    }

    /// Scrolls to a pending change or to the cursor, and keeps the other side aligned.
    fn apply_scroll(&mut self, geometry: &Geometry) {
        let visible = geometry.visible;
        if let Some(target) = self.pending_jump.take() {
            self.offsets[0] = self.blocks.start(target, Side::Left) as f32 - visible / 3.0;
            self.sync(Side::Left, visible);
            let line = self.blocks.start(target, self.active) as usize;
            let editor = &mut self.panes[index(self.active)].editor;
            let pos = editor.pos(line, 0);
            editor.click(pos, false);
            self.current = Some(target);
        }
        if self.reveal_cursor {
            self.reveal_cursor = false;
            let i = index(self.active);
            let editor = &self.panes[i].editor;
            let (line, col) = editor.line_col(editor.selection.head);
            let line = line as f32;
            if line < self.offsets[i] {
                self.offsets[i] = line;
            } else if line + 1.0 > self.offsets[i] + visible - 1.0 {
                self.offsets[i] = line + 2.0 - visible;
            }
            let width = geometry.texts[i].width();
            let column = editor.visual_column(editor.line_of(editor.selection.head), col) as f32;
            let x = column * geometry.digit_width;
            if x < self.horizontal {
                self.horizontal = (x - 40.0).max(0.0);
            } else if x > self.horizontal + width - 40.0 {
                self.horizontal = x - width + 80.0;
            }
            self.sync(self.active, visible);
        }
    }

    /// Clamps the offset of `master` and sets the offset of the other side to follow it.
    fn sync(&mut self, master: Side, visible: f32) {
        let m = index(master);
        let lens = [self.blocks.left_len, self.blocks.right_len];
        self.offsets[m] = clamp_offset(self.offsets[m], lens[m], visible);
        let follow = follow_offset(&self.blocks, master, self.offsets[m], visible);
        self.offsets[1 - m] = clamp_offset(follow, lens[1 - m], visible);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pane(
        &self,
        ui: &Ui,
        side: Side,
        geometry: &Geometry,
        font: &FontId,
        palette: &Palette,
        styles: Option<&LineStyles>,
        focused: bool,
        regex: Option<&Regex>,
    ) {
        let i = index(side);
        let pane = &self.panes[i];
        let rect = geometry.panes[i];
        let text_rect = geometry.texts[i];
        let line_height = geometry.line_height;
        let painter = ui.painter_at(rect);
        if let Some(note) = &pane.note {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                note,
                FontId::proportional(FONT_SIZE),
                ui.visuals().weak_text_color(),
            );
            return;
        }
        let gutter = geometry.gutters[i];
        painter.rect_filled(gutter, 0.0, palette.gutter);
        let text_painter = ui.painter_at(text_rect);
        let editor = &pane.editor;
        let selection = editor.selection.range();
        let selection_color = ui.visuals().selection.bg_fill;
        let cursor_line = editor.line_col(editor.selection.head).0;
        let current_line_color = ui.visuals().text_color().gamma_multiply(0.06);
        let match_color = Color32::from_rgba_unmultiplied(0xd0, 0xa0, 0x20, 0x70);

        let offset = self.offsets[i];
        let first = offset.floor().max(0.0) as usize;
        let rows = (rect.height() / line_height).ceil() as usize + 1;
        for line in first..(first + rows).min(editor.lines().len()) {
            let y = rect.top() + (line as f32 - offset) * line_height;
            let line_rect =
                Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), line_height));
            let hunk = self.blocks.at(side, line as u32);
            if let Some(h) = hunk {
                painter.rect_filled(line_rect, 0.0, palette.block(self.blocks.kind(h)));
            }
            if focused && line == cursor_line && selection.is_empty() {
                painter.rect_filled(line_rect, 0.0, current_line_color);
            }
            painter.text(
                pos2(gutter.right() - GUTTER_PADDING, y),
                Align2::RIGHT_TOP,
                (line + 1).to_string(),
                font.clone(),
                palette.line_number,
            );
            let text = editor.line(line);
            let word_color =
                hunk.map_or(Color32::TRANSPARENT, |h| palette.word(self.blocks.kind(h)));
            let words = pane
                .words
                .get(&(line as u32))
                .map_or(&[][..], Vec::as_slice);
            let job = line_job(
                text,
                styles
                    .and_then(|s| s.get(line))
                    .map_or(&[][..], Vec::as_slice),
                &[],
                Color32::TRANSPARENT,
                palette.text,
                font,
            );
            let galley = text_painter.layout_job(job);
            let origin = pos2(text_rect.left() - self.horizontal, y);
            let x_of = |byte: usize| {
                origin.x
                    + galley
                        .pos_from_cursor(CCursor::new(expanded_index(text, byte)))
                        .min
                        .x
            };
            let range = editor.lines()[line].clone();
            for word in words {
                let (start, end) = (word.start as usize, (word.end as usize).min(text.len()));
                if start < end && text.is_char_boundary(start) && text.is_char_boundary(end) {
                    let r = Rect::from_x_y_ranges(x_of(start)..=x_of(end), y..=y + line_height);
                    text_painter.rect_filled(r, 0.0, word_color);
                }
            }
            if let Some(regex) = regex {
                for m in regex.find_iter(text) {
                    let r =
                        Rect::from_x_y_ranges(x_of(m.start())..=x_of(m.end()), y..=y + line_height);
                    text_painter.rect_filled(r, 2.0, match_color);
                }
            }
            if selection.start <= range.end + 1
                && selection.end > range.start
                && !selection.is_empty()
            {
                let start = selection.start.max(range.start) - range.start;
                let end = selection.end.min(range.end) - range.start;
                let mut right = x_of(end);
                if selection.end > range.end {
                    right += line_height * 0.4;
                }
                let r = Rect::from_x_y_ranges(x_of(start)..=right, y..=y + line_height);
                text_painter.rect_filled(r, 0.0, selection_color);
            }
            text_painter.galley(origin, galley, palette.text);
        }

        // Each block has a line above and below it, which continue the edges of the band.
        // A hunk with no lines on this side is one thicker line between two lines.
        for h in 0..self.blocks.hunks.len() {
            let (left, right) = &self.blocks.hunks[h];
            let range = if side == Side::Left { left } else { right };
            let color = palette.word(self.blocks.kind(h));
            let top = rect.top() + (range.start as f32 - offset) * line_height;
            let bottom = rect.top() + (range.end as f32 - offset) * line_height;
            let width = if range.is_empty() { 2.0 } else { 1.0 };
            for y in [top, bottom] {
                if rect.y_range().contains(y) {
                    painter.hline(rect.x_range(), y, Stroke::new(width, color));
                }
            }
        }

        if focused && let Some(cursor) = self.cursor_rect(ui, side, geometry, font) {
            let (_, _, since) = self.cursor_seen;
            let elapsed = ui.input(|i| i.time) - since;
            let blink = ui.visuals().text_cursor.blink;
            if !blink || elapsed < 0.6 || ((elapsed * 2.0) as u64).is_multiple_of(2) {
                text_painter.rect_filled(cursor, 0.0, ui.visuals().text_cursor.stroke.color);
            }
            if blink {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
        }
    }

    /// Draws curved bands that join each hunk on the left to the same hunk on the right.
    fn draw_connectors(&self, painter: &egui::Painter, geometry: &Geometry, palette: &Palette) {
        let rect = geometry.middle;
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, 0.0, palette.gutter);
        let y = |side: Side, line: u32| {
            rect.top() + (line as f32 - self.offsets[index(side)]) * geometry.line_height
        };
        for h in 0..self.blocks.hunks.len() {
            let (left, right) = &self.blocks.hunks[h];
            let ppp = painter.pixels_per_point();
            let snap = |y: f32| snap_line(y, 1.0, ppp);
            let (lt, lb) = (
                snap(y(Side::Left, left.start)),
                snap(y(Side::Left, left.end)),
            );
            let (rt, rb) = (
                snap(y(Side::Right, right.start)),
                snap(y(Side::Right, right.end)),
            );
            if lb.max(rb) < rect.top() || lt.min(rt) > rect.bottom() {
                continue;
            }
            let kind = self.blocks.kind(h);
            let fill = palette.block(kind);
            let edge = Stroke::new(1.0, palette.word(kind));
            let top_edge: Vec<_> = band_curve(rect, lt, rt).collect();
            let bottom_edge: Vec<_> = band_curve(rect, lb, rb).collect();
            let mut mesh = egui::Mesh::default();
            for (top, bottom) in top_edge.iter().zip(&bottom_edge) {
                mesh.colored_vertex(*top, fill);
                mesh.colored_vertex(*bottom, fill);
            }
            for step in 0..top_edge.len() as u32 - 1 {
                let i = step * 2;
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i + 1, i + 3, i + 2);
            }
            painter.add(Shape::mesh(mesh));
            painter.add(Shape::line(top_edge, edge));
            painter.add(Shape::line(bottom_edge, edge));
        }
    }

    /// Draws one closed outline around the current change: the left block, the band and the right block.
    fn draw_current_outline(
        &self,
        painter: &egui::Painter,
        geometry: &Geometry,
        palette: &Palette,
    ) {
        let Some(current) = self.current.filter(|&c| c < self.blocks.hunks.len()) else {
            return;
        };
        let [left_pane, right_pane] = geometry.panes;
        let middle = geometry.middle;
        let body = left_pane.union(middle).union(right_pane);
        let painter = painter.with_clip_rect(body.expand(1.0));
        let (left, right) = &self.blocks.hunks[current];
        let y = |side: Side, line: u32| {
            body.top() + (line as f32 - self.offsets[index(side)]) * geometry.line_height
        };
        let ppp = painter.pixels_per_point();
        let snap = |y: f32| snap_line(y, 2.0, ppp);
        let (left_top, left_bottom) = (
            snap(y(Side::Left, left.start)),
            snap(y(Side::Left, left.end)),
        );
        let (right_top, right_bottom) = (
            snap(y(Side::Right, right.start)),
            snap(y(Side::Right, right.end)),
        );
        let curve = |from: f32, to: f32| band_curve(middle, from, to);
        let (x_left, x_right) = (snap(left_pane.left() + 1.0), snap(right_pane.right() - 1.0));
        let mut points = vec![pos2(x_left, left_top)];
        points.extend(curve(left_top, right_top));
        points.push(pos2(x_right, right_top));
        points.push(pos2(x_right, right_bottom));
        let mut back: Vec<_> = curve(left_bottom, right_bottom).collect();
        back.reverse();
        points.extend(back);
        points.push(pos2(x_left, left_bottom));
        painter.add(Shape::closed_line(
            points,
            Stroke::new(2.0, palette.current),
        ));
    }

    /// Draws `>>` and `<<` buttons that copy a block to a side that can be edited.
    fn draw_transfer_buttons(&mut self, ui: &mut Ui, geometry: &Geometry) {
        let rect = geometry.middle;
        let size = vec2(18.0, geometry.line_height.min(16.0));
        let mut clicked = None;
        for h in 0..self.blocks.hunks.len() {
            let (left, right) = self.blocks.hunks[h].clone();
            for to in [Side::Right, Side::Left] {
                if !self.panes[index(to)].writable() {
                    continue;
                }
                let (from_side, from_line, x, label, tip) = match to {
                    Side::Right => (
                        Side::Left,
                        left.start,
                        rect.left() + 1.0,
                        egui_phosphor::regular::CARET_DOUBLE_RIGHT,
                        "Replace the right block with this block. Ctrl+click inserts it after the right block.",
                    ),
                    Side::Left => (
                        Side::Right,
                        right.start,
                        rect.right() - size.x - 1.0,
                        egui_phosphor::regular::CARET_DOUBLE_LEFT,
                        "Replace the left block with this block. Ctrl+click inserts it after the left block.",
                    ),
                };
                let y = rect.top()
                    + (from_line as f32 - self.offsets[index(from_side)]) * geometry.line_height;
                let button = Rect::from_min_size(pos2(x, y), size);
                if !rect.contains_rect(button) {
                    continue;
                }
                let response = ui
                    .interact(
                        button,
                        ui.scope_id().with(("transfer", h, index(to))),
                        Sense::click(),
                    )
                    .on_hover_text(tip);
                let strong = ui.visuals().strong_text_color();
                let color = if response.hovered() {
                    strong
                } else {
                    ui.visuals().text_color().lerp_to_gamma(strong, 0.5)
                };
                ui.painter().text(
                    button.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(14.0),
                    color,
                );
                if response.clicked() {
                    let append = ui.input(|i| i.modifiers.command);
                    clicked = Some((h, to, append));
                }
            }
        }
        if let Some((h, to, append)) = clicked {
            self.transfer(h, to, append);
            self.active = to;
        }
    }

    /// Draws the change markers of one side over its whole length, and a box for the visible part.
    fn draw_overview(
        &self,
        painter: &egui::Painter,
        geometry: &Geometry,
        side: Side,
        palette: &Palette,
        frame_color: Color32,
    ) {
        let i = index(side);
        let rect = geometry.overviews[i];
        painter.rect_filled(rect, 0.0, palette.gutter);
        let total = [self.blocks.left_len, self.blocks.right_len][i].max(1) as f32;
        let y = |line: f32| rect.top() + line / total * rect.height();
        for h in 0..self.blocks.hunks.len() {
            let (left, right) = &self.blocks.hunks[h];
            let range = if side == Side::Left { left } else { right };
            let top = y(range.start as f32);
            let bottom = y(range.end as f32).max(top + 2.0);
            let marker =
                Rect::from_x_y_ranges(rect.left() + 3.0..=rect.right() - 3.0, top..=bottom);
            painter.rect_filled(marker, 1.0, palette.word(self.blocks.kind(h)));
            if self.current == Some(h) {
                painter.rect_stroke(
                    marker.expand(1.5),
                    2.0,
                    Stroke::new(1.5, palette.current),
                    egui::StrokeKind::Outside,
                );
            }
        }
        let top = y(self.offsets[i]);
        let bottom = y(self.offsets[i] + geometry.visible).min(rect.bottom());
        let thumb = Rect::from_x_y_ranges(rect.left() + 1.0..=rect.right() - 1.0, top..=bottom);
        painter.rect_filled(thumb, 3.0, frame_color.gamma_multiply(0.12));
        painter.rect_stroke(
            thumb,
            3.0,
            Stroke::new(1.0, frame_color.gamma_multiply(0.35)),
            egui::StrokeKind::Inside,
        );
    }

    /// Width of the longest line of the two sides, in points.
    fn content_width(&self, geometry: &Geometry) -> f32 {
        let columns = self.panes.iter().map(Pane::max_columns).max().unwrap_or(0);
        columns as f32 * geometry.digit_width + 40.0
    }

    /// Draws a horizontal scroll bar under each pane when the longest line does not fit.
    fn draw_horizontal_bars(
        &self,
        painter: &egui::Painter,
        geometry: &Geometry,
        frame_color: Color32,
    ) {
        let content = self.content_width(geometry);
        for i in 0..2 {
            let bar = geometry.horizontal_bars[i];
            let width = geometry.texts[i].width();
            if content <= width || bar.width() <= 0.0 {
                continue;
            }
            let start = bar.left() + self.horizontal / content * bar.width();
            let end = (start + width / content * bar.width()).min(bar.right());
            let thumb = Rect::from_x_y_ranges(start..=end, bar.top() + 2.0..=bar.bottom() - 2.0);
            painter.rect_filled(thumb, 3.0, frame_color.gamma_multiply(0.3));
        }
    }

    /// Cursor position, selection and file format of the side with the keyboard.
    fn status_bar(&self, ui: &mut Ui) {
        let pane = &self.panes[index(self.active)];
        let editor = &pane.editor;
        ui.horizontal(|ui| {
            let side = match self.active {
                Side::Left => "Left",
                Side::Right => "Right",
            };
            ui.weak(side);
            let (line, col) = editor.line_col(editor.selection.head);
            let column = editor.visual_column(line, col) + 1;
            ui.label(format!("Ln {}, Col {column}", line + 1));
            let selected = editor.selected_text().chars().count();
            if selected > 0 {
                ui.weak(format!("{selected} selected"));
            }
            if let Some(message) = &self.message {
                ui.colored_label(ui.visuals().warn_fg_color, message);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let state = if pane.note.is_some() {
                    ""
                } else if pane.is_new_file() {
                    "New file"
                } else if pane.writable() {
                    "Editable"
                } else {
                    "Read-only"
                };
                ui.weak(state);
                ui.weak(pane.info());
            });
        });
    }

    fn unified(&mut self, ui: &mut Ui) {
        let font = FontId::monospace(FONT_SIZE);
        let line_height = ui.fonts_mut(|f| f.row_height(&font));
        let digit_width = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let palette = Palette::new(ui.visuals().dark_mode);
        let dark = ui.visuals().dark_mode;
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let visible = rect.height() / line_height;

        if response.hovered() {
            let delta = ui.input(|i| i.smooth_scroll_delta);
            self.unified_offset -= delta.y / line_height;
            self.horizontal = (self.horizontal - delta.x).max(0.0);
        }
        let (f7, shift) = ui.input(|i| (i.key_pressed(Key::F7), i.modifiers.shift));
        if f7 {
            self.step(!shift);
        }
        if let Some(target) = self.pending_jump.take() {
            self.unified_offset = self.hunk_rows[target] as f32 - visible / 3.0;
        }
        self.unified_offset = clamp_offset(self.unified_offset, self.rows.len() as u32, visible);

        let styles = [
            self.panes[0].styles(ui.ctx(), dark),
            self.panes[1].styles(ui.ctx(), dark),
        ];
        let painter = ui.painter_at(rect);
        let lines = self.panes[0]
            .editor
            .lines()
            .len()
            .max(self.panes[1].editor.lines().len());
        let digits = lines.max(1).to_string().len() as f32;
        let number_width = digits * digit_width + GUTTER_PADDING;
        let gutter = Rect::from_min_size(
            rect.min,
            vec2(2.0 * number_width + GUTTER_PADDING, rect.height()),
        );
        let text_rect =
            Rect::from_min_max(pos2(gutter.right() + GUTTER_PADDING, rect.top()), rect.max);
        painter.rect_filled(gutter, 0.0, palette.gutter);
        let text_painter = ui.painter_at(text_rect);

        let first = self.unified_offset.floor().max(0.0) as usize;
        let count = (rect.height() / line_height).ceil() as usize + 1;
        if let Some(current) = self.current.filter(|&c| c < self.hunk_rows.len()) {
            let (left, right) = &self.blocks.hunks[current];
            let start = self.hunk_rows[current] as f32;
            let rows = (left.len() + right.len()) as f32;
            let top = rect.top() + (start - self.unified_offset) * line_height;
            let bottom = top + rows * line_height;
            painter.rect_stroke(
                Rect::from_x_y_ranges(rect.x_range(), top..=bottom),
                0.0,
                Stroke::new(2.0, palette.current),
                egui::StrokeKind::Inside,
            );
        }
        for row_index in first..(first + count).min(self.rows.len()) {
            let row = self.rows[row_index];
            let y = rect.top() + (row_index as f32 - self.unified_offset) * line_height;
            let (background, word_color) = match row.kind {
                RowKind::Context => (Color32::TRANSPARENT, Color32::TRANSPARENT),
                RowKind::Removed => (palette.deleted, palette.deleted_word),
                RowKind::Added => (palette.inserted, palette.inserted_word),
            };
            painter.rect_filled(
                Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), line_height)),
                0.0,
                background,
            );
            for (column, number) in [row.left, row.right].into_iter().enumerate() {
                if let Some(number) = number {
                    painter.text(
                        pos2(rect.left() + (column as f32 + 1.0) * number_width, y),
                        Align2::RIGHT_TOP,
                        (number + 1).to_string(),
                        font.clone(),
                        palette.line_number,
                    );
                }
            }
            let (side, line) = match (row.kind, row.left, row.right) {
                (RowKind::Added, _, Some(r)) => (1, r as usize),
                (_, Some(l), _) => (0, l as usize),
                _ => continue,
            };
            let pane = &self.panes[side];
            if line >= pane.editor.lines().len() {
                continue;
            }
            let words = if row.kind == RowKind::Context {
                &[][..]
            } else {
                pane.words
                    .get(&(line as u32))
                    .map_or(&[][..], Vec::as_slice)
            };
            let job = line_job(
                pane.editor.line(line),
                styles[side]
                    .as_ref()
                    .and_then(|s| s.get(line))
                    .map_or(&[][..], Vec::as_slice),
                words,
                word_color,
                palette.text,
                &font,
            );
            let galley = text_painter.layout_job(job);
            text_painter.galley(
                pos2(text_rect.left() - self.horizontal, y),
                galley,
                palette.text,
            );
        }
    }
}

/// Moves a horizontal line to where egui draws line segments: on the pixel grid,
/// so that a line of `width` points covers whole pixels and stays sharp.
/// Points of one edge of a band from `from` on the left to `to` on the right of `rect`:
/// straight next to each pane, and an S curve in between.
fn band_curve(rect: Rect, from: f32, to: f32) -> impl Iterator<Item = egui::Pos2> {
    const STEPS: usize = 32;
    let (start, end) = (rect.left() + BAND_FLAT, rect.right() - BAND_FLAT);
    let curve = (0..=STEPS).map(move |step| {
        let t = step as f32 / STEPS as f32;
        let s = t * t * (3.0 - 2.0 * t);
        pos2(start + t * (end - start), from + s * (to - from))
    });
    std::iter::once(pos2(rect.left(), from))
        .chain(curve)
        .chain(std::iter::once(pos2(rect.right(), to)))
}

fn snap_line(y: f32, width: f32, pixels_per_point: f32) -> f32 {
    use egui::emath::GuiRounding;
    let pixels = (width * pixels_per_point).round() as i64;
    if pixels % 2 == 1 {
        y.round_to_pixel_center(pixels_per_point)
    } else {
        y.round_to_pixels(pixels_per_point)
    }
}

/// Draws buttons that belong together as one group.
fn segmented(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(6)
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                add(ui);
            });
        });
}

fn index(side: Side) -> usize {
    match side {
        Side::Left => 0,
        Side::Right => 1,
    }
}

/// Replaces every line break of a text with `line_break`.
fn convert_line_breaks(text: &str, line_break: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['\r', '\n']) {
        out.push_str(&rest[..at]);
        out.push_str(line_break);
        let skip = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = &rest[at + skip..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use anydiff_core::content::decode;

    use super::*;

    fn input(text: &str, disk: bool) -> FileInput {
        FileInput {
            label: "x".to_string(),
            path: "x.txt".into(),
            revision: None,
            content: Some(decode(text.as_bytes().to_vec())),
            disk_path: disk.then(|| std::env::temp_dir().join("anydiff-never-written.txt")),
        }
    }

    #[test]
    fn converts_line_breaks() {
        assert_eq!(convert_line_breaks("a\r\nb\nc\rd", "\n"), "a\nb\nc\nd");
        assert_eq!(convert_line_breaks("a\nb\n", "\r\n"), "a\r\nb\r\n");
    }

    #[test]
    fn transfer_replaces_and_appends_blocks() {
        let mut view = FileView::new(input("1\n2\n3\n", false), input("1\nX\nY\n3\n", true));
        assert_eq!(view.change_count(), 1);
        view.transfer(0, Side::Right, true);
        assert_eq!(view.text(Side::Right), "1\nX\nY\n2\n3\n");
        view.transfer(0, Side::Right, false);
        assert_eq!(view.text(Side::Right), "1\n2\n3\n");
        assert_eq!(view.change_count(), 0);
        assert!(view.is_dirty());
    }

    #[test]
    fn transfer_into_a_file_without_final_line_break() {
        let mut view = FileView::new(input("a\nb\nc\n", false), input("a\nb", true));
        view.transfer(view.change_count() - 1, Side::Right, false);
        assert_eq!(view.text(Side::Right), "a\nb\nc\n");
    }

    #[test]
    fn transfer_converts_line_breaks() {
        let mut view = FileView::new(input("a\nnew\nb\n", false), input("a\r\nb\r\n", true));
        view.transfer(0, Side::Right, false);
        assert_eq!(view.text(Side::Right), "a\r\nnew\r\nb\r\n");
    }

    #[test]
    fn transfer_of_a_last_line_without_line_break() {
        let mut view = FileView::new(input("a\nb", false), input("a\nc\nd\n", true));
        view.transfer(0, Side::Right, false);
        assert_eq!(view.text(Side::Right), "a\nb");
    }
}
