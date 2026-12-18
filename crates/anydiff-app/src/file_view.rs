use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use anydiff_core::diff::diff;
use anydiff_core::{Content, DiffOptions, LineEnding, TextDiff, Whitespace};
use egui::{Align2, Color32, FontId, Key, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use crate::colors::Palette;
use crate::highlight::Highlight;
use crate::layout::{Blocks, Side, clamp_offset, follow_offset};
use crate::text::{line_job, line_ranges};

/// One side of a file comparison.
pub struct FileInput {
    pub label: String,
    /// Path that selects the syntax colors.
    pub path: PathBuf,
    /// None if the file does not exist on this side.
    pub content: Option<Content>,
}

struct Pane {
    label: String,
    path: PathBuf,
    text: String,
    lines: Vec<Range<usize>>,
    /// Shown instead of the text for a binary or missing file.
    note: Option<String>,
    /// Encoding, BOM and line endings.
    info: String,
    highlight: Option<Highlight>,
    words: HashMap<u32, Vec<Range<u32>>>,
}

impl Pane {
    fn new(input: FileInput) -> Pane {
        let (text, note, info) = match input.content {
            None => (
                String::new(),
                Some("No file on this side".to_string()),
                String::new(),
            ),
            Some(Content::Binary(bytes)) => (
                String::new(),
                Some(format!("Binary file, {} bytes", bytes.len())),
                String::new(),
            ),
            Some(Content::Text { text, format, .. }) => {
                let eol = match format.line_ending {
                    LineEnding::None => "no line break",
                    LineEnding::Lf => "LF",
                    LineEnding::CrLf => "CRLF",
                    LineEnding::Cr => "CR",
                    LineEnding::Mixed => "mixed line breaks",
                };
                let bom = if format.bom { " with BOM" } else { "" };
                let info = format!("{}{bom}, {eol}", format.encoding.name());
                (text, None, info)
            }
        };
        Pane {
            label: input.label,
            path: input.path,
            lines: line_ranges(&text),
            text,
            note,
            info,
            highlight: None,
            words: HashMap::new(),
        }
    }

    fn line(&self, index: usize) -> &str {
        &self.text[self.lines[index].clone()]
    }
}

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

/// Width of the strip with change markers at the right edge.
const OVERVIEW_WIDTH: f32 = 14.0;
/// Width of the band between the two panes.
const MIDDLE_WIDTH: f32 = 40.0;
/// Space between the line numbers and the text.
const GUTTER_PADDING: f32 = 8.0;
const FONT_SIZE: f32 = 13.0;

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
}

impl FileView {
    pub fn new(left: FileInput, right: FileInput) -> FileView {
        let mut view = FileView {
            panes: [Pane::new(left), Pane::new(right)],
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
        };
        view.recompute();
        view
    }

    /// Number of changed blocks.
    pub fn change_count(&self) -> usize {
        self.diff.hunks.len()
    }

    fn recompute(&mut self) {
        let [left, right] = &mut self.panes;
        self.diff = diff(&left.text, &right.text, &self.options);
        self.blocks = Blocks::new(
            &self.diff,
            left.lines.len() as u32,
            right.lines.len() as u32,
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
        self.current = None;
    }

    pub fn show(&mut self, ui: &mut Ui) {
        for pane in &mut self.panes {
            if pane.highlight.is_none() && pane.note.is_none() {
                pane.highlight = Some(Highlight::start(
                    pane.text.clone(),
                    &pane.path,
                    ui.visuals().dark_mode,
                    ui.ctx().clone(),
                ));
            }
        }
        self.toolbar(ui);
        ui.separator();
        match self.mode {
            ViewMode::SideBySide => self.side_by_side(ui),
            ViewMode::Unified => self.unified(ui),
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui
                .button("Previous change")
                .on_hover_text("Shift+F7")
                .clicked()
            {
                self.step(false);
            }
            if ui.button("Next change").on_hover_text("F7").clicked() {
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
            egui::ComboBox::from_label("Whitespace")
                .selected_text(match self.options.whitespace {
                    Whitespace::Exact => "Compare whitespace",
                    Whitespace::Trim => "Trim whitespace",
                    Whitespace::Ignore => "Ignore whitespace",
                })
                .show_ui(ui, |ui| {
                    let w = &mut self.options.whitespace;
                    ui.selectable_value(w, Whitespace::Exact, "Compare whitespace");
                    ui.selectable_value(w, Whitespace::Trim, "Trim whitespace");
                    ui.selectable_value(w, Whitespace::Ignore, "Ignore whitespace");
                });
            ui.checkbox(&mut self.options.ignore_line_endings, "Ignore line endings");
            if self.options != before {
                self.recompute();
            }
            ui.separator();
            ui.selectable_value(&mut self.mode, ViewMode::SideBySide, "Side by side");
            ui.selectable_value(&mut self.mode, ViewMode::Unified, "Unified");
            if self.diff.line_endings_differ && self.options.ignore_line_endings {
                ui.separator();
                ui.weak("Line endings differ");
            }
        });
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

    fn side_by_side(&mut self, ui: &mut Ui) {
        let font = FontId::monospace(FONT_SIZE);
        let line_height = ui.fonts_mut(|f| f.row_height(&font));
        let digit_width = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let palette = Palette::new(ui.visuals().dark_mode);

        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let header_height = line_height + 6.0;
        let body = Rect::from_min_max(pos2(rect.left(), rect.top() + header_height), rect.max);
        let pane_width = ((body.width() - OVERVIEW_WIDTH - MIDDLE_WIDTH) / 2.0).max(0.0);
        let left_rect = Rect::from_min_size(body.min, vec2(pane_width, body.height()));
        let middle = Rect::from_min_size(left_rect.right_top(), vec2(MIDDLE_WIDTH, body.height()));
        let right_rect = Rect::from_min_size(middle.right_top(), vec2(pane_width, body.height()));
        let overview =
            Rect::from_min_size(right_rect.right_top(), vec2(OVERVIEW_WIDTH, body.height()));
        let visible = body.height() / line_height;

        self.handle_input(
            ui,
            &response,
            middle.center().x,
            overview,
            visible,
            line_height,
        );

        let painter = ui.painter_at(rect);
        for (side, pane_rect) in [(Side::Left, left_rect), (Side::Right, right_rect)] {
            let pane = &self.panes[side_index(side)];
            let header = Rect::from_min_size(
                pos2(pane_rect.left(), rect.top()),
                vec2(pane_rect.width(), header_height),
            );
            let header_painter = ui.painter_at(header);
            let label = format!("{}   {}", pane.label, pane.info);
            header_painter.text(
                header.left_center() + vec2(6.0, 0.0),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(FONT_SIZE),
                ui.visuals().strong_text_color(),
            );
            self.draw_pane(
                ui,
                side,
                pane_rect,
                &font,
                line_height,
                digit_width,
                &palette,
            );
        }
        self.draw_connectors(&painter, middle, line_height, &palette);
        self.draw_overview(
            &painter,
            overview,
            visible,
            &palette,
            ui.visuals().text_color(),
        );
    }

    fn handle_input(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        split_x: f32,
        overview: Rect,
        visible: f32,
        line_height: f32,
    ) {
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let mut master = None;
        if response.hovered() {
            let delta = ui.input(|i| i.smooth_scroll_delta);
            let side = match pointer {
                Some(p) if p.x >= split_x => Side::Right,
                _ => Side::Left,
            };
            if delta.y != 0.0 {
                self.offsets[side_index(side)] -= delta.y / line_height;
                master = Some(side);
            }
            if delta.x != 0.0 {
                self.horizontal = (self.horizontal - delta.x).max(0.0);
            }
        }
        if response.is_pointer_button_down_on()
            && let Some(p) = ui.input(|i| i.pointer.interact_pos())
            && overview.contains(p)
        {
            let fraction = (p.y - overview.top()) / overview.height();
            self.offsets[1] = fraction * self.blocks.right_len as f32 - visible / 2.0;
            master = Some(Side::Right);
        }

        ui.input(|i| {
            let page = (visible - 1.0).max(1.0);
            if i.key_pressed(Key::PageDown) {
                self.offsets[0] += page;
                master = Some(Side::Left);
            }
            if i.key_pressed(Key::PageUp) {
                self.offsets[0] -= page;
                master = Some(Side::Left);
            }
            if i.modifiers.command && i.key_pressed(Key::Home) {
                self.offsets[0] = 0.0;
                master = Some(Side::Left);
            }
            if i.modifiers.command && i.key_pressed(Key::End) {
                self.offsets[0] = self.blocks.left_len as f32;
                master = Some(Side::Left);
            }
        });
        let (f7, shift) = ui.input(|i| (i.key_pressed(Key::F7), i.modifiers.shift));
        if f7 {
            self.step(!shift);
        }
        if let Some(target) = self.pending_jump.take() {
            self.offsets[0] = self.blocks.start(target, Side::Left) as f32 - visible / 3.0;
            master = Some(Side::Left);
        }
        if let Some(master) = master {
            let m = side_index(master);
            let lens = [self.blocks.left_len, self.blocks.right_len];
            self.offsets[m] = clamp_offset(self.offsets[m], lens[m], visible);
            let follow = follow_offset(&self.blocks, master, self.offsets[m], visible);
            self.offsets[1 - m] = clamp_offset(follow, lens[1 - m], visible);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pane(
        &self,
        ui: &Ui,
        side: Side,
        rect: Rect,
        font: &FontId,
        line_height: f32,
        digit_width: f32,
        palette: &Palette,
    ) {
        let pane = &self.panes[side_index(side)];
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
        let digits = pane.lines.len().max(1).to_string().len() as f32;
        let gutter_width = digits * digit_width + 2.0 * GUTTER_PADDING;
        let gutter = Rect::from_min_size(rect.min, vec2(gutter_width, rect.height()));
        let text_rect =
            Rect::from_min_max(pos2(gutter.right() + GUTTER_PADDING, rect.top()), rect.max);
        painter.rect_filled(gutter, 0.0, palette.gutter);
        let text_painter = ui.painter_at(text_rect);

        let offset = self.offsets[side_index(side)];
        let styles = pane.highlight.as_ref().and_then(Highlight::get);
        let first = offset.floor().max(0.0) as usize;
        let rows = (rect.height() / line_height).ceil() as usize + 1;
        for line in first..(first + rows).min(pane.lines.len()) {
            let y = rect.top() + (line as f32 - offset) * line_height;
            let hunk = self.blocks.at(side, line as u32);
            if let Some(index) = hunk {
                let color = palette.block(self.blocks.kind(index));
                painter.rect_filled(
                    Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), line_height)),
                    0.0,
                    color,
                );
            }
            painter.text(
                pos2(gutter.right() - GUTTER_PADDING, y),
                Align2::RIGHT_TOP,
                (line + 1).to_string(),
                font.clone(),
                palette.line_number,
            );
            let word_color =
                hunk.map_or(Color32::TRANSPARENT, |i| palette.word(self.blocks.kind(i)));
            let job = line_job(
                pane.line(line),
                styles
                    .as_ref()
                    .and_then(|s| s.get(line))
                    .map_or(&[][..], Vec::as_slice),
                pane.words
                    .get(&(line as u32))
                    .map_or(&[][..], Vec::as_slice),
                word_color,
                palette.text,
                font,
            );
            let galley = text_painter.layout_job(job);
            text_painter.galley(
                pos2(text_rect.left() - self.horizontal, y),
                galley,
                palette.text,
            );
        }

        // A hunk with no lines on this side is a line between two lines.
        for index in 0..self.blocks.hunks.len() {
            let (left, right) = &self.blocks.hunks[index];
            let range = if side == Side::Left { left } else { right };
            if range.is_empty() {
                let y = rect.top() + (range.start as f32 - offset) * line_height;
                if rect.y_range().contains(y) {
                    painter.hline(
                        rect.x_range(),
                        y,
                        Stroke::new(2.0, palette.word(self.blocks.kind(index))),
                    );
                }
            }
        }
    }

    /// Draws curved bands that join each hunk on the left to the same hunk on the right.
    fn draw_connectors(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        line_height: f32,
        palette: &Palette,
    ) {
        let painter = painter.with_clip_rect(rect);
        let y = |side: Side, line: u32| {
            rect.top() + (line as f32 - self.offsets[side_index(side)]) * line_height
        };
        const STEPS: usize = 12;
        for index in 0..self.blocks.hunks.len() {
            let (left, right) = &self.blocks.hunks[index];
            let (lt, lb) = (y(Side::Left, left.start), y(Side::Left, left.end));
            let (rt, rb) = (y(Side::Right, right.start), y(Side::Right, right.end));
            if lb.max(rb) < rect.top() || lt.min(rt) > rect.bottom() {
                continue;
            }
            let kind = self.blocks.kind(index);
            let fill = palette.block(kind);
            let edge = palette.word(kind);
            let point = |t: f32, from: f32, to: f32| {
                let s = t * t * (3.0 - 2.0 * t);
                pos2(rect.left() + t * rect.width(), from + s * (to - from))
            };
            let mut top_edge = Vec::with_capacity(STEPS + 1);
            let mut bottom_edge = Vec::with_capacity(STEPS + 1);
            for step in 0..=STEPS {
                let t = step as f32 / STEPS as f32;
                top_edge.push(point(t, lt, rt));
                bottom_edge.push(point(t, lb, rb));
            }
            let mut mesh = egui::Mesh::default();
            for (top, bottom) in top_edge.iter().zip(&bottom_edge) {
                mesh.colored_vertex(*top, fill);
                mesh.colored_vertex(*bottom, fill);
            }
            for step in 0..STEPS as u32 {
                let i = step * 2;
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i + 1, i + 3, i + 2);
            }
            painter.add(Shape::mesh(mesh));
            painter.add(Shape::line(top_edge, Stroke::new(1.0, edge)));
            painter.add(Shape::line(bottom_edge, Stroke::new(1.0, edge)));
        }
    }

    /// Draws change markers for the whole right file and a box for the visible part.
    fn draw_overview(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        visible: f32,
        palette: &Palette,
        frame_color: Color32,
    ) {
        let total = self.blocks.right_len.max(1) as f32;
        let y = |line: f32| rect.top() + line / total * rect.height();
        for index in 0..self.blocks.hunks.len() {
            let (_, right) = &self.blocks.hunks[index];
            let top = y(right.start as f32);
            let bottom = y(right.end as f32).max(top + 2.0);
            painter.rect_filled(
                Rect::from_x_y_ranges(rect.left() + 2.0..=rect.right() - 2.0, top..=bottom),
                0.0,
                palette.word(self.blocks.kind(index)),
            );
        }
        let top = y(self.offsets[1]);
        let bottom = y(self.offsets[1] + visible).min(rect.bottom());
        painter.rect_stroke(
            Rect::from_x_y_ranges(rect.x_range(), top..=bottom),
            0.0,
            Stroke::new(1.0, frame_color.gamma_multiply(0.6)),
            egui::StrokeKind::Inside,
        );
    }

    fn unified(&mut self, ui: &mut Ui) {
        let font = FontId::monospace(FONT_SIZE);
        let line_height = ui.fonts_mut(|f| f.row_height(&font));
        let digit_width = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let palette = Palette::new(ui.visuals().dark_mode);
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

        let painter = ui.painter_at(rect);
        let digits = self.panes[0]
            .lines
            .len()
            .max(self.panes[1].lines.len())
            .max(1)
            .to_string()
            .len() as f32;
        let number_width = digits * digit_width + GUTTER_PADDING;
        let gutter = Rect::from_min_size(
            rect.min,
            vec2(2.0 * number_width + GUTTER_PADDING, rect.height()),
        );
        let text_rect =
            Rect::from_min_max(pos2(gutter.right() + GUTTER_PADDING, rect.top()), rect.max);
        painter.rect_filled(gutter, 0.0, palette.gutter);
        let text_painter = ui.painter_at(text_rect);
        let styles = [
            self.panes[0].highlight.as_ref().and_then(Highlight::get),
            self.panes[1].highlight.as_ref().and_then(Highlight::get),
        ];

        let first = self.unified_offset.floor().max(0.0) as usize;
        let count = (rect.height() / line_height).ceil() as usize + 1;
        for index in first..(first + count).min(self.rows.len()) {
            let row = self.rows[index];
            let y = rect.top() + (index as f32 - self.unified_offset) * line_height;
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
                (RowKind::Added, _, Some(r)) => (1, r),
                (_, Some(l), _) => (0, l),
                _ => continue,
            };
            let pane = &self.panes[side];
            let words = if row.kind == RowKind::Context {
                &[][..]
            } else {
                pane.words.get(&line).map_or(&[][..], Vec::as_slice)
            };
            let job = line_job(
                pane.line(line as usize),
                styles[side]
                    .as_ref()
                    .and_then(|s| s.get(line as usize))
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

fn side_index(side: Side) -> usize {
    match side {
        Side::Left => 0,
        Side::Right => 1,
    }
}
