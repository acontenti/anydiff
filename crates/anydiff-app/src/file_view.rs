use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use anydiff_core::content::{encode, missing_character};
use anydiff_core::diff::{diff_aligned, line_changes, split_lines};
use anydiff_core::merge::push_conflict;
use anydiff_core::{
    ChunkKind, DiffOptions, IgnoredDifferences, Locator, Merge, MergeChunk, MovedBlock, TextDiff,
    TextFormat, Whitespace, moved_blocks,
};
use egui::epaint::text::cursor::CCursor;
use egui::text::Galley;
use egui::{
    Align2, Color32, Event, EventFilter, FontId, Key, Modifiers, Rect, Sense, Shape, Stroke, Ui,
    pos2, vec2,
};
use regex::Regex;

use crate::binary_view::BinaryView;
use crate::blame_column::{BlameColumns, WIDTH_IN_DIGITS};
use crate::colors::Palette;
use crate::commands::{Command, system_keys};
use crate::editor::{Editor, Motion, Selection, TextChange, TrackedEdit};
use crate::find::{FindBar, FindOptions, option_buttons};
use crate::highlight::LineStyles;
use crate::layout::{Blocks, HunkKind, Side, clamp_offset, follow_offset};
use crate::merge_file::{Block, Choice, Followed, Written};
use crate::notice::Notice;
use crate::pane::{FileInput, Pane, SaveError, SaveOptions};
use crate::text::{byte_at_expanded, expanded_index, galley_index, line_job};
use crate::toolbar::Rows;
use crate::tools::{NARROW_TOOLBAR, Tool, Tools, button_text};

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
    /// Unchanged lines that are hidden, from `left` and `right` on. A click shows them.
    Fold(u32),
}

/// Background of the matches of the search.
pub(crate) const MATCH_COLOR: Color32 =
    Color32::from_rgba_unmultiplied_const(0xd0, 0xa0, 0x20, 0x70);

/// Unchanged lines that stay around each change when the others are collapsed.
const FOLD_CONTEXT: u32 = 3;

/// Which views collapse the unchanged lines away from changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Collapse {
    pub side_by_side: bool,
    pub unified: bool,
}

impl Default for Collapse {
    fn default() -> Self {
        Collapse {
            side_by_side: false,
            unified: true,
        }
    }
}

/// A run of unchanged lines that is collapsed: its lines on each side. Changes that do not count
/// can make them more on one side.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fold {
    left: Range<u32>,
    right: Range<u32>,
}

impl Fold {
    /// The lines of the fold in a pane.
    fn range(&self, pane: usize) -> Range<u32> {
        [&self.left, &self.right][pane].clone()
    }
}

/// Where a line goes with the changes from an old text to a new one. A line of a changed block
/// goes to the same place in the block.
fn follow_line(changes: &[(Range<u32>, Range<u32>)], line: u32) -> u32 {
    let next = changes.partition_point(|(old, _)| old.end <= line);
    match changes.get(next) {
        Some((old, new)) if old.contains(&line) => (new.start + line - old.start).min(new.end),
        _ => match next.checked_sub(1).map(|index| &changes[index]) {
            Some((old, new)) => line - old.end + new.end,
            None => line,
        },
    }
}

/// Pairs of a left and a right line that the user put side by side, in order.
type Aligned = Vec<(u32, u32)>;

/// How many states of the texts keep their aligned lines for undo.
const ALIGNED_STATES: usize = 100;

fn hash_of(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A line of the unified view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    kind: RowKind,
    left: Option<u32>,
    right: Option<u32>,
}

impl Row {
    /// The side with the text of the row: the active one for an unchanged line.
    fn side(&self, active: usize) -> usize {
        match self.kind {
            RowKind::Removed => 0,
            RowKind::Added => 1,
            // A line that does not count as a change can be on the left only.
            RowKind::Context if self.right.is_none() => 0,
            RowKind::Context | RowKind::Fold(_) => active,
        }
    }

    fn line(&self, side: usize) -> Option<usize> {
        [self.left, self.right][side].map(|line| line as usize)
    }
}

/// A match in a row of the unified view. The range is that of the bytes in the line.
#[derive(Debug, Clone)]
struct UnifiedMatch {
    row: usize,
    side: usize,
    line: usize,
    range: Range<usize>,
}

/// A scroll bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bar {
    /// The overview at the left, 0, or at the right, 1.
    Overview(usize),
    /// The horizontal bar under a pane.
    Horizontal(usize),
}

/// A scroll bar on the screen. `content`, `visible` and `scroll` are rows for an overview and
/// points for a horizontal bar.
struct BarArea {
    bar: Bar,
    rect: Rect,
    content: f32,
    visible: f32,
    scroll: f32,
}

impl BarArea {
    /// The place of a point along the bar, as an offset in the content.
    fn content_at(&self, point: egui::Pos2) -> f32 {
        let fraction = match self.bar {
            Bar::Overview(_) => (point.y - self.rect.top()) / self.rect.height(),
            Bar::Horizontal(_) => (point.x - self.rect.left()) / self.rect.width(),
        };
        fraction * self.content
    }
}

/// A press on a scroll bar, until the button is released, wherever the pointer goes.
#[derive(Debug, Clone, Copy)]
struct BarPress {
    bar: Bar,
    /// Where the button was pressed.
    origin: egui::Pos2,
    /// The scroll of the bar at the press.
    scroll: f32,
    /// The press was on the box of the visible part.
    on_thumb: bool,
    /// The pointer moved, so this is a drag and not a click.
    dragged: bool,
}

/// A question shown in a dialog, about a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialog {
    Conflict(usize),
    /// The file of the result of a merge that is not the first one saved there.
    Replace(usize),
    Lossy(usize),
    /// The encoding of the file does not have this character.
    Encoding(usize, char),
}

/// The blocks between pane `k` and pane `k + 1`, where `Side::Left` is pane `k`.
/// Every link has one block for each change, so a change has the same index in all of them.
#[derive(Debug, Clone, Default)]
struct Link {
    blocks: Blocks,
    kinds: Vec<HunkKind>,
    /// False for a block that the link does not draw, such as a merge change of the other side only.
    /// It still keeps the panes aligned.
    shown: Vec<bool>,
}

impl Link {
    fn from_blocks(blocks: Blocks) -> Link {
        let count = blocks.hunks.len();
        Link {
            kinds: (0..count).map(|h| blocks.kind(h)).collect(),
            shown: vec![true; count],
            blocks,
        }
    }
}

/// How the text of a file view is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Display {
    /// Show a dot for each space and an arrow for each tab.
    pub whitespace: bool,
    /// Columns from one tab stop to the next.
    pub tab_width: usize,
    /// Break long lines at the width of their pane.
    pub wrap: bool,
    /// Scroll the sides together, so that the changes stay side by side.
    pub sync_scroll: bool,
    /// Give the lines that moved a color of their own.
    pub moved_lines: bool,
}

impl Default for Display {
    fn default() -> Self {
        Display {
            whitespace: false,
            tab_width: 4,
            wrap: false,
            sync_scroll: true,
            moved_lines: true,
        }
    }
}

/// The comparison of two texts.
struct Compared {
    diff: TextDiff,
    moved: Vec<MovedBlock>,
    /// What differs without a visible change. None if there are changes.
    ignored: Option<IgnoredDifferences>,
}

impl Compared {
    /// Compares two texts, with the pairs of `aligned` lines side by side.
    fn new(left: &str, right: &str, options: &DiffOptions, aligned: &[(u32, u32)]) -> Compared {
        let diff = diff_aligned(left, right, options, aligned);
        Compared {
            moved: moved_blocks(left, right, &diff.hunks, options),
            ignored: (diff.hunks.is_empty())
                .then(|| IgnoredDifferences::new(left, right, &diff, options)),
            diff,
        }
    }
}

/// The choices of the changes of a merge, and their ranges in the result.
type MergePoint = (Vec<[Choice; 2]>, Vec<Range<usize>>);

/// A three-way merge: left, result and right panes.
struct MergeState {
    /// The chunks that are not equal: the changes.
    changes: Vec<MergeChunk>,
    /// Byte range of each change in the result, kept up to date while the result changes.
    ranges: Vec<Range<usize>>,
    /// The choice for the left and the right side of each change.
    /// The result starts as the base, with every change open.
    choices: Vec<[Choice; 2]>,
    /// The base, whose lines a change gets back when its choices are undone.
    base: String,
    base_lines: Vec<Range<usize>>,
    /// Conflicts left when the result was last saved. None before the first save.
    saved_unresolved: Option<usize>,
    /// The version of the text of the result when the merge opened.
    opened_version: u64,
    /// `choices` and `ranges` at each depth of the undo history of the result, so that undo and
    /// redo bring back what was chosen and where.
    history: Vec<MergePoint>,
    /// The change whose lines a choice replaces now. The edit is part of it.
    taking: Option<usize>,
    /// The edits decide nothing: they come from the file on disk, which another program changed,
    /// or from Replace all.
    reloading: bool,
    /// Where the changes that wait are in the result after the file on disk changed.
    placed: Vec<(usize, Range<usize>)>,
    /// Several choices are one step of the history. It is kept after the last one.
    grouping: bool,
    /// The count of undo and redo moves of the result that `history` follows.
    seen_moves: u64,
}

impl MergeState {
    /// The changes of `merge`, with their ranges in `base`, the text that the result starts with.
    fn new(merge: Merge, base: &str) -> MergeState {
        let base_lines = crate::text::line_ranges(base);
        let changes: Vec<MergeChunk> = merge
            .chunks
            .into_iter()
            .filter(|chunk| chunk.kind != ChunkKind::Equal)
            .collect();
        let choices: Vec<[Choice; 2]> = changes.iter().map(|c| Self::open(c.kind)).collect();
        let mut state = MergeState {
            ranges: Vec::new(),
            history: Vec::new(),
            taking: None,
            reloading: false,
            placed: Vec::new(),
            grouping: false,
            choices,
            changes,
            base: base.to_string(),
            base_lines,
            saved_unresolved: None,
            opened_version: 0,
            seen_moves: 0,
        };
        state.ranges = state
            .changes
            .iter()
            .map(|c| state.base_offset(c.base.start)..state.base_offset(c.base.end))
            .collect();
        state.history = vec![(state.choices.clone(), state.ranges.clone())];
        state
    }

    /// The choices of a change that waits: open on the sides that changed.
    fn open(kind: ChunkKind) -> [Choice; 2] {
        match kind {
            ChunkKind::Left => [Choice::Open, Choice::Closed],
            ChunkKind::Right => [Choice::Closed, Choice::Open],
            _ => [Choice::Open, Choice::Open],
        }
    }

    /// Byte offset of the start of a line of the base, or its end.
    fn base_offset(&self, line: u32) -> usize {
        self.base_lines
            .get(line as usize)
            .map_or(self.base.len(), |r| r.start)
    }

    /// Takes the edits of the result that come from the file on disk. `followed` is there if the
    /// file had changes that wait.
    fn follow_disk(&mut self, followed: Option<Followed>) {
        self.reloading = true;
        let Some(followed) = followed else {
            return;
        };
        for change in followed.closed {
            self.choices[change] = [Choice::Closed; 2];
        }
        for (change, choices, range) in followed.open {
            self.choices[change] = choices;
            self.placed.push((change, range));
        }
    }

    /// The lines of the base of a change.
    fn base_text(&self, change: usize) -> &str {
        let lines = &self.changes[change].base;
        &self.base[self.base_offset(lines.start)..self.base_offset(lines.end)]
    }

    /// True if no side of a change waits for a choice.
    fn resolved(&self, change: usize) -> bool {
        !self.choices[change].contains(&Choice::Open)
    }

    /// Keeps `choices` and `ranges` as the state of the undo history at `depth`.
    fn record(&mut self, depth: usize) {
        if self.grouping {
            return;
        }
        self.history.truncate(depth);
        while self.history.len() < depth {
            let last = self.history.last().cloned().unwrap_or_default();
            self.history.push(last);
        }
        self.history
            .push((self.choices.clone(), self.ranges.clone()));
    }

    /// Follows the undo history of the result: after undo or redo, the choices and ranges are those
    /// of that point of the history; after new edits, the state is kept for their point.
    fn follow_history(&mut self, depth: usize, moves: u64, edited: bool) {
        if moves != self.seen_moves {
            self.seen_moves = moves;
            if let Some((choices, ranges)) = self.history.get(depth) {
                self.choices.clone_from(choices);
                self.ranges.clone_from(ranges);
            }
        } else if edited {
            self.record(depth);
        }
    }

    /// Changes that wait for a choice on a side.
    fn unresolved(&self) -> usize {
        (0..self.changes.len())
            .filter(|&c| !self.resolved(c))
            .count()
    }

    /// Conflicts that wait for a choice on a side.
    fn conflicts(&self) -> usize {
        (0..self.changes.len())
            .filter(|&c| self.changes[c].kind == ChunkKind::Conflict && !self.resolved(c))
            .count()
    }

    /// Moves the ranges with the edits of the result, oldest first.
    fn apply_all(&mut self, edits: Vec<TrackedEdit>, text_len: usize) {
        let place = |edit: &TrackedEdit| match edit.change {
            TextChange::Replace { at, removed, .. } => Some(at..at + removed),
            _ => None,
        };
        // The edits of Replace all go from the last match to the first.
        let backwards = self.taking.is_none()
            && edits
                .windows(2)
                .all(|pair| match (place(&pair[0]), place(&pair[1])) {
                    (Some(later), Some(earlier)) => earlier.end <= later.start,
                    _ => false,
                });
        if edits.len() < 2 || !backwards {
            let all = 0..self.ranges.len();
            for edit in edits {
                self.apply(edit, text_len, all.clone());
            }
            return;
        }
        // Each edit looks only at the changes that it can touch. Those after it also move with
        // every edit that follows, and they move once, by the sum.
        let mut moved = vec![0; self.ranges.len()];
        let mut end = self.ranges.len();
        let mut sum = 0_isize;
        for edit in edits {
            let Some(at) = place(&edit) else {
                continue;
            };
            while end > 0 && self.ranges[end - 1].start > at.end {
                end -= 1;
                moved[end] = sum;
            }
            let mut start = end;
            while start > 0 && self.ranges[start - 1].end >= at.start {
                start -= 1;
            }
            if let TextChange::Replace {
                removed, inserted, ..
            } = edit.change
            {
                sum += inserted as isize - removed as isize;
            }
            self.apply(edit, text_len, start..end);
        }
        for (range, before) in self.ranges[end..].iter_mut().zip(&moved[end..]) {
            let by = sum - before;
            *range = range.start.saturating_add_signed(by)..range.end.saturating_add_signed(by);
        }
    }

    /// Moves the ranges of some changes with an edit of the result. A change that an edit of the
    /// user touches is done. Text next to a change is no part of it.
    fn apply(&mut self, edit: TrackedEdit, text_len: usize, among: Range<usize>) {
        let TextChange::Replace {
            at,
            removed,
            inserted,
        } = edit.change
        else {
            // Another text took the place of the result.
            self.ranges.fill(text_len..text_len);
            return;
        };
        let old_end = at + removed;
        let shift = |p: usize| p - removed + inserted;
        // Where a place goes that the edit removed, for the start and for the end of a range:
        // the new text is outside.
        let start_after = |p: usize| {
            if p >= old_end {
                shift(p)
            } else {
                at + inserted
            }
        };
        // Text at the end of a change became a part of it: the changes after it move on.
        let mut taken_in = false;
        let ranges = self.ranges[among.clone()].iter_mut();
        let choices = &mut self.choices[among.clone()];
        for (i, (range, choices)) in among.zip(ranges.zip(choices)) {
            let (start, end) = (range.start, range.end);
            if taken_in {
                *range = shift(start)..shift(end);
                continue;
            }
            // At the end of a last line without a line break, text goes on in that line.
            let on_last_line = at == end && start < end && !edit.at_line_start;
            // Whole lines before the first line of a change
            let before = removed == 0 && at == start && start < end && edit.ends_line;
            let touched = if removed == 0 {
                (start <= at && at < end && !before) || on_last_line
            } else {
                (at < end && old_end > start) || on_last_line
            };
            if let Some(taking) = self.taking {
                // The lines of the choice go between the changes before and after it. They can
                // take a part of these where an edit joined their lines.
                if touched && i != taking {
                    *choices = [Choice::Closed; 2];
                }
                *range = match i.cmp(&taking) {
                    std::cmp::Ordering::Less => start.min(at)..end.min(at),
                    std::cmp::Ordering::Equal => start.min(at)..start_after(end),
                    std::cmp::Ordering::Greater => start_after(start)..start_after(end),
                };
                continue;
            }
            if touched && !self.reloading {
                *choices = [Choice::Closed; 2];
            }
            *range = if before {
                shift(start)..shift(end)
            } else if touched && start <= at && old_end <= end {
                // An edit inside the change
                taken_in = at == end;
                start..shift(end)
            } else {
                let new_start = if start <= at {
                    start
                } else {
                    start_after(start)
                };
                let new_end = match () {
                    () if end <= at => end,
                    () if end >= old_end => shift(end),
                    () => at,
                };
                new_start..new_end.max(new_start)
            };
        }
    }
}

/// Starts `text` with a line break if it goes after a last line without one.
fn end_last_line(editor: &Editor, at: u32, text: &mut String, line_break: &str) {
    let before = editor.text();
    if at as usize >= editor.lines().len()
        && !before.is_empty()
        && !before.ends_with(['\n', '\r'])
        && !text.is_empty()
    {
        text.insert_str(0, line_break);
    }
}

/// Git takes UTF-16 files as binary.
fn is_utf16(format: &TextFormat) -> bool {
    format.encoding.output_encoding() != format.encoding
}

/// `1 change`, `2 changes`.
pub(crate) fn count_text(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

/// Width of the strip with change markers at the right edge.
const OVERVIEW_WIDTH: f32 = 12.0;
/// Height of the horizontal scroll bars.
const SCROLL_BAR_HEIGHT: f32 = 12.0;
/// How far the pointer moves before a press on a scroll bar is a drag.
const BAR_DRAG_START: f32 = 3.0;
/// Lines that a notch of a mouse wheel scrolls, as Windows does by default.
const WHEEL_LINES: f32 = 3.0;
/// Width of the band between two panes.
const MIDDLE_WIDTH: f32 = 64.0;
/// Width of the straight part of each band next to each pane, which holds the copy buttons.
/// Blocks of one side never overlap, so no other band crosses a button there.
const BAND_FLAT: f32 = 20.0;
/// Width of a button of a merge band.
const MERGE_BUTTON_WIDTH: f32 = 16.0;
/// Width of the straight part of a merge band next to its left or right side, which holds two
/// buttons: a cross or an undo mark at the edge, and an arrow.
const MERGE_BAND_FLAT: f32 = 2.0 * MERGE_BUTTON_WIDTH + 4.0;
/// Width of the straight part of a merge band next to the result, which holds no button:
/// the margin of the line numbers already keeps the band apart from them.
const MERGE_RESULT_FLAT: f32 = 0.0;
/// Lines wrap by themselves in a comparison with a line longer than this, in columns.
const AUTO_WRAP_COLUMNS: usize = 1000;
/// Width of the curve of a band: the same as between the two sides of a comparison.
const BAND_CURVE: f32 = MIDDLE_WIDTH - 2.0 * BAND_FLAT;
/// Width between the panes of a merge. Its buttons are all next to the left or right side.
const MERGE_MIDDLE_WIDTH: f32 = MERGE_BAND_FLAT + BAND_CURVE + MERGE_RESULT_FLAT;
/// Radius of the corners where a block ends.
const BLOCK_RADIUS: f32 = 4.0;
/// Margin of the line numbers in their column, on the side of the text.
const GUTTER_PADDING: f32 = 6.0;
/// Margin of the text inside its pane: next to the line numbers and at the edges.
const TEXT_MARGIN: f32 = 4.0;
/// Margin of the line numbers on the side of the band, where a smaller one suffices.
const GUTTER_EDGE: f32 = 4.0;
/// Texts up to this size together are compared again at once after an edit.
/// Larger texts are compared on a background thread.
const SYNC_DIFF_BYTES: usize = 256 * 1024;

/// Geometry of the side by side view in the current frame.
struct Geometry {
    /// The rows of the headers, 1 or 2.
    header_rows: usize,
    panes: Vec<Rect>,
    texts: Vec<Rect>,
    /// Line number columns: at the right edge of the first pane and at the left edge of the others.
    gutters: Vec<Rect>,
    /// The author and date of the lines, between the line numbers and the text.
    blames: Vec<Option<Rect>>,
    /// A second line number column at the right edge of a pane between two others.
    right_gutters: Vec<Option<Rect>>,
    /// The band between pane `k` and pane `k + 1`.
    middles: Vec<Rect>,
    /// Vertical scroll bars with change markers: left of the first pane, right of the last pane.
    overviews: [Rect; 2],
    /// Horizontal scroll bars under the text of each pane.
    horizontal_bars: Vec<Rect>,
    line_height: f32,
    digit_width: f32,
    visible: f32,
}

/// The matches of the find bar, with their side, for the texts and the query that they are of.
struct Found {
    query: String,
    options: FindOptions,
    unified: bool,
    active: usize,
    versions: Vec<u64>,
    diff_versions: [u64; 2],
    matches: Vec<(usize, Range<usize>)>,
}

/// The bar of Ctrl+G: a line, or a line and a column, of the active side.
struct GoToBar {
    text: String,
    focus: bool,
}

/// Reads `LINE` or `LINE:COLUMN`, counted from 1, as a line and a column counted from 0.
fn parse_line_column(text: &str) -> Option<(usize, usize)> {
    let (line, column) = match text.trim().split_once([':', ',']) {
        Some((line, column)) => (line.trim(), Some(column.trim())),
        None => (text.trim(), None),
    };
    let line: usize = line.parse().ok()?;
    let column: usize = match column {
        Some(column) if !column.is_empty() => column.parse().ok()?,
        _ => 1,
    };
    Some((line.max(1) - 1, column.max(1) - 1))
}

pub struct FileView {
    /// Two panes for a comparison, or left, result and right for a merge.
    panes: Vec<Pane>,
    options: DiffOptions,
    /// The comparison of two panes. Empty for a merge.
    diff: TextDiff,
    /// The lines that `diff` removes at one place and adds at another.
    moved: Vec<MovedBlock>,
    /// What differs in two texts without a visible change. None if there are changes.
    ignored: Option<IgnoredDifferences>,
    /// The top of the texts on the screen, side by side.
    text_top: f32,
    /// The names of ours, the base and theirs, for a binary file with a conflict.
    conflict_titles: Option<[String; 3]>,
    /// One link between each two neighbor panes.
    links: Vec<Link>,
    merge: Option<MergeState>,
    /// Editor version of the merge result that the links show.
    merge_version: u64,
    rows: Vec<Row>,
    /// Counts the times `rows` was built, for `unified_starts`.
    rows_built: u64,
    /// With line wrap: the first screen row of each row of the unified view, and the count of
    /// screen rows at the end.
    unified_starts: Option<Vec<u32>>,
    /// What `unified_starts` was worked out for: `rows_built`, the versions of the texts,
    /// the columns and the tab width.
    unified_key: (u64, u64, u64, usize, usize),
    pub collapse: Collapse,
    /// Whitespace marks, width of a tab, line wrap and scrolling together.
    display: Display,
    /// Align the other sides with the active one in the next frame.
    align_sides: bool,
    /// Lines wrap without the option, as a line is longer than `AUTO_WRAP_COLUMNS`.
    /// The option of the menu turns it off for this view.
    auto_wrap: bool,
    /// Left lines that stay visible when unchanged lines are collapsed, in order and apart.
    opened: Vec<Range<u32>>,
    /// The commits of the lines, while they are shown.
    blame: Option<BlameColumns>,
    /// Where the two files are, for their blame. The app sets it.
    pub file_sides: Option<[Locator; 2]>,
    /// The versions of the file that a click on the blame compares. The app takes them.
    pub commit_request: Option<[Locator; 2]>,
    aligned: Aligned,
    /// The aligned lines of earlier states of the texts, by the hashes of both, so that undo
    /// brings them back.
    aligned_states: std::collections::VecDeque<([u64; 2], Aligned)>,
    /// The pane and the line that wait for a line of the other pane to go with.
    aligning: Option<(usize, u32)>,
    /// The version of each text that `opened`, `aligned` and `aligning` are of, and the text if
    /// any of them has lines.
    lines_of: [(u64, Arc<str>); 2],
    /// The cursor has to be looked for in the collapsed lines after an edit.
    check_cursor: bool,
    /// Another program changed a file since the last comparison.
    reloaded: bool,
    /// The changed blocks of a comparison, with those that `DiffOptions::ignore_lines` leaves
    /// out. The lines between them are equal, one by one.
    all_blocks: Vec<(Range<u32>, Range<u32>)>,
    /// The collapsed lines of the side by side view.
    folds: Vec<Fold>,
    /// The button of the pointer was pressed on a collapsed run or on the blame, not on the text.
    press_off_text: bool,
    /// The cursor of each pane in the last frame.
    heads: Vec<usize>,
    /// Row of the unified view where each hunk starts.
    hunk_rows: Vec<usize>,
    pub mode: ViewMode,
    /// The first visible row of each pane, as a fraction: a line, or with line wrap a row of a
    /// line.
    offsets: Vec<f32>,
    /// With line wrap: the columns of a row, the same in every pane so that equal lines align.
    wrap_cols: Option<usize>,
    /// The scroll bar that the pointer pressed and still holds.
    bar_press: Option<BarPress>,
    /// Points that the wheel scrolled and that do not make a whole line yet, down if positive.
    wheel_rest: f32,
    /// With line wrap or collapsed lines: the first row of each line of each pane, and the count
    /// of rows at the end. The first line of a collapsed run has one row and the others have none.
    row_starts: Vec<Option<Vec<u32>>>,
    /// With line wrap: the rows of each line of each pane.
    row_counts: Vec<Option<Vec<u32>>>,
    /// What `row_counts` was worked out for: the version of each text, the columns, the tab width.
    rows_key: Vec<(u64, usize, usize)>,
    /// The `rows_built` that `row_starts` was worked out for, if lines are collapsed.
    folds_key: Option<u64>,
    unified_offset: f32,
    /// A row of the unified view to bring on the screen, with the match selected in it.
    unified_reveal: Option<usize>,
    horizontal: f32,
    current: Option<usize>,
    /// A change to scroll to in the next frame.
    pending_jump: Option<usize>,
    /// F7 went past the last change, or Shift+F7 before the first: true for forward.
    /// The app takes it, to go to the next or previous file.
    pub step_past_end: Option<bool>,
    /// A file was saved. The app takes it.
    pub saved: bool,
    /// Go to the first change, or the last one if false, once the texts are compared.
    end_jump: Option<bool>,
    /// The pane that gets the keyboard.
    active: usize,
    /// Scroll the active pane to its cursor in the next frame.
    reveal_cursor: bool,
    /// Editor versions of the two panes that `diff` was computed for.
    diff_versions: [u64; 2],
    diff_job: Option<Receiver<([u64; 2], Compared)>>,
    find: Option<FindBar>,
    /// The text had the focus in the last frame.
    text_focused: bool,
    /// The options of the find bar when it was closed.
    find_options: FindOptions,
    found: std::cell::RefCell<Option<Found>>,
    go_to: Option<GoToBar>,
    /// The view of files that are not text, shown in place of the panes.
    binary: Option<BinaryView>,
    /// The text of the pattern of ignored lines, as typed, and why it is not a pattern.
    ignore_text: String,
    ignore_error: Option<String>,
    /// Give the keyboard to the text in the next frame.
    focus_text: bool,
    /// Scroll the cursor to the upper third of the pane, not only into view, in the next frame.
    center_cursor: bool,
    dialog: Option<Dialog>,
    /// The answers to the questions about saving that came before `dialog`.
    save_options: SaveOptions,
    /// The next save asks first if it can replace the file of the result.
    replaces_file: bool,
    pub message: Option<String>,
    /// A side to change, 0 for the left and 1 for the right, and whether to open the chooser
    /// of a Git point at once. The app takes it.
    pub change_request: Option<(usize, bool)>,
    /// Buttons of the headers that act on the whole comparison. The app sets them.
    pub tools: Tools,
    /// The button of `tools` that the user clicked. The app takes it.
    pub tool_request: Option<Tool>,
    /// The change under the right click that opened the menu of the text, if any.
    menu_change: Option<usize>,
    /// The pane and the line under that click.
    menu_line: Option<(usize, u32)>,
    /// Pane and position of the cursor in the last frame, and when it got there.
    /// The cursor is shown without blinking for a moment after it moves.
    cursor_seen: (usize, usize, f64),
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
        let raw = |input: &FileInput| -> Option<std::sync::Arc<[u8]>> {
            match &input.content {
                Some(anydiff_core::Content::Binary(bytes)) => Some(bytes.as_slice().into()),
                Some(anydiff_core::Content::Text { text, .. }) => Some(text.as_bytes().into()),
                None => None,
            }
        };
        let is_binary =
            |input: &FileInput| matches!(input.content, Some(anydiff_core::Content::Binary(_)));
        let binary = (is_binary(&left) || is_binary(&right))
            .then(|| BinaryView::new(raw(&left), raw(&right)));
        let mut panes = vec![Pane::new(left, right_format), Pane::new(right, left_format)];
        // A side without line breaks gets the most common one of the other side.
        let [left_break, right_break] = [0, 1].map(|side: usize| panes[side].editor.line_break());
        panes[0].editor.set_line_break(right_break);
        panes[1].editor.set_line_break(left_break);
        let active = usize::from(panes[1].writable() || !panes[0].writable());
        let mut view = FileView::with_panes(panes, active);
        view.binary = binary;
        view.recompute_now();
        view
    }

    /// A merge of `left` and `right` into `result`, whose content is the base.
    /// The result starts as the base, and each change of `merge` waits to be applied.
    /// Left and right are read-only. The result is not saved yet.
    pub fn new_merge(
        left: FileInput,
        right: FileInput,
        mut result: FileInput,
        merge: Merge,
        options: DiffOptions,
    ) -> FileView {
        // The result can take the lines of every side.
        let lossless = [&left, &result, &right].iter().all(|input| {
            !matches!(
                input.content,
                Some(anydiff_core::Content::Text {
                    lossless: false,
                    ..
                })
            )
        });
        let (base, format) = match &result.content {
            Some(anydiff_core::Content::Text { format, .. }) => (merge.base.clone(), Some(*format)),
            _ => (String::new(), None),
        };
        result.content = Some(anydiff_core::Content::Text {
            text: base.clone(),
            format: format.unwrap_or(TextFormat {
                encoding: encoding_rs::UTF_8,
                bom: false,
                line_ending: anydiff_core::LineEnding::Lf,
            }),
            lossless,
        });
        // A base without line breaks, as an empty one, gives none for the lines of the sides.
        let sides_format = [&left, &right]
            .iter()
            .find_map(|input| match &input.content {
                Some(anydiff_core::Content::Text { format, .. })
                    if format.line_ending != anydiff_core::LineEnding::None =>
                {
                    Some(*format)
                }
                _ => None,
            });
        let read_only = |input: FileInput| FileInput {
            disk_path: None,
            ..input
        };
        let mut panes = vec![
            Pane::new(read_only(left), None),
            Pane::new(result, sides_format),
            Pane::new(read_only(right), None),
        ];
        if let Some(line_break) = merge.line_break {
            panes[1].editor.set_line_break(line_break);
        }
        panes[1].mark_unsaved();
        panes[1].editor.track_changes();
        let mut view = FileView::with_panes(panes, 1);
        view.options = options;
        view.merge = Some(MergeState::new(merge, &base));
        view.merge_version = u64::MAX;
        view.refresh_merge();
        let version = view.panes[1].editor.version();
        if let Some(merge) = &mut view.merge {
            merge.opened_version = version;
        }
        view
    }

    /// Shows a binary file as the two sides of a conflict, with the base between them if there is one.
    pub(crate) fn show_as_conflict(&mut self, titles: [String; 3], base: Option<Vec<u8>>) {
        if let Some(binary) = &mut self.binary {
            if let Some(base) = base {
                binary.set_base(titles[1].clone(), base.into());
            }
            self.conflict_titles = Some(titles);
        }
    }

    /// Asks before the result of a merge replaces a file that exists.
    pub(crate) fn ask_before_replacing(&mut self) {
        self.replaces_file = self.merge.is_some() && !self.panes[1].is_new_file();
    }

    fn with_panes(panes: Vec<Pane>, active: usize) -> FileView {
        let count = panes.len();
        let auto_wrap = panes
            .iter()
            .any(|pane| pane.max_columns() > AUTO_WRAP_COLUMNS);
        FileView {
            panes,
            options: DiffOptions::default(),
            diff: TextDiff {
                hunks: Vec::new(),
                ignored: Vec::new(),
                line_endings_differ: false,
                left_line_break: None,
            },
            moved: Vec::new(),
            ignored: None,
            text_top: 0.0,
            conflict_titles: None,
            links: vec![Link::default(); count - 1],
            merge: None,
            merge_version: 0,
            rows: Vec::new(),
            rows_built: 0,
            unified_starts: None,
            unified_key: (u64::MAX, 0, 0, 0, 0),
            collapse: Collapse::default(),
            display: Display::default(),
            align_sides: false,
            menu_change: None,
            menu_line: None,
            auto_wrap,
            opened: Vec::new(),
            blame: None,
            file_sides: None,
            commit_request: None,
            aligned: Vec::new(),
            aligned_states: std::collections::VecDeque::new(),
            aligning: None,
            lines_of: [(u64::MAX, "".into()), (u64::MAX, "".into())],
            check_cursor: false,
            reloaded: false,
            all_blocks: Vec::new(),
            folds: Vec::new(),
            press_off_text: false,
            heads: vec![0; count],
            hunk_rows: Vec::new(),
            mode: ViewMode::SideBySide,
            offsets: vec![0.0; count],
            wrap_cols: None,
            bar_press: None,
            wheel_rest: 0.0,
            row_starts: vec![None; count],
            row_counts: vec![None; count],
            rows_key: vec![(u64::MAX, 0, 0); count],
            folds_key: None,
            unified_offset: 0.0,
            unified_reveal: None,
            horizontal: 0.0,
            current: None,
            pending_jump: None,
            step_past_end: None,
            saved: false,
            end_jump: None,
            active,
            reveal_cursor: false,
            diff_versions: [u64::MAX; 2],
            diff_job: None,
            find: None,
            text_focused: false,
            find_options: FindOptions::default(),
            found: std::cell::RefCell::default(),
            go_to: None,
            binary: None,
            ignore_text: String::new(),
            ignore_error: None,
            focus_text: false,
            center_cursor: false,
            dialog: None,
            save_options: SaveOptions::default(),
            replaces_file: false,
            message: None,
            change_request: None,
            tools: Tools::default(),
            tool_request: None,
            cursor_seen: (active, 0, 0.0),
        }
    }

    /// Collapses or shows the unchanged lines away from changes.
    pub fn set_collapse(&mut self, collapse: Collapse) {
        self.collapse = collapse;
        self.opened.clear();
        self.align_sides |= self.display.sync_scroll;
        self.build_rows();
    }

    /// True if the view on the screen collapses unchanged lines.
    fn collapses(&self) -> bool {
        match self.mode {
            ViewMode::SideBySide => self.collapse.side_by_side,
            ViewMode::Unified => self.collapse.unified,
        }
    }

    fn toggle_collapse(&mut self) {
        let mut collapse = self.collapse;
        match self.mode {
            ViewMode::SideBySide => collapse.side_by_side = !collapse.side_by_side,
            ViewMode::Unified => collapse.unified = !collapse.unified,
        }
        self.set_collapse(collapse);
    }

    /// The collapsed runs of the side by side view, as their first left line and their length.
    pub fn collapsed_lines(&self) -> Vec<(u32, u32)> {
        self.folds
            .iter()
            .map(|fold| (fold.left.start, fold.left.len() as u32))
            .collect()
    }

    /// True if the commits of the lines can be shown: the files are two sides with known places.
    fn has_blame(&self) -> bool {
        self.merge.is_none() && self.is_text() && self.file_sides.is_some()
    }

    /// Shows or hides the commits of the lines.
    pub fn toggle_blame(&mut self, ctx: &egui::Context) {
        if self.blame.is_some() && self.mode == ViewMode::Unified {
            self.mode = ViewMode::SideBySide;
            return;
        }
        if self.blame.take().is_some() {
            return;
        }
        if let Some(sides) = self.file_sides.as_ref().filter(|_| self.has_blame()) {
            let editors = [0, 1].map(|side| {
                let pane = &self.panes[side];
                (!self.has_no_file(side)).then_some(&pane.editor)
            });
            self.blame = Some(BlameColumns::start(sides, editors, ctx));
            // The unified view has no place for it.
            self.mode = ViewMode::SideBySide;
        }
    }

    /// Takes the commits that were found. Without any, the blame closes with the error.
    fn update_blame(&mut self) {
        let Some(blame) = &mut self.blame else {
            return;
        };
        if let Some(error) = blame.update([&self.panes[0].editor, &self.panes[1].editor]) {
            self.blame = None;
            self.message = Some(error);
        }
    }

    /// The pane and the line of the blame under a point.
    fn blame_at(&self, geometry: &Geometry, point: egui::Pos2) -> Option<(usize, usize)> {
        let contains = |rect: &Option<Rect>| rect.is_some_and(|rect| rect.contains(point));
        let pane = geometry.blames.iter().position(contains)?;
        let row = (point.y - geometry.panes[pane].top()) / geometry.line_height;
        let row = row + self.offsets[pane];
        if row >= self.total_rows(pane) as f32 || self.fold_at(pane, geometry, point).is_some() {
            return None;
        }
        Some((pane, self.line_at_row(pane, row).0))
    }

    /// Shows the commit of the line under the pointer, and opens it with a click. Returns true if
    /// the pointer is on the blame.
    fn handle_blame(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        geometry: &Geometry,
        point: egui::Pos2,
    ) -> bool {
        let Some((pane, line)) = self.blame_at(geometry, point) else {
            return false;
        };
        let Some(blame) = self.blame.as_ref().filter(|_| response.hovered()) else {
            return false;
        };
        if let Some(commit) = blame.commit(pane, line) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            let commit = &commit.commit;
            response.clone().on_hover_ui_at_pointer(|ui| {
                ui.strong(&commit.summary);
                ui.label(&commit.author_name);
                let id = crate::history_panel::short(commit.id);
                let date = crate::history_panel::readable_date(&commit.date_time());
                ui.weak(format!("{date}  {id}"));
            });
            if response.clicked() {
                self.commit_request = blame.versions(pane, line);
            }
        }
        true
    }

    /// Draws the date and the author of the first of the lines of a commit.
    fn draw_blame(
        &self,
        ui: &Ui,
        side: usize,
        geometry: &Geometry,
        palette: &Palette,
        lines: &[(usize, f32)],
    ) {
        let (Some(blame), Some(rect)) = (&self.blame, geometry.blames[side]) else {
            return;
        };
        let painter = ui.painter_at(rect.shrink2(vec2(4.0, 0.0)));
        let font = egui::TextStyle::Small.resolve(ui.style());
        let draw = |y: f32, text: String| {
            let at = pos2(rect.left() + 4.0, y + geometry.line_height / 2.0);
            let color = palette.line_number;
            painter.text(at, Align2::LEFT_CENTER, text, font.clone(), color);
        };
        if blame.is_loading(side) {
            draw(rect.top(), "Loading…".to_string());
            return;
        }
        let mut before = None;
        for &(line, y) in lines {
            let commit = blame.commit(side, line);
            let id = commit.map(|commit| commit.commit.id);
            if before != Some(id) {
                before = Some(id);
                draw(
                    y,
                    match commit {
                        Some(found) => {
                            let date = found.commit.date_time();
                            let day = date.split('T').next().unwrap_or_default();
                            format!("{day}  {}", found.commit.author_name)
                        }
                        None => "Uncommitted".to_string(),
                    },
                );
            }
        }
    }

    /// Keeps left lines visible when unchanged lines are collapsed.
    fn open_lines(&mut self, lines: Range<u32>) {
        let had_lines = self.has_lines();
        let (mut start, mut end) = (lines.start, lines.end);
        self.opened.retain(|opened| {
            let apart = opened.end < start || opened.start > end;
            if !apart {
                start = start.min(opened.start);
                end = end.max(opened.end);
            }
            apart
        });
        let at = self.opened.partition_point(|opened| opened.start < start);
        self.opened.insert(at, start..end);
        // The edits since the last comparison move the other lines too.
        match had_lines {
            true => self.follow_edits(),
            false => self.keep_texts(),
        }
        self.align_sides |= self.display.sync_scroll;
        self.build_rows();
    }

    /// Moves the opened and the aligned lines with the edits of the texts since the last call.
    fn follow_edits(&mut self) {
        let versions = [0, 1].map(|pane| self.panes[pane].editor.version());
        let edited = [0, 1].map(|pane| versions[pane] != self.lines_of[pane].0);
        if edited.contains(&true) && self.has_lines() {
            let old = self.lines_of.clone();
            let changes = [0, 1].map(|pane| match edited[pane] {
                true => line_changes(
                    &old[pane].1,
                    self.panes[pane].editor.text(),
                    &DiffOptions::default(),
                ),
                false => Vec::new(),
            });
            self.follow_changes(&changes);
            self.restore_aligned();
        }
        self.keep_texts();
    }

    /// True if lines have to follow the edits.
    fn has_lines(&self) -> bool {
        !self.opened.is_empty()
            || !self.aligned.is_empty()
            || !self.aligned_states.is_empty()
            || self.aligning.is_some()
    }

    /// Keeps the texts that the opened and the aligned lines are of, while there are any.
    fn keep_texts(&mut self) {
        let has_lines = self.has_lines();
        for (pane, (version, kept)) in self.lines_of.iter_mut().enumerate() {
            *version = self.panes[pane].editor.version();
            let text = match has_lines {
                true => self.panes[pane].editor.text(),
                false => "",
            };
            if **kept != *text {
                *kept = text.into();
            }
        }
    }

    fn follow_changes(&mut self, changes: &[Vec<(Range<u32>, Range<u32>)>; 2]) {
        for opened in &mut self.opened {
            let start = follow_line(&changes[0], opened.start);
            // The end is after the last line of the range.
            *opened = start..follow_line(&changes[0], opened.end - 1) + 1;
        }
        // The lines of a changed block can come together.
        let mut end = 0;
        self.opened.retain_mut(|opened| {
            opened.start = opened.start.max(end);
            end = end.max(opened.end);
            opened.start < opened.end
        });
        let is_gone = |pane: usize, line: u32| {
            let removed = |(old, new): &(Range<u32>, Range<u32>)| {
                old.contains(&line) && line - old.start >= new.len() as u32
            };
            changes[pane].iter().any(removed)
        };
        self.aligned
            .retain(|&(left, right)| !is_gone(0, left) && !is_gone(1, right));
        for (left, right) in &mut self.aligned {
            *left = follow_line(&changes[0], *left);
            *right = follow_line(&changes[1], *right);
        }
        self.aligned
            .dedup_by(|next, pair| next.0 <= pair.0 || next.1 <= pair.1);
        self.aligning = self
            .aligning
            .filter(|&(pane, line)| !is_gone(pane, line))
            .map(|(pane, line)| (pane, follow_line(&changes[pane], line)));
    }

    /// Takes back the aligned lines that these texts had before, as after undo.
    fn restore_aligned(&mut self) {
        if self.aligned_states.is_empty() {
            return;
        }
        let now = self.hashes();
        match self.aligned_states.iter().find(|(texts, _)| *texts == now) {
            Some((_, aligned)) => self.aligned.clone_from(aligned),
            None => {
                if self.aligned_states.len() == ALIGNED_STATES {
                    // The first one is from when the lines were aligned.
                    self.aligned_states.remove(1);
                }
                self.aligned_states.push_back((now, self.aligned.clone()));
            }
        }
    }

    fn hashes(&self) -> [u64; 2] {
        [0, 1].map(|pane| hash_of(self.panes[pane].editor.text()))
    }

    /// The left line next to a right line that is equal on both sides.
    fn left_line(&self, right: u32) -> u32 {
        let next = self.all_blocks.partition_point(|(_, r)| r.end <= right);
        match self.all_blocks.get(next) {
            Some((l, r)) if r.contains(&right) => (l.start + right - r.start).min(l.end),
            _ => match next.checked_sub(1).map(|index| &self.all_blocks[index]) {
                Some((l, r)) => right - r.end + l.end,
                None => right,
            },
        }
    }

    /// The pairs were changed by hand: this is how the texts have them from now on.
    fn keep_aligned(&mut self) {
        self.aligned_states.clear();
        if !self.aligned.is_empty() {
            let now = self.hashes();
            self.aligned_states.push_back((now, self.aligned.clone()));
        }
        self.keep_texts();
    }

    /// Puts a left and a right line side by side. The pairs that cross them go away.
    pub fn align(&mut self, left: u32, right: u32) {
        self.follow_edits();
        let before = |a: &(u32, u32), b: &(u32, u32)| a.0 < b.0 && a.1 < b.1;
        let pair = (left, right);
        self.aligned
            .retain(|other| before(other, &pair) || before(&pair, other));
        let at = self.aligned.partition_point(|other| other.0 < left);
        self.aligned.insert(at, pair);
        self.keep_aligned();
        self.recompute_now();
    }

    /// The pairs of lines that the user put side by side.
    pub fn aligned_lines(&self) -> &[(u32, u32)] {
        &self.aligned
    }

    /// The items of the menu of the text that put its line side by side with another.
    fn align_items(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        let Some((pane, line)) = self.menu_line else {
            return;
        };
        self.follow_edits();
        let pair = self
            .aligned
            .iter()
            .position(|&(left, right)| [left, right][pane] == line);
        let before = self.aligned.len();
        let item = |ui: &mut Ui, icon: &str, text: &str| {
            let clicked = ui.button(format!("{icon}  {text}")).clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if item(ui, icon::ARROWS_HORIZONTAL, "Align line with...") {
            self.aligning = Some((pane, line));
            self.keep_texts();
        }
        if let Some(pair) = pair
            && item(ui, icon::X, "Remove alignment")
        {
            self.aligned.remove(pair);
        }
        if before > 1 && item(ui, icon::X, "Remove all alignments") {
            self.aligned.clear();
        }
        if self.aligned.len() != before {
            self.keep_aligned();
            self.recompute_now();
        }
    }

    /// The collapsed run with a line of a pane.
    fn fold_with(&self, pane: usize, line: u32) -> Option<Fold> {
        let next = self
            .folds
            .partition_point(|fold| fold.range(pane).end <= line);
        let fold = self.folds.get(next)?;
        fold.range(pane).contains(&line).then(|| fold.clone())
    }

    /// Opens the lines around the cursor if it moved to a collapsed line.
    fn open_at_cursor(&mut self, geometry: &Geometry) {
        let head = self.panes[self.active].editor.selection.head;
        let moved = std::mem::replace(&mut self.heads[self.active], head) != head;
        let edited = std::mem::take(&mut self.check_cursor);
        if !moved && !edited && !self.reveal_cursor {
            return;
        }
        let editor = &self.panes[self.active].editor;
        if editor.after_last_line(head) {
            return;
        }
        let line = editor.line_of(head) as u32;
        if let Some(fold) = self.fold_with(self.active, line) {
            let range = fold.range(0);
            let left = match self.active {
                0 => line,
                _ => self.left_line(line).clamp(range.start, range.end - 1),
            };
            let start = left.saturating_sub(FOLD_CONTEXT).max(range.start);
            self.open_lines(start..(left + FOLD_CONTEXT + 1).min(range.end));
            self.update_rows(geometry);
        }
    }

    /// The lines that the cursor moves for `rows` rows, if collapsed lines are on the way.
    /// A collapsed run is one row, and the cursor goes past it.
    fn lines_over_folds(&self, rows: isize) -> Option<isize> {
        let pane = self.active;
        let editor = &self.panes[pane].editor;
        let count = editor.lines().len();
        if self.folds.is_empty() || count == 0 {
            return None;
        }
        let head = editor.selection.head;
        let line = match editor.after_last_line(head) {
            true => count,
            false => editor.line_of(head),
        };
        let last_row = self.total_rows(pane).saturating_sub(1) as f32;
        let row = (self.cursor_row(pane) + rows as f32).clamp(0.0, last_row);
        let mut target = self.line_at_row(pane, row).0;
        let (from, to) = (line.min(target) as u32, line.max(target) as u32);
        let on_the_way = |fold: &Fold| fold.range(pane).start <= to && fold.range(pane).end > from;
        if !self.folds.iter().any(on_the_way) {
            return None;
        }
        if let Some(fold) = self.fold_with(pane, target as u32) {
            let range = fold.range(pane);
            let before = (range.start as usize).checked_sub(1);
            let after = Some(range.end as usize).filter(|&end| end < count);
            // At an end of the text the cursor stops next to the run.
            let past = match rows > 0 {
                true => after.or(before.filter(|&before| before > line)),
                false => before.or(after.filter(|&after| after < line)),
            };
            target = past.unwrap_or(line);
        }
        Some(target as isize - line as isize)
    }

    /// The number of rows of the unified view, and how many of them are folds of unchanged lines.
    pub fn unified_rows(&self) -> (usize, usize) {
        let folds = self
            .rows
            .iter()
            .filter(|row| matches!(row.kind, RowKind::Fold(_)))
            .count();
        (self.rows.len(), folds)
    }

    /// The menu of how the text is shown: whitespace, tab width, line wrap, scrolling together.
    fn display_menu(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        let mut display = self.display;
        let mut wrap = self.wraps();
        let auto = self.auto_wrap;
        let (mut blame, has_blame) = (self.blame.is_some(), self.has_blame());
        let is_merge = self.merge.is_some();
        egui::containers::menu::MenuButton::new(icon::SLIDERS_HORIZONTAL)
            .ui(ui, |ui| {
                ui.checkbox(&mut display.whitespace, "Show whitespace");
                ui.checkbox(&mut wrap, "Wrap lines").on_hover_text(if auto {
                    "Turned on automatically: a line is longer than 1000 columns"
                } else {
                    "Wrap lines at the pane width"
                });
                ui.checkbox(&mut display.sync_scroll, "Synchronize scrolling")
                    .on_hover_text("Scroll both sides together");
                if !is_merge {
                    ui.checkbox(&mut display.moved_lines, "Detect moved lines");
                    let button = egui::Checkbox::new(&mut blame, "Show blame");
                    ui.add_enabled(has_blame, button)
                        .on_hover_text("Author and date of each line");
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Tab width");
                    for width in crate::text::TAB_WIDTHS {
                        ui.selectable_value(&mut display.tab_width, width, width.to_string());
                    }
                });
            })
            .0
            .on_hover_text("View options");
        if blame != self.blame.is_some() {
            self.toggle_blame(ui.ctx());
        }
        if wrap != self.wraps() {
            display.wrap = wrap;
            self.auto_wrap = false;
        }
        if display != self.display {
            self.set_display(display);
        }
    }

    /// True if long lines wrap: by the option, or by themselves in a text with a very long line.
    pub fn wraps(&self) -> bool {
        self.display.wrap || self.auto_wrap
    }

    /// The top of the texts on the screen, side by side.
    pub fn text_top(&self) -> f32 {
        self.text_top
    }

    /// The first visible line of each pane, with a fraction while scrolling.
    pub fn top_lines(&self) -> Vec<f32> {
        self.offsets.clone()
    }

    /// The first visible row of the unified view, with a fraction while scrolling.
    pub fn unified_top(&self) -> f32 {
        self.unified_offset
    }

    /// Points that the text of the panes is scrolled to the left.
    pub fn horizontal_scroll(&self) -> f32 {
        self.horizontal
    }

    /// Runs a command of the palette that belongs to the file view.
    pub fn run(&mut self, command: Command, ctx: &egui::Context) {
        use crate::commands::Command::*;
        let before = self.options;
        let mut display = self.display;
        match command {
            NextChange => self.step(true),
            PreviousChange => self.step(false),
            TakeLeft => self.take_current(Side::Left, false),
            TakeRight => self.take_current(Side::Right, false),
            AddLeft => self.take_current(Side::Left, true),
            AddRight => self.take_current(Side::Right, true),
            LeaveOut => self.leave_out_current(),
            Find => self.open_find(false),
            Replace => self.open_find(true),
            FindNext => self.find_next(true),
            FindPrevious => self.find_next(false),
            GoToLine => self.open_go_to(),
            Save => {
                self.save_all();
            }
            CopyPatch => self.copy_patch(ctx),
            SavePatch => self.save_patch(),
            Undo | Redo => {
                // A merge edits its result. In a comparison the last edit of both sides counts,
                // and the edits come back in the order in which they were made.
                let [left, right] = [0, 1].map(|side| &self.panes[side].editor);
                let pane = match (&self.merge, command) {
                    (Some(_), _) => 1,
                    (None, Undo) => usize::from(right.undo_order() > left.undo_order()),
                    (None, _) => match (left.redo_order(), right.redo_order()) {
                        (Some(left), Some(right)) => usize::from(right < left),
                        (left, _) => usize::from(left.is_none()),
                    },
                };
                let editor = &mut self.panes[pane].editor;
                let changed = if command == Undo {
                    editor.undo()
                } else {
                    editor.redo()
                };
                if changed {
                    self.refresh_diff(ctx);
                    self.reveal_cursor = true;
                }
            }
            SideBySide => self.mode = ViewMode::SideBySide,
            Unified => self.mode = ViewMode::Unified,
            CollapseUnchanged => self.toggle_collapse(),
            CompareWhitespace => self.options.whitespace = Whitespace::Exact,
            TrimWhitespace => self.options.whitespace = Whitespace::Trim,
            IgnoreWhitespace => self.options.whitespace = Whitespace::Ignore,
            IgnoreLineEndings => {
                self.options.ignore_line_endings = !self.options.ignore_line_endings;
            }
            IgnoreCase => self.options.ignore_case = !self.options.ignore_case,
            ShowWhitespace => display.whitespace = !display.whitespace,
            WrapLines => {
                display.wrap = !self.wraps();
                self.auto_wrap = false;
            }
            ScrollTogether => display.sync_scroll = !display.sync_scroll,
            MovedLines => display.moved_lines = !display.moved_lines,
            Blame => self.toggle_blame(ctx),
            TabWidth2 => display.tab_width = 2,
            TabWidth4 => display.tab_width = 4,
            TabWidth8 => display.tab_width = 8,
            ApplyNonConflicting => {
                self.apply_non_conflicting();
            }
            _ => {}
        }
        if self.options != before && self.merge.is_none() {
            self.recompute_now();
        }
        if display != self.display {
            self.set_display(display);
        }
    }

    /// The differences as a patch, with the comparison options of the view. None if there are
    /// none. Both names are the path of the left file in its repository, so that `git apply` in
    /// the folder of the repository changes that file.
    pub fn patch(&self) -> Option<String> {
        if self.merge.is_some() || !self.is_text() || self.is_link_and_file() {
            return None;
        }
        let texts = [0, 1].map(|side| self.panes[side].editor.text());
        let mut result = diff_aligned(texts[0], texts[1], &self.options, &self.aligned);
        if result.is_empty() {
            return None;
        }
        let missing = [0, 1].map(|side| self.has_no_file(side));
        // The BOM of the file is in its first line for Git.
        let format = self.patch_format();
        let bom = format.bom && format.encoding == encoding_rs::UTF_8;
        let [left, right] = [0, 1].map(|side| match bom && !missing[side] {
            true => format!("\u{feff}{}", texts[side]),
            false => texts[side].to_string(),
        });
        // With lines added or removed at the top, the BOM moves to another line.
        let moved = result.hunks.iter().chain(&result.ignored).any(|hunk| {
            hunk.left.start == 0
                && hunk.right.start == 0
                && hunk.left.is_empty() != hunk.right.is_empty()
        });
        if bom && moved {
            result = diff_aligned(&left, &right, &self.options, &self.aligned);
        }
        let name = self.patch_name();
        // As Git does, a tab after a name with spaces marks its end.
        let end = if name.contains(' ') { "\t" } else { "" };
        let [left_name, right_name] = [0, 1].map(|side| match missing[side] {
            true => "/dev/null".to_string(),
            false => format!("{}/{name}{end}", ["a", "b"][side]),
        });
        let patch =
            anydiff_core::unified::unified(&left, &right, &result, 3, &left_name, &right_name);
        if !self.panes.iter().any(|pane| pane.link) {
            return Some(patch);
        }
        // Without its mode Git writes a link as a file. Git does not check the ids here.
        let mode = match missing {
            [true, _] => "new file mode 120000\nindex 0..1",
            [_, true] => "deleted file mode 120000\nindex 1..0",
            _ => "index 1..2 120000",
        };
        Some(format!("diff --git a/{name} b/{name}\n{mode}\n{patch}"))
    }

    /// True if one side is a link and the other one a file.
    fn is_link_and_file(&self) -> bool {
        let links = [0, 1].map(|side| self.panes[side].link);
        links.contains(&true) && (0..2).any(|side| !links[side] && !self.has_no_file(side))
    }

    fn has_no_file(&self, side: usize) -> bool {
        let pane = &self.panes[side];
        pane.is_missing() || anydiff_core::source::is_null_device(&pane.path)
    }

    /// The format of the file that a patch changes, creates or deletes.
    fn patch_format(&self) -> TextFormat {
        let [left, right] = [0, 1].map(|side| &self.panes[side]);
        if self.has_no_file(0) {
            return right.format;
        }
        // A text of ASCII is the same in the encoding of the right side.
        if left.editor.text().is_ascii() && !left.format.bom && !is_utf16(&right.format) {
            return TextFormat {
                bom: false,
                ..right.format
            };
        }
        left.format
    }

    /// The name of the file in the header of a patch: a path in a repository if a side has one,
    /// and a file name otherwise. Git takes the right one of two different names, and the patch
    /// is for the left file. A side without a file has the path where the file belongs.
    fn patch_name(&self) -> String {
        // The null device and pasted text have no path of their own.
        let sides: Vec<&Pane> = self
            .panes
            .iter()
            .filter(|pane| !anydiff_core::source::is_null_device(&pane.path))
            .filter(|pane| pane.label != crate::app::PASTED)
            .collect();
        let in_repository =
            |pane: &&Pane| anydiff_core::source::repository_path(&pane.path, pane.link);
        let file_name = |pane: &&Pane| {
            let name = pane.path.file_name()?;
            Some(name.to_string_lossy().into_owned())
        };
        sides
            .iter()
            .find_map(in_repository)
            .or_else(|| sides.iter().find_map(file_name))
            .unwrap_or_else(|| "text".to_string())
    }

    /// The bytes of a patch. The lines have the encoding of the file that it changes, and the
    /// names are UTF-8. Git cannot apply a patch to UTF-16, so that one is UTF-8. Gives the
    /// character that the encoding does not have, if there is one. The patch is UTF-8 then.
    pub fn patch_bytes(&self, patch: &str) -> (Vec<u8>, Option<char>) {
        let format = TextFormat {
            bom: false,
            ..self.patch_format()
        };
        if is_utf16(&format) {
            return (patch.as_bytes().to_vec(), None);
        }
        let header = patch.find("\n@@ ").map_or(0, |i| i + 1);
        let (header, lines) = patch.split_at(header);
        match missing_character(lines, &format) {
            Some(c) => (patch.as_bytes().to_vec(), Some(c)),
            None => ([header.as_bytes(), &encode(lines, &format)].concat(), None),
        }
    }

    fn copy_patch(&mut self, ctx: &egui::Context) {
        let Some(patch) = self.patch_or_message() else {
            return;
        };
        let mut notes = self.patch_notes();
        let format = self.patch_format();
        if !is_utf16(&format) && format.encoding != encoding_rs::UTF_8 && !patch.is_ascii() {
            notes.push_str(&format!(
                ". The file encoding is {}: use \"Save as patch\" to keep it",
                format.encoding.name()
            ));
        }
        ctx.copy_text(patch);
        self.message = Some(format!("Patch copied{notes}"));
    }

    /// Asks for a file and writes the patch to it.
    fn save_patch(&mut self) {
        let Some(patch) = self.patch_or_message() else {
            return;
        };
        let name = self.patch_name();
        let name = name.rsplit('/').next().unwrap_or(&name);
        let mut dialog = rfd::FileDialog::new()
            .set_file_name(format!("{name}.patch"))
            .add_filter("Patch", &["patch", "diff"]);
        let mut folders = self
            .panes
            .iter()
            .filter(|pane| pane.label != crate::app::PASTED)
            .filter_map(|pane| std::path::absolute(&pane.path).ok());
        if let Some(folder) = folders.find_map(|path| {
            let mut folders = path.ancestors().skip(1);
            folders
                .find(|folder| folder.is_dir())
                .map(Path::to_path_buf)
        }) {
            dialog = dialog.set_directory(folder);
        }
        let Some(file) = dialog.save_file() else {
            return;
        };
        let mut notes = self.patch_notes();
        let (bytes, missing) = self.patch_bytes(&patch);
        if let Some(c) = missing {
            notes.push_str(&format!(
                ". Saved as UTF-8: {} cannot encode {c}",
                self.patch_format().encoding.name()
            ));
        }
        self.message = Some(match std::fs::write(&file, bytes) {
            Ok(()) => format!("Patch saved to {}{notes}", file.display()),
            Err(error) => format!("Cannot save the patch: {error}"),
        });
    }

    /// Why a patch of these files cannot be applied exactly.
    fn patch_notes(&self) -> String {
        let mut notes = String::new();
        if !self.panes.iter().all(|pane| pane.lossless) {
            notes.push_str(". Invalid bytes were replaced with U+FFFD");
        }
        if is_utf16(&self.patch_format()) {
            notes.push_str(". Git cannot apply patches to UTF-16 files");
        }
        notes
    }

    fn patch_or_message(&mut self) -> Option<String> {
        if self.is_link_and_file() {
            self.message = Some("Cannot create a patch between a link and a file".to_string());
            return None;
        }
        let patch = self.patch();
        if patch.is_none() {
            self.message = Some("No differences".to_string());
        }
        patch
    }

    /// The items of a menu that copy and save the patch.
    fn patch_items(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        let on = self.change_count() > 0;
        let copy = egui::Button::new(format!("{}  Copy as patch", icon::COPY));
        if ui.add_enabled(on, copy).clicked() {
            self.copy_patch(ui.ctx());
            ui.close();
        }
        let save = egui::Button::new(format!("{}  Save as patch…", icon::FLOPPY_DISK));
        if ui.add_enabled(on, save).clicked() {
            self.save_patch();
            ui.close();
        }
    }

    /// True if the view shows text, not images or bytes.
    pub fn is_text(&self) -> bool {
        self.binary.is_none()
    }

    /// How the text is shown.
    pub fn display(&self) -> Display {
        self.display
    }

    /// The commands of the view that are on, for the menu bar of macOS.
    #[cfg(target_os = "macos")]
    pub fn checked_commands(&self) -> Vec<Command> {
        let unified = self.mode == ViewMode::Unified;
        let mut on = vec![if unified {
            Command::Unified
        } else {
            Command::SideBySide
        }];
        for (is_on, command) in [
            (self.wraps(), Command::WrapLines),
            (self.display.whitespace, Command::ShowWhitespace),
            (self.display.sync_scroll, Command::ScrollTogether),
        ] {
            if is_on {
                on.push(command);
            }
        }
        on
    }

    /// Turns off the wrap of a text with a very long line.
    pub(crate) fn stop_auto_wrap(&mut self) {
        self.auto_wrap = false;
    }

    /// Shows the text as `display` says. Scrolling together again aligns the sides at once.
    pub fn set_display(&mut self, display: Display) {
        self.align_sides |= display.sync_scroll && !self.display.sync_scroll;
        self.display = display;
        crate::text::set_tab_width(display.tab_width);
    }

    /// The button and menu of the pattern of lines whose changes are left out.
    fn ignored_lines_menu(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        let active = self.options.ignore_lines.is_some();
        let text = egui::RichText::new(icon::FUNNEL);
        let text = if active {
            text.color(ui.visuals().selection.stroke.color)
        } else {
            text
        };
        // The menu holds a text field: only a click outside closes it.
        let config = egui::containers::menu::MenuConfig::new()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        egui::containers::menu::MenuButton::new(text)
            .config(config)
            .ui(ui, |ui| {
                ui.set_min_width(320.0);
                ui.label("Ignore changes where all lines match this regular expression:");
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.ignore_text)
                        .id_salt("anydiff ignored lines")
                        .hint_text("^\\s*//")
                        .code_editor()
                        .desired_width(f32::INFINITY),
                );
                if edit.changed() {
                    let text = self.ignore_text.trim();
                    match (text.is_empty(), anydiff_core::LinePattern::new(text)) {
                        (true, _) => {
                            self.ignore_error = None;
                            self.options.ignore_lines = None;
                        }
                        (false, Ok(pattern)) => {
                            self.ignore_error = None;
                            self.options.ignore_lines = Some(pattern);
                        }
                        (false, Err(error)) => self.ignore_error = Some(error.to_string()),
                    }
                }
                if let Some(error) = &self.ignore_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            })
            .0
            .on_hover_text("Ignore matching lines");
    }

    /// The view of files that are not text, if a side is not text.
    pub fn binary(&mut self) -> Option<&mut BinaryView> {
        self.binary.as_mut()
    }

    /// The comparison options.
    pub fn options(&self) -> DiffOptions {
        self.options
    }

    /// Sets the comparison options and compares again.
    pub fn with_options(mut self, options: DiffOptions) -> FileView {
        self.options = options;
        self.ignore_text = options
            .ignore_lines
            .map(|pattern| pattern.as_str().to_string())
            .unwrap_or_default();
        if self.merge.is_none() {
            self.recompute_now();
        }
        self
    }

    /// The pane of a side: the first or the last.
    fn pane_of(&self, side: Side) -> usize {
        match side {
            Side::Left => 0,
            Side::Right => self.panes.len() - 1,
        }
    }

    /// The pane whose lines F7 and the overview follow: the left pane, or the result of a merge.
    fn nav_pane(&self) -> usize {
        usize::from(self.merge.is_some())
    }

    /// Widths of the straight parts of the bands of a link, next to its left and right pane.
    /// The bands of a merge hold a cross and an arrow next to the left or right side.
    fn band_flats(&self, link: usize) -> [f32; 2] {
        match (self.merge.is_some(), link) {
            (false, _) => [BAND_FLAT; 2],
            (true, 0) => [MERGE_BAND_FLAT, MERGE_RESULT_FLAT],
            (true, _) => [MERGE_RESULT_FLAT, MERGE_BAND_FLAT],
        }
    }

    /// Works out the rows of each line for the width of the panes, when long lines wrap.
    /// The panes keep their first visible line.
    fn update_rows(&mut self, geometry: &Geometry) {
        let cols = (self.wraps() && self.binary.is_none()).then(|| {
            let narrowest = geometry
                .texts
                .iter()
                .map(|t| t.width())
                .fold(f32::INFINITY, f32::min);
            ((narrowest / geometry.digit_width).floor() as usize).max(16)
        });
        self.wrap_rows(cols);
    }

    /// Works out the rows of each line for lines wrapped at `cols` columns, or without wrap.
    /// The panes keep their first visible line.
    fn wrap_rows(&mut self, cols: Option<usize>) {
        let tops: Vec<(usize, u32)> = (0..self.panes.len())
            .map(|pane| self.line_at_row(pane, self.offsets[pane]))
            .collect();
        let folds_key = (!self.folds.is_empty()).then_some(self.rows_built);
        let folds_changed = folds_key != self.folds_key;
        self.folds_key = folds_key;
        let mut moved = cols != self.wrap_cols || folds_changed;
        self.wrap_cols = cols;
        if cols.is_some() {
            self.horizontal = 0.0;
        }
        for (i, pane) in self.panes.iter().enumerate() {
            if cols.is_none() && self.folds.is_empty() {
                self.row_starts[i] = None;
                self.row_counts[i] = None;
                continue;
            }
            // Without wrap every line has one row.
            let key = (
                pane.editor.version(),
                cols.unwrap_or(0),
                crate::text::tab_width(),
            );
            if self.rows_key[i] == key && self.row_starts[i].is_some() && !folds_changed {
                continue;
            }
            // After one change of the text, only the rows of the lines around it are counted again.
            let (version, old_cols, old_tab) = self.rows_key[i];
            let rows = |line: &str| crate::text::wrapped_rows(line, cols);
            let counts = self.row_counts[i]
                .as_deref()
                .filter(|_| (old_cols, old_tab) == (key.1, key.2))
                .and_then(|old| pane.editor.update_per_line(old, version, rows))
                .unwrap_or_else(|| {
                    (0..pane.editor.lines().len())
                        .map(|line| rows(pane.editor.line(line)))
                        .collect()
                });
            let starts = if self.folds.is_empty() {
                row_starts(&counts)
            } else {
                let mut shown = counts.clone();
                for fold in &self.folds {
                    let range = fold.range(i);
                    let end = (range.end as usize).min(shown.len());
                    let start = (range.start as usize).min(end);
                    shown[start..end].fill(0);
                    if start < end {
                        shown[start] = 1;
                    }
                }
                row_starts(&shown)
            };
            self.row_counts[i] = Some(counts);
            self.row_starts[i] = Some(starts);
            self.rows_key[i] = key;
            moved = true;
        }
        if moved {
            for (pane, (line, sub)) in tops.into_iter().enumerate() {
                self.offsets[pane] = self.row_of(pane, line as u32) + sub as f32;
            }
        }
    }

    /// Works out the screen rows of each row of the unified view when long lines wrap at `wrap`
    /// columns: a fold takes one, a line the rows of its text.
    fn update_unified_rows(&mut self, wrap: Option<usize>) {
        let Some(cols) = wrap else {
            // Back to one screen row for each row of the view, with the same row at the top.
            if let Some(starts) = self.unified_starts.take() {
                self.unified_offset = starts
                    .partition_point(|&s| s as f32 <= self.unified_offset.max(0.0).floor())
                    .saturating_sub(1) as f32;
            }
            return;
        };
        let key = (
            self.rows_built,
            self.panes[0].editor.version(),
            self.panes[1].editor.version(),
            cols,
            crate::text::tab_width(),
        );
        if self.unified_starts.is_some() && self.unified_key == key {
            return;
        }
        // Keep the first visible row of the view.
        let top = match &self.unified_starts {
            Some(starts) => starts
                .partition_point(|&s| s as f32 <= self.unified_offset.max(0.0).floor())
                .saturating_sub(1),
            None => self.unified_offset.max(0.0) as usize,
        };
        let counts: Vec<u32> = self
            .rows
            .iter()
            .map(|row| {
                let (side, line) = match (row.kind, row.left, row.right) {
                    (RowKind::Fold(_), ..) => return 1,
                    (RowKind::Added, _, Some(r)) => (1, r as usize),
                    (_, Some(l), _) => (0, l as usize),
                    _ => return 1,
                };
                let editor = &self.panes[side].editor;
                if line < editor.lines().len() {
                    crate::text::wrapped_rows(editor.line(line), Some(cols))
                } else {
                    1
                }
            })
            .collect();
        let starts = row_starts(&counts);
        self.unified_offset = starts[top.min(starts.len() - 1)] as f32;
        self.unified_starts = Some(starts);
        self.unified_key = key;
    }

    /// The first row of a line of a pane, or the end of the text after its last line.
    fn row_of(&self, pane: usize, line: u32) -> f32 {
        match &self.row_starts[pane] {
            Some(starts) => starts[(line as usize).min(starts.len() - 1)] as f32,
            None => line as f32,
        }
    }

    /// Rows of the text of a pane.
    fn total_rows(&self, pane: usize) -> u32 {
        match &self.row_starts[pane] {
            Some(starts) => starts.last().copied().unwrap_or(0),
            None => self.panes[pane].editor.lines().len() as u32,
        }
    }

    /// The line of a pane at a row, and the row inside the line.
    fn line_at_row(&self, pane: usize, row: f32) -> (usize, u32) {
        let row = row.max(0.0).floor() as u32;
        match &self.row_starts[pane] {
            Some(starts) if starts.len() > 1 => {
                let line = starts.partition_point(|&s| s <= row).saturating_sub(1);
                let line = line.min(starts.len() - 2);
                (line, row.saturating_sub(starts[line]))
            }
            _ => (row as usize, 0),
        }
    }

    /// The blocks of a link in rows instead of lines, to keep the panes aligned while lines wrap
    /// or are collapsed.
    /// Lines that count as equal can wrap into other counts of rows, as when whitespace is
    /// ignored: each such pair of lines is a block too, so that the lines after it align.
    fn row_blocks(&self, link: usize) -> Blocks {
        let blocks = &self.links[link].blocks;
        // The blocks of a comparison are also those that do not count as changes.
        let places = match &self.merge {
            Some(_) => &blocks.hunks,
            None => &self.all_blocks,
        };
        if self.row_starts[link].is_none() {
            return Blocks {
                hunks: places.clone(),
                ..*blocks
            };
        }
        let (left, right) = (link, link + 1);
        let rows = |pane: usize, lines: &Range<u32>| {
            (self.row_of(pane, lines.start) as u32)..(self.row_of(pane, lines.end) as u32)
        };
        let mut hunks = Vec::with_capacity(blocks.hunks.len());
        // The equal lines from `l` and `r`, up to the line `end` of the left side.
        let equal = |hunks: &mut Vec<(Range<u32>, Range<u32>)>, l: u32, r: u32, end: u32| {
            for i in 0..end.saturating_sub(l) {
                let (a, b) = ((l + i)..(l + i + 1), (r + i)..(r + i + 1));
                let (a, b) = (rows(left, &a), rows(right, &b));
                if a.len() != b.len() {
                    hunks.push((a, b));
                }
            }
        };
        let (mut l, mut r) = (0, 0);
        for (a, b) in places {
            equal(&mut hunks, l, r, a.start);
            hunks.push((rows(left, a), rows(right, b)));
            (l, r) = (a.end, b.end);
        }
        equal(&mut hunks, l, r, blocks.left_len);
        Blocks {
            left_len: self.total_rows(left),
            right_len: self.total_rows(right),
            hunks,
        }
    }

    /// The row of the cursor of a pane.
    fn cursor_row(&self, pane: usize) -> f32 {
        let editor = &self.panes[pane].editor;
        let (line, col) = editor.line_col(editor.selection.head);
        if editor.after_last_line(editor.selection.head) {
            return self.total_rows(pane) as f32;
        }
        let start = self.row_of(pane, line as u32);
        match self.wrap_cols {
            Some(cols) if !editor.lines().is_empty() => {
                let text = editor.line(line);
                let expanded = expanded_index(text, col);
                let rows = crate::text::wrapped_rows(text, Some(cols));
                let row = crate::text::row_of(text, expanded, Some(cols)) as u32;
                start + row.min(rows - 1) as f32
            }
            _ => start,
        }
    }

    /// Line range of a change in a pane.
    fn range_in(&self, pane: usize, hunk: usize) -> Range<u32> {
        if pane < self.links.len() {
            self.links[pane].blocks.range(hunk, Side::Left).clone()
        } else {
            self.links[pane - 1].blocks.range(hunk, Side::Right).clone()
        }
    }

    /// Color of a change in a pane, and whether its block ends at the left and right edge of the pane:
    /// at the outer edge of the first and last pane, and where no band goes on. None if not shown.
    fn block_ends(&self, pane: usize, hunk: usize) -> Option<(HunkKind, bool, bool)> {
        let left = pane.checked_sub(1).filter(|&l| self.links[l].shown[hunk]);
        let right = Some(pane).filter(|&l| l < self.links.len() && self.links[l].shown[hunk]);
        let link = left.or(right)?;
        Some((
            self.links[link].kinds[hunk],
            left.is_none(),
            right.is_none(),
        ))
    }

    /// The lines that moved, as the lines of a pane and of the other one.
    fn moved_lines(&self, pane: usize) -> impl Iterator<Item = (&Range<u32>, &Range<u32>)> {
        let shown = self.display.moved_lines && self.merge.is_none();
        let blocks = self.moved.iter().filter(move |_| shown);
        blocks.map(move |block| match pane {
            0 => (&block.left, &block.right),
            _ => (&block.right, &block.left),
        })
    }

    /// The moved block with a line of a pane, as the lines of the pane and of the other one.
    fn moved_at(&self, pane: usize, line: u32) -> Option<(&Range<u32>, &Range<u32>)> {
        self.moved_lines(pane)
            .find(|(lines, _)| lines.contains(&line))
    }

    /// Draws the label of a moved block. `at` is its top right corner. Returns false if the text of
    /// the line, which ends at `text_end`, leaves no place for it.
    #[allow(clippy::too_many_arguments)]
    fn paint_moved_label(
        &self,
        ui: &Ui,
        painter: &egui::Painter,
        side: usize,
        other: &Range<u32>,
        at: egui::Pos2,
        text_end: f32,
        line_height: f32,
    ) -> bool {
        let palette = Palette::new(ui.visuals().dark_mode);
        let (arrow, direction) = match side {
            0 => (egui_phosphor::regular::ARROW_BEND_UP_RIGHT, "to"),
            _ => (egui_phosphor::regular::ARROW_BEND_DOWN_RIGHT, "from"),
        };
        let text = format!("{arrow}  Moved {direction} line {}", other.start + 1);
        let font = egui::TextStyle::Small.resolve(ui.style());
        let galley = painter.layout_no_wrap(text, font, palette.text);
        let size = vec2(galley.size().x + 12.0, line_height);
        let label = Rect::from_min_size(pos2(at.x - size.x, at.y), size);
        if text_end > label.left() - 4.0 {
            return false;
        }
        painter.rect_filled(label, 2.0, palette.moved_word);
        painter.galley(label.center() - galley.size() / 2.0, galley, palette.text);
        true
    }

    /// The shown change that contains a line of a pane, with its color.
    fn block_at(&self, pane: usize, line: u32) -> Option<(usize, HunkKind)> {
        let mut found = None;
        if pane < self.links.len() {
            let link = &self.links[pane];
            found = link
                .blocks
                .at(Side::Left, line)
                .filter(|&h| link.shown[h])
                .map(|h| (h, link.kinds[h]));
        }
        if found.is_none() && pane > 0 {
            let link = &self.links[pane - 1];
            found = link
                .blocks
                .at(Side::Right, line)
                .filter(|&h| link.shown[h])
                .map(|h| (h, link.kinds[h]));
        }
        found
    }

    /// Number of changes: blocks of a comparison, or chunks of a merge that are not equal.
    fn changes(&self) -> usize {
        self.links.first().map_or(0, |link| link.blocks.hunks.len())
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
        if self.merge.is_some() {
            return format!(
                "{}  +  {}  →  {}",
                self.panes[0].label, self.panes[2].label, self.panes[1].label
            );
        }
        format!("{}  vs  {}", self.panes[0].label, self.panes[1].label)
    }

    pub fn is_merge(&self) -> bool {
        self.merge.is_some()
    }

    /// Conflicts of the merge that are not resolved.
    pub fn conflicts(&self) -> usize {
        self.merge.as_ref().map_or(0, MergeState::conflicts)
    }

    /// Changes of the merge, conflicts included, that are not applied or resolved.
    pub fn unresolved(&self) -> usize {
        self.merge.as_ref().map_or(0, MergeState::unresolved)
    }

    /// True if the merge is as it opened: without a choice and without an edit of the result.
    pub(crate) fn is_untouched_merge(&self) -> bool {
        self.merge.as_ref().is_some_and(|merge| {
            let mut choices = merge.choices.iter().zip(&merge.changes);
            merge.opened_version == self.panes[1].editor.version()
                && choices.all(|(choice, change)| *choice == MergeState::open(change.kind))
        })
    }

    /// True if a question about saving is open.
    pub(crate) fn asks(&self) -> bool {
        self.dialog.is_some()
    }

    /// True if the merge result was saved without a conflict that waits,
    /// and has no edits since.
    pub fn merge_succeeded(&self) -> bool {
        self.merge
            .as_ref()
            .is_some_and(|m| m.saved_unresolved == Some(0))
            && !self.is_dirty()
    }

    /// Takes into the result every change of the merge that is not a conflict and still waits:
    /// the changes of one side, and those both sides made the same way. One step of undo.
    /// Returns how many.
    pub fn apply_non_conflicting(&mut self) -> usize {
        let Some(merge) = &self.merge else {
            return 0;
        };
        let todo: Vec<(usize, Side)> = (0..merge.changes.len())
            .filter(|&c| merge.changes[c].kind != ChunkKind::Conflict && !merge.resolved(c))
            .map(|c| {
                let side = if merge.changes[c].kind == ChunkKind::Right {
                    Side::Right
                } else {
                    Side::Left
                };
                (c, side)
            })
            .collect();
        // Nothing to apply: no step of the history, which would drop the steps to redo.
        if todo.is_empty() {
            return 0;
        }
        self.panes[1].editor.begin_group();
        self.set_grouping(true);
        for &(change, side) in &todo {
            self.take(change, side, false);
        }
        self.panes[1].editor.end_group();
        self.set_grouping(false);
        self.record_choices();
        // The current change stays where it was, though the cursor moved with the edits.
        let head = self.panes[self.active].editor.selection.head;
        (self.cursor_seen.0, self.cursor_seen.1) = (self.active, head);
        todo.len()
    }

    /// The text of the merge result.
    pub fn result_text(&self) -> &str {
        self.panes[1].editor.text()
    }

    /// Keeps the choices of the merge for the present point of the undo history, and draws them.
    fn record_choices(&mut self) {
        let depth = self.panes[1].editor.undo_depth();
        if let Some(merge) = &mut self.merge {
            merge.record(depth);
        }
        self.merge_version = u64::MAX;
        self.refresh_merge();
    }

    /// Copies the lines of a side of a merge change into the result, and closes that side.
    /// The lines replace those of the result, or with `append` go after them, as they do when
    /// the other side of a conflict was taken already.
    pub fn take(&mut self, change: usize, from: Side, append: bool) {
        let Some(merge) = &self.merge else {
            return;
        };
        let side = usize::from(from == Side::Right);
        let mut choices = merge.choices[change];
        let kind = merge.changes[change].kind;
        let append = append || (kind == ChunkKind::Conflict && choices[1 - side] == Choice::Taken);
        self.set_taking(Some(change));
        self.transfer_link(side, change, 1, append);
        self.set_taking(None);
        choices[side] = Choice::Taken;
        if kind == ChunkKind::Both {
            choices[1 - side] = Choice::Closed;
        }
        if let Some(merge) = &mut self.merge {
            merge.choices[change] = choices;
        }
        self.record_choices();
    }

    fn set_grouping(&mut self, grouping: bool) {
        if let Some(merge) = &mut self.merge {
            merge.grouping = grouping;
        }
    }

    fn set_taking(&mut self, change: Option<usize>) {
        if let Some(merge) = &mut self.merge {
            merge.taking = change;
        }
    }

    /// Leaves out the change of a side: the result stays as it is there.
    pub fn reject(&mut self, change: usize, from: Side) {
        let Some(merge) = &mut self.merge else {
            return;
        };
        let side = usize::from(from == Side::Right);
        let choices = &mut merge.choices[change];
        choices[side] = Choice::Closed;
        if merge.changes[change].kind == ChunkKind::Both {
            choices[1 - side] = Choice::Closed;
        }
        // A step of the history, so that undo brings the change back.
        self.panes[1].editor.mark_step();
        self.refresh_merge();
        self.record_choices();
    }

    /// Takes the lines of a side of the current change, as its arrow does, and goes to the next
    /// change. With `append` they go after the lines that are there.
    fn take_current(&mut self, from: Side, append: bool) {
        if !self.diff_ready() {
            return;
        }
        let Some(change) = self.current_or_message() else {
            return;
        };
        if let Some(merge) = &self.merge {
            if merge.choices[change][usize::from(from == Side::Right)] != Choice::Open {
                let side = if from == Side::Left { "left" } else { "right" };
                self.message = Some(format!("No {side} change to accept"));
                return;
            }
            self.take(change, from, append);
            self.active = 1;
            self.go_on_after(change);
            return;
        }
        let to = usize::from(from == Side::Left);
        if !self.panes[to].writable() {
            self.message = Some(format!("The {} side is read-only", ["left", "right"][to]));
            return;
        }
        self.transfer_link(0, change, to, append);
        self.active = to;
        if append {
            // The change is still there, with more lines.
            self.reveal_cursor = true;
        } else {
            self.go_on_after(change);
        }
    }

    /// Leaves out the current change of a merge on every side that waits, and goes to the next.
    fn leave_out_current(&mut self) {
        let Some(change) = self.current_or_message() else {
            return;
        };
        let Some(merge) = &mut self.merge else {
            return;
        };
        if merge.resolved(change) {
            self.message = Some("Change already resolved".to_string());
            return;
        }
        for choice in &mut merge.choices[change] {
            if *choice == Choice::Open {
                *choice = Choice::Closed;
            }
        }
        self.panes[1].editor.mark_step();
        self.refresh_merge();
        self.record_choices();
        self.go_on_after(change);
    }

    fn current_or_message(&mut self) -> Option<usize> {
        let count = self.changes();
        let current = self.current.filter(|&change| change < count);
        self.message = current.is_none().then(|| {
            let keys = Command::NextChange.keys().unwrap_or_default();
            format!("No change selected. Press {keys} to go to the next change.")
        });
        // Undo and the other keys of the text work right after.
        self.focus_text |= current.is_some();
        current
    }

    /// Goes to the change after one that was decided. It stays on a change of a merge that waits
    /// for the choice of the other side.
    fn go_on_after(&mut self, change: usize) {
        let next = match &self.merge {
            Some(_) => {
                let waiting = self.waiting_changes();
                let next = waiting.iter().find(|&&w| w >= change);
                next.or(waiting.first()).copied()
            }
            // The change is gone, and the next one has its place.
            None => (change < self.changes()).then_some(change),
        };
        self.current = next;
        self.pending_jump = next;
        if next.is_none() {
            self.message = Some(match self.merge {
                Some(_) => "All changes resolved".to_string(),
                None => "No more changes".to_string(),
            });
        }
    }

    /// Takes the keys of [`FileView::take_current`]. On a Mac, Option and an arrow move by a word.
    fn take_change_keys(&mut self, ui: &Ui) {
        if crate::app::dialog_is_open(ui.ctx()) || types_in_a_field(ui.ctx()) {
            return;
        }
        let keys = if cfg!(target_os = "macos") {
            Modifiers::CTRL | Modifiers::COMMAND
        } else {
            Modifiers::ALT
        };
        let command = ui.input_mut(|i| {
            [
                (keys | Modifiers::SHIFT, Key::ArrowRight, Command::AddLeft),
                (keys | Modifiers::SHIFT, Key::ArrowLeft, Command::AddRight),
                (keys, Key::ArrowRight, Command::TakeLeft),
                (keys, Key::ArrowLeft, Command::TakeRight),
                (keys, Key::Delete, Command::LeaveOut),
                // The Delete key of a Mac
                (keys, Key::Backspace, Command::LeaveOut),
            ]
            .into_iter()
            .filter(|(_, key, _)| cfg!(target_os = "macos") || *key != Key::Backspace)
            .find_map(|(modifiers, key, command)| i.consume_key(modifiers, key).then_some(command))
        });
        if let Some(command) = command {
            self.run(command, ui.ctx());
        }
    }

    /// Undoes the choices of a change: the result gets the lines of the base back there,
    /// and the change waits again.
    pub fn reopen(&mut self, change: usize) {
        let Some(merge) = &self.merge else {
            return;
        };
        let target_break = self.panes[1].editor.line_break();
        let mut text = convert_line_breaks(merge.base_text(change), target_break);
        let kind = merge.changes[change].kind;
        let range = self.range_in(1, change);
        let editor = &mut self.panes[1].editor;
        if !text.is_empty()
            && !text.ends_with(['\n', '\r'])
            && (range.end as usize) < editor.lines().len()
        {
            text.push_str(target_break);
        }
        end_last_line(editor, range.start, &mut text, target_break);
        editor.replace_lines(range, &text);
        self.set_taking(Some(change));
        self.refresh_merge();
        self.set_taking(None);
        if let Some(merge) = &mut self.merge {
            merge.choices[change] = MergeState::open(kind);
        }
        self.record_choices();
    }

    /// Moves to the first change, or to the last one if not `first`, once the texts are compared.
    pub fn go_to_end_change(&mut self, first: bool) {
        self.end_jump = Some(first);
    }

    /// True if the changes are those of the texts as they are, not of a comparison that runs.
    fn diff_ready(&self) -> bool {
        self.merge.is_some()
            || (self.diff_job.is_none()
                && self.diff_versions
                    == [
                        self.panes[0].editor.version(),
                        self.panes[1].editor.version(),
                    ])
    }

    /// Index of the current change, the one that F7 moved to or that contains the cursor.
    pub fn current_change(&self) -> Option<usize> {
        self.current
    }

    /// Number of changed blocks, or of changes of a merge.
    pub fn change_count(&self) -> usize {
        self.changes()
    }

    /// True if a pane has edits that are not saved.
    pub fn is_dirty(&self) -> bool {
        self.panes.iter().any(Pane::is_dirty)
    }

    /// The text of a side.
    pub fn text(&self, side: Side) -> &str {
        self.panes[self.pane_of(side)].editor.text()
    }

    /// The selected text of a side.
    pub fn selected_text(&self, side: Side) -> &str {
        self.panes[self.pane_of(side)].editor.selected_text()
    }

    pub fn is_writable(&self, side: Side) -> bool {
        self.panes[self.pane_of(side)].writable()
    }

    /// Saves every pane with unsaved edits. Stops at the first pane that needs a question.
    pub fn save_all(&mut self) -> bool {
        for pane in 0..self.panes.len() {
            if self.panes[pane].is_dirty() && !self.save(pane, SaveOptions::default()) {
                return false;
            }
        }
        true
    }

    /// Copies a changed block to the other side. With `append`, the block goes after the target block.
    pub fn transfer(&mut self, hunk: usize, to: Side, append: bool) {
        let to = self.pane_of(to);
        self.transfer_link(to.saturating_sub(1), hunk, to, append);
    }

    /// Copies a block of a link to pane `to`, one of the two panes of the link.
    fn transfer_link(&mut self, link: usize, hunk: usize, to: usize, append: bool) {
        // While large texts are compared, the blocks are those of the texts before the last edit.
        if !self.diff_ready() {
            return;
        }
        let from = if to == link { link + 1 } else { link };
        let (from_range, to_range) = (self.range_in(from, hunk), self.range_in(to, hunk));
        let target_break = self.panes[to].editor.line_break();
        let source = self.panes[from].editor.lines_text(from_range);
        // Where line breaks count, they are a part of the block.
        let mut text = if self.options.ignore_line_endings {
            convert_line_breaks(source, target_break)
        } else {
            source.to_string()
        };
        let target = &mut self.panes[to].editor;
        let at = if append { to_range.end } else { to_range.start };
        let lines_after = (to_range.end as usize) < target.lines().len();
        if !text.is_empty() && !text.ends_with(['\n', '\r']) && (lines_after || append) {
            text.push_str(target_break);
        }
        end_last_line(target, at, &mut text, target_break);
        if append {
            target.replace_lines(at..at, &text);
        } else {
            target.replace_lines(to_range, &text);
        }
        if self.merge.is_some() {
            self.refresh_merge();
        } else {
            self.recompute_now();
        }
    }

    /// Moves the merge changes with the edits of the result, and builds the links again.
    fn refresh_merge(&mut self) {
        let Some(merge) = &mut self.merge else {
            return;
        };
        let result = &mut self.panes[1].editor;
        let text_len = result.text().len();
        merge.apply_all(result.take_changes(), text_len);
        for (change, range) in std::mem::take(&mut merge.placed) {
            merge.ranges[change] = range;
        }
        // A change is whole lines. An edit that joins its first line with the line before is an
        // edit of the change, and that line is outside it from then on.
        for (range, choices) in merge.ranges.iter_mut().zip(&mut merge.choices) {
            let line = result.line_of(range.start);
            let Some(bytes) = result.lines().get(line) else {
                continue;
            };
            if range.start >= range.end || bytes.start >= range.start {
                continue;
            }
            let next = result.lines().get(line + 1).map_or(text_len, |l| l.start);
            range.start = next.min(range.end);
            if !merge.reloading {
                *choices = [Choice::Closed; 2];
            }
        }
        merge.reloading = false;
        let edited = result.version() != self.merge_version;
        merge.follow_history(result.undo_depth(), result.undo_moves(), edited);
        if !edited {
            return;
        }
        self.merge_version = result.version();
        // The first line of a byte range, and the line after it.
        let lines = |range: &Range<usize>| -> Range<u32> {
            let line_at = |pos: usize| {
                let line = result.line_of(pos);
                match result.lines().get(line) {
                    Some(range) if range.start < pos => line + 1,
                    _ => line,
                }
            };
            let start = line_at(range.start);
            (start as u32)..(line_at(range.end).max(start) as u32)
        };
        let result_lines: Vec<Range<u32>> = merge.ranges.iter().map(lines).collect();
        let lens: Vec<u32> = self
            .panes
            .iter()
            .map(|pane| pane.editor.lines().len() as u32)
            .collect();
        let mut links = Vec::new();
        for (link, other) in [(0, Side::Left), (1, Side::Right)] {
            let hunks: Vec<_> = merge
                .changes
                .iter()
                .zip(&result_lines)
                .map(|(chunk, result)| match other {
                    Side::Left => (chunk.left.clone(), result.clone()),
                    Side::Right => (result.clone(), chunk.right.clone()),
                })
                .collect();
            let blocks = Blocks {
                left_len: lens[link],
                right_len: lens[link + 1],
                hunks,
            };
            let mut link_state = Link::from_blocks(blocks);
            for (h, chunk) in merge.changes.iter().enumerate() {
                if chunk.kind == ChunkKind::Conflict {
                    link_state.kinds[h] = HunkKind::Conflict;
                } else if other == Side::Left {
                    // Seen from the result: lines that only the left has are lines to add.
                    link_state.kinds[h] = match link_state.kinds[h] {
                        HunkKind::Deleted => HunkKind::Inserted,
                        HunkKind::Inserted => HunkKind::Deleted,
                        kind => kind,
                    };
                }
                // A side is shown while its change waits for a choice.
                link_state.shown[h] = merge.choices[h][link] == Choice::Open;
            }
            links.push(link_state);
        }
        self.links = links;
        for pane in &mut self.panes {
            pane.words.clear();
        }
        if self.current.is_some_and(|c| c >= self.changes()) {
            self.current = None;
        }
    }

    fn recompute_now(&mut self) {
        self.follow_edits();
        let (left, right) = (&self.panes[0], &self.panes[1]);
        let result = Compared::new(
            left.editor.text(),
            right.editor.text(),
            &self.options,
            &self.aligned,
        );
        self.diff_job = None;
        self.apply_diff([left.editor.version(), right.editor.version()], result);
    }

    /// Compares the texts again if they changed since the last comparison.
    /// Large texts are compared on a background thread, and the old result is shown until it ends.
    fn refresh_diff(&mut self, ctx: &egui::Context) {
        if self.merge.is_some() {
            self.refresh_merge();
            return;
        }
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
        self.follow_edits();
        let aligned = self.aligned.clone();
        let (sender, receiver) = channel();
        let texts = [
            self.panes[0].editor.text().to_string(),
            self.panes[1].editor.text().to_string(),
        ];
        let options = self.options;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = Compared::new(&texts[0], &texts[1], &options, &aligned);
            let _ = sender.send((versions, result));
            ctx.request_repaint();
        });
        self.diff_job = Some(receiver);
    }

    fn apply_diff(&mut self, versions: [u64; 2], result: Compared) {
        let first = self.diff_versions == [u64::MAX; 2];
        let reloaded = std::mem::take(&mut self.reloaded);
        self.check_cursor |= !first && !reloaded && versions != self.diff_versions;
        self.diff_versions = versions;
        self.diff = result.diff;
        let blocks = self.diff.hunks.iter().chain(&self.diff.ignored);
        self.all_blocks = blocks
            .map(|hunk| (hunk.left.clone(), hunk.right.clone()))
            .collect();
        self.all_blocks
            .sort_by_key(|(left, right)| (left.start, right.start));
        self.moved = result.moved;
        self.ignored = result.ignored;
        let [left, right] = &mut self.panes[..] else {
            unreachable!("a comparison has two panes");
        };
        self.links = vec![Link::from_blocks(Blocks::new(
            &self.diff,
            left.editor.lines().len() as u32,
            right.editor.lines().len() as u32,
        ))];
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
        self.build_rows();
        if self.current.is_some_and(|c| c >= self.diff.hunks.len()) {
            self.current = None;
        }
    }

    /// The rows of the unified view: unchanged lines, removed lines and added lines.
    /// With `collapse`, a long run of unchanged lines is one fold row, except the lines next to changes.
    fn build_rows(&mut self) {
        self.rows_built += 1;
        (self.rows, self.hunk_rows) = self.rows_with(self.collapse.unified);
        let collapse = self.collapse.side_by_side && self.merge.is_none();
        self.folds = if collapse { self.folds() } else { Vec::new() };
    }

    /// The runs of unchanged lines that are away from the changes and not opened.
    fn folds(&self) -> Vec<Fold> {
        let blocks = &self.links[0].blocks;
        let mut folds = Vec::new();
        let (mut i, mut j) = (0, 0);
        let end = (
            blocks.left_len..blocks.left_len,
            blocks.right_len..blocks.right_len,
        );
        // The right line next to a left one. Only changes that do not count are between.
        let right_line = |left: u32| follow_line(&self.all_blocks, left);
        for (index, (left, right)) in blocks.hunks.iter().chain([&end]).enumerate() {
            let before = if index == 0 { 0 } else { FOLD_CONTEXT };
            let after = if index == blocks.hunks.len() {
                0
            } else {
                FOLD_CONTEXT
            };
            let hidden = i + before..left.start.saturating_sub(after);
            let hidden_right = j + before..right.start.saturating_sub(after);
            let mut start = hidden.start;
            let opened = self.opened.iter().filter(|o| o.end > hidden.start);
            let opened = opened.take_while(|o| o.start < hidden.end).cloned();
            for shown in opened.chain(std::iter::once(hidden.end..hidden.end)) {
                // The ends of the run are as far from the changes on both sides.
                let at = |left: u32| match left {
                    left if left == hidden.start => hidden_right.start,
                    left if left == hidden.end => hidden_right.end,
                    left => right_line(left).clamp(hidden_right.start, hidden_right.end),
                };
                // Folding fewer than two lines saves nothing.
                if shown.start >= start + 2 && hidden_right.start <= hidden_right.end {
                    let right = at(start)..at(shown.start);
                    if !right.is_empty() {
                        folds.push(Fold {
                            left: start..shown.start,
                            right,
                        });
                    }
                }
                start = start.max(shown.end);
            }
            (i, j) = (left.end, right.end);
        }
        folds
    }

    /// The rows of the unified view, and the first row of each change. With `collapse`, unchanged
    /// lines away from the changes are folded.
    fn rows_with(&self, collapse: bool) -> (Vec<Row>, Vec<usize>) {
        let folds = if collapse { self.folds() } else { Vec::new() };
        let mut folds = folds.iter().peekable();
        let (mut all, mut hunk_rows) = (Vec::new(), Vec::new());
        let (mut i, mut j) = (0, 0);
        let context = |i: u32, j: u32| Row {
            kind: RowKind::Context,
            left: Some(i),
            right: Some(j),
        };
        let hunks = &self.links[0].blocks.hunks;
        let (left_len, right_len) = (
            self.links[0].blocks.left_len,
            self.links[0].blocks.right_len,
        );
        // Unchanged lines from `i` and `j` up to the left line `end`. Where changes do not count,
        // the left lines are shown.
        let mut push_context = |rows: &mut Vec<Row>, i: &mut u32, j: &mut u32, end: u32| {
            while *i < end {
                if let Some(fold) = folds.next_if(|fold| fold.left.start == *i) {
                    rows.push(Row {
                        kind: RowKind::Fold(fold.left.len() as u32),
                        left: Some(*i),
                        right: Some(fold.right.start),
                    });
                    *i = fold.left.end;
                    continue;
                }
                *j = follow_line(&self.all_blocks, *i).min(right_len.saturating_sub(1));
                // A line of a change that does not count can have none on the right.
                let blocks = &self.all_blocks;
                let next = blocks.partition_point(|(left, _)| left.end <= *i);
                let only_left = blocks.get(next).is_some_and(|(left, right)| {
                    left.contains(i) && *i - left.start >= right.len() as u32
                });
                rows.push(Row {
                    right: (!only_left).then_some(*j),
                    ..context(*i, *j)
                });
                *i += 1;
            }
        };
        for (left_range, right_range) in hunks {
            push_context(&mut all, &mut i, &mut j, left_range.start);
            hunk_rows.push(all.len());
            all.extend(left_range.clone().map(|l| Row {
                kind: RowKind::Removed,
                left: Some(l),
                right: None,
            }));
            all.extend(right_range.clone().map(|r| Row {
                kind: RowKind::Added,
                left: None,
                right: Some(r),
            }));
            i = left_range.end;
        }
        push_context(&mut all, &mut i, &mut j, left_len);
        (all, hunk_rows)
    }

    /// Asks a question about saving a pane. `options` has the answers to the questions before it.
    fn ask_to_save(&mut self, dialog: Dialog, options: SaveOptions) {
        self.dialog = Some(dialog);
        self.save_options = options;
    }

    /// The result of a merge as Git writes it, if changes of it wait for a choice: conflicts are
    /// between markers, and the other changes are applied. None if nothing waits.
    fn text_with_open_changes(&self) -> Option<Written> {
        let merge = self.merge.as_ref().filter(|merge| merge.unresolved() > 0)?;
        let pane = &self.panes[1];
        let (text, line_break) = (pane.editor.text(), pane.editor.line_break());
        let of_lines = self.options.ignore_line_endings.then_some(line_break);
        // A name that the encoding of the file does not have would change the encoding.
        let label = |side: usize| -> String {
            let side = &self.panes[side];
            let name = side.revision.as_deref().unwrap_or(&side.label);
            let known = |c: char| missing_character(c.encode_utf8(&mut [0; 4]), &pane.format);
            name.chars()
                .map(|c| if known(c).is_some() { '?' } else { c })
                .collect()
        };
        let labels = [label(0), label(2)];
        let end_line = |out: &mut String| {
            if !out.is_empty() && !out.ends_with(['\n', '\r']) {
                out.push_str(line_break);
            }
        };
        let mut out = String::with_capacity(text.len());
        let mut blocks = Vec::new();
        let mut at = 0;
        for (c, change) in merge.changes.iter().enumerate() {
            if merge.resolved(c) {
                continue;
            }
            let lines = self.range_in(1, c);
            let start = pane.editor.lines_text(0..lines.start).len().max(at);
            let end = pane.editor.lines_text(0..lines.end).len().max(start);
            out.push_str(&text[at..start]);
            at = end;
            let lines = |side: usize, lines: &Range<u32>| {
                split_lines(self.panes[side].editor.lines_text(lines.clone()))
            };
            let (left, right) = (lines(0, &change.left), lines(2, &change.right));
            let side = match change.kind {
                ChunkKind::Right => &right,
                _ => &left,
            };
            if change.kind == ChunkKind::Conflict || !side.is_empty() {
                end_line(&mut out);
            }
            let first = out.len();
            if change.kind == ChunkKind::Conflict {
                let labels = [labels[0].as_str(), labels[1].as_str()];
                push_conflict(&mut out, [&left, &right], labels, of_lines, line_break);
            } else {
                for line in side {
                    match of_lines {
                        Some(line_break) => out.push_str(&convert_line_breaks(line, line_break)),
                        None => out.push_str(line),
                    }
                }
            }
            if at < text.len() {
                end_line(&mut out);
            }
            blocks.push(Block {
                change: c,
                choices: merge.choices[c],
                range: first..out.len(),
                result: text[start..end].to_string(),
            });
        }
        out.push_str(&text[at..]);
        Some(Written { text: out, blocks })
    }

    /// True if Replace all changed lines of the result that `written` does not have, as they are in
    /// a change that waits.
    fn leaves_out_edits(&self, written: &Written) -> bool {
        let Some(merge) = &self.merge else {
            return false;
        };
        written.blocks.iter().any(|block| {
            let change = &merge.changes[block.change];
            let expected = match block.choices {
                [Choice::Taken, _] => self.panes[0].editor.lines_text(change.left.clone()),
                [_, Choice::Taken] => self.panes[2].editor.lines_text(change.right.clone()),
                _ => merge.base_text(block.change),
            };
            let lines = |text: &str| convert_line_breaks(text, "\n").trim_end().to_string();
            lines(expected) != lines(&block.result)
        })
    }

    /// True if a line of the result starts a conflict, and no side has such a line.
    fn has_markers(&self) -> bool {
        let found = |pane: &Pane| {
            let mut lines = pane.editor.text().split(['\n', '\r']);
            lines.any(|line| line.starts_with("<<<<<<< "))
        };
        found(&self.panes[1]) && !found(&self.panes[0]) && !found(&self.panes[2])
    }

    /// Saves one pane. If it needs an answer first, it opens a dialog and returns false.
    fn save(&mut self, side: usize, options: SaveOptions) -> bool {
        if self.replaces_file {
            self.ask_to_save(Dialog::Replace(side), options);
            return false;
        }
        let written = self.text_with_open_changes();
        let leaves_out = written
            .as_ref()
            .is_some_and(|written| self.leaves_out_edits(written));
        let has_markers = self.merge.is_some() && self.has_markers();
        match self.panes[side].save(options, written) {
            Ok(()) => {
                self.saved = true;
                self.message = None;
                if let Some(merge) = &mut self.merge {
                    let (unresolved, conflicts) = (merge.unresolved(), merge.conflicts());
                    merge.saved_unresolved = Some(conflicts + usize::from(has_markers));
                    if let Some(disk) = &self.panes[side].disk {
                        crate::conflicts::note_saved(&disk.path);
                    }
                    let parts = [
                        (conflicts, "unresolved conflict", "unresolved conflicts"),
                        (unresolved - conflicts, "change applied", "changes applied"),
                    ];
                    let parts: Vec<String> = parts
                        .into_iter()
                        .filter(|(count, ..)| *count > 0)
                        .map(|(count, one, many)| count_text(count, one, many))
                        .collect();
                    if !parts.is_empty() {
                        let mut message = format!("Saved with {}", parts.join(" and "));
                        if leaves_out {
                            message.push_str(". Replacements in them were not saved");
                        }
                        self.message = Some(message);
                    }
                }
                true
            }
            Err(SaveError::Conflict) => {
                self.ask_to_save(Dialog::Conflict(side), options);
                false
            }
            Err(SaveError::Lossy) => {
                self.ask_to_save(Dialog::Lossy(side), options);
                false
            }
            Err(SaveError::Encoding(c)) => {
                self.ask_to_save(Dialog::Encoding(side, c), options);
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
        // The width of a tab is the one of the view on the screen, as tabs of the window differ.
        crate::text::set_tab_width(self.display.tab_width);
        // Ctrl+S saves also when the text does not have the focus, as after a click on a button.
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save_all();
        }
        if self.binary.is_some() {
            let labels = match &self.conflict_titles {
                Some([ours, _, theirs]) => [ours.clone(), theirs.clone()],
                None => [self.panes[0].label.clone(), self.panes[1].label.clone()],
            };
            let notice = self.notice();
            if let Some(binary) = &mut self.binary {
                self.tool_request =
                    binary.show(ui, [&labels[0], &labels[1]], self.tools, notice.as_ref());
            }
            return;
        }
        if !crate::app::dialog_is_open(&ctx) {
            if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::G)) {
                self.open_go_to();
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::H)) {
                self.open_find(true);
            }
        }
        self.take_change_keys(ui);
        for pane in &mut self.panes {
            let reloaded = pane.check_disk(&ctx);
            self.reloaded |= reloaded;
            if reloaded && let Some(merge) = &mut self.merge {
                merge.follow_disk(pane.followed.take());
            }
        }
        self.refresh_diff(&ctx);
        if self.diff_ready()
            && let Some(first) = self.end_jump.take()
        {
            let count = self.change_count();
            if count > 0 {
                let target = if first { 0 } else { count - 1 };
                self.current = Some(target);
                self.pending_jump = Some(target);
            }
        }
        self.toolbar(ui);
        for side in 0..self.panes.len() {
            if self.panes[side].changed_on_disk {
                let mut reload = false;
                let mut keep = false;
                ui.horizontal(|ui| {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("{} changed on disk.", self.panes[side].label),
                    );
                    reload = ui.button("Load the disk version").clicked();
                    keep = ui.button("Keep my edits").clicked();
                });
                if reload
                    && self.panes[side].reload()
                    && let Some(merge) = &mut self.merge
                {
                    merge.follow_disk(self.panes[side].followed.take());
                }
                if keep {
                    self.panes[side].changed_on_disk = false;
                }
            }
        }
        if let Some(notice) = self.notice() {
            notice.show(ui);
            ui.add_space(4.0);
        }
        egui::Panel::bottom("anydiff file status").show(ui, |ui| self.status_bar(ui));
        match self.mode {
            ViewMode::Unified if self.merge.is_none() => self.unified(ui),
            _ => self.side_by_side(ui),
        }
        self.show_dialog(&ctx);
    }

    /// What to say about two files without a visible change.
    pub(crate) fn notice(&self) -> Option<Notice> {
        let [left, right] = &self.panes[..] else {
            return None;
        };
        if let Some(binary) = &self.binary {
            let same = binary.differing_bytes() == 0 && binary.is_ready();
            return same.then(|| Notice::of_same_bytes(left, right));
        }
        let ignored = self.ignored.filter(|_| self.diff_ready())?;
        Notice::of_texts(left, right, ignored)
    }

    fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog else {
            return;
        };
        let (side, text, action) = match dialog {
            Dialog::Conflict(side) => (
                side,
                "The file has changed on disk.".to_string(),
                "Overwrite the disk version",
            ),
            Dialog::Replace(side) => (
                side,
                "This file already exists. The merge result does not include its changes."
                    .to_string(),
                "Replace the file",
            ),
            Dialog::Lossy(side) => (
                side,
                "The file contains invalid bytes. Saving will change them.".to_string(),
                "Save anyway",
            ),
            Dialog::Encoding(side, c) => (
                side,
                format!(
                    "{} cannot encode the character {c}.",
                    self.panes[side].format.encoding.name()
                ),
                "Save as UTF-8",
            ),
        };
        let mut close = false;
        let mut confirm = false;
        egui::Modal::new(egui::Id::unique("anydiff save dialog")).show(ctx, |ui| {
            ui.strong(&self.panes[side].label);
            ui.label(text);
            ui.horizontal(|ui| {
                confirm = ui.button(action).clicked();
                close = ui.button("Cancel").clicked();
            });
        });
        if confirm {
            self.dialog = None;
            let mut options = self.save_options;
            match dialog {
                Dialog::Conflict(_) => options.overwrite_changes = true,
                Dialog::Replace(_) => self.replaces_file = false,
                Dialog::Lossy(_) => options.allow_lossy = true,
                Dialog::Encoding(..) => options.change_to_utf8 = true,
            }
            self.save(side, options);
        } else if close {
            self.dialog = None;
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        let narrow = ui.available_width() < NARROW_TOOLBAR;
        let mut rows = Rows::new(ui, "anydiff file toolbar", |ui| {
            if self.tools.history.is_some() {
                self.tool_request = self.tool_request.or(self.tools.history_button(ui));
                ui.separator();
            }
            self.tool_request = self.tool_request.or(self.tools.resolve_button(ui, narrow));
            self.tool_request = self.tool_request.or(self.tools.deletion_button(ui, narrow));
            if self.panes.iter().any(Pane::writable) {
                let dirty = self.is_dirty();
                if ui
                    .add_enabled(
                        dirty,
                        egui::Button::new(button_text(icon::FLOPPY_DISK, "Save", narrow)),
                    )
                    .on_hover_text(Command::Save.hint("Save"))
                    .clicked()
                {
                    self.save_all();
                }
            }
            self.display_menu(ui);
            let finding = self.find.is_some();
            if ui
                .selectable_label(finding, icon::MAGNIFYING_GLASS)
                .on_hover_text(Command::Find.hint("Find"))
                .clicked()
            {
                match finding {
                    true => self.close_find(),
                    false => self.open_find(false),
                }
            }
            ui.separator();
        });
        self.toolbar_left(ui, &mut rows);
        rows.finish(ui);
        let mut escape = self.dialog.is_none() && closes_a_bar(ui.ctx());
        if escape && self.aligning.take().is_some() {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            escape = false;
        }
        self.find_bar(ui, escape);
        self.go_to_bar(ui);
    }

    fn toolbar_left(&mut self, ui: &mut Ui, rows: &mut Rows) {
        rows.group(ui, false, |ui| {
            self.tool_request = self.tool_request.or(self.tools.files_button(ui));
            self.tool_request = self.tool_request.or(self.tools.swap_button(ui));
        });
        rows.group(ui, true, |ui| self.change_buttons(ui));
        if self.merge.is_some() {
            self.merge_toolbar(ui, rows);
        } else {
            self.comparison_toolbar(ui, rows);
        }
    }

    /// The buttons of the previous and next change, and how many there are.
    fn change_buttons(&mut self, ui: &mut Ui) {
        use egui_phosphor::regular as icon;
        if ui
            .button(icon::ARROW_UP)
            .on_hover_text(Command::PreviousChange.hint("Previous change"))
            .clicked()
        {
            self.step(false);
        }
        if ui
            .button(icon::ARROW_DOWN)
            .on_hover_text(Command::NextChange.hint("Next change"))
            .clicked()
        {
            self.step(true);
        }
        // A merge counts the changes that wait for a choice.
        let waiting = self.waiting_changes();
        let count = waiting.len();
        let position = self
            .current
            .and_then(|c| waiting.iter().position(|&w| w == c));
        let status = match (count, position) {
            (0, _) if self.merge.is_some() => "No changes left".to_string(),
            (0, _) => "No differences".to_string(),
            (n, Some(i)) => format!("Change {} of {n}", i + 1),
            (1, None) => "1 change".to_string(),
            (n, None) => format!("{n} changes"),
        };
        ui.label(status);
    }

    fn merge_toolbar(&mut self, ui: &mut Ui, rows: &mut Rows) {
        use egui_phosphor::regular as icon;
        let (unresolved, conflicts) = (self.unresolved(), self.conflicts());
        let others = unresolved - conflicts;
        rows.group(ui, true, |ui| {
            if unresolved == 0 {
                ui.label("All changes resolved");
            }
            if others > 0 {
                ui.label(format!("{others} to apply"));
            }
            if conflicts > 0 {
                let text = count_text(conflicts, "conflict", "conflicts");
                ui.colored_label(ui.visuals().warn_fg_color, text);
            }
        });
        rows.group(ui, false, |ui| {
            let text = format!("{}  Apply non-conflicting", icon::LIGHTNING);
            if ui
                .add_enabled(others > 0, egui::Button::new(text))
                .on_hover_text("Apply all changes without conflicts")
                .clicked()
            {
                self.apply_non_conflicting();
            }
        });
    }

    fn comparison_toolbar(&mut self, ui: &mut Ui, rows: &mut Rows) {
        use egui_phosphor::regular as icon;
        rows.group(ui, true, |ui| self.compare_options_buttons(ui));
        rows.group(ui, true, |ui| {
            segmented(ui, |ui| {
                ui.selectable_value(&mut self.mode, ViewMode::SideBySide, icon::COLUMNS)
                    .on_hover_text("Side by side");
                ui.selectable_value(&mut self.mode, ViewMode::Unified, icon::ROWS)
                    .on_hover_text("Unified");
            });
            if ui
                .selectable_label(self.collapses(), icon::ARROWS_IN_LINE_VERTICAL)
                .on_hover_text("Collapse unchanged lines")
                .clicked()
            {
                self.toggle_collapse();
            }
        });
        rows.group(ui, true, |ui| {
            // The bar of files without a visible change says it too.
            let seen = self.diff.hunks.is_empty();
            if self.diff.line_endings_differ && self.options.ignore_line_endings && !seen {
                ui.weak("Line endings differ");
            }
        });
    }

    /// The buttons of what the comparison ignores.
    fn compare_options_buttons(&mut self, ui: &mut Ui) {
        let before = self.options;
        let choices = [
            (Whitespace::Exact, "Compare", "Compare all whitespace"),
            (
                Whitespace::Trim,
                "Trim",
                "Ignore leading and trailing whitespace",
            ),
            (Whitespace::Ignore, "Ignore", "Ignore all whitespace"),
        ];
        let current = choices
            .iter()
            .find(|(value, ..)| *value == self.options.whitespace)
            .map_or("", |(_, name, _)| name);
        // Line endings are compared only on request: the label says so then.
        let label = if self.options.ignore_line_endings {
            format!("Whitespace: {current}")
        } else {
            format!("Whitespace: {current}, line endings")
        };
        egui::ComboBox::from_id_salt("anydiff whitespace")
            .selected_text(&label)
            .show_ui(ui, |ui| {
                for (value, name, tip) in choices {
                    ui.selectable_value(&mut self.options.whitespace, value, name)
                        .on_hover_text(tip);
                }
                ui.separator();
                ui.checkbox(&mut self.options.ignore_line_endings, "Ignore line endings")
                    .on_hover_text("Treat CRLF, CR and LF as equal");
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, &label));
        if ui
            .selectable_label(self.options.ignore_case, "Aa")
            .on_hover_text("Ignore case")
            .clicked()
        {
            self.options.ignore_case = !self.options.ignore_case;
        }
        self.ignored_lines_menu(ui);
        if self.options != before {
            self.recompute_now();
        }
    }

    /// Opens the bar of Ctrl+G.
    pub fn open_go_to(&mut self) {
        self.go_to = Some(GoToBar {
            text: String::new(),
            focus: true,
        });
    }

    fn go_to_bar(&mut self, ui: &mut Ui) {
        let escape = self.dialog.is_none() && closes_a_bar(ui.ctx());
        let Some(bar) = &mut self.go_to else {
            return;
        };
        let lines = self.panes[self.active].editor.lines().len().max(1);
        let side = match (self.active, self.merge.is_some()) {
            (0, _) => "left side",
            (1, true) => "result",
            _ => "right side",
        };
        let (mut go, mut close) = (false, false);
        ui.horizontal(|ui| {
            ui.label(format!("Go to line of the {side}"));
            let edit = ui.add(
                egui::TextEdit::singleline(&mut bar.text)
                    .hint_text(format!("1-{lines} or line:column"))
                    .desired_width(180.0),
            );
            if bar.focus {
                edit.request_focus();
                bar.focus = false;
            }
            go = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            close = escape;
            go |= ui.button("Go").clicked();
            close |= ui.button("Close").clicked();
        });
        if go {
            match parse_line_column(&bar.text) {
                Some((line, column)) => {
                    self.go_to = None;
                    self.go_to_line(line, column);
                }
                None => self.message = Some(format!("Invalid line: {}", bar.text.trim())),
            }
        } else if close {
            self.go_to = None;
            self.focus_text = true;
        }
    }

    /// Moves the cursor of the active side to a line and a column counted from 0,
    /// clamped to the text, and scrolls to it. The column counts tabs as the status bar does.
    pub fn go_to_line(&mut self, line: usize, column: usize) {
        let editor = &mut self.panes[self.active].editor;
        let line = line.min(editor.lines().len().saturating_sub(1));
        let col = editor.col_at_visual(line, column);
        let pos = editor.pos(line, col);
        editor.click(pos, false);
        // The cursor is shown only side by side.
        self.mode = ViewMode::SideBySide;
        self.reveal_cursor = true;
        self.center_cursor = true;
        self.focus_text = true;
        self.message = None;
    }

    /// The line and the byte in the line of the cursor of the active side.
    pub fn cursor(&self) -> (usize, usize) {
        let editor = &self.panes[self.active].editor;
        editor.line_col(editor.selection.head)
    }

    /// The line of the cursor of the active side, counted from 0.
    pub fn cursor_line(&self) -> usize {
        let editor = &self.panes[self.active].editor;
        editor.line_of(editor.selection.head)
    }

    /// Opens the find bar with the selected text, or gives it the focus.
    fn open_find(&mut self, replace: bool) {
        // While the user types in the bar, its query stays.
        let take_selection = self.find.is_none() || self.text_focused;
        let editor = &self.panes[self.active].editor;
        let selected = Some(editor.selected_text())
            .filter(|text| take_selection && !text.is_empty() && !text.contains(['\n', '\r']))
            .map(str::to_string);
        let options = self.find_options;
        let find = self.find.get_or_insert_with(|| FindBar::new(options));
        if let Some(selected) = selected {
            find.query = match find.options.regex {
                true => regex::escape(&selected),
                false => selected,
            };
        }
        find.replace |= replace;
        // With a query there, Replace goes on with the replacement.
        find.focus_replacement = replace && !find.query.is_empty();
        find.focus = !find.focus_replacement;
    }

    fn close_find(&mut self) {
        if let Some(find) = self.find.take() {
            self.find_options = find.options;
            self.focus_text = true;
        }
    }

    fn find_regex(&self) -> Option<Regex> {
        self.find.as_ref()?.regex()?.ok()
    }

    /// The bar with the query and its options, and a row for the replacement.
    fn find_bar(&mut self, ui: &mut Ui, escape: bool) {
        use egui_phosphor::regular as icon;
        let (position, count) = self.found_place();
        let writable = self.panes[self.active].writable();
        let Some(find) = &mut self.find else {
            return;
        };
        let (mut close, mut search) = (escape, None);
        let (mut replace_one, mut replace_all) = (false, false);
        let enter = |ui: &Ui, edit: &egui::Response| {
            edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        };
        const FIELD: f32 = 240.0;
        let caret = ui.spacing().interact_size.y;
        ui.horizontal(|ui| {
            let (glyph, hint) = match find.replace {
                true => (icon::CARET_DOWN, "Hide replace"),
                false => (icon::CARET_RIGHT, "Show replace"),
            };
            let button = egui::Button::new(glyph).frame(false);
            let button = ui.add_sized([caret, caret], button).on_hover_text(hint);
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, hint));
            if button.clicked() {
                find.replace = !find.replace;
            }
            let edit = ui.add(
                egui::TextEdit::singleline(&mut find.query)
                    .hint_text("Find")
                    .desired_width(FIELD),
            );
            if std::mem::take(&mut find.focus) {
                edit.request_focus();
            }
            if enter(ui, &edit) {
                search = Some(!ui.input(|i| i.modifiers.shift));
                find.focus = true;
            }
            option_buttons(ui, &mut find.options);
            if ui.button("Previous").on_hover_text("Shift+Enter").clicked() {
                search = Some(false);
            }
            let keys = Command::FindNext.keys().unwrap_or_default();
            let next = ui.button("Next").on_hover_text(format!("Enter, {keys}"));
            if next.clicked() {
                search = Some(true);
            }
            if ui.button("Close").clicked() {
                close = true;
            }
            match find.regex() {
                Some(Err(error)) => {
                    let color = ui.visuals().error_fg_color;
                    ui.colored_label(color, "Invalid regular expression")
                        .on_hover_text(egui::RichText::new(error).monospace());
                }
                Some(Ok(_)) => {
                    ui.weak(match (position, count) {
                        (_, 0) => "No results".to_string(),
                        (Some(position), _) => format!("{} of {count}", position + 1),
                        (None, _) => count_text(count, "result", "results"),
                    });
                }
                None => {}
            }
        });
        if find.replace {
            ui.horizontal(|ui| {
                ui.add_space(caret + ui.spacing().item_spacing.x);
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut find.replacement)
                        .hint_text("Replace")
                        .desired_width(FIELD),
                );
                if std::mem::take(&mut find.focus_replacement) {
                    edit.request_focus();
                }
                if enter(ui, &edit) {
                    replace_one = true;
                    find.focus_replacement = true;
                }
                let on = writable && count > 0;
                let hint = if writable {
                    ""
                } else {
                    "This side is read-only"
                };
                let button = |ui: &mut Ui, text: &str| {
                    let button = ui.add_enabled(on, egui::Button::new(text));
                    match hint {
                        "" => button,
                        hint => button.on_disabled_hover_text(hint),
                    }
                    .clicked()
                };
                replace_one |= button(ui, "Replace");
                replace_all = button(ui, "Replace all");
            });
        }
        if close {
            self.close_find();
        } else if let Some(forward) = search {
            self.find_next(forward);
        } else if replace_one {
            self.replace_match(ui.ctx());
        } else if replace_all {
            self.replace_matches(ui.ctx());
        }
    }

    /// The place of the selected match, and the number of matches: those of the active side, or
    /// those of the lines of the unified view.
    fn found_place(&self) -> (Option<usize>, usize) {
        let (Some(find), Some(regex)) = (&self.find, self.find_regex()) else {
            return (None, 0);
        };
        let unified = self.mode == ViewMode::Unified && self.merge.is_none();
        let versions: Vec<u64> = self.panes.iter().map(|p| p.editor.version()).collect();
        let mut found = self.found.borrow_mut();
        let current = found.as_ref().is_some_and(|found| {
            found.query == find.query
                && found.options == find.options
                && found.unified == unified
                && found.active == self.active
                && found.versions == versions
                && found.diff_versions == self.diff_versions
        });
        if !current {
            let matches = if unified {
                let (rows, _) = self.rows_with(false);
                let place = |m: UnifiedMatch| {
                    let start = self.panes[m.side].editor.lines()[m.line].start;
                    (m.side, start + m.range.start..start + m.range.end)
                };
                let matches = self.unified_matches(&rows, &regex);
                matches.into_iter().map(place).collect()
            } else {
                regex
                    .find_iter(self.panes[self.active].editor.text())
                    .filter(|m| !m.is_empty())
                    .map(|m| (self.active, m.range()))
                    .collect()
            };
            *found = Some(Found {
                query: find.query.clone(),
                options: find.options,
                unified,
                active: self.active,
                versions,
                diff_versions: self.diff_versions,
                matches,
            });
        }
        let matches = &found.as_ref().expect("the matches").matches;
        let selected = (
            self.active,
            self.panes[self.active].editor.selection.range(),
        );
        (matches.iter().position(|m| *m == selected), matches.len())
    }

    /// Replaces the selected match, and selects the next one.
    fn replace_match(&mut self, ctx: &egui::Context) {
        let selected = self.panes[self.active].editor.selection.range();
        let replaced = self.replace_where(ctx, |range| *range == selected) > 0;
        // Replace stays on its side, and the new text can have a match too.
        let stays = replaced || self.panes[self.active].writable();
        if stays && self.mode == ViewMode::Unified && self.merge.is_none() {
            if let Some(regex) = self.find_regex() {
                let end = self.panes[self.active].editor.selection.range().end;
                self.find_next_unified(&regex, true, replaced.then_some(end), true);
            }
            return;
        }
        self.find_next(true);
    }

    /// Replaces every match of the active side, in one step of the undo history.
    fn replace_matches(&mut self, ctx: &egui::Context) {
        // The user did not look at each change of a merge that has a match: they stay open.
        if let Some(merge) = &mut self.merge {
            merge.reloading = true;
        }
        let count = self.replace_where(ctx, |_| true);
        if let Some(merge) = &mut self.merge {
            merge.reloading = false;
        }
        self.focus_text = true;
        self.message = Some(format!(
            "{} replaced",
            count_text(count, "match", "matches")
        ));
        self.reveal_cursor = true;
    }

    fn replace_where(
        &mut self,
        ctx: &egui::Context,
        places: impl Fn(&Range<usize>) -> bool,
    ) -> usize {
        let pane = &mut self.panes[self.active];
        let Some(find) = self.find.as_ref().filter(|_| pane.writable()) else {
            return 0;
        };
        let line_break = pane.editor.line_break();
        let parts = find.replacements(pane.editor.text(), line_break, places);
        if !parts.is_empty() {
            pane.editor.replace_ranges(&parts);
            self.refresh_diff(ctx);
        }
        parts.len()
    }

    /// Selects the next match in the order of the rows of the unified view: removed lines are of
    /// the left text, and added ones of the right text. An unchanged line counts once. With
    /// `after` the search goes on from that place of the active side. With `one_side` it finds
    /// only matches of that side.
    fn find_next_unified(
        &mut self,
        regex: &Regex,
        forward: bool,
        after: Option<usize>,
        one_side: bool,
    ) {
        // Matches in folded lines count too.
        let (rows, _) = self.rows_with(false);
        let mut matches = self.unified_matches(&rows, regex);
        let active = self.active;
        if one_side {
            matches.retain(|m| m.side == active);
        }
        // The selected match, or the place before the first row on the screen
        let editor = &self.panes[active].editor;
        let selected = editor.selection.range();
        let from = if let Some(after) = after {
            // A match that starts at this place counts.
            let (line, col) = editor.line_col(after);
            let row = rows
                .iter()
                .position(|row| row.side(active) == active && row.line(active) == Some(line));
            (row.unwrap_or(0), col.checked_sub(1))
        } else if selected.is_empty() {
            let top = self.rows.get(self.unified_top_row());
            let place = |row: &Row| (row.left, row.right);
            let row = top.and_then(|top| rows.iter().position(|row| place(row) == place(top)));
            (row.unwrap_or(0), None)
        } else {
            let (line, col) = editor.line_col(selected.start);
            let row = rows
                .iter()
                .position(|row| row.side(active) == active && row.line(active) == Some(line));
            (row.unwrap_or(0), Some(col))
        };
        let place = |m: &UnifiedMatch| (m.row, Some(m.range.start));
        let next = if forward {
            let next = matches.iter().find(|m| place(m) > from);
            next.or(matches.first())
        } else {
            let before = matches.iter().rev().find(|m| place(m) < from);
            before.or(matches.last())
        };
        let Some(UnifiedMatch {
            row,
            side,
            line,
            range,
        }) = next.cloned()
        else {
            self.message = Some("No results".to_string());
            return;
        };
        let row = rows[row];
        self.active = side;
        let editor = &mut self.panes[side].editor;
        let start = editor.lines()[line].start;
        editor.selection = Selection {
            anchor: start + range.start,
            head: start + range.end,
        };
        self.reveal_row(row);
    }

    /// Brings a row of the unified view on the screen, with the match selected in it.
    fn reveal_row(&mut self, row: Row) {
        let fold = self.rows.iter().find_map(|fold| match fold.kind {
            RowKind::Fold(hidden) => {
                let first = fold.left?;
                Some(first..first + hidden)
                    .filter(|lines| row.left.is_some_and(|l| lines.contains(&l)))
            }
            _ => None,
        });
        if let Some(lines) = fold.filter(|_| row.kind == RowKind::Context) {
            self.open_lines(lines);
        }
        self.unified_reveal = self.rows.iter().position(|shown| *shown == row);
        // The same match is in view if the sides are shown next to each other after this.
        self.reveal_cursor = true;
        self.center_cursor = true;
        self.message = None;
    }

    /// Selects bytes of a line of a side, and brings them on the screen. The find bar opens with
    /// the query that found them. If the text changed since, it is the match closest to the line.
    pub(crate) fn show_match(
        &mut self,
        side: usize,
        line: usize,
        bytes: Range<usize>,
        by: &FindBar,
    ) {
        let Some(Ok(regex)) = by.regex().filter(|_| self.is_text()) else {
            return;
        };
        let editor = &mut self.panes[side].editor;
        let count = editor.lines().len();
        let first = |line: usize| {
            let text = (line < count).then(|| editor.line(line))?;
            let mut found = regex.find_iter(text).filter(|m| !m.is_empty());
            found.next().map(|m| (line, m.range()))
        };
        let there = first(line).filter(|(_, found)| *found == bytes);
        let close = || {
            // The text can have fewer lines now.
            let line = line.min(count.saturating_sub(1));
            (0..count)
                .find_map(|apart| first(line + apart).or_else(|| first(line.checked_sub(apart)?)))
        };
        let Some((line, bytes)) = there.or_else(close) else {
            return;
        };
        let (start, end) = (editor.pos(line, bytes.start), editor.pos(line, bytes.end));
        editor.click(start, false);
        editor.click(end, true);
        self.active = side;
        let mut find = FindBar::new(by.options);
        find.query.clone_from(&by.query);
        self.find = Some(find);
        if self.mode == ViewMode::Unified && self.merge.is_none() {
            let (rows, _) = self.rows_with(false);
            let shows = |row: &&Row| row.side(side) == side && row.line(side) == Some(line);
            if let Some(row) = rows.iter().find(shows) {
                self.reveal_row(*row);
            }
            return;
        }
        self.reveal_cursor = true;
        self.center_cursor = true;
        self.focus_text = true;
    }

    /// The matches in the rows of the unified view.
    fn unified_matches(&self, rows: &[Row], regex: &Regex) -> Vec<UnifiedMatch> {
        let mut matches = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let side = row.side(self.active);
            let editor = &self.panes[side].editor;
            if let Some(line) = row.line(side).filter(|&l| l < editor.lines().len()) {
                let found = regex.find_iter(editor.line(line)).filter(|m| !m.is_empty());
                matches.extend(found.map(|m| UnifiedMatch {
                    row: index,
                    side,
                    line,
                    range: m.range(),
                }));
            }
        }
        matches
    }

    /// The first row of the unified view on the screen.
    fn unified_top_row(&self) -> usize {
        let top = self.unified_offset.max(0.0).ceil();
        match &self.unified_starts {
            Some(starts) => starts.partition_point(|&start| (start as f32) < top),
            None => top as usize,
        }
    }

    /// Selects the next or previous match in the active pane, wrapping at the ends.
    fn find_next(&mut self, forward: bool) {
        let Some(regex) = self.find_regex() else {
            return;
        };
        if self.mode == ViewMode::Unified && self.merge.is_none() {
            self.find_next_unified(&regex, forward, None, false);
            return;
        }
        let editor = &mut self.panes[self.active].editor;
        let text = editor.text();
        let range = editor.selection.range();
        let full = |m: &regex::Match| !m.is_empty();
        let found = if forward {
            let after = regex.find_iter(text).filter(full);
            let mut after = after.skip_while(|m| m.start() < range.end);
            let next = after.next().or_else(|| regex.find_iter(text).find(full));
            next.map(|m| m.range())
        } else {
            let before = regex.find_iter(text).filter(full);
            let before: Vec<_> = before.map(|m| m.range()).collect();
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
            None => self.message = Some("No results".to_string()),
        }
    }

    /// The changes that F7 goes through: all of them, or those of a merge that wait for a choice.
    fn waiting_changes(&self) -> Vec<usize> {
        match &self.merge {
            Some(merge) => (0..self.changes())
                .filter(|&c| c < merge.changes.len() && !merge.resolved(c))
                .collect(),
            None => (0..self.changes()).collect(),
        }
    }

    /// Moves to the next or previous change of a merge that waits for a choice.
    fn step_merge(&mut self, forward: bool) {
        let waiting = self.waiting_changes();
        let top = self.line_at_row(1, self.offsets[1]).0 as u32;
        let target = match (self.current, forward) {
            (Some(i), true) => waiting.iter().find(|&&w| w > i),
            (Some(i), false) => waiting.iter().rev().find(|&&w| w < i),
            (None, true) => waiting
                .iter()
                .find(|&&w| self.range_in(1, w).start >= top)
                .or(waiting.last()),
            (None, false) => waiting
                .iter()
                .rev()
                .find(|&&w| self.range_in(1, w).start <= top)
                .or(waiting.first()),
        };
        if let Some(&target) = target {
            self.current = Some(target);
            self.pending_jump = Some(target);
        }
    }

    /// Moves to the next or previous change. Past the last or before the first, asks the app
    /// for the next or previous file with `step_past_end`.
    fn step(&mut self, forward: bool) {
        if self.merge.is_some() {
            self.step_merge(forward);
            return;
        }
        let count = self.change_count();
        let at_end = match self.current {
            Some(i) => (forward && i + 1 >= count) || (!forward && i == 0),
            None => false,
        };
        if !self.diff_ready() {
            return;
        }
        if count == 0 || at_end {
            self.step_past_end = Some(forward);
            self.pending_jump = self.current;
            return;
        }
        let pane = self.nav_pane();
        let (blocks, side) = (&self.links[0].blocks, [Side::Left, Side::Right][pane]);
        let mut top = self.line_at_row(pane, self.offsets[pane]).0 as u32;
        if self.mode == ViewMode::Unified && self.hunk_rows.len() == count {
            // The start of the first change that is not above the view
            let row_of = |row: usize| match &self.unified_starts {
                Some(starts) => starts[row] as f32,
                None => row as f32,
            };
            let below = |&&row: &&usize| row_of(row) >= self.unified_offset;
            let next = self.hunk_rows.iter().take_while(|row| !below(row)).count();
            top = match next < count {
                true => blocks.start(next, side),
                false => u32::MAX,
            };
        }
        let target = match (self.current, forward) {
            (Some(i), true) => (i + 1).min(count - 1),
            (Some(i), false) => i.saturating_sub(1),
            // A change that starts on the first line of the view is the next one.
            (None, true) => (0..count)
                .find(|&i| blocks.start(i, side) >= top)
                .unwrap_or(count - 1),
            (None, false) => blocks.previous(side, top).unwrap_or(0),
        };
        self.current = Some(target);
        self.pending_jump = Some(target);
    }

    fn geometry(&self, ui: &Ui, rect: Rect) -> Geometry {
        let font = text_font(ui);
        let line_height = ui.fonts_mut(|f| f.row_height(&font));
        let digit_width = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let count = self.panes.len();
        let middle_width = if self.merge.is_some() {
            MERGE_MIDDLE_WIDTH
        } else {
            MIDDLE_WIDTH
        };
        let pane_width =
            ((rect.width() - 2.0 * OVERVIEW_WIDTH - (count - 1) as f32 * middle_width)
                / count as f32)
                .max(0.0);
        // The buttons of the headers have the size of the other buttons, also with a small text.
        let row_height = line_height.max(ui.spacing().interact_size.y);
        let fits = (0..count).all(|side| self.header_width(ui, side) <= pane_width);
        let header_height = match fits {
            true => row_height + 6.0,
            false => 2.0 * row_height + 2.0,
        };
        let body = Rect::from_min_max(
            pos2(rect.left(), rect.top() + header_height),
            pos2(rect.right(), rect.bottom() - SCROLL_BAR_HEIGHT),
        );
        let left_overview = Rect::from_min_size(body.min, vec2(OVERVIEW_WIDTH, body.height()));
        let mut panes = Vec::with_capacity(count);
        let mut middles = Vec::with_capacity(count - 1);
        let mut x = left_overview.right();
        for pane in 0..count {
            if pane > 0 {
                middles.push(Rect::from_min_size(
                    pos2(x, body.top()),
                    vec2(middle_width, body.height()),
                ));
                x += middle_width;
            }
            panes.push(Rect::from_min_size(
                pos2(x, body.top()),
                vec2(pane_width, body.height()),
            ));
            x += pane_width;
        }
        let right_overview =
            Rect::from_min_size(pos2(x, body.top()), vec2(OVERVIEW_WIDTH, body.height()));
        let gutter_width = |pane: &Pane| {
            let digits = pane.editor.lines().len().max(1).to_string().len() as f32;
            digits * digit_width + GUTTER_PADDING + GUTTER_EDGE
        };
        // The first pane has its line numbers on the right, next to the band. The others on the left.
        let gutters: Vec<Rect> = panes
            .iter()
            .zip(&self.panes)
            .enumerate()
            .map(|(i, (rect, pane))| {
                let width = gutter_width(pane);
                if i == 0 {
                    Rect::from_min_max(pos2(rect.right() - width, rect.top()), rect.max)
                } else {
                    Rect::from_min_max(rect.min, pos2(rect.left() + width, rect.bottom()))
                }
            })
            .collect();
        // A pane between two others also has its line numbers on the right, next to the other band.
        let right_gutters: Vec<Option<Rect>> = panes
            .iter()
            .zip(&gutters)
            .enumerate()
            .map(|(i, (rect, gutter))| {
                (i > 0 && i + 1 < count).then(|| {
                    Rect::from_min_max(pos2(rect.right() - gutter.width(), rect.top()), rect.max)
                })
            })
            .collect();
        let blame_width = WIDTH_IN_DIGITS * digit_width;
        let blames: Vec<Option<Rect>> = gutters
            .iter()
            .enumerate()
            .map(|(i, gutter)| {
                let blame = self.blame.as_ref()?;
                // A narrow pane keeps its place for the text.
                let fits = pane_width > 2.0 * blame_width;
                (fits && blame.is_shown(i)).then(|| match i {
                    0 => gutter
                        .with_min_x(gutter.left() - blame_width)
                        .with_max_x(gutter.left()),
                    _ => gutter
                        .with_min_x(gutter.right())
                        .with_max_x(gutter.right() + blame_width),
                })
            })
            .collect();
        let texts: Vec<Rect> = panes
            .iter()
            .zip(&gutters)
            .enumerate()
            .map(|(i, (rect, gutter))| {
                let gutter = blames[i].map_or(*gutter, |blame| gutter.union(blame));
                if i == 0 {
                    let left = rect.left() + TEXT_MARGIN;
                    Rect::from_min_max(
                        pos2(left, rect.top()),
                        pos2((gutter.left() - TEXT_MARGIN).max(left), rect.bottom()),
                    )
                } else {
                    let right = match right_gutters[i] {
                        Some(right_gutter) => right_gutter.left() - TEXT_MARGIN,
                        None => rect.right(),
                    };
                    Rect::from_min_max(
                        pos2(gutter.right() + TEXT_MARGIN, rect.top()),
                        pos2(right, rect.bottom()),
                    )
                }
            })
            .collect();
        let bar = |text: &Rect| {
            Rect::from_min_max(
                pos2(text.left(), text.bottom()),
                pos2(text.right(), text.bottom() + SCROLL_BAR_HEIGHT),
            )
        };
        Geometry {
            header_rows: if fits { 1 } else { 2 },
            horizontal_bars: texts.iter().map(bar).collect(),
            panes,
            gutters,
            blames,
            right_gutters,
            texts,
            middles,
            overviews: [left_overview, right_overview],
            line_height,
            digit_width,
            visible: body.height() / line_height,
        }
    }

    fn side_by_side(&mut self, ui: &mut Ui) {
        let font = text_font(ui);
        let palette = Palette::new(ui.visuals().dark_mode);
        let dark = ui.visuals().dark_mode;
        // A fixed id keeps the focus when a bar above the text opens or closes.
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let id = egui::Id::unique("anydiff text of the sides");
        let response = ui.interact(rect, id, Sense::click_and_drag());
        let takes_focus = std::mem::take(&mut self.focus_text);
        if takes_focus {
            response.request_focus();
        }
        self.update_blame();
        let geometry = self.geometry(ui, rect);
        self.text_top = geometry.panes[0].top();
        self.update_rows(&geometry);
        self.open_at_cursor(&geometry);
        self.text_focused = response.has_focus();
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

        let styles: Vec<_> = self
            .panes
            .iter_mut()
            .map(|pane| pane.styles(ui.ctx(), dark))
            .collect();
        self.handle_mouse(ui, &response, &geometry, &font);
        self.text_menu(ui, &response, &geometry, &font);
        self.handle_scroll(ui, &response, &geometry);
        // The Enter that closed a bar or pressed a button is no key of the text.
        let edited = if response.has_focus() && !takes_focus {
            self.handle_keys(ui, &geometry)
        } else {
            self.keys_without_cursor(ui);
            false
        };
        if edited {
            self.refresh_diff(ui.ctx());
        }
        self.open_at_cursor(&geometry);
        self.apply_scroll(ui, &geometry, &font);
        let editor = &self.panes[self.active].editor;
        let head = editor.selection.head;
        if (self.cursor_seen.0, self.cursor_seen.1) != (self.active, head) {
            self.cursor_seen = (self.active, head, ui.input(|i| i.time));
            let line = editor.line_col(head).0 as u32;
            if let Some((hunk, _)) = self.block_at(self.active, line) {
                self.current = Some(hunk);
            }
        }

        let painter = ui.painter_at(rect);
        let header_height = geometry.panes[0].top() - rect.top();
        let regex = self.find_regex();
        // The headers and the bands next to them have the color of the gutters,
        // from the left edge to the right edge.
        let headers = Rect::from_min_max(rect.min, pos2(rect.right(), geometry.panes[0].top()));
        ui.painter().rect_filled(headers, 0.0, palette.gutter);
        for side in 0..self.panes.len() {
            let i = side;
            let pane_rect = geometry.panes[i];
            let header = Rect::from_min_size(
                pos2(pane_rect.left(), rect.top()),
                vec2(pane_rect.width(), header_height),
            );
            let inner = header.shrink2(vec2(TEXT_MARGIN, 0.0));
            let (change, pick, external) = self.header(ui, inner, side, geometry.header_rows);
            if change || pick {
                self.change_request = Some((side, pick));
            }
            if let Some((path, reveal)) = external
                && let Err(error) = crate::external::open(&path, reveal)
            {
                self.message = Some(error);
            }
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
        for link in 0..self.links.len() {
            self.draw_connectors(&painter, &geometry, link, &palette);
        }
        self.draw_current_outline(&painter, &geometry, &palette);
        self.draw_aligned(&painter, &geometry, &palette);
        for link in 0..self.links.len() {
            self.draw_transfer_buttons(ui, &geometry, link, &palette);
        }
        for bar in 0..2 {
            self.draw_overview(
                &painter,
                &geometry,
                bar,
                &palette,
                ui.visuals().text_color(),
            );
        }
        self.draw_horizontal_bars(&painter, &geometry, ui.visuals().text_color());

        if response.has_focus() {
            let pane = &self.panes[self.active];
            if pane.writable()
                && let Some(cursor) = self.cursor_rect(ui, self.active, &geometry, &font)
            {
                ui.ctx().output_mut(|o| {
                    o.ime = Some(egui::output::IMEOutput {
                        purpose: egui::IMEPurpose::Normal,
                        rect: geometry.texts[self.active],
                        cursor_rect: cursor,
                        should_interrupt_composition: false,
                    })
                });
            }
        }
    }

    /// The width of the header of a side in one row, with little of the path of its folder.
    fn header_width(&self, ui: &Ui, side: usize) -> f32 {
        use egui_phosphor::regular as icon;
        const MIN_FOLDER_WIDTH: f32 = 40.0;
        let pane = &self.panes[side];
        let body = |text: &str| text_width(ui, text, egui::TextStyle::Body);
        let small = |text: &str| text_width(ui, text, egui::TextStyle::Small);
        let mut total = body(icon::LOCK_SIMPLE) + body(&pane.file_name()) + small(&pane.info());
        total += match self.merge.is_some() {
            true => body(SIDE_LABELS[side]),
            false => body(icon::FOLDER_OPEN) + body(icon::GIT_BRANCH),
        };
        if pane.writable() {
            // The place of the mark of unsaved edits, so that the first edit moves no row.
            total += body(icon::CIRCLE);
        }
        if let Some(revision) = &pane.revision {
            total += small(&revision_text(revision)) + REVISION_PADDING;
        }
        if pane.folder().is_some() {
            total += MIN_FOLDER_WIDTH;
        }
        total + 2.0 * TEXT_MARGIN
    }

    /// Draws the header of a side in one row, or in two if one is too short for it: the name with
    /// the buttons, and the revision, the folder and the format.
    /// Returns whether to change the side, whether to choose a Git point for it,
    /// and a file to open with the default app, or in the file manager if the flag is set.
    fn header(
        &self,
        ui: &mut Ui,
        rect: Rect,
        side: usize,
        rows: usize,
    ) -> (bool, bool, Option<(std::path::PathBuf, bool)>) {
        use egui::RichText;
        use egui_phosphor::regular as icon;
        let pane = &self.panes[side];
        let change;
        let mut pick;
        let mut external = None;
        let row = |index: usize| {
            let height = rect.height() / rows as f32;
            let top = rect.top() + index as f32 * height;
            let rect = Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), height));
            (rect, egui::Layout::left_to_right(egui::Align::Center))
        };
        // The format is at the right of the last row, and the rest does not go over it.
        let (last, _) = row(rows - 1);
        let mut info_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(last)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        info_ui.shrink_clip_rect(last);
        let revision = pane.revision.as_deref().map_or(0.0, |revision| {
            let text = text_width(ui, &revision_text(revision), egui::TextStyle::Small);
            text + REVISION_PADDING
        });
        // The status bar has the format too. It gives its place to the revision.
        let info = pane.info();
        let end = match rows == 1
            || revision + text_width(ui, &info, egui::TextStyle::Small) <= last.width()
        {
            true => {
                let info = info_ui.weak(RichText::new(info).small()).rect;
                info.left() - ui.spacing().item_spacing.x
            }
            false => last.right(),
        };
        let child = |ui: &mut Ui, index: usize| {
            let (rect, layout) = row(index);
            let rect = match index == rows - 1 {
                true => rect.with_max_x(end),
                false => rect,
            };
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("anydiff header", side, index))
                    .max_rect(rect)
                    .layout(layout),
            );
            child.shrink_clip_rect(rect);
            child
        };
        let mut first = child(ui, 0);
        {
            let ui = &mut first;
            let (state, tip) = if pane.note.is_some() {
                (icon::FILE, "No text to edit")
            } else if pane.is_new_file() {
                (icon::FILE_PLUS, "New file")
            } else if pane.writable() {
                (icon::PENCIL_SIMPLE, "Editable")
            } else {
                (icon::LOCK_SIMPLE, "Read-only")
            };
            ui.label(state).on_hover_text(tip);
            if self.merge.is_some() && rect.width() > MIN_LABELLED_WIDTH {
                ui.weak(SIDE_LABELS[side]);
            }
            let name = pane.file_name();
            let on_disk = pane
                .disk
                .as_ref()
                .map(|disk| disk.path.clone())
                .filter(|path| path.exists());
            // A long name leaves the place of the buttons and of the mark after it.
            let icon_width = |glyph: &str| text_width(ui, glyph, egui::TextStyle::Body);
            let mut after = 0.0;
            if self.merge.is_none() {
                after += icon_width(icon::FOLDER_OPEN) + icon_width(icon::GIT_BRANCH);
            }
            if pane.writable() {
                after += icon_width(icon::CIRCLE);
            }
            let name = ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - after).max(0.0));
                let name = egui::Label::new(RichText::new(name).strong());
                ui.add(name.sense(egui::Sense::click()).truncate())
            });
            let name = name.inner.on_hover_text(&pane.label);
            // The path of the side: the file on disk, or where it is in the folder of the repository.
            let full_path = on_disk
                .clone()
                .unwrap_or_else(|| pane.path.clone())
                .display()
                .to_string();
            name.context_menu(|ui| {
                if ui
                    .button(format!("{}  Copy path", icon::COPY))
                    .on_hover_text(&full_path)
                    .clicked()
                {
                    ui.ctx().copy_text(full_path.clone());
                    ui.close();
                }
                if let Some(path) = &on_disk {
                    ui.separator();
                    if ui
                        .button(format!(
                            "{}  Open with the default app",
                            icon::ARROW_SQUARE_OUT
                        ))
                        .clicked()
                    {
                        external = Some((path.clone(), false));
                        ui.close();
                    }
                    if ui
                        .button(format!(
                            "{}  Show in {}",
                            icon::FOLDER_OPEN,
                            crate::external::FILE_MANAGER
                        ))
                        .clicked()
                    {
                        external = Some((path.clone(), true));
                        ui.close();
                    }
                }
            });
            change = self.merge.is_none()
                && ui
                    .add(egui::Button::new(icon::FOLDER_OPEN).frame(false))
                    .on_hover_text(format!("Change {} file", ["left", "right"][side.min(1)]))
                    .clicked();
            pick = self.merge.is_none()
                && ui
                    .add(egui::Button::new(icon::GIT_BRANCH).frame(false))
                    .on_hover_text(format!(
                        "Select Git revision ({} side)",
                        ["left", "right"][side.min(1)]
                    ))
                    .clicked();
            if pane.is_dirty() {
                ui.label(RichText::new(icon::CIRCLE).color(ui.visuals().warn_fg_color))
                    .on_hover_text("Unsaved edits");
            }
        }
        let mut second = (rows > 1).then(|| child(ui, 1));
        {
            let ui = second.as_mut().unwrap_or(&mut first);
            if let Some(revision) = &pane.revision {
                let chip = revision_chip(ui, revision, self.merge.is_none());
                pick |= chip.clicked();
            }
            if let Some(parent) = pane.folder().filter(|_| ui.available_width() > 24.0) {
                ui.add(
                    egui::Label::new(RichText::new(parent.display().to_string()).weak().small())
                        .truncate(),
                )
                .on_hover_text(&pane.label);
            }
        }
        (change, pick, external)
    }

    /// The collapsed run under a point of a pane.
    fn fold_at(&self, side: usize, geometry: &Geometry, point: egui::Pos2) -> Option<Fold> {
        let row = (point.y - geometry.texts[side].top()) / geometry.line_height;
        let row = row + self.offsets[side];
        if self.folds.is_empty() || row >= self.total_rows(side) as f32 {
            return None;
        }
        self.fold_with(side, self.line_at_row(side, row).0 as u32)
    }

    /// Byte under a point of a pane, as a position in the editor text.
    fn hit(
        &self,
        ui: &Ui,
        side: usize,
        geometry: &Geometry,
        font: &FontId,
        point: egui::Pos2,
    ) -> usize {
        let pane = &self.panes[side];
        let editor = &pane.editor;
        if editor.lines().is_empty() {
            return 0;
        }
        let text_rect = geometry.texts[side];
        let row = (point.y - text_rect.top()) / geometry.line_height + self.offsets[side];
        if row >= self.total_rows(side) as f32 {
            return editor.text().len();
        }
        let (line, sub) = self.line_at_row(side, row);
        let galley = self.line_galley(ui, side, line, font);
        let x = point.x - text_rect.left() + self.horizontal;
        let y = (sub as f32 + 0.5) * geometry.line_height;
        let index = galley.cursor_from_pos(vec2(x, y)).index.0;
        let text = editor.line(line);
        let index = crate::text::expanded_from_galley(text, index, self.wrap_cols);
        editor.pos(line, byte_at_expanded(text, index))
    }

    fn line_galley(&self, ui: &Ui, side: usize, line: usize, font: &FontId) -> Arc<Galley> {
        let text = self.panes[side].editor.line(line);
        let job = line_job(
            text,
            &[],
            &[],
            [Color32::TRANSPARENT; 2],
            Color32::WHITE,
            font,
            self.wrap_cols,
        );
        ui.fonts_mut(|f| f.layout_job(job))
    }

    /// Place of the cursor of a pane from the top left corner of its line.
    fn cursor_in_line(&self, ui: &Ui, side: usize, font: &FontId) -> egui::Pos2 {
        let editor = &self.panes[side].editor;
        let head = editor.selection.head;
        if editor.lines().is_empty() || editor.after_last_line(head) {
            return egui::Pos2::ZERO;
        }
        let (line, col) = editor.line_col(head);
        let galley = self.line_galley(ui, side, line, font);
        let text = editor.line(line);
        let index = galley_index(text, expanded_index(text, col), self.wrap_cols);
        galley.pos_from_cursor(CCursor::new(index)).min
    }

    /// Screen rect of the cursor of a pane, if it is in view.
    fn cursor_rect(
        &self,
        ui: &Ui,
        side: usize,
        geometry: &Geometry,
        font: &FontId,
    ) -> Option<Rect> {
        let editor = &self.panes[side].editor;
        let line = editor.line_col(editor.selection.head).0;
        let line_row = if editor.after_last_line(editor.selection.head) {
            self.total_rows(side) as f32
        } else {
            self.row_of(side, line as u32)
        };
        // The cursor of a collapsed line is not on the screen.
        if self.fold_with(side, line as u32).is_some() {
            return None;
        }
        let text_rect = geometry.texts[side];
        let y = text_rect.top() + (line_row - self.offsets[side]) * geometry.line_height;
        let in_line = self.cursor_in_line(ui, side, font);
        let rect = Rect::from_min_size(
            pos2(
                text_rect.left() + in_line.x - self.horizontal,
                y + in_line.y,
            ),
            vec2(2.0, geometry.line_height),
        );
        text_rect.intersects(rect).then_some(rect)
    }

    /// Follows a press on one of the scroll bars `areas` until the release. Returns the bar while
    /// it is pressed, with its new scroll if it changes: a drag moves the visible part as far as
    /// the pointer, and a click outside the visible part centers it there, at the release.
    fn press_bar(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        areas: &[BarArea],
    ) -> Option<(Bar, Option<f32>)> {
        let (pressed, down, point) = ui.input(|i| {
            let pointer = &i.pointer;
            (
                pointer.primary_pressed(),
                pointer.primary_down(),
                pointer.interact_pos(),
            )
        });
        if pressed && let Some(point) = point {
            let area = areas
                .iter()
                .find(|area| response.hovered() && area.rect.contains(point));
            self.bar_press = area.map(|area| {
                let at = area.content_at(point);
                BarPress {
                    bar: area.bar,
                    origin: point,
                    scroll: area.scroll,
                    on_thumb: (area.scroll..area.scroll + area.visible).contains(&at),
                    dragged: false,
                }
            });
        }
        let mut press = self.bar_press?;
        let area = areas.iter().find(|area| area.bar == press.bar);
        let scroll = area.zip(point).and_then(|(area, point)| {
            press.dragged |= press.origin.distance(point) > BAR_DRAG_START;
            if press.dragged {
                let moved = area.content_at(point) - area.content_at(press.origin);
                Some(press.scroll + moved)
            } else if !down && !press.on_thumb {
                Some(area.content_at(point) - area.visible / 2.0)
            } else {
                None
            }
        });
        self.bar_press = down.then_some(press);
        Some((press.bar, scroll))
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
        let side = (0..self.panes.len()).find(|&s| geometry.panes[s].contains(point));
        // The text under the pointer takes no part while a scroll bar is pressed.
        let last = self.panes.len() - 1;
        let mut areas: Vec<BarArea> = [0, last]
            .into_iter()
            .enumerate()
            .map(|(bar, pane)| BarArea {
                bar: Bar::Overview(bar),
                rect: geometry.overviews[bar],
                content: self.total_rows(pane).max(1) as f32,
                visible: geometry.visible,
                scroll: self.offsets[pane],
            })
            .collect();
        let content = self.content_width(geometry);
        if self.wrap_cols.is_none() {
            areas.extend((0..=last).map(|i| BarArea {
                bar: Bar::Horizontal(i),
                rect: geometry.horizontal_bars[i],
                content,
                visible: geometry.texts[i].width(),
                scroll: self.horizontal,
            }));
        }
        if let Some((bar, scroll)) = self.press_bar(ui, response, &areas) {
            match (bar, scroll) {
                (Bar::Overview(bar), Some(scroll)) => {
                    let pane = if bar == 0 { 0 } else { last };
                    self.offsets[pane] = scroll;
                    self.follow(pane, geometry.visible);
                }
                (Bar::Horizontal(i), Some(scroll)) => {
                    let max = (content - geometry.texts[i].width()).max(0.0);
                    self.horizontal = scroll.clamp(0.0, max);
                }
                (_, None) => {}
            }
            return;
        }
        let Some(side) = side else {
            return;
        };
        let fold = self.fold_at(side, geometry, point);
        let on_blame = self.aligning.is_none() && self.handle_blame(ui, response, geometry, point);
        if fold.is_some() && response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if ui.input(|i| i.pointer.primary_pressed()) && response.hovered() {
            self.press_off_text = fold.is_some() || on_blame;
        }
        if self.press_off_text {
            if let Some(fold) = fold.filter(|_| response.clicked()) {
                self.open_lines(fold.range(0));
                self.update_rows(geometry);
            }
            return;
        }
        if let Some((pane, line)) = self.aligning {
            if ui.input(|i| i.pointer.primary_pressed()) && response.hovered() {
                self.aligning = None;
                let other = self.panes[side]
                    .editor
                    .line_of(self.hit(ui, side, geometry, font, point));
                match pane {
                    _ if pane == side => {}
                    0 => self.align(line, other as u32),
                    _ => self.align(other as u32, line),
                }
                self.update_rows(geometry);
            }
            return;
        }
        let shift = ui.input(|i| i.modifiers.shift);
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        if response.triple_clicked() {
            let pos = self.hit(ui, side, geometry, font, point);
            let editor = &mut self.panes[side].editor;
            let line = editor.line_of(pos);
            editor.select_line(line);
            self.active = side;
        } else if response.double_clicked() {
            let pos = self.hit(ui, side, geometry, font, point);
            self.panes[side].editor.select_word_at(pos);
            self.active = side;
        } else if ui.input(|i| i.pointer.primary_pressed()) && response.hovered() {
            let pos = self.hit(ui, side, geometry, font, point);
            self.active = side;
            self.panes[side].editor.click(pos, shift);
        } else if response.dragged() && self.active == side {
            let pos = self.hit(ui, side, geometry, font, point);
            self.panes[side].editor.click(pos, true);
        }
    }

    /// The menu of a right click on the text: copy the selection, or the lines of the change
    /// under the click on each side.
    fn text_menu(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        geometry: &Geometry,
        font: &FontId,
    ) {
        use egui_phosphor::regular as icon;
        if response.secondary_clicked()
            && let Some(point) = response.interact_pointer_pos()
        {
            self.menu_line = (0..self.panes.len())
                .find(|&s| geometry.panes[s].contains(point))
                .filter(|&side| self.fold_at(side, geometry, point).is_none())
                .map(|side| {
                    let pos = self.hit(ui, side, geometry, font, point);
                    (side, self.panes[side].editor.line_of(pos) as u32)
                });
            let change = |(side, line)| self.block_at(side, line);
            self.menu_change = self.menu_line.and_then(change).map(|(hunk, _)| hunk);
        }
        let names: &[&str] = if self.merge.is_some() {
            &["left", "result", "right"]
        } else {
            &["left", "right"]
        };
        let mut copied = None;
        let moved = self.menu_line.and_then(|(side, line)| {
            let (_, other) = self.moved_at(side, line)?;
            Some((1 - side, other.start as usize))
        });
        let mut go_to = None;
        response.context_menu(|ui| {
            let selected = self.panes[self.active].editor.selected_text();
            if ui
                .add_enabled(
                    !selected.is_empty(),
                    egui::Button::new(format!("{}  Copy", icon::COPY)),
                )
                .clicked()
            {
                copied = Some(selected.to_string());
                ui.close();
            }
            if let Some(hunk) = self.menu_change.filter(|&h| h < self.changes()) {
                ui.separator();
                for (pane, name) in names.iter().enumerate() {
                    let lines = self.range_in(pane, hunk);
                    let text = self.panes[pane].editor.lines_text(lines.clone());
                    let count = lines.len();
                    let label = match count {
                        0 => format!("{}  No {name} lines", icon::COPY),
                        1 => format!("{}  Copy {name} line", icon::COPY),
                        n => format!("{}  Copy {n} {name} lines", icon::COPY),
                    };
                    if ui
                        .add_enabled(count > 0, egui::Button::new(label))
                        .clicked()
                    {
                        copied = Some(text.to_string());
                        ui.close();
                    }
                }
            }
            if let Some((side, line)) = moved {
                ui.separator();
                let name = names[side];
                let label = format!(
                    "{}  Go to {name} line {}",
                    icon::ARROWS_LEFT_RIGHT,
                    line + 1
                );
                if ui.button(label).clicked() {
                    go_to = Some((side, line));
                    ui.close();
                }
            }
            if self.merge.is_none() {
                ui.separator();
                self.align_items(ui);
                ui.separator();
                self.patch_items(ui);
            }
        });
        if let Some((side, line)) = go_to {
            self.active = side;
            self.go_to_line(line, 0);
        }
        if let Some(text) = copied {
            ui.ctx().copy_text(text);
        }
    }

    /// Whole lines that the mouse wheel scrolled down in this frame, up if negative.
    /// A notch is `WHEEL_LINES` lines and a page is `page` lines. The points of a touchpad,
    /// and parts of a notch, add up to whole lines.
    fn wheel_lines(&mut self, ui: &Ui, line_height: f32, page: f32) -> f32 {
        let points: f32 = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    // Shift scrolls sideways and Ctrl zooms
                    Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } if !modifiers.shift && !modifiers.command && !modifiers.ctrl => {
                        let lines = match unit {
                            egui::MouseWheelUnit::Point => return Some(-delta.y),
                            egui::MouseWheelUnit::Line => WHEEL_LINES,
                            egui::MouseWheelUnit::Page => page,
                        };
                        Some(-delta.y * lines * line_height)
                    }
                    _ => None,
                })
                .sum()
        });
        // What is left of the other direction does not count
        if points * self.wheel_rest < 0.0 {
            self.wheel_rest = 0.0;
        }
        self.wheel_rest += points;
        let lines = (self.wheel_rest / line_height).trunc();
        self.wheel_rest -= lines * line_height;
        lines
    }

    fn handle_scroll(&mut self, ui: &Ui, response: &egui::Response, geometry: &Geometry) {
        if !response.hovered() {
            return;
        }
        let delta = ui.input(|i| i.smooth_scroll_delta);
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let side = geometry
            .middles
            .iter()
            .position(|middle| pointer.is_some_and(|p| p.x < middle.center().x))
            .unwrap_or(self.panes.len() - 1);
        // The wheel moves by whole lines, so that no line is cut at the top
        let page = (geometry.visible - 1.0).max(1.0);
        let lines = self.wheel_lines(ui, geometry.line_height, page);
        if lines != 0.0 {
            self.offsets[side] = self.offsets[side].round() + lines;
            self.follow(side, geometry.visible);
        }
        if delta.x != 0.0 && self.wrap_cols.is_none() {
            let max = self.max_horizontal(geometry);
            self.horizontal = (self.horizontal - delta.x).clamp(0.0, max);
        }
    }

    /// The keys that work also while no text has the focus, as in the unified view.
    fn keys_without_cursor(&mut self, ui: &Ui) {
        if crate::app::dialog_is_open(ui.ctx()) {
            return;
        }
        // The modifiers that the key was pressed with
        let pressed = |i: &egui::InputState, wanted: Key| {
            i.events.iter().find_map(|event| match event {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if *key == wanted => Some(*modifiers),
                _ => None,
            })
        };
        let (change, found, find) = ui.input(|i| {
            (
                pressed(i, Key::F7),
                pressed(i, Key::F3),
                pressed(i, Key::F).is_some_and(|m| m.command),
            )
        });
        if !types_in_a_field(ui.ctx()) {
            let (undo, redo) = ui.input_mut(|i| {
                let redo = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y);
                (i.consume_key(Modifiers::COMMAND, Key::Z), redo)
            });
            if undo || redo {
                let command = if undo { Command::Undo } else { Command::Redo };
                self.run(command, ui.ctx());
            }
        }
        if let Some(modifiers) = change {
            self.step(!modifiers.shift);
        }
        if let Some(modifiers) = found {
            self.find_next(!modifiers.shift);
        }
        if find {
            self.open_find(false);
        }
    }

    /// Handles keys while the view has the focus. Returns true if a text changed.
    fn handle_keys(&mut self, ui: &Ui, geometry: &Geometry) -> bool {
        let events = ui.input(|i| i.events.clone());
        let page = (geometry.visible - 1.0).max(1.0) as usize;
        let active = self.active;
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
                    editor.insert(&convert_line_breaks(&text, editor.line_break()));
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
            // The undo history of the merge keeps the state after each edit.
            if self.merge.is_some() && self.panes[active].editor.version() != before {
                self.refresh_merge();
            }
        }
        self.panes[active].editor.version() != before
    }

    fn key(&mut self, key: Key, modifiers: Modifiers, page: usize, writable: bool) {
        let (key, modifiers) = if cfg!(target_os = "macos") {
            crate::mac_keys::text_key(key, modifiers)
        } else {
            (key, modifiers)
        };
        let command = modifiers.command;
        let shift = modifiers.shift;
        let rows = match key {
            Key::ArrowUp if !modifiers.alt && !command => Some(-1),
            Key::ArrowDown if !modifiers.alt && !command => Some(1),
            Key::PageUp => Some(-(page as isize)),
            Key::PageDown => Some(page as isize),
            _ => None,
        };
        let over_folds = rows.and_then(|rows| self.lines_over_folds(rows));
        let editor = &mut self.panes[self.active].editor;
        if let Some(lines) = over_folds {
            let motion = match lines < 0 {
                true => Motion::PageUp(lines.unsigned_abs()),
                false => Motion::PageDown(lines.unsigned_abs()),
            };
            editor.move_cursor(motion, shift);
            // Up goes to the last row of a line that wraps.
            if let (Some(-1), Some(cols), true) = (rows, self.wrap_cols, lines < 0) {
                let line = editor.line_of(editor.selection.head);
                let count = crate::text::wrapped_rows(editor.line(line), Some(cols));
                editor.move_rows(count as isize - 1, cols, shift);
            }
            self.reveal_cursor = true;
            return;
        }
        // Lines that wrap: up and down go by rows of the screen.
        if let (Some(cols), Some(rows)) = (self.wrap_cols, rows) {
            editor.move_rows(rows, cols, shift);
            self.reveal_cursor = true;
            return;
        }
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
            Key::Tab if writable && !command && !modifiers.ctrl && !modifiers.alt => {
                if shift {
                    editor.unindent();
                } else {
                    editor.tab();
                }
            }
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
                self.open_find(false);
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
    fn apply_scroll(&mut self, ui: &Ui, geometry: &Geometry, font: &FontId) {
        let visible = geometry.visible;
        if let Some(target) = self.pending_jump.take() {
            let pane = self.nav_pane();
            self.offsets[pane] =
                self.row_of(pane, self.range_in(pane, target).start) - visible / 3.0;
            self.sync(pane, visible);
            let line = self.range_in(self.active, target).start as usize;
            let editor = &mut self.panes[self.active].editor;
            let pos = editor.pos(line, 0);
            editor.click(pos, false);
            self.current = Some(target);
        }
        if self.reveal_cursor {
            self.reveal_cursor = false;
            let i = self.active;
            let line = self.cursor_row(i);
            if std::mem::take(&mut self.center_cursor) {
                self.offsets[i] = line - visible / 3.0;
            } else if line < self.offsets[i] {
                self.offsets[i] = line;
            } else if line + 1.0 > self.offsets[i] + visible - 1.0 {
                self.offsets[i] = line + 2.0 - visible;
            }
            let width = geometry.texts[i].width();
            let x = self.cursor_in_line(ui, i, font).x;
            if self.wrap_cols.is_some() {
                self.horizontal = 0.0;
            } else if x < self.horizontal {
                self.horizontal = (x - 40.0).max(0.0);
            } else if x > self.horizontal + width - 40.0 {
                self.horizontal = x - width + 80.0;
            }
            self.follow(self.active, visible);
        }
        if std::mem::take(&mut self.align_sides) {
            self.sync(self.active, visible);
        }
        // A file that another program made shorter was loaded again.
        for pane in 0..self.panes.len() {
            self.offsets[pane] = clamp_offset(self.offsets[pane], self.total_rows(pane), visible);
        }
        self.horizontal = self.horizontal.clamp(0.0, self.max_horizontal(geometry));
    }

    /// How far the texts can move to the left.
    fn max_horizontal(&self, geometry: &Geometry) -> f32 {
        let widths = geometry.texts.iter().map(|text| text.width());
        let narrowest = widths.fold(f32::INFINITY, f32::min);
        (self.content_width(geometry) - narrowest).max(0.0)
    }

    /// After pane `master` scrolled: the other panes follow it if the sides scroll together,
    /// and otherwise only `master` is kept inside its text.
    fn follow(&mut self, master: usize, visible: f32) {
        if self.display.sync_scroll {
            self.sync(master, visible);
        } else {
            let len = self.total_rows(master);
            self.offsets[master] = clamp_offset(self.offsets[master], len, visible);
        }
    }

    /// Clamps the offset of pane `master` and sets the offsets of the other panes to follow it,
    /// one link after the other.
    fn sync(&mut self, master: usize, visible: f32) {
        let lens: Vec<u32> = (0..self.panes.len()).map(|p| self.total_rows(p)).collect();
        self.offsets[master] = clamp_offset(self.offsets[master], lens[master], visible);
        for k in master..self.links.len() {
            let follow = follow_offset(&self.row_blocks(k), Side::Left, self.offsets[k], visible);
            self.offsets[k + 1] = clamp_offset(follow, lens[k + 1], visible);
        }
        for k in (0..master).rev() {
            let follow = follow_offset(
                &self.row_blocks(k),
                Side::Right,
                self.offsets[k + 1],
                visible,
            );
            self.offsets[k] = clamp_offset(follow, lens[k], visible);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pane(
        &self,
        ui: &Ui,
        side: usize,
        geometry: &Geometry,
        font: &FontId,
        palette: &Palette,
        styles: Option<&LineStyles>,
        focused: bool,
        regex: Option<&Regex>,
    ) {
        let i = side;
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
                FontId::proportional(text_font(ui).size),
                ui.visuals().weak_text_color(),
            );
            return;
        }
        let gutter = geometry.gutters[i];
        painter.rect_filled(gutter, 0.0, palette.gutter);
        if let Some(blame) = geometry.blames[i] {
            painter.rect_filled(blame, 0.0, palette.gutter);
        }
        let right_gutter = geometry.right_gutters[i];
        if let Some(right_gutter) = right_gutter {
            painter.rect_filled(right_gutter, 0.0, palette.gutter);
        }
        let text_painter = ui.painter_at(text_rect);
        let editor = &pane.editor;
        let selection = editor.selection.range();
        let selection_color = ui.visuals().selection.bg_fill;
        let cursor_line = editor.cursor_place().0;
        let current_line_color = ui.visuals().text_color().gamma_multiply(0.06);

        let offset = self.offsets[i];
        let ppp = painter.pixels_per_point();
        let snap = |v: f32| snap_line(v, 1.0, ppp);
        let y_of = |line: u32| rect.top() + (self.row_of(side, line) - offset) * line_height;
        let wrap = self.wrap_cols;
        // The background of each block, with round corners where it ends.
        for h in 0..self.changes() {
            let Some((kind, closed_left, closed_right)) = self.block_ends(side, h) else {
                continue;
            };
            let range = self.range_in(side, h);
            let (top, bottom) = (y_of(range.start), y_of(range.end));
            if range.is_empty() || bottom < rect.top() || top > rect.bottom() {
                continue;
            }
            let radius = |closed: bool| if closed { BLOCK_RADIUS as u8 } else { 0 };
            painter.rect_filled(
                Rect::from_x_y_ranges(rect.x_range(), snap(top)..=snap(bottom)),
                egui::CornerRadius {
                    nw: radius(closed_left),
                    sw: radius(closed_left),
                    ne: radius(closed_right),
                    se: radius(closed_right),
                },
                palette.block(kind),
            );
        }
        for (lines, _) in self.moved_lines(side) {
            let (top, bottom) = (y_of(lines.start), y_of(lines.end));
            if bottom < rect.top() || top > rect.bottom() {
                continue;
            }
            let area = Rect::from_x_y_ranges(rect.x_range(), snap(top)..=snap(bottom));
            painter.rect_filled(area, 0.0, palette.moved);
        }
        // The empty line after the last line break
        if focused && editor.after_last_line(editor.selection.head) && selection.is_empty() {
            let top = rect.top() + (self.total_rows(side) as f32 - offset) * line_height;
            let line_rect =
                Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), line_height));
            painter.rect_filled(line_rect, 0.0, current_line_color);
        }
        let first = self.line_at_row(side, offset).0;
        let mut shown = Vec::new();
        let mut next = first;
        // The moved block whose label is drawn
        let mut labelled = None;
        while next < editor.lines().len() {
            let line = next;
            next += 1;
            let y = y_of(line as u32);
            if y > rect.bottom() {
                break;
            }
            if let Some(fold) = self.fold_with(side, line as u32) {
                let range = fold.range(side);
                next = range.end as usize;
                // The first line on the screen can be inside the run that starts above it.
                if line as u32 == range.start {
                    let band =
                        Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), line_height));
                    let hover = ui.input(|i| i.pointer.hover_pos());
                    let hovered = hover.is_some_and(|point| band.contains(point));
                    let count = range.len() as u32;
                    paint_fold(ui, &painter, band, text_rect.left(), count, hovered);
                }
                continue;
            }
            shown.push((line, y));
            let text = editor.line(line);
            let height = crate::text::wrapped_rows(text, wrap) as f32 * line_height;
            let line_rect = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), height));
            let hunk = self.block_at(side, line as u32);
            if focused && line == cursor_line && selection.is_empty() {
                painter.rect_filled(line_rect, 0.0, current_line_color);
            }
            // The numbers are next to the text. Where the band is at the right of the numbers,
            // only the small margin is between them.
            let band_at_right = [side == 0, true];
            for (column, band_right) in std::iter::once(gutter)
                .chain(right_gutter)
                .zip(band_at_right)
            {
                let margin = if band_right {
                    GUTTER_EDGE
                } else {
                    GUTTER_PADDING
                };
                painter.text(
                    pos2(column.right() - margin, y),
                    Align2::RIGHT_TOP,
                    (line + 1).to_string(),
                    font.clone(),
                    palette.line_number,
                );
            }
            let moved = self.moved_at(side, line as u32);
            let [block_color, word_color] = match (moved, hunk) {
                (Some(_), _) => [palette.moved, palette.moved_word],
                (None, Some((_, kind))) => [palette.block(kind), palette.word(kind)],
                (None, None) => [Color32::TRANSPARENT; 2],
            };
            let words = pane
                .words
                .get(&(line as u32))
                .filter(|_| moved.is_none())
                .map_or(&[][..], Vec::as_slice);
            let job = line_job(
                text,
                styles
                    .and_then(|s| s.get(line))
                    .map_or(&[][..], Vec::as_slice),
                words,
                [block_color, word_color],
                palette.text,
                font,
                wrap,
            );
            let galley = text_painter.layout_job(job);
            let origin = pos2(text_rect.left() - self.horizontal, y);
            let spans = std::cell::LazyCell::new(|| {
                LineSpans::new(
                    &galley,
                    text,
                    origin,
                    wrap,
                    line_height,
                    text_painter.clip_rect(),
                )
            });
            let range = editor.lines()[line].clone();
            if !words.is_empty() {
                spans.fill_words(&text_painter, text, words, word_color);
            }
            if let Some(regex) = regex {
                for m in regex.find_iter(text) {
                    if spans.is_below(m.start()) {
                        break;
                    }
                    spans.fill(&text_painter, m.start(), m.end(), 2.0, MATCH_COLOR);
                }
            }
            if selection.start <= range.end && selection.end > range.start && !selection.is_empty()
            {
                let start = selection.start.max(range.start) - range.start;
                let end = selection.end.min(range.end) - range.start;
                let mut rects = spans.rects(start, end);
                if rects.is_empty() {
                    let index = galley_index(text, expanded_index(text, start), wrap);
                    let pos = origin + galley.pos_from_cursor(CCursor::new(index)).min.to_vec2();
                    rects.push(Rect::from_min_size(pos, vec2(0.0, line_height)));
                }
                if selection.end > range.end
                    && let Some(last) = rects.last_mut()
                {
                    last.max.x += line_height * 0.4;
                }
                for r in rects {
                    text_painter.rect_filled(r, 0.0, selection_color);
                }
            }
            if self.display.whitespace {
                crate::text::paint_whitespace(
                    &text_painter,
                    text,
                    |index| origin + galley.pos_from_cursor(CCursor::new(index)).min.to_vec2(),
                    geometry.digit_width,
                    line_height,
                    wrap,
                    palette.line_number.gamma_multiply(0.7),
                );
            }
            let end = origin.x + galley.size().x;
            text_painter.galley(origin, galley, palette.text);
            if let Some((lines, other)) = moved.filter(|(lines, _)| labelled != Some(lines.start)) {
                let at = pos2(text_rect.right() - TEXT_MARGIN, y);
                if self.paint_moved_label(ui, &text_painter, side, other, at, end, line_height) {
                    labelled = Some(lines.start);
                }
            }
        }

        self.draw_blame(ui, side, geometry, palette, &shown);

        // Each block has an edge above and below it, which continue the edges of the band,
        // and an edge with round corners where it ends.
        // A hunk with no lines on this side is one line between two lines, as thin as the edges
        // of the band that it continues.
        for h in 0..self.changes() {
            let Some((kind, closed_left, closed_right)) = self.block_ends(side, h) else {
                continue;
            };
            let range = self.range_in(side, h);
            let color = palette.word(kind);
            let (top, bottom) = (snap(y_of(range.start)), snap(y_of(range.end)));
            if range.is_empty() {
                if rect.y_range().contains(top) {
                    painter.hline(rect.x_range(), top, Stroke::new(1.0, color));
                }
                continue;
            }
            if bottom < rect.top() || top > rect.bottom() {
                continue;
            }
            let (left, right) = (snap(rect.left() + 0.5), snap(rect.right() - 0.5));
            let (path, corners): (Vec<_>, Vec<usize>) = match (closed_left, closed_right) {
                (true, false) => (
                    vec![
                        pos2(right, top),
                        pos2(left, top),
                        pos2(left, bottom),
                        pos2(right, bottom),
                    ],
                    vec![1, 2],
                ),
                (false, true) => (
                    vec![
                        pos2(left, top),
                        pos2(right, top),
                        pos2(right, bottom),
                        pos2(left, bottom),
                    ],
                    vec![1, 2],
                ),
                _ => {
                    painter.hline(rect.x_range(), top, Stroke::new(1.0, color));
                    painter.hline(rect.x_range(), bottom, Stroke::new(1.0, color));
                    continue;
                }
            };
            painter.add(Shape::line(
                round_corners(&path, &corners, BLOCK_RADIUS, false),
                Stroke::new(1.0, color),
            ));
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

    /// Draws curved bands that join each block of a link on the left to the same block on the right.
    fn draw_connectors(
        &self,
        painter: &egui::Painter,
        geometry: &Geometry,
        link: usize,
        palette: &Palette,
    ) {
        let rect = geometry.middles[link];
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, 0.0, palette.gutter);
        let state = &self.links[link];
        let y = |side: Side, line: u32| {
            let pane = link + usize::from(side == Side::Right);
            rect.top() + (self.row_of(pane, line) - self.offsets[pane]) * geometry.line_height
        };
        for h in 0..state.blocks.hunks.len() {
            if !state.shown[h] {
                continue;
            }
            let (left, right) = &state.blocks.hunks[h];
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
            let kind = state.kinds[h];
            let fill = palette.block(kind);
            let edge = Stroke::new(1.0, palette.word(kind));
            let flats = self.band_flats(link);
            let top_edge: Vec<_> = band_curve(rect, lt, rt, flats).collect();
            let bottom_edge: Vec<_> = band_curve(rect, lb, rb, flats).collect();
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

    /// Draws one closed outline around the current change: its block in each pane where it is shown,
    /// and the bands between them.
    fn draw_current_outline(
        &self,
        painter: &egui::Painter,
        geometry: &Geometry,
        palette: &Palette,
    ) {
        let Some(current) = self.current.filter(|&c| c < self.changes()) else {
            return;
        };
        let shown: Vec<usize> = (0..self.links.len())
            .filter(|&link| self.links[link].shown[current])
            .collect();
        let (Some(&first), Some(&last)) = (shown.first(), shown.last()) else {
            return;
        };
        // The links of the outline, and their panes `first ..= last + 1`.
        let links = first..=last;
        let (first_pane, last_pane) = (first, last + 1);
        let body = geometry.panes[first_pane].union(geometry.panes[last_pane]);
        let painter = painter.with_clip_rect(body.expand(1.0));
        let ppp = painter.pixels_per_point();
        let snap = |y: f32| snap_line(y, 2.0, ppp);
        let y = |pane: usize, line: u32| {
            snap(body.top() + (self.row_of(pane, line) - self.offsets[pane]) * geometry.line_height)
        };
        let top = |pane: usize| y(pane, self.range_in(pane, current).start);
        let bottom = |pane: usize| y(pane, self.range_in(pane, current).end);
        let (x_left, x_right) = (
            snap(geometry.panes[first_pane].left() + 1.0),
            snap(geometry.panes[last_pane].right() - 1.0),
        );
        let mut points = vec![pos2(x_left, top(first_pane))];
        for link in links.clone() {
            points.extend(band_curve(
                geometry.middles[link],
                top(link),
                top(link + 1),
                self.band_flats(link),
            ));
        }
        points.push(pos2(x_right, top(last_pane)));
        points.push(pos2(x_right, bottom(last_pane)));
        for link in links.rev() {
            let mut back: Vec<_> = band_curve(
                geometry.middles[link],
                bottom(link),
                bottom(link + 1),
                self.band_flats(link),
            )
            .collect();
            back.reverse();
            points.extend(back);
        }
        points.push(pos2(x_left, bottom(first_pane)));
        // The four outer corners, as on the blocks.
        let last_point = points.len() - 1;
        let top_right = 1 + links_len(&geometry.middles, first, last);
        let corners = [0, top_right, top_right + 1, last_point];
        painter.add(Shape::closed_line(
            round_corners(&points, &corners, BLOCK_RADIUS, true),
            Stroke::new(2.0, palette.current),
        ));
    }

    /// Draws a line above each pair of lines that the user put side by side, and an outline
    /// around the line that waits for the other one.
    fn draw_aligned(&self, painter: &egui::Painter, geometry: &Geometry, palette: &Palette) {
        let y = |pane: usize, line: u32| {
            let row = self.row_of(pane, line) - self.offsets[pane];
            let top = geometry.panes[pane].top() + row * geometry.line_height;
            snap_line(top, 1.0, painter.pixels_per_point())
        };
        let body = geometry.panes[0].union(geometry.panes[self.panes.len() - 1]);
        let painter = painter.with_clip_rect(body);
        let stroke = Stroke::new(1.0, palette.current);
        for &(left, right) in &self.aligned {
            if self.fold_with(0, left).is_some() || self.fold_with(1, right).is_some() {
                continue;
            }
            let (from, to) = (y(0, left), y(1, right));
            painter.hline(geometry.panes[0].x_range(), from, stroke);
            let curve = band_curve(geometry.middles[0], from, to, self.band_flats(0));
            painter.add(Shape::line(curve.collect(), stroke));
            painter.hline(geometry.panes[1].x_range(), to, stroke);
        }
        if let Some((pane, line)) = self.aligning {
            let rows = y(pane, line)..=y(pane, line + 1);
            let area = Rect::from_x_y_ranges(geometry.panes[pane].x_range(), rows);
            let stroke = Stroke::new(2.0, palette.current);
            painter.rect_stroke(area, 2.0, stroke, egui::StrokeKind::Inside);
        }
    }

    /// Draws `>>` and `<<` buttons that copy a block to a side that can be edited.
    fn draw_transfer_buttons(
        &mut self,
        ui: &mut Ui,
        geometry: &Geometry,
        link: usize,
        palette: &Palette,
    ) {
        let rect = geometry.middles[link];
        let width = if self.merge.is_some() {
            MERGE_BUTTON_WIDTH
        } else {
            18.0
        };
        let size = vec2(width, geometry.line_height.min(16.0));
        let mut clicked = None;
        for h in 0..self.links[link].blocks.hunks.len() {
            if !self.links[link].shown[h] {
                continue;
            }
            let (left, right) = self.links[link].blocks.hunks[h].clone();
            for to in [Side::Right, Side::Left] {
                let to_pane = link + usize::from(to == Side::Right);
                if !self.panes[to_pane].writable() {
                    continue;
                }
                let (from_side, from_line, x, label, tip) = match to {
                    Side::Right => (
                        Side::Left,
                        left.start,
                        rect.left() + 1.0,
                        egui_phosphor::regular::CARET_DOUBLE_RIGHT,
                        "Copy to right. Ctrl+click to append.",
                    ),
                    Side::Left => (
                        Side::Right,
                        right.start,
                        rect.right() - size.x - 1.0,
                        egui_phosphor::regular::CARET_DOUBLE_LEFT,
                        "Copy to left. Ctrl+click to append.",
                    ),
                };
                // In a merge the cross of the change is at the outer edge, and the arrow next to it.
                let x = match (self.merge.is_some(), to) {
                    (false, _) => x,
                    (true, Side::Right) => x + size.x,
                    (true, Side::Left) => x - size.x,
                };
                // Aligned lines can leave two changes at one line: their buttons are side by side.
                let before = self.links[link].blocks.hunks[..h].iter().rev();
                let same = before
                    .take_while(|(l, r)| [l.start, r.start][from_side as usize] == from_line)
                    .count() as f32;
                let x = match to {
                    Side::Right => x + same * size.x,
                    Side::Left => x - same * size.x,
                };
                let tip = if self.merge.is_some() {
                    "Accept change. Ctrl+click to append."
                } else {
                    tip
                };
                let tip = system_keys(tip);
                let from_pane = link + usize::from(from_side == Side::Right);
                let y = rect.top()
                    + (self.row_of(from_pane, from_line) - self.offsets[from_pane])
                        * geometry.line_height;
                let button = Rect::from_min_size(pos2(x, y), size);
                if !rect.contains_rect(button) {
                    continue;
                }
                let response = ui
                    .interact(
                        button,
                        ui.scope_id().with(("transfer", link, h, to_pane)),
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
                    clicked = Some((h, to_pane, append));
                }
            }
        }
        if let Some((h, to, append)) = clicked {
            if self.merge.is_some() {
                self.take(h, [Side::Left, Side::Right][link], append);
            } else {
                self.transfer_link(link, h, to, append);
            }
            self.active = to;
        }
        if self.merge.is_some() {
            self.draw_merge_choices(ui, geometry, link, palette);
        }
    }

    /// Next to the arrows of a merge, a cross that leaves out the change of that side.
    /// Where a change is done, a mark at the result: hovering it shows the area of the change,
    /// and a click undoes its choices.
    fn draw_merge_choices(
        &mut self,
        ui: &mut Ui,
        geometry: &Geometry,
        link: usize,
        palette: &Palette,
    ) {
        use egui_phosphor::regular as icon;
        let Some(merge) = &self.merge else {
            return;
        };
        let rect = geometry.middles[link];
        let size = vec2(MERGE_BUTTON_WIDTH, geometry.line_height.min(16.0));
        let side = [Side::Left, Side::Right][link];
        // The buttons are next to the side the change comes from: a cross while it waits,
        // an undo mark once it is done, at the edge, and the arrow inward of them.
        let edge_x = match side {
            Side::Left => rect.left() + 1.0,
            Side::Right => rect.right() - size.x - 1.0,
        };
        let side_pane = if link == 0 { 0 } else { 2 };
        let y_of = |pane: usize, line: u32| {
            rect.top() + (self.row_of(pane, line) - self.offsets[pane]) * geometry.line_height
        };
        let strong = ui.visuals().strong_text_color();
        let weak = ui.visuals().text_color().lerp_to_gamma(strong, 0.5);
        let mut reject = None;
        let mut reopen = None;
        let mut hovered = None;
        for h in 0..merge.changes.len().min(self.links[link].shown.len()) {
            let relevant = MergeState::open(merge.changes[h].kind)[link] == Choice::Open;
            let (label, x, pane, line, id, tip) = if self.links[link].shown[h] {
                (
                    icon::X,
                    edge_x,
                    side_pane,
                    self.range_in(side_pane, h).start,
                    "reject",
                    "Ignore change",
                )
            } else if relevant && merge.resolved(h) {
                (
                    icon::ARROW_COUNTER_CLOCKWISE,
                    edge_x,
                    side_pane,
                    self.range_in(side_pane, h).start,
                    "reopen",
                    "Resolved. Click to undo.",
                )
            } else {
                continue;
            };
            let button = Rect::from_min_size(pos2(x, y_of(pane, line)), size);
            if !rect.contains_rect(button) {
                continue;
            }
            let response = ui
                .interact(button, ui.scope_id().with((id, link, h)), Sense::click())
                .on_hover_text(tip);
            let color = if response.hovered() { strong } else { weak };
            let font = FontId::proportional(if id == "reopen" { 12.0 } else { 14.0 });
            ui.painter()
                .text(button.center(), Align2::CENTER_CENTER, label, font, color);
            if response.hovered() && id == "reopen" {
                hovered = Some(h);
            }
            if response.clicked() {
                if id == "reopen" {
                    reopen = Some(h);
                } else {
                    reject = Some(h);
                }
            }
        }
        if let Some(h) = hovered {
            self.highlight_change(ui, geometry, h, palette);
        }
        if let Some(h) = reject {
            self.reject(h, side);
        }
        if let Some(h) = reopen {
            self.reopen(h);
        }
    }

    /// Outlines the lines of a merge change in the result and in the sides that changed them.
    fn highlight_change(&self, ui: &Ui, geometry: &Geometry, change: usize, palette: &Palette) {
        let Some(merge) = &self.merge else {
            return;
        };
        let open = MergeState::open(merge.changes[change].kind);
        let panes = [
            (0, open[0] == Choice::Open),
            (1, true),
            (2, open[1] == Choice::Open),
        ];
        for (pane, shown) in panes {
            if !shown {
                continue;
            }
            let rect = geometry.panes[pane];
            let range = self.range_in(pane, change);
            let y = |line: u32| {
                rect.top() + (self.row_of(pane, line) - self.offsets[pane]) * geometry.line_height
            };
            let painter = ui.painter().with_clip_rect(rect);
            let stroke = Stroke::new(1.0, palette.current);
            if range.is_empty() {
                let ppp = painter.pixels_per_point();
                let top = snap_line(y(range.start), 2.0, ppp);
                painter.hline(rect.x_range(), top, Stroke::new(2.0, palette.current));
            } else {
                let area = Rect::from_x_y_ranges(rect.x_range(), y(range.start)..=y(range.end));
                painter.rect_filled(area, 2.0, palette.current.gamma_multiply(0.15));
                painter.rect_stroke(area, 2.0, stroke, egui::StrokeKind::Inside);
            }
        }
    }

    /// Draws the change markers of one side over its whole length, and a box for the visible part.
    fn draw_overview(
        &self,
        painter: &egui::Painter,
        geometry: &Geometry,
        bar: usize,
        palette: &Palette,
        frame_color: Color32,
    ) {
        let i = if bar == 0 { 0 } else { self.panes.len() - 1 };
        let link = if bar == 0 { 0 } else { self.links.len() - 1 };
        let rect = geometry.overviews[bar];
        painter.rect_filled(rect, 0.0, palette.gutter);
        let total = self.total_rows(i).max(1) as f32;
        let y = |row: f32| rect.top() + row / total * rect.height();
        for h in 0..self.changes() {
            if !self.links[link].shown[h] {
                continue;
            }
            let range = self.range_in(i, h);
            let top = y(self.row_of(i, range.start));
            let bottom = y(self.row_of(i, range.end)).max(top + 2.0);
            let marker =
                Rect::from_x_y_ranges(rect.left() + 2.0..=rect.right() - 2.0, top..=bottom);
            painter.rect_filled(marker, 1.0, palette.word(self.links[link].kinds[h]));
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
        if self.wrap_cols.is_some() {
            return;
        }
        let content = self.content_width(geometry);
        for i in 0..self.panes.len() {
            let bar = geometry.horizontal_bars[i];
            let width = geometry.texts[i].width();
            if content <= width || bar.width() <= 0.0 {
                continue;
            }
            let start = bar.left() + self.horizontal / content * bar.width();
            let end = (start + width / content * bar.width()).min(bar.right());
            let thumb = Rect::from_x_y_ranges(start..=end, bar.top() + 1.0..=bar.bottom() - 1.0);
            painter.rect_filled(thumb, 3.0, frame_color.gamma_multiply(0.3));
        }
    }

    /// Cursor position, selection and file format of the side with the keyboard.
    fn status_bar(&self, ui: &mut Ui) {
        let pane = &self.panes[self.active];
        let editor = &pane.editor;
        ui.horizontal(|ui| {
            let side = match (self.active, self.merge.is_some()) {
                (0, _) => "Left",
                (1, true) => "Result",
                _ => "Right",
            };
            ui.weak(side);
            let (line, column) = editor.cursor_place();
            ui.label(format!("Ln {}, Col {}", line + 1, column + 1));
            let selected = editor.selected_text().chars().count();
            if selected > 0 {
                ui.weak(format!("{selected} selected"));
            }
            if let Some((pane, line)) = self.aligning {
                let [name, other] = match pane {
                    0 => ["left", "right"],
                    _ => ["right", "left"],
                };
                let text = format!(
                    "Click a line on the {other} side to align with {name} line {}",
                    line + 1
                );
                ui.colored_label(ui.visuals().warn_fg_color, text);
            } else if let Some(message) = &self.message {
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
        self.text_focused = false;
        let font = text_font(ui);
        let line_height = ui.fonts_mut(|f| f.row_height(&font));
        let digit_width = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let palette = Palette::new(ui.visuals().dark_mode);
        let dark = ui.visuals().dark_mode;
        let (full, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        response.context_menu(|ui| self.patch_items(ui));
        // The overview of the changes is at the right, the horizontal scroll bar at the bottom.
        let overview = Rect::from_min_max(
            pos2(full.right() - OVERVIEW_WIDTH, full.top()),
            pos2(full.right(), full.bottom() - SCROLL_BAR_HEIGHT),
        );
        let rect = Rect::from_min_max(full.min, pos2(overview.left(), overview.bottom()));
        let visible = rect.height() / line_height;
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
            Rect::from_min_max(pos2(gutter.right() + TEXT_MARGIN, rect.top()), rect.max);
        let wrap = self
            .wraps()
            .then(|| ((text_rect.width() / digit_width).floor() as usize).max(16));
        self.update_unified_rows(wrap);
        if wrap.is_some() {
            self.horizontal = 0.0;
        }
        // The first screen row of a row of the view, or the end after the last row.
        let starts = self.unified_starts.clone();
        let start_of = |row: usize| -> f32 {
            match &starts {
                Some(starts) => starts[row.min(starts.len() - 1)] as f32,
                None => row as f32,
            }
        };
        let total = start_of(self.rows.len());
        // The row of the view at a screen row.
        let row_of_screen = |screen: f32| -> usize {
            let screen = screen.max(0.0).floor();
            match &starts {
                Some(starts) => starts
                    .partition_point(|&s| s as f32 <= screen)
                    .saturating_sub(1),
                None => screen as usize,
            }
        };
        let row_at = |offset: f32, y: f32| row_of_screen((y - rect.top()) / line_height + offset);
        let fold_under = |rows: &[Row], offset: f32, pos: Option<egui::Pos2>| {
            let pos = pos.filter(|pos| rect.contains(*pos))?;
            let row = rows.get(row_at(offset, pos.y))?;
            match (row.kind, row.left) {
                (RowKind::Fold(hidden), Some(first)) => Some(first..first + hidden),
                _ => None,
            }
        };
        let horizontal_bar = Rect::from_min_max(
            pos2(text_rect.left(), rect.bottom()),
            pos2(text_rect.right(), full.bottom()),
        );
        let content =
            self.panes.iter().map(Pane::max_columns).max().unwrap_or(0) as f32 * digit_width + 40.0;
        let max_horizontal = (content - text_rect.width()).max(0.0);
        let scrolls_sideways = wrap.is_none() && max_horizontal > 0.0;
        let mut areas = vec![BarArea {
            bar: Bar::Overview(1),
            rect: overview,
            content: total.max(1.0),
            visible,
            scroll: self.unified_offset,
        }];
        if scrolls_sideways {
            areas.push(BarArea {
                bar: Bar::Horizontal(0),
                rect: horizontal_bar,
                content,
                visible: text_rect.width(),
                scroll: self.horizontal,
            });
        }
        match self.press_bar(ui, &response, &areas) {
            Some((Bar::Overview(_), Some(scroll))) => self.unified_offset = scroll,
            Some((Bar::Horizontal(_), Some(scroll))) => self.horizontal = scroll,
            _ => {}
        }
        if fold_under(&self.rows, self.unified_offset, response.hover_pos()).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if response.clicked()
            && let Some(lines) = fold_under(
                &self.rows,
                self.unified_offset,
                response.interact_pointer_pos(),
            )
        {
            self.open_lines(lines);
            // The screen rows of the view are worked out again in the next frame.
            ui.ctx().request_repaint();
            return;
        }

        if response.hovered() {
            let lines = self.wheel_lines(ui, line_height, (visible - 1.0).max(1.0));
            if lines != 0.0 {
                self.unified_offset = self.unified_offset.round() + lines;
            }
            let delta = ui.input(|i| i.smooth_scroll_delta);
            if wrap.is_none() {
                self.horizontal = (self.horizontal - delta.x).max(0.0);
            }
        }
        self.keys_without_cursor(ui);
        if let Some(target) = self.pending_jump.take() {
            self.unified_offset = start_of(self.hunk_rows[target]) - visible / 3.0;
        }
        if let Some(row) = self.unified_reveal.take() {
            let (top, bottom) = (start_of(row), start_of(row + 1));
            if top < self.unified_offset || bottom > self.unified_offset + visible {
                self.unified_offset = (top - visible / 3.0).floor();
            }
            let editor = &self.panes[self.active].editor;
            let (line, col) = editor.line_col(editor.selection.range().start);
            let text = editor.line(line.min(editor.lines().len().saturating_sub(1)));
            let x = expanded_index(text, col) as f32 * digit_width;
            let width = text_rect.width();
            if x < self.horizontal || x > self.horizontal + width - 80.0 {
                self.horizontal = (x - width / 2.0).max(0.0);
            }
        }
        self.unified_offset = clamp_offset(self.unified_offset, total as u32, visible);
        self.horizontal = self.horizontal.clamp(0.0, max_horizontal);

        let styles = [
            self.panes[0].styles(ui.ctx(), dark),
            self.panes[1].styles(ui.ctx(), dark),
        ];
        let painter = ui.painter_at(rect);
        painter.rect_filled(gutter, 0.0, palette.gutter);
        let text_painter = ui.painter_at(text_rect);

        let regex = self.find_regex();
        let selection_color = ui.visuals().selection.bg_fill;
        // The row and the column of the selected match
        let selected = regex.as_ref().and_then(|_| {
            let side = self.active;
            let editor = &self.panes[side].editor;
            let range = editor.selection.range();
            let (line, col) = editor.line_col(range.start);
            let other = [RowKind::Added, RowKind::Removed][side];
            let on_line =
                |row: &&Row| row.kind != other && [row.left, row.right][side] == Some(line as u32);
            let row = self
                .rows
                .iter()
                .find(on_line)
                .filter(|_| !range.is_empty())?;
            Some((*row, col))
        });
        let first = row_of_screen(self.unified_offset);
        let y_of = |row: usize| rect.top() + (start_of(row) - self.unified_offset) * line_height;
        if let Some(current) = self.current.filter(|&c| c < self.hunk_rows.len()) {
            let (left, right) = &self.links[0].blocks.hunks[current];
            let start = self.hunk_rows[current];
            let rows = left.len() + right.len();
            let (top, bottom) = (y_of(start), y_of(start + rows));
            painter.rect_stroke(
                Rect::from_x_y_ranges(rect.x_range(), top..=bottom),
                0.0,
                Stroke::new(2.0, palette.current),
                egui::StrokeKind::Inside,
            );
        }
        // The moved block whose label is drawn
        let mut labelled = None;
        for row_index in first..self.rows.len() {
            let row = self.rows[row_index];
            let y = y_of(row_index);
            if y > rect.bottom() {
                break;
            }
            let height = y_of(row_index + 1) - y;
            if let RowKind::Fold(hidden) = row.kind {
                let band =
                    Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), line_height));
                let hovered = response.hover_pos().is_some_and(|p| band.contains(p));
                paint_fold(ui, &painter, band, text_rect.left(), hidden, hovered);
                continue;
            }
            let moved = match row.kind {
                RowKind::Removed => row.left.and_then(|line| self.moved_at(0, line)),
                RowKind::Added => row.right.and_then(|line| self.moved_at(1, line)),
                _ => None,
            };
            let (background, word_color) = match row.kind {
                RowKind::Fold(_) => continue,
                _ if moved.is_some() => (palette.moved, palette.moved_word),
                RowKind::Context => (Color32::TRANSPARENT, Color32::TRANSPARENT),
                RowKind::Removed => (palette.deleted, palette.deleted_word),
                RowKind::Added => (palette.inserted, palette.inserted_word),
            };
            painter.rect_filled(
                Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), height)),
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
            let words = if row.kind == RowKind::Context || moved.is_some() {
                &[][..]
            } else {
                pane.words
                    .get(&(line as u32))
                    .map_or(&[][..], Vec::as_slice)
            };
            let text = pane.editor.line(line);
            let job = line_job(
                text,
                styles[side]
                    .as_ref()
                    .and_then(|s| s.get(line))
                    .map_or(&[][..], Vec::as_slice),
                words,
                [background, word_color],
                palette.text,
                &font,
                wrap,
            );
            let galley = text_painter.layout_job(job);
            let origin = pos2(text_rect.left() - self.horizontal, y);
            // The changed words, the matches and the selected match have a background behind the
            // text, as side by side.
            let spans = std::cell::LazyCell::new(|| {
                let clip = text_painter.clip_rect();
                LineSpans::new(&galley, text, origin, wrap, line_height, clip)
            });
            if !words.is_empty() {
                spans.fill_words(&text_painter, text, words, word_color);
            }
            if let Some(regex) = &regex {
                for m in regex.find_iter(text) {
                    if spans.is_below(m.start()) {
                        break;
                    }
                    let here = selected == Some((row, m.start()));
                    let color = if here { selection_color } else { MATCH_COLOR };
                    spans.fill(&text_painter, m.start(), m.end(), 2.0, color);
                }
            }
            if self.display.whitespace {
                crate::text::paint_whitespace(
                    &text_painter,
                    text,
                    |index| origin + galley.pos_from_cursor(CCursor::new(index)).min.to_vec2(),
                    digit_width,
                    line_height,
                    wrap,
                    palette.line_number.gamma_multiply(0.7),
                );
            }
            let end = origin.x + galley.size().x;
            text_painter.galley(origin, galley, palette.text);
            let start = moved.map(|(lines, _)| (side, lines.start));
            if let Some((_, other)) = moved.filter(|_| labelled != start) {
                let at = pos2(text_rect.right() - TEXT_MARGIN, y);
                if self.paint_moved_label(ui, &text_painter, side, other, at, end, line_height) {
                    labelled = start;
                }
            }
        }

        // The overview: a mark for each change, and the part of the view on the screen
        let frame_color = ui.visuals().text_color();
        let painter = ui.painter_at(full);
        painter.rect_filled(overview, 0.0, palette.gutter);
        let total = total.max(1.0);
        let overview_y = |screen_row: f32| overview.top() + screen_row / total * overview.height();
        for (h, &start) in self.hunk_rows.iter().enumerate() {
            if !self.links[0].shown.get(h).copied().unwrap_or(false) {
                continue;
            }
            let (left, right) = &self.links[0].blocks.hunks[h];
            let top = overview_y(start_of(start));
            let bottom = overview_y(start_of(start + left.len() + right.len())).max(top + 2.0);
            let marker =
                Rect::from_x_y_ranges(overview.left() + 2.0..=overview.right() - 2.0, top..=bottom);
            painter.rect_filled(marker, 1.0, palette.word(self.links[0].kinds[h]));
            if self.current == Some(h) {
                painter.rect_stroke(
                    marker.expand(1.5),
                    2.0,
                    Stroke::new(1.5, palette.current),
                    egui::StrokeKind::Outside,
                );
            }
        }
        let top = overview_y(self.unified_offset);
        let bottom = overview_y(self.unified_offset + visible).min(overview.bottom());
        let thumb =
            Rect::from_x_y_ranges(overview.left() + 1.0..=overview.right() - 1.0, top..=bottom);
        painter.rect_filled(thumb, 3.0, frame_color.gamma_multiply(0.12));
        painter.rect_stroke(
            thumb,
            3.0,
            Stroke::new(1.0, frame_color.gamma_multiply(0.35)),
            egui::StrokeKind::Inside,
        );
        if scrolls_sideways {
            let bar = horizontal_bar;
            let start = bar.left() + self.horizontal / content * bar.width();
            let end = (start + text_rect.width() / content * bar.width()).min(bar.right());
            let thumb = Rect::from_x_y_ranges(start..=end, bar.top() + 1.0..=bar.bottom() - 1.0);
            painter.rect_filled(thumb, 3.0, frame_color.gamma_multiply(0.3));
        }
    }
}

/// Draws the row of a collapsed run of unchanged lines. `x` is the left edge of the text.
fn paint_fold(ui: &Ui, painter: &egui::Painter, band: Rect, x: f32, lines: u32, hovered: bool) {
    let palette = Palette::new(ui.visuals().dark_mode);
    let fill = match hovered {
        true => ui.visuals().widgets.hovered.weak_bg_fill,
        false => palette.gutter,
    };
    painter.rect_filled(band, 0.0, fill);
    painter.text(
        pos2(x, band.center().y),
        Align2::LEFT_CENTER,
        format!(
            "{}  {lines} unchanged lines",
            egui_phosphor::regular::DOTS_THREE
        ),
        FontId::proportional(text_font(ui).size),
        palette.line_number,
    );
}

/// Number of points that `band_curve` gives for the links `first ..= last`.
fn links_len(middles: &[Rect], first: usize, last: usize) -> usize {
    (first..=last)
        .map(|link| band_curve(middles[link], 0.0, 0.0, [BAND_FLAT; 2]).count())
        .sum()
}

/// Replaces the vertices `corners` of a polyline with round corners of `radius`,
/// or less where a side is shorter. With `closed`, the last point joins the first.
fn round_corners(
    points: &[egui::Pos2],
    corners: &[usize],
    radius: f32,
    closed: bool,
) -> Vec<egui::Pos2> {
    const STEPS: usize = 6;
    let n = points.len();
    let mut out = Vec::with_capacity(n + corners.len() * STEPS);
    for (i, &vertex) in points.iter().enumerate() {
        let neighbors = if closed {
            Some((points[(i + n - 1) % n], points[(i + 1) % n]))
        } else if i > 0 && i + 1 < n {
            Some((points[i - 1], points[i + 1]))
        } else {
            None
        };
        let Some((previous, next)) = neighbors.filter(|_| corners.contains(&i)) else {
            out.push(vertex);
            continue;
        };
        let (to_previous, to_next) = (previous - vertex, next - vertex);
        let r = radius
            .min(to_previous.length() / 2.0)
            .min(to_next.length() / 2.0);
        if r <= 0.0 {
            out.push(vertex);
            continue;
        }
        let start = vertex + to_previous.normalized() * r;
        let end = vertex + to_next.normalized() * r;
        for step in 0..=STEPS {
            let t = step as f32 / STEPS as f32;
            // A quadratic Bézier curve with the vertex as control point.
            let a = start.lerp(vertex, t);
            let b = vertex.lerp(end, t);
            out.push(a.lerp(b, t));
        }
    }
    out
}

/// Moves a horizontal line to where egui draws line segments: on the pixel grid,
/// so that a line of `width` points covers whole pixels and stays sharp.
/// Points of one edge of a band from `from` on the left to `to` on the right of `rect`:
/// straight next to each pane, and an S curve in between.
/// `flats` are the widths of the straight parts next to the left and the right pane.
fn band_curve(rect: Rect, from: f32, to: f32, flats: [f32; 2]) -> impl Iterator<Item = egui::Pos2> {
    const STEPS: usize = 32;
    let (start, end) = (rect.left() + flats[0], rect.right() - flats[1]);
    let curve = (0..=STEPS).map(move |step| {
        let t = step as f32 / STEPS as f32;
        let s = t * t * (3.0 - 2.0 * t);
        pos2(start + t * (end - start), from + s * (to - from))
    });
    std::iter::once(pos2(rect.left(), from))
        .chain(curve)
        .chain(std::iter::once(pos2(rect.right(), to)))
}

/// The first row of each line, from the rows of each line, and the count of rows at the end.
fn row_starts(counts: &[u32]) -> Vec<u32> {
    let mut starts = Vec::with_capacity(counts.len() + 1);
    let mut row = 0;
    for count in counts {
        starts.push(row);
        row += count;
    }
    starts.push(row);
    starts
}

/// True if Esc was pressed and no dialog or menu takes it.
fn closes_a_bar(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(Key::Escape))
        && !crate::app::dialog_is_open(ctx)
        && !egui::Popup::is_any_open(ctx)
}

/// True if a text field has the focus, such as that of the find bar. The keys of the text belong
/// to it.
fn types_in_a_field(ctx: &egui::Context) -> bool {
    let focused = ctx.memory(|m| m.focused());
    focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
}

/// Finds the rects of parts of a drawn line. The line is read once for all of them.
struct LineSpans<'a> {
    galley: &'a Galley,
    origin: egui::Pos2,
    height: f32,
    clip: Rect,
    /// Expanded index of each byte of the line, and of its end.
    indexes: Vec<u32>,
    /// Expanded index of the start of each row after the first.
    breaks: Vec<usize>,
    /// Expanded indexes of the rows on the screen.
    shown: Range<usize>,
}

impl<'a> LineSpans<'a> {
    fn new(
        galley: &'a Galley,
        line: &str,
        origin: egui::Pos2,
        wrap: Option<usize>,
        height: f32,
        clip: Rect,
    ) -> LineSpans<'a> {
        let breaks: Vec<usize> = wrap.map_or_else(Vec::new, |cols| {
            crate::text::row_breaks(line, cols).collect()
        });
        let row_at = |y: f32| ((y - origin.y) / height).floor().max(0.0) as usize;
        let start = match row_at(clip.top()) {
            0 => 0,
            row => breaks.get(row - 1).copied().unwrap_or(usize::MAX),
        };
        // One row more, so that the end of a cut part is not on the screen.
        let end = breaks.get(row_at(clip.bottom()) + 1).copied();
        LineSpans {
            galley,
            origin,
            height,
            clip,
            indexes: crate::text::expanded_indexes(line),
            breaks,
            shown: start..end.unwrap_or(usize::MAX),
        }
    }

    /// True if a part that starts at this byte, and the parts after it, are below the screen.
    fn is_below(&self, byte: usize) -> bool {
        self.indexes[byte] as usize >= self.shown.end
    }

    /// Rects of the bytes `start..end` of the line, one for each row on the screen that they are on.
    fn rects(&self, start: usize, end: usize) -> Vec<Rect> {
        // Index in the laid out text: a line break comes before each row after the first.
        let laid_out = |index: usize| index + self.breaks.partition_point(|&start| start <= index);
        let x_of = |index: usize| self.galley.pos_from_cursor(CCursor::new(index)).min;
        let mut rects = Vec::new();
        let mut from = (self.indexes[start] as usize).max(self.shown.start);
        let end = (self.indexes[end] as usize).min(self.shown.end);
        while from < end {
            let next_row = self.breaks.partition_point(|&start| start <= from);
            let to = self
                .breaks
                .get(next_row)
                .map_or(end, |&start| end.min(start));
            let left = x_of(laid_out(from));
            // After the last character of a row comes its line break, or the end of the text.
            let right = x_of(laid_out(to - 1) + 1).x;
            rects.push(Rect::from_min_max(
                self.origin + left.to_vec2(),
                pos2(self.origin.x + right, self.origin.y + left.y + self.height),
            ));
            from = to;
        }
        rects
    }

    fn fill(&self, painter: &egui::Painter, start: usize, end: usize, radius: f32, color: Color32) {
        for rect in self.rects(start, end) {
            if rect.intersects(self.clip) {
                painter.rect_filled(rect, radius, color);
            }
        }
    }

    /// Fills the changed words of the line.
    fn fill_words(
        &self,
        painter: &egui::Painter,
        line: &str,
        words: &[Range<u32>],
        color: Color32,
    ) {
        for word in words {
            let (start, end) = (word.start as usize, (word.end as usize).min(line.len()));
            if start < end && line.is_char_boundary(start) && line.is_char_boundary(end) {
                if self.is_below(start) {
                    break;
                }
                self.fill(painter, start, end, 0.0, color);
            }
        }
    }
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
pub(crate) fn segmented(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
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

/// Replaces every line break of a text with `line_break`.
pub(crate) fn convert_line_breaks(text: &str, line_break: &str) -> String {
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

/// The font of the text of the panes: the monospace style, which the zoom of the window scales.
/// Draws the revision of a side in a rounded box, lower than the buttons.
/// The box is a button if `clickable` is set.
/// A narrower header has no name of its side.
const MIN_LABELLED_WIDTH: f32 = 150.0;

/// The names of the panes of a merge.
const SIDE_LABELS: [&str; 3] = ["Left", "Result", "Right"];

/// Space at the left and right of the text of a revision, in all.
const REVISION_PADDING: f32 = 12.0;

fn revision_text(revision: &str) -> String {
    format!("{}  {revision}", egui_phosphor::regular::GIT_COMMIT)
}

fn revision_chip(ui: &mut Ui, revision: &str, clickable: bool) -> egui::Response {
    let text = revision_text(revision);
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.clone(), font, ui.visuals().text_color());
    let height = ui.spacing().interact_size.y - 4.0;
    let size = vec2(galley.size().x + REVISION_PADDING, height);
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, clickable, &text));
    let fill = if response.hovered() && clickable {
        ui.visuals().widgets.hovered.weak_bg_fill
    } else {
        ui.visuals().widgets.inactive.bg_fill
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    let pos = pos2(rect.left() + 6.0, rect.center().y - galley.size().y / 2.0);
    let pos = egui::emath::GuiRounding::round_to_pixels(pos, ui.pixels_per_point());
    ui.painter().galley(pos, galley, Color32::PLACEHOLDER);
    if clickable {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Change revision")
    } else {
        response
    }
}

/// The width of a text in one line, with the space after it.
fn text_width(ui: &Ui, text: &str, style: egui::TextStyle) -> f32 {
    let font = style.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, Color32::WHITE);
    galley.size().x + ui.spacing().item_spacing.x
}

fn text_font(ui: &Ui) -> FontId {
    egui::TextStyle::Monospace.resolve(ui.style())
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_and_column_of_go_to() {
        assert_eq!(super::parse_line_column("12"), Some((11, 0)));
        assert_eq!(super::parse_line_column(" 3:7 "), Some((2, 6)));
        assert_eq!(super::parse_line_column("3,"), Some((2, 0)));
        assert_eq!(super::parse_line_column("0"), Some((0, 0)));
        assert_eq!(super::parse_line_column("x"), None);
        assert_eq!(super::parse_line_column(""), None);
    }

    use anydiff_core::content::decode;

    use super::*;

    fn input(text: &str, disk: bool) -> FileInput {
        FileInput {
            label: "x".to_string(),
            path: "x.txt".into(),
            revision: None,
            content: Some(decode(text.as_bytes().to_vec())),
            disk_path: disk.then(|| std::env::temp_dir().join("anydiff-never-written.txt")),
            disk_bytes: None,
            ..FileInput::default()
        }
    }

    #[test]
    fn aligned_lines_follow_edits() {
        let mut view = FileView::new(input("a\nb\nc\nd\n", true), input("a\nB\nC\nd\n", true));
        view.align(2, 1);
        view.align(3, 3);
        assert_eq!(view.aligned_lines(), [(2, 1), (3, 3)]);
        let type_at = |view: &mut FileView, pane: usize, pos: usize, text: &str| {
            view.panes[pane].editor.click(pos, false);
            view.panes[pane].editor.insert(text);
            view.recompute_now();
        };
        type_at(&mut view, 0, 1, "\nx");
        assert_eq!(view.aligned_lines(), [(3, 1), (4, 3)]);
        type_at(&mut view, 1, 3, "\ny\nz");
        assert_eq!(view.aligned_lines(), [(3, 1), (4, 5)]);
        // A pair that crosses others takes their place.
        view.align(1, 4);
        assert_eq!(view.aligned_lines(), [(1, 4), (4, 5)]);
        view.align(0, 5);
        assert_eq!(view.aligned_lines(), [(0, 5)]);
    }

    #[test]
    fn aligned_lines_stay_with_their_text() {
        let left = "start\nlet a\nlet b\nend\n";
        let right = "start\nlet b\nlet total\nend\n";
        let mut view = FileView::new(input(left, true), input(right, true));
        view.align(1, 2);
        assert_eq!(view.change_count(), 2);
        // The added block above the pair goes to the left: the pair goes down with its lines.
        view.transfer(0, Side::Left, false);
        view.recompute_now();
        assert_eq!(view.text(Side::Left), "start\nlet b\nlet a\nlet b\nend\n");
        assert_eq!(view.aligned_lines(), [(2, 2)]);
        assert_eq!(view.change_count(), 1);
        // A line break at the start of the line of the pair
        let at = view.panes[0].editor.pos(2, 0);
        view.panes[0].editor.click(at, false);
        view.panes[0].editor.insert("\n");
        view.recompute_now();
        assert_eq!(view.aligned_lines(), [(3, 2)]);
        // A pair goes away with its line, and undo brings it back.
        view.panes[0].editor.replace_lines(3..4, "");
        view.recompute_now();
        assert!(view.aligned_lines().is_empty());
        view.panes[0].editor.undo();
        view.recompute_now();
        assert_eq!(view.aligned_lines(), [(3, 2)]);
        // A file that another program changed
        let text = format!("one\ntwo\n{right}");
        view.panes[1].editor.set_text(text);
        view.recompute_now();
        assert_eq!(view.aligned_lines(), [(3, 4)]);
        view.panes[1].editor.set_text("gone\n".to_string());
        view.recompute_now();
        assert!(view.aligned_lines().is_empty());
    }

    #[test]
    fn lines_opened_during_a_comparison_keep_the_edits() {
        let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let mut view = collapsed(&text, &text, DiffOptions::default());
        view.align(50, 50);
        // An edit that was not compared yet
        view.panes[0].editor.click(0, false);
        view.panes[0].editor.insert("a\nb\n");
        view.open_lines(10..20);
        view.recompute_now();
        assert_eq!(view.aligned_lines(), [(52, 50)]);
        // Many edits and their undo bring back the pair of a line that was deleted.
        view.panes[0].editor.replace_lines(52..53, "");
        view.recompute_now();
        assert!(view.aligned_lines().is_empty());
        for _ in 0..ALIGNED_STATES + 20 {
            view.panes[0].editor.replace_lines(0..0, "x\n");
            view.recompute_now();
        }
        while view.panes[0].editor.undo() {}
        view.recompute_now();
        assert_eq!(view.aligned_lines(), [(50, 50)]);
    }

    #[test]
    fn a_line_that_waits_follows_the_edits() {
        let mut view = FileView::new(input("a\nb\nc\n", true), input("x\n", true));
        view.aligning = Some((0, 1));
        view.keep_texts();
        view.panes[0].editor.set_text("new\na\nb\nc\n".to_string());
        view.recompute_now();
        assert_eq!(view.aligning, Some((0, 2)));
        view.panes[0].editor.set_text("a\n".to_string());
        view.recompute_now();
        assert_eq!(view.aligning, None);
    }

    /// A view side by side with collapsed unchanged lines.
    fn collapsed(left: &str, right: &str, options: DiffOptions) -> FileView {
        let mut view = FileView::new(input(left, true), input(right, true)).with_options(options);
        view.set_collapse(Collapse {
            side_by_side: true,
            unified: true,
        });
        view.wrap_rows(None);
        view
    }

    #[test]
    fn folds_around_changes_that_do_not_count() {
        let comments = "// note\n".repeat(40);
        let lines = |change: &str| -> String {
            (0..60)
                .map(|i| match i {
                    30 => format!("{change}\n"),
                    i => format!("line {i}\n"),
                })
                .collect()
        };
        let options = DiffOptions {
            ignore_lines: Some(anydiff_core::LinePattern::new("^//").unwrap()),
            ..DiffOptions::default()
        };
        let left = format!("top\n{comments}{}", lines("old"));
        let right = format!("top\n{}", lines("new"));
        let view = collapsed(&left, &right, options);
        assert_eq!(view.change_count(), 1);
        assert_eq!(
            view.folds,
            [
                Fold {
                    left: 0..68,
                    right: 0..28
                },
                Fold {
                    left: 75..101,
                    right: 35..61
                }
            ]
        );
        assert_eq!(view.total_rows(0), view.total_rows(1));
        // The unified view has the right numbers after the changes that do not count, and none for
        // the lines that the right side does not have.
        let (rows, _) = view.rows_with(false);
        let last = rows.last().unwrap();
        assert_eq!((last.left, last.right), (Some(100), Some(60)));
        assert!(rows[1..41].iter().all(|row| row.right.is_none()));
        for active in 0..2 {
            let mut view = collapsed(&left, &right, options);
            view.active = active;
            let (rows, _) = view.rows_with(false);
            let count = |text: &str| {
                let regex = Regex::new(text).unwrap();
                view.unified_matches(&rows, &regex).len()
            };
            assert_eq!((count("note"), count("line 0")), (40, 1));
        }
    }

    #[test]
    fn page_keys_go_over_collapsed_lines() {
        let left: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        let right = left.replace("line 500\n", "changed\n");
        let mut view = collapsed(&left, &right, DiffOptions::default());
        assert_eq!(view.collapsed_lines(), [(0, 497), (504, 496)]);
        view.active = 0;
        let go = |view: &mut FileView, key: Key, page: usize| {
            view.key(key, Modifiers::NONE, page, false);
            view.cursor().0
        };
        let at = view.panes[0].editor.pos(499, 0);
        view.panes[0].editor.click(at, false);
        // The ends of the text are collapsed: the cursor stays on the lines on the screen.
        assert_eq!(go(&mut view, Key::PageDown, 14), 503);
        assert_eq!(go(&mut view, Key::PageDown, 14), 503);
        assert_eq!(go(&mut view, Key::ArrowDown, 14), 503);
        assert_eq!(go(&mut view, Key::PageUp, 2), 501);
        assert_eq!(go(&mut view, Key::PageUp, 14), 497);
        assert_eq!(go(&mut view, Key::ArrowUp, 14), 497);
        // With wrapped lines, Up stays on the first line on the screen.
        view.wrap_rows(Some(4));
        let head = view.panes[0].editor.selection.head;
        assert_eq!(go(&mut view, Key::ArrowUp, 14), 497);
        for _ in 0..3 {
            go(&mut view, Key::ArrowUp, 14);
        }
        assert!(view.panes[0].editor.selection.head <= head);
        view.wrap_rows(None);
        // From the empty line at the end, past the run that ends there
        let end = view.panes[0].editor.text().len();
        view.panes[0].editor.click(end, false);
        assert_eq!(go(&mut view, Key::ArrowUp, 14), 503);
        assert_eq!(view.collapsed_lines().len(), 2);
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

    fn merge_view(left: &str, base: &str, right: &str) -> FileView {
        let merge = anydiff_core::merge::merge(left, base, right, &DiffOptions::default());
        FileView::new_merge(
            input(left, false),
            input(right, false),
            input(base, true),
            merge,
            DiffOptions::default(),
        )
    }

    /// Texts of a few lines, from a fixed sequence of numbers.
    #[test]
    fn open_changes_are_saved_as_git_writes_them() {
        let mut seed = 7_u32;
        let mut number = |below: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % below
        };
        for round in 0..2000 {
            let line_break = ["\n", "\r\n"][number(4) as usize / 3];
            let mut text = |from: &[String]| -> Vec<String> {
                let mut lines = Vec::new();
                for line in from {
                    match number(6) {
                        0 => {}
                        1 => lines.push(format!("new {}", number(3))),
                        2 => lines.extend([line.clone(), format!("more {}", number(3))]),
                        _ => lines.push(line.clone()),
                    }
                }
                lines
            };
            let lines: Vec<String> = (0..6).map(|i| format!("line {i}")).collect();
            let versions = [text(&lines), lines.clone(), text(&lines)];
            let [left, base, right] = versions.map(|lines| {
                let end = if number(4) == 0 { "" } else { line_break };
                lines.join(line_break) + end
            });
            let merge = anydiff_core::merge::merge(&left, &base, &right, &DiffOptions::default());
            let expected = merge.text_with_markers(&left, &base, &right, ["l", "r"]);
            let mut view = merge_view(&left, &base, &right);
            view.panes[0].label = "l".to_string();
            view.panes[2].label = "r".to_string();
            let written = view.text_with_open_changes();
            let saved = written.map_or(merge.text, |written| written.text);
            assert_eq!(saved, expected, "{round}: {left:?} {base:?} {right:?}");

            // Another program changes lines of the file, twice. The next save gives the same file.
            let mut disk = expected;
            let mut written = view.text_with_open_changes();
            for _ in 0..2 {
                let mut lines: Vec<&str> = split_lines(&disk);
                let at = number(lines.len() as u32 + 1) as usize;
                match number(3) {
                    0 if at < lines.len() => drop(lines.remove(at)),
                    1 if at < lines.len() => lines[at] = "other\n",
                    _ if at == lines.len() && !disk.ends_with('\n') => {}
                    _ => lines.insert(at, "added\n"),
                }
                disk = lines.concat();
                let Some(last) = written.take() else {
                    break;
                };
                let followed = last.follow(disk.clone());
                view.panes[1].editor.change_to(&followed.result);
                view.merge.as_mut().unwrap().follow_disk(Some(followed));
                view.refresh_merge();
                written = view.text_with_open_changes();
                let text = written.as_ref().map_or(view.result_text(), |w| &w.text);
                assert_eq!(text, disk, "{round}: {left:?} {base:?} {right:?}");
            }
        }
    }

    #[test]
    fn text_typed_after_an_open_change_at_the_end_keeps_its_line() {
        let saved = |left: &str, right: &str| {
            let mut view = merge_view(left, "a\nb\n", right);
            let editor = &mut view.panes[1].editor;
            editor.selection = Selection::cursor(4);
            editor.backspace(false);
            editor.insert("xyz");
            view.refresh_merge();
            assert_eq!(view.result_text(), "a\nbxyz");
            view.text_with_open_changes().map(|written| written.text)
        };
        let added = saved("a\nb\n", "a\nb\nc\n");
        assert!(
            added.as_deref().is_none_or(|text| text == "a\nbxyz\nc\n"),
            "{added:?}"
        );
        let both = saved("a\nb\nl\n", "a\nb\nc\n").unwrap_or_default();
        assert!(both.starts_with("a\nbxyz\n<<<<<<<"), "{both:?}");
    }

    #[test]
    fn a_side_with_a_name_that_the_file_cannot_have_keeps_the_encoding() {
        let mut view = merge_view("l\n", "b\n", "r\n");
        view.panes[0].label = "\u{432}e".to_string();
        view.panes[1].format.encoding = encoding_rs::WINDOWS_1252;
        let text = view.text_with_open_changes().unwrap().text;
        assert!(text.starts_with("<<<<<<< ?e\n"), "{text}");
    }

    const BASE: &str = "a\nb\nc\nd\ne\nf\n";
    const LEFT: &str = "A\nb\nc\nL\ne\nf\n";
    const RIGHT: &str = "a\nb\nc\nR\nR2\ne\nf\nG\n";

    /// Run with `cargo test --release -- --ignored --nocapture` to see the time of a keystroke.
    #[test]
    #[ignore]
    fn time_of_a_keystroke_in_a_large_text() {
        let text: String = (0..300_000)
            .map(|i| format!("    let value_{i} = compute(\"some text\", {i}) + other(a, b);\n"))
            .collect();
        let mut editor = crate::editor::Editor::new(text);
        let rows = |line: &str| crate::text::wrapped_rows(line, Some(80));
        let mut counts: Vec<u32> = (0..editor.lines().len())
            .map(|line| rows(editor.line(line)))
            .collect();
        let start = std::time::Instant::now();
        for i in 0..100 {
            let version = editor.version();
            let at = editor.pos(150_000 + i, 4);
            editor.selection = Selection::cursor(at);
            editor.insert("x");
            counts = editor.update_per_line(&counts, version, rows).unwrap();
            let starts = row_starts(&counts);
            assert_eq!(starts.len(), counts.len() + 1);
        }
        eprintln!(
            "TIMING {} bytes: {:?} for each keystroke, with the lines and the wrapped rows",
            editor.text().len(),
            start.elapsed() / 100
        );
    }

    #[test]
    fn merge_starts_from_the_base() {
        let view = merge_view(LEFT, BASE, RIGHT);
        assert!(view.is_merge());
        assert_eq!(view.change_count(), 3);
        assert_eq!(view.unresolved(), 3);
        assert_eq!(view.conflicts(), 1);
        assert_eq!(view.result_text(), BASE);
        assert!(view.is_dirty());
        assert!(!view.merge_succeeded());
        // Left change: shown only between left and result.
        assert!(view.links[0].shown[0] && !view.links[1].shown[0]);
        // Right change: only between result and right.
        assert!(!view.links[0].shown[2] && view.links[1].shown[2]);
        assert_eq!(view.links[0].kinds[0], HunkKind::Modified);
        assert_eq!(view.links[0].kinds[1], HunkKind::Conflict);
        // Lines that only the left adds are an insertion into the result.
        let view = merge_view("a\nNEW\nb\n", "a\nb\n", "a\nb\n");
        assert_eq!(view.links[0].kinds[0], HunkKind::Inserted);
        let view = merge_view("a\n", "a\nb\n", "a\nb\n");
        assert_eq!(view.links[0].kinds[0], HunkKind::Deleted);
        let view = merge_view(LEFT, BASE, RIGHT);
        assert_eq!(view.links[1].blocks.hunks[1], (3..4, 3..5));
        assert_eq!(view.links[1].blocks.hunks[2], (6..6, 7..8));
    }

    #[test]
    fn applying_the_changes_that_are_not_conflicts() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        assert_eq!(view.apply_non_conflicting(), 2);
        assert_eq!(view.result_text(), "A\nb\nc\nd\ne\nf\nG\n");
        assert_eq!(view.unresolved(), 1);
        assert_eq!(view.conflicts(), 1);
        // Changes that are done are no longer drawn.
        assert!(!view.links[0].shown[0]);
        assert!(!view.links[1].shown[2]);
        assert!(view.links[0].shown[1] && view.links[1].shown[1]);
        assert_eq!(view.apply_non_conflicting(), 0);
    }

    #[test]
    fn undo_and_redo_bring_back_the_choices() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        let undo = |view: &mut FileView| {
            assert!(view.panes[1].editor.undo());
            view.refresh_merge();
        };
        let redo = |view: &mut FileView| {
            assert!(view.panes[1].editor.redo());
            view.refresh_merge();
        };
        view.apply_non_conflicting();
        view.take(1, Side::Right, false);
        assert_eq!((view.unresolved(), view.conflicts()), (1, 1));
        view.reject(1, Side::Left);
        assert_eq!(view.unresolved(), 0);
        // Each undo brings back one choice; the first two changes come back at once.
        undo(&mut view);
        assert_eq!((view.unresolved(), view.conflicts()), (1, 1));
        assert!(view.links[0].shown[1] && !view.links[1].shown[1]);
        undo(&mut view);
        assert_eq!(view.result_text(), "A\nb\nc\nd\ne\nf\nG\n");
        assert!(view.links[1].shown[1]);
        undo(&mut view);
        assert_eq!(view.unresolved(), 3);
        assert_eq!(view.result_text(), BASE);
        redo(&mut view);
        redo(&mut view);
        redo(&mut view);
        assert_eq!(view.unresolved(), 0);
        assert_eq!(view.result_text(), "A\nb\nc\nR\nR2\ne\nf\nG\n");
    }

    #[test]
    fn typing_after_a_change_leaves_it_waiting() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        // The left change is the first line "a\n"; the next line starts at byte 2.
        let editor = &mut view.panes[1].editor;
        editor.click(2, false);
        editor.insert("x");
        view.refresh_merge();
        assert_eq!(view.unresolved(), 3);
        // Typing inside it resolves it.
        let editor = &mut view.panes[1].editor;
        editor.click(1, false);
        editor.insert("y");
        view.refresh_merge();
        assert_eq!(view.unresolved(), 2);
    }

    #[test]
    fn equal_lines_that_wrap_otherwise_stay_side_by_side() {
        // Whitespace is ignored: the left lines are longer, and wrap into more rows.
        let left: String = (0..40)
            .map(|i| format!("\t\t\tvalue_{i} = {i}\n"))
            .collect();
        let right: String = (0..40).map(|i| format!("value_{i} = {i}\n")).collect();
        let mut view =
            FileView::new(input(&left, false), input(&right, false)).with_options(DiffOptions {
                whitespace: Whitespace::Ignore,
                ..DiffOptions::default()
            });
        assert_eq!(view.change_count(), 0);
        view.display.wrap = true;
        view.wrap_rows(Some(20));
        assert!(view.total_rows(0) > view.total_rows(1));
        // The sides follow each other at the middle of the view: line 30 there on the left
        // is line 30 there on the right too.
        let visible = 10.0;
        view.offsets[0] = view.row_of(0, 30) - visible / 2.0;
        view.sync(0, visible);
        let middle = |view: &FileView, pane: usize| {
            view.line_at_row(pane, view.offsets[pane] + visible / 2.0).0
        };
        assert_eq!(middle(&view, 0), 30);
        assert_eq!(middle(&view, 1), 30);
    }

    #[test]
    fn nothing_to_apply_keeps_the_choices_to_redo() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        view.apply_non_conflicting();
        view.take(1, Side::Right, false);
        assert!(view.panes[1].editor.undo());
        view.refresh_merge();
        // Nothing left to apply: the step to redo keeps its choices.
        assert_eq!(view.apply_non_conflicting(), 0);
        assert!(view.panes[1].editor.redo());
        view.refresh_merge();
        assert!(
            !view.links[1].shown[1],
            "the right side of the conflict is taken"
        );
        assert!(view.links[0].shown[1]);
    }

    #[test]
    fn both_sides_of_a_conflict_are_chosen_one_by_one() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        view.take(1, Side::Right, false);
        assert_eq!(view.result_text(), "a\nb\nc\nR\nR2\ne\nf\n");
        assert_eq!(view.conflicts(), 1);
        // The left side still waits, and goes after the right lines.
        assert!(view.links[0].shown[1] && !view.links[1].shown[1]);
        view.take(1, Side::Left, false);
        assert_eq!(view.result_text(), "a\nb\nc\nR\nR2\nL\ne\nf\n");
        assert_eq!(view.conflicts(), 0);
        assert_eq!(view.links[0].blocks.hunks[1], (3..4, 3..6));
        // The right change after it, G, moved down by two lines.
        assert_eq!(view.links[1].blocks.hunks[2], (8..8, 7..8));
    }

    #[test]
    fn a_copied_block_has_the_line_breaks_that_count() {
        // The new file on the right takes those of the left.
        let missing = FileInput {
            content: None,
            ..input("", true)
        };
        let mut view = FileView::new(input("a\r\nb\r\n", false), missing);
        view.transfer(0, Side::Right, false);
        assert_eq!(view.text(Side::Right), "a\r\nb\r\n");
        view.panes[1].editor.newline();
        assert!(view.text(Side::Right).starts_with("\r\na"));
        // A block that differs only in its line breaks
        let options = DiffOptions {
            ignore_line_endings: false,
            ..DiffOptions::default()
        };
        let sides = [input("a\r\nb\n", true), input("a\nb\n", true)];
        let [left, right] = sides;
        let mut view = FileView::new(left, right).with_options(options);
        view.transfer(0, Side::Right, false);
        assert_eq!(view.text(Side::Right), "a\r\nb\n");
    }

    #[test]
    fn a_block_of_an_old_comparison_is_not_copied() {
        let left: String = (0..30_000)
            .map(|i| format!("line {i} of the text\n"))
            .collect();
        let right = left.replace("line 20000 ", "changed ");
        let mut view = FileView::new(input(&left, true), input(&right, true));
        // An edit moves the lines, and the comparison of the large texts has not run again.
        view.panes[1].editor.insert("new\n");
        let edited = view.text(Side::Right).to_string();
        view.transfer(0, Side::Right, false);
        assert_eq!(view.text(Side::Right), edited);
        view.recompute_now();
        view.transfer(1, Side::Right, false);
        assert!(view.text(Side::Right).ends_with(&left));
    }

    #[test]
    fn a_result_that_another_program_changes_resolves_nothing() {
        let dir = std::env::temp_dir().join(format!("anydiff-result-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.txt");
        std::fs::write(&path, BASE).unwrap();
        let merge = anydiff_core::merge::merge(LEFT, BASE, RIGHT, &DiffOptions::default());
        let result = FileInput {
            disk_path: Some(path.clone()),
            disk_bytes: Some(BASE.into()),
            ..input(BASE, false)
        };
        let sides = [input(LEFT, false), input(RIGHT, false)];
        let [left, right] = sides;
        let mut view = FileView::new_merge(left, right, result, merge, DiffOptions::default());
        view.take(0, Side::Left, false);
        assert!(view.save_all());
        // The file is deleted: the result stays, and is not saved any more.
        std::fs::remove_file(&path).unwrap();
        assert!(!view.panes[1].reload());
        view.refresh_merge();
        assert_eq!(view.result_text(), "A\nb\nc\nd\ne\nf\n");
        assert!(view.is_dirty() && !view.merge_succeeded());
        assert_eq!(view.unresolved(), 2);
        // It is written again with other lines: the changes still wait.
        assert!(view.save_all());
        std::fs::write(&path, "x\n").unwrap();
        assert!(view.panes[1].reload());
        view.merge.as_mut().unwrap().reloading = true;
        view.refresh_merge();
        assert_eq!(view.unresolved(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn text_of_another_program_stays_when_a_change_is_taken() {
        let base = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let left = base.replace("d\n", "D\n");
        for (now, result) in [
            // The first and the last line, then also the lines next to the change
            ("a1\nb\nc\nd\ne\nf\ng\nh1\n", "a1\nb\nc\nD\ne\nf\ng\nh1\n"),
            ("a\nb\nc1\nd\ne1\nf\ng\nh\n", "a\nb\nc1\nD\ne1\nf\ng\nh\n"),
            ("a\nb\nc1\nd1\ne1\nf\ng\nh\n", "a\nb\nc1\nD\ne1\nf\ng\nh\n"),
        ] {
            let mut view = merge_view(&left, base, base);
            view.panes[1].editor.change_to(now);
            view.merge.as_mut().unwrap().reloading = true;
            view.refresh_merge();
            assert_eq!(view.unresolved(), 1);
            view.apply_non_conflicting();
            assert_eq!(view.result_text(), result);
        }
        // Lines that are gone take nothing else with them.
        let mut view = merge_view(&left, base, base);
        view.panes[1].editor.change_to("a\nx\ny\nh\n");
        view.merge.as_mut().unwrap().reloading = true;
        view.refresh_merge();
        view.apply_non_conflicting();
        assert_eq!(view.result_text(), "a\nx\ny\nD\nh\n");
    }

    #[test]
    fn edits_over_several_lines_keep_the_changes_apart() {
        // Tab on every line, then the choices of one change are undone.
        let mut view = merge_view(LEFT, BASE, RIGHT);
        view.panes[1].editor.select_all();
        view.panes[1].editor.tab();
        view.refresh_merge();
        view.reopen(0);
        let indented = "a\n    b\n    c\n    d\n    e\n    f\n";
        assert_eq!(view.result_text(), indented);
        // Text at the end of a last line without a line break is a part of its change.
        let mut view = merge_view("a\nb\nC", "a\nb\nc", "a\nb\nc");
        view.panes[1].editor.click(5, false);
        view.panes[1].editor.insert("x");
        view.refresh_merge();
        assert_eq!(view.unresolved(), 0);
        assert_eq!(view.apply_non_conflicting(), 0);
        assert_eq!(view.result_text(), "a\nb\ncx");
        // A new line above a change leaves it waiting.
        let mut view = merge_view(LEFT, BASE, RIGHT);
        view.panes[1].editor.click(0, false);
        view.panes[1].editor.newline();
        view.refresh_merge();
        assert_eq!(view.unresolved(), 3);
        view.take(0, Side::Left, false);
        assert_eq!(view.result_text(), "\nA\nb\nc\nd\ne\nf\n");
    }

    #[test]
    fn many_choices_at_once_are_one_point_of_the_history() {
        let base: String = (0..400).map(|i| format!("line {i}\n")).collect();
        let left = base.replace("0\n", "0 changed\n");
        let mut view = merge_view(&left, &base, &base);
        assert_eq!(view.apply_non_conflicting(), 40);
        assert_eq!(view.result_text(), left);
        assert!(view.merge.as_ref().unwrap().history.len() <= 2);
        assert!(view.panes[1].editor.undo());
        view.refresh_merge();
        assert_eq!((view.unresolved(), view.result_text()), (40, base.as_str()));
        assert!(view.panes[1].editor.redo());
        view.refresh_merge();
        assert_eq!((view.unresolved(), view.result_text()), (0, left.as_str()));
    }

    #[test]
    fn a_result_gets_the_line_breaks_that_the_sides_have_now() {
        let crlf = |text: &str| text.replace('\n', "\r\n");
        let mut view = merge_view(&crlf(LEFT), BASE, RIGHT);
        view.apply_non_conflicting();
        assert_eq!(view.result_text(), crlf("A\nb\nc\nd\ne\nf\nG\n"));
        // An empty base, as when both sides added the file, and one without a line break
        for base in ["", "one"] {
            let mut view = merge_view("a\r\nb\r\n", base, "a\r\nc\r\n");
            view.take(0, Side::Left, false);
            assert_eq!(view.result_text(), "a\r\nb\r\n", "{base:?}");
        }
    }

    #[test]
    fn taking_a_change_keeps_the_edits_next_to_it() {
        // Text typed at the start of the line after the change of "a", then an indented block
        let mut view = merge_view(LEFT, BASE, RIGHT);
        view.panes[1].editor.click(2, false);
        view.panes[1].editor.insert("x");
        view.refresh_merge();
        view.take(0, Side::Left, false);
        assert_eq!(view.result_text(), "A\nxb\nc\nd\ne\nf\n");
        let editor = &mut view.panes[1].editor;
        editor.click(2, false);
        editor.click(7, true);
        editor.tab();
        view.refresh_merge();
        assert_eq!(view.unresolved(), 2);
        view.reopen(0);
        assert_eq!(view.result_text(), "a\n    xb\n    c\nd\ne\nf\n");
        // An edit where a change only adds lines leaves it waiting.
        let mut view = merge_view("a\nNEW\nb\n", "a\nb\n", "a\nb\n");
        view.panes[1].editor.click(2, false);
        view.panes[1].editor.delete(false);
        view.panes[1].editor.insert("B");
        view.refresh_merge();
        assert_eq!(view.unresolved(), 1);
        view.take(0, Side::Left, false);
        assert_eq!(view.result_text(), "a\nNEW\nB\n");
        view.reopen(0);
        assert_eq!(view.result_text(), "a\nB\n");
    }

    #[test]
    fn undo_brings_back_the_places_of_the_changes() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        view.panes[1].editor.select_all();
        view.panes[1].editor.insert("x");
        view.refresh_merge();
        // Only the line that goes after the end of the text still waits.
        assert_eq!(view.unresolved(), 1);
        assert!(view.panes[1].editor.undo());
        view.refresh_merge();
        assert_eq!(view.unresolved(), 3);
        view.apply_non_conflicting();
        assert_eq!(view.result_text(), "A\nb\nc\nd\ne\nf\nG\n");
    }

    #[test]
    fn choices_change_nothing_outside_their_change() {
        let mut seed = 7u32;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % n
        };
        for _ in 0..200 {
            let mut view = merge_view(LEFT, BASE, RIGHT);
            for _ in 0..40 {
                let editor = &mut view.panes[1].editor;
                let len = editor.text().len();
                let change = random(3);
                match random(8) {
                    0 | 1 => {
                        editor.click(random(len + 1), false);
                        editor.insert(["x", "\n", "y\nz"][random(3)]);
                    }
                    2 => {
                        let start = random(len + 1);
                        editor.click(start, false);
                        editor.click((start + random(6)).min(len), true);
                        editor.delete(false);
                    }
                    3 => {
                        editor.undo();
                    }
                    4 => {
                        editor.redo();
                    }
                    kind => {
                        let lines = view.range_in(1, change);
                        let before: Vec<&str> = view.result_text().lines().collect();
                        let (head, tail) = (lines.start as usize, lines.end as usize);
                        let head = before[..head].join("\n");
                        let tail = before[tail.min(before.len())..].join("\n");
                        match kind {
                            5 => view.take(change, Side::Left, false),
                            6 => view.take(change, Side::Right, false),
                            _ => view.reopen(change),
                        }
                        let after: Vec<&str> = view.result_text().lines().collect();
                        let after = after.join("\n");
                        assert!(after.starts_with(&head), "{head:?} {after:?}");
                        assert!(after.ends_with(&tail), "{tail:?} {after:?}");
                    }
                }
                view.refresh_merge();
                let (ranges, text) = (&view.merge.as_ref().unwrap().ranges, view.result_text());
                assert!(
                    ranges
                        .iter()
                        .all(|r| r.start <= r.end && r.end <= text.len())
                );
                assert!(
                    ranges.windows(2).all(|w| w[0].end <= w[1].start),
                    "{ranges:?}"
                );
            }
        }
    }

    #[test]
    fn a_result_changed_by_another_program_keeps_the_other_changes() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        // The line "b" gets longer, before the conflict.
        view.panes[1].editor.change_to("a\nbbbb\nc\nd\ne\nf\n");
        view.refresh_merge();
        assert_eq!(view.unresolved(), 3);
        view.apply_non_conflicting();
        assert_eq!(view.result_text(), "A\nbbbb\nc\nd\ne\nf\nG\n");
    }

    #[test]
    fn editing_inside_a_change_resolves_it() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        let editor = &mut view.panes[1].editor;
        // Typing in the first change resolves it, and moves the conflict.
        editor.click(0, false);
        editor.insert("x");
        view.refresh_merge();
        assert_eq!((view.unresolved(), view.conflicts()), (2, 1));
        assert_eq!(view.merge.as_ref().unwrap().ranges[1], 7..9);
        let editor = &mut view.panes[1].editor;
        editor.click(8, false);
        editor.insert("!");
        view.refresh_merge();
        assert_eq!((view.unresolved(), view.conflicts()), (1, 0));
        assert_eq!(view.result_text(), "xa\nb\nc\nd!\ne\nf\n");
    }

    #[test]
    fn rejecting_and_reopening_changes() {
        let mut view = merge_view(LEFT, BASE, RIGHT);
        view.reject(1, Side::Left);
        assert_eq!(view.conflicts(), 1);
        assert!(!view.links[0].shown[1] && view.links[1].shown[1]);
        view.reject(1, Side::Right);
        assert_eq!(view.conflicts(), 0);
        assert_eq!(view.result_text(), BASE);
        view.reopen(1);
        assert_eq!(view.conflicts(), 1);
        assert!(view.links[0].shown[1] && view.links[1].shown[1]);
        // Reopening a taken change puts the lines of the base back.
        view.take(0, Side::Left, false);
        view.take(1, Side::Right, false);
        view.take(1, Side::Left, false);
        assert_eq!(view.result_text(), "A\nb\nc\nR\nR2\nL\ne\nf\n");
        view.reopen(1);
        assert_eq!(view.result_text(), "A\nb\nc\nd\ne\nf\n");
        assert_eq!((view.unresolved(), view.conflicts()), (2, 1));
        view.reopen(0);
        assert_eq!(view.result_text(), BASE);
        assert_eq!(view.unresolved(), 3);
    }

    #[test]
    fn transfer_of_a_last_line_without_line_break() {
        let mut view = FileView::new(input("a\nb", false), input("a\nc\nd\n", true));
        view.transfer(0, Side::Right, false);
        assert_eq!(view.text(Side::Right), "a\nb");
    }
    #[test]
    fn a_change_that_waits_has_the_lines_of_the_base() {
        let mut seed = 99u32;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % n
        };
        let texts = [
            (LEFT, BASE, RIGHT),
            ("x\r\ny", "", "x\r\nz\r\n"),
            ("a\nB\nc", "a\nb\nc", "a\nb\nc\nd"),
            ("a\nb\nc\nd\n", "a\nb\nc", "a\nb\nc"),
        ];
        for round in 0..1200 {
            let (left, base, right) = texts[round % texts.len()];
            let mut view = merge_view(left, base, right);
            for _ in 0..25 {
                let change = random(view.change_count());
                let editor = &mut view.panes[1].editor;
                let at = random(editor.text().len() + 1);
                match random(7) {
                    0 | 1 => {
                        editor.click(at, false);
                        editor.insert(["x", "\n", "y\nz", "\r\n"][random(4)]);
                    }
                    2 => {
                        let end = (at + random(6)).min(editor.text().len());
                        editor.click(at, false);
                        editor.click(end, true);
                        editor.insert(["", "q", "q\nw"][random(3)]);
                    }
                    3 => {
                        editor.undo();
                    }
                    4 => {
                        editor.redo();
                    }
                    5 => view.reopen(change),
                    _ => {
                        let side = random(2);
                        if view.merge.as_ref().unwrap().choices[change][side] == Choice::Open {
                            view.take(change, [Side::Left, Side::Right][side], random(4) == 0);
                        }
                    }
                }
                view.refresh_merge();
                let merge = view.merge.as_ref().unwrap();
                for (i, chunk) in merge.changes.iter().enumerate() {
                    if merge.choices[i] != MergeState::open(chunk.kind) {
                        continue;
                    }
                    let found = view.panes[1].editor.lines_text(view.range_in(1, i));
                    // The line break is that of the result, or missing at the end of the text.
                    let lines = |text: &str| text.trim_end_matches(['\r', '\n']).to_string();
                    assert_eq!(lines(found), lines(merge.base_text(i)));
                }
            }
        }
    }

    #[test]
    fn many_edits_at_once_move_the_changes_as_one_by_one() {
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut random = |limit: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % limit as u64) as usize
        };
        for _ in 0..3000 {
            // Changes and edits at random places of a text, some of them next to each other
            let mut ranges = Vec::new();
            let mut at = random(4);
            while ranges.len() < 8 {
                let end = at + random(5);
                ranges.push(at..end);
                at = end + random(3) * random(4);
            }
            let text_len = at + 10;
            let mut edits = Vec::new();
            let mut at = 0;
            while at < text_len {
                let removed = random(4);
                if at + removed <= text_len {
                    edits.push(TrackedEdit {
                        change: TextChange::Replace {
                            at,
                            removed,
                            inserted: random(4),
                        },
                        at_line_start: random(2) == 0,
                        ends_line: random(2) == 0,
                    });
                }
                at += removed + 1 + random(6);
            }
            edits.reverse();
            let merge = anydiff_core::merge::merge("", "", "", &DiffOptions::default());
            let mut state = MergeState::new(merge, "");
            state.choices = vec![[Choice::Open; 2]; ranges.len()];
            state.ranges = ranges;
            let mut expected = (state.ranges.clone(), state.choices.clone());
            std::mem::swap(&mut state.ranges, &mut expected.0);
            for edit in edits.clone() {
                state.apply(edit, text_len, 0..8);
            }
            std::mem::swap(&mut state.ranges, &mut expected.0);
            std::mem::swap(&mut state.choices, &mut expected.1);
            state.apply_all(edits, text_len);
            assert_eq!((state.ranges, state.choices), expected);
        }
    }
}
