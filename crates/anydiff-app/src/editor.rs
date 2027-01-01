use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::text::line_ranges;

/// Selected bytes. `head` is the cursor and `anchor` is the other end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn cursor(pos: usize) -> Selection {
        Selection {
            anchor: pos,
            head: pos,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// How many edits were made in every text.
static EDITS: AtomicU64 = AtomicU64::new(0);

/// One change of the text, kept for undo and redo.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Edit {
    at: usize,
    removed: String,
    inserted: String,
    before: Selection,
    after: Selection,
    /// Its place among the edits of every text.
    order: u64,
}

/// A change of the text, in bytes: `removed` bytes at `at` were replaced by `inserted` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextChange {
    Replace {
        at: usize,
        removed: usize,
        inserted: usize,
    },
    /// The whole text was replaced.
    Reset,
}

/// An edit as the changes of a merge follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackedEdit {
    pub change: TextChange,
    /// The edit starts at the start of a line.
    pub at_line_start: bool,
    /// The inserted text ends with a line break.
    pub ends_line: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    PageUp(usize),
    PageDown(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Space,
    LineBreak,
    Other,
}

fn class(c: char) -> CharClass {
    if c == '\n' || c == '\r' {
        CharClass::LineBreak
    } else if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Other
    }
}

/// What Tab inserts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Indent {
    Tab,
    /// Spaces up to the next multiple of this many columns.
    Spaces(usize),
}

/// How many lines are read to find the indentation of a text.
const INDENT_LINES: usize = 10_000;

/// A text with a selection and undo history.
pub struct Editor {
    text: String,
    lines: Vec<Range<usize>>,
    pub selection: Selection,
    /// Visual column that up and down movement keeps.
    preferred_column: Option<usize>,
    /// Each step of the history is one edit, or the edits of a group, in order.
    undo: Vec<Vec<Edit>>,
    redo: Vec<Vec<Edit>>,
    /// The length of `undo` when a group of edits began: they are undone as one step.
    group: Option<usize>,
    /// How many times undo and redo changed the text.
    moves: u64,
    /// True while typed characters join the last edit.
    typing: bool,
    version: u64,
    /// Line break that Enter inserts: the most common one in the text.
    line_break: &'static str,
    /// The indentation of the text, once Tab needed it and found one. Later edits do not change
    /// it, so that Shift+Tab takes back what Tab inserted.
    indent: Option<Indent>,
    /// Changes since the last `take_changes`, once `track_changes` turned them on.
    changes: Option<Vec<TrackedEdit>>,
    /// The last changes, each with the version that it made, for `changes_since`.
    log: std::collections::VecDeque<(u64, TextChange)>,
    /// `changes_since` knows every change after this version.
    log_from: u64,
}

/// How many changes `changes_since` remembers.
const LOG_LEN: usize = 32;

impl Editor {
    pub fn new(text: String) -> Editor {
        let line_break = main_line_break(&text).unwrap_or("\n");
        Editor {
            lines: line_ranges(&text),
            text,
            selection: Selection::default(),
            preferred_column: None,
            undo: Vec::new(),
            redo: Vec::new(),
            group: None,
            moves: 0,
            typing: false,
            version: 0,
            line_break,
            indent: None,
            changes: None,
            log: std::collections::VecDeque::new(),
            log_from: 0,
        }
    }

    /// Records every change of the text from now on, for `take_changes`.
    pub fn track_changes(&mut self) {
        self.changes.get_or_insert_with(Vec::new);
    }

    /// True after `track_changes`.
    pub fn tracks_changes(&self) -> bool {
        self.changes.is_some()
    }

    /// The changes since the last call, oldest first.
    pub fn take_changes(&mut self) -> Vec<TrackedEdit> {
        self.changes
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Keeps `inserted` in the place of `removed` bytes at `at` for `take_changes`. Call it before
    /// the text changes.
    fn track(&mut self, at: usize, removed: usize, inserted: &str) {
        let at_line_start = at == 0 || self.text[..at].ends_with(['\n', '\r']);
        if let Some(changes) = &mut self.changes {
            changes.push(TrackedEdit {
                change: TextChange::Replace {
                    at,
                    removed,
                    inserted: inserted.len(),
                },
                at_line_start,
                ends_line: inserted.ends_with(['\n', '\r']),
            });
        }
    }

    fn record(&mut self, change: TextChange) {
        // The change makes the next version.
        let version = self.version + 1;
        if self.log.len() == LOG_LEN
            && let Some((dropped, _)) = self.log.pop_front()
        {
            self.log_from = self.log_from.max(dropped);
        }
        self.log.push_back((version, change));
    }

    /// The changes since `version`, oldest first, if they are still known.
    pub fn changes_since(&self, version: u64) -> Option<Vec<TextChange>> {
        if version > self.version || version < self.log_from {
            return None;
        }
        Some(
            self.log
                .iter()
                .filter(|(v, _)| *v > version)
                .map(|(_, change)| *change)
                .collect(),
        )
    }

    /// A value of each line, as `value` gives it, from `old`, the values worked out at version
    /// `since`: after one change only the lines around it are read again, and the others keep
    /// their values. None if that is not possible, as after several changes.
    pub fn update_per_line<T: Copy>(
        &self,
        old: &[T],
        since: u64,
        value: impl Fn(&str) -> T,
    ) -> Option<Vec<T>> {
        let changes = self.changes_since(since)?;
        let (at, inserted) = match changes.as_slice() {
            [] => return (old.len() == self.lines.len()).then(|| old.to_vec()),
            [TextChange::Replace { at, inserted, .. }] => (*at, *inserted),
            _ => return None,
        };
        let (lines, old_lines) = (self.lines.len(), old.len());
        if lines == 0 || old_lines == 0 {
            return None;
        }
        // A line more on each side, as `update_lines` reads them.
        let first = self.line_of(at).saturating_sub(1);
        let last = (self.line_of(at + inserted) + 1).min(lines - 1);
        // The lines after `last` were the lines after `old_last` before the change.
        let old_last = (last + old_lines).checked_sub(lines)?;
        if old_last + 1 < first || old_last >= old_lines {
            return None;
        }
        let mut values = Vec::with_capacity(lines);
        values.extend_from_slice(&old[..first]);
        values.extend((first..=last).map(|line| value(self.line(line))));
        values.extend_from_slice(&old[old_last + 1..]);
        Some(values)
    }

    /// Finds the lines again after `removed` bytes at `at` became `inserted` bytes. Only the lines
    /// around the change are read: the others keep their place, moved by the change.
    fn update_lines(&mut self, at: usize, removed: usize, inserted: usize) {
        let old_len = self.text.len() + removed - inserted;
        if self.lines.len() < 3 {
            self.lines = line_ranges(&self.text);
            return;
        }
        // A line more on each side: a CR and an LF next to the change can join or split.
        let first = self.line_of(at).saturating_sub(1);
        let last = (self.line_of(at + removed) + 1).min(self.lines.len() - 1);
        let start = self.lines[first].start;
        let old_end = self.lines.get(last + 1).map_or(old_len, |r| r.start);
        let new_end = old_end + inserted - removed;
        let middle = line_ranges(&self.text[start..new_end])
            .into_iter()
            .map(|r| r.start + start..r.end + start);
        let shift = |r: &Range<usize>| r.start + inserted - removed..r.end + inserted - removed;
        let tail: Vec<Range<usize>> = self.lines[last + 1..].iter().map(shift).collect();
        self.lines.truncate(first);
        self.lines.extend(middle);
        self.lines.extend(tail);
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Byte ranges of the lines without line breaks.
    pub fn lines(&self) -> &[Range<usize>] {
        &self.lines
    }

    pub fn line(&self, index: usize) -> &str {
        &self.text[self.lines[index].clone()]
    }

    /// Changes on every edit, undo and redo.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn line_break(&self) -> &'static str {
        self.line_break
    }

    /// Sets the line break of a text that has none, as of a new file.
    pub fn set_line_break(&mut self, line_break: &'static str) {
        if main_line_break(&self.text).is_none() {
            self.line_break = line_break;
        }
    }

    /// Changes the text to `text` in one edit of the part that differs, and keeps the history.
    pub fn change_to(&mut self, text: &str) {
        let same = |a: &str, b: &str| {
            a.char_indices()
                .zip(b.chars())
                .find(|((_, x), y)| x != y)
                .map_or(a.len().min(b.len()), |((i, _), _)| i)
        };
        let start = same(&self.text, text);
        let (old, new) = (&self.text[start..], &text[start..]);
        let end: usize = old
            .chars()
            .rev()
            .zip(new.chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let range = start..self.text.len() - end;
        let inserted = &text[start..text.len() - end];
        if range.is_empty() && inserted.is_empty() {
            return;
        }
        if let Some(line_break) = main_line_break(text) {
            self.line_break = line_break;
        }
        let head = self.selection.head;
        let head = if head <= range.start {
            head
        } else if head >= range.end {
            head - range.len() + inserted.len()
        } else {
            range.start
        };
        self.track_blocks(text);
        self.replace_tracked(range, inserted, Selection::cursor(head), false);
        self.snap_selection();
        self.preferred_column = None;
    }

    /// Gives `track` the blocks of lines that differ from `new`, from the last to the first.
    fn track_blocks(&mut self, new: &str) {
        if self.changes.is_none() {
            return;
        }
        let options = anydiff_core::DiffOptions {
            ignore_line_endings: false,
            ..anydiff_core::DiffOptions::default()
        };
        let blocks = anydiff_core::diff::diff(&self.text, new, &options).hunks;
        let new_editor = Editor::new(new.to_string());
        for block in blocks.iter().rev() {
            // As many lines as before: each line is one of its own.
            let parts: Vec<(Range<u32>, Range<u32>)> = if block.left.len() == block.right.len() {
                let lines = block.left.clone().zip(block.right.clone());
                lines.map(|(l, r)| (l..l + 1, r..r + 1)).collect()
            } else {
                vec![(block.left.clone(), block.right.clone())]
            };
            for (old, new) in parts.into_iter().rev() {
                let span = self.line_span(old);
                self.track(span.start, span.len(), new_editor.lines_text(new));
            }
        }
    }

    /// Replaces the whole text and clears the history.
    pub fn set_text(&mut self, text: String) {
        if let Some(line_break) = main_line_break(&text) {
            self.line_break = line_break;
        }
        self.indent = None;
        self.text = text;
        self.lines = line_ranges(&self.text);
        let end = self.text.len();
        self.selection = Selection::cursor(self.selection.head.min(end));
        self.snap_selection();
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
        self.version += 1;
        self.record(TextChange::Reset);
        if let Some(changes) = &mut self.changes {
            changes.push(TrackedEdit {
                change: TextChange::Reset,
                at_line_start: true,
                ends_line: false,
            });
        }
        // The old text is gone: `changes_since` knows nothing before this version.
        self.log.clear();
        self.log_from = self.version;
    }

    /// The line that contains a byte. A byte in a line break belongs to the line before it.
    pub fn line_of(&self, pos: usize) -> usize {
        match self.lines.binary_search_by(|r| r.start.cmp(&pos)) {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => i - 1,
        }
    }

    /// Line and byte offset in the line text. An offset inside a line break is the end of the line.
    pub fn line_col(&self, pos: usize) -> (usize, usize) {
        if self.lines.is_empty() {
            return (0, 0);
        }
        let line = self.line_of(pos);
        let range = &self.lines[line];
        (line, pos.clamp(range.start, range.end) - range.start)
    }

    /// The byte of a line and a byte offset in it, clamped to the line text.
    pub fn pos(&self, line: usize, col: usize) -> usize {
        match self.lines.get(line) {
            Some(range) => range.start.saturating_add(col).min(range.end),
            None => self.text.len(),
        }
    }

    /// True for the end of a text that ends with a line break. It is on an empty line of its own,
    /// which is not one of `lines`.
    pub fn after_last_line(&self, pos: usize) -> bool {
        pos == self.text.len() && self.text.ends_with(['\n', '\r'])
    }

    /// The line of the cursor and its column with tabs expanded, both counted from 0.
    pub fn cursor_place(&self) -> (usize, usize) {
        self.place(self.selection.head)
    }

    fn place(&self, pos: usize) -> (usize, usize) {
        if self.after_last_line(pos) {
            return (self.lines.len(), 0);
        }
        let (line, col) = self.line_col(pos);
        (line, self.visual_column(line, col))
    }

    /// Column of a byte in a line, with tabs expanded.
    pub fn visual_column(&self, line: usize, col: usize) -> usize {
        let Some(range) = self.lines.get(line) else {
            return 0;
        };
        crate::text::expanded_index(&self.text[range.clone()], col)
    }

    /// The byte offset in a line nearest to a visual column.
    pub fn col_at_visual(&self, line: usize, target: usize) -> usize {
        let Some(range) = self.lines.get(line) else {
            return 0;
        };
        crate::text::byte_at_expanded(&self.text[range.clone()], target)
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection.range()]
    }

    /// The text of whole lines, with their line breaks.
    pub fn lines_text(&self, lines: Range<u32>) -> &str {
        &self.text[self.line_span(lines)]
    }

    /// Byte range of whole lines, with their line breaks.
    fn line_span(&self, lines: Range<u32>) -> Range<usize> {
        let start = |line: u32| {
            self.lines
                .get(line as usize)
                .map_or(self.text.len(), |r| r.start)
        };
        start(lines.start)..start(lines.end)
    }

    fn replace(&mut self, range: Range<usize>, inserted: &str, after: Selection, typing: bool) {
        self.track(range.start, range.len(), inserted);
        self.replace_tracked(range, inserted, after, typing);
    }

    /// Replaces a text by parts that were given to `track`, in one step of the undo history.
    fn replace_tracked(
        &mut self,
        range: Range<usize>,
        inserted: &str,
        after: Selection,
        typing: bool,
    ) {
        let edit = Edit {
            at: range.start,
            removed: self.text[range.clone()].to_string(),
            inserted: inserted.to_string(),
            before: self.selection,
            after,
            order: EDITS.fetch_add(1, Ordering::Relaxed),
        };
        self.record(TextChange::Replace {
            at: range.start,
            removed: range.len(),
            inserted: inserted.len(),
        });
        let (at, removed) = (range.start, range.len());
        self.text.replace_range(range, inserted);
        self.update_lines(at, removed, inserted.len());
        self.selection = after;
        self.redo.clear();
        self.version += 1;
        match self.undo.last_mut().and_then(|step| step.last_mut()) {
            Some(last)
                if typing
                    && self.typing
                    && self.group.is_none()
                    && last.removed.is_empty()
                    && edit.removed.is_empty()
                    && last.at + last.inserted.len() == edit.at =>
            {
                last.inserted.push_str(&edit.inserted);
                last.after = edit.after;
                last.order = edit.order;
            }
            _ => self.undo.push(vec![edit]),
        }
        self.typing = typing;
    }

    /// Replaces the selection with text, as when typing or pasting.
    pub fn insert(&mut self, text: &str) {
        let range = self.selection.range();
        let end = range.start + text.len();
        let typing = !text.contains(['\n', '\r']) && text.chars().count() == 1;
        self.replace(range, text, Selection::cursor(end), typing);
        self.preferred_column = None;
    }

    /// Inserts the line break of the text, and the indentation of the line before the cursor.
    /// A line of spaces alone is left empty, so that no spaces stay at the end of a line.
    pub fn newline(&mut self) {
        let line_break = self.line_break;
        let mut range = self.selection.range();
        let mut indent = String::new();
        if !self.after_last_line(range.start) && !self.lines.is_empty() {
            let (line, col) = self.line_col(range.start);
            let line = self.lines[line].clone();
            let before = &self.text[line.start..line.start + col];
            let width = before.len() - before.trim_start_matches([' ', '\t']).len();
            indent.push_str(&before[..width]);
            if width == col && range.end == line.end {
                range.start = line.start;
            }
        }
        let text = format!("{line_break}{indent}");
        let end = range.start + text.len();
        self.replace(range, &text, Selection::cursor(end), false);
        self.preferred_column = None;
    }

    /// What Tab inserts. Without indented lines, spaces of the width of a tab.
    fn indent(&mut self) -> Indent {
        if self.indent.is_none() {
            self.indent = self.find_indent();
        }
        self.indent
            .unwrap_or_else(|| Indent::Spaces(crate::text::tab_width()))
    }

    /// The indentation that most lines of the text have, if any has one.
    fn find_indent(&self) -> Option<Indent> {
        let (mut tabs, mut spaces) = (0, 0);
        // How many times a line has 2 to 8 spaces more than the line before.
        let mut steps = [0; 9];
        let mut previous = 0;
        for range in self.lines.iter().take(INDENT_LINES) {
            let line = &self.text[range.clone()];
            if line.trim().is_empty() {
                continue;
            }
            let count = line.len() - line.trim_start_matches(' ').len();
            tabs += usize::from(line.starts_with('\t'));
            spaces += usize::from(count >= 2);
            if let Some(step @ 2..=8) = count.checked_sub(previous) {
                steps[step] += 1;
            }
            previous = count;
        }
        if tabs > spaces {
            return Some(Indent::Tab);
        }
        let most = steps.iter().copied().max().unwrap_or(0);
        let step = steps.iter().position(|&n| n == most && n > 0);
        step.map(Indent::Spaces)
    }

    /// Indents at the cursor, or the selected lines if the selection has a line break.
    pub fn tab(&mut self) {
        let indent = self.indent();
        if self.selected_text().contains(['\n', '\r']) {
            let step = match indent {
                Indent::Tab => "\t".to_string(),
                Indent::Spaces(width) => " ".repeat(width),
            };
            self.shift_lines(|line| match line.is_empty() {
                true => (0, ""),
                false => (0, &step),
            });
            return;
        }
        let text = match indent {
            Indent::Tab => "\t".to_string(),
            Indent::Spaces(width) => {
                let (_, column) = self.place(self.selection.range().start);
                " ".repeat(width - column % width)
            }
        };
        self.insert(&text);
    }

    /// Takes one step of indentation from the line of the cursor or from the selected lines.
    pub fn unindent(&mut self) {
        let width = match self.indent() {
            Indent::Tab => crate::text::tab_width(),
            Indent::Spaces(width) => width,
        };
        if self.selection.is_empty() && self.after_last_line(self.selection.head) {
            return;
        }
        self.shift_lines(|line| {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            let removed = match spaces {
                0 => usize::from(line.starts_with('\t')),
                n => (n - 1) % width + 1,
            };
            (removed, "")
        });
    }

    /// Changes the start of each selected line in one step of the undo history. For the text of
    /// a line, `change` gives the bytes to remove and the text to insert.
    fn shift_lines<'a>(&mut self, change: impl Fn(&str) -> (usize, &'a str)) {
        if self.lines.is_empty() {
            return;
        }
        let range = self.selection.range();
        let first = self.line_of(range.start);
        let mut last = self.line_of(range.end);
        // A selection that ends at the start of a line does not take that line.
        if last > first && self.lines[last].start == range.end {
            last -= 1;
        }
        let span = self.lines[first].start..self.lines[last].end;
        let mut text = String::with_capacity(span.len());
        let mut changes = Vec::with_capacity(last - first + 1);
        for line in first..=last {
            let range = self.lines[line].clone();
            let (removed, inserted) = change(&self.text[range.clone()]);
            changes.push((range.start, removed, inserted));
            text.push_str(inserted);
            let end = if line < last {
                self.lines[line + 1].start
            } else {
                range.end
            };
            text.push_str(&self.text[range.start + removed..end]);
        }
        if text == self.text[span.clone()] {
            return;
        }
        let moved = |pos: usize| {
            changes
                .iter()
                .filter(|(at, ..)| pos > *at)
                .fold(pos, |new, (at, removed, inserted)| {
                    new - (*removed).min(pos - at) + inserted.len()
                })
        };
        let after = Selection {
            anchor: moved(self.selection.anchor),
            head: moved(self.selection.head),
        };
        // From the last line to the first, so that each place is that of the text before.
        for &(at, removed, inserted) in changes.iter().rev() {
            if removed > 0 || !inserted.is_empty() {
                self.track(at, removed, inserted);
            }
        }
        self.replace_tracked(span, &text, after, false);
        self.preferred_column = None;
    }

    /// Deletes the selection, or the character or word before the cursor.
    pub fn backspace(&mut self, word: bool) {
        if self.selection.is_empty() {
            let from = if word {
                self.word_left(self.selection.head)
            } else {
                self.prev_boundary(self.selection.head)
            };
            self.selection.anchor = from;
        }
        self.delete_selection();
    }

    /// Deletes the selection, or the character or word after the cursor.
    pub fn delete(&mut self, word: bool) {
        if self.selection.is_empty() {
            let to = if word {
                self.word_right(self.selection.head)
            } else {
                self.next_boundary(self.selection.head)
            };
            self.selection.anchor = to;
        }
        self.delete_selection();
    }

    fn delete_selection(&mut self) {
        let range = self.selection.range();
        if !range.is_empty() {
            self.replace(range.clone(), "", Selection::cursor(range.start), false);
        }
        self.preferred_column = None;
    }

    /// Replaces ranges of the text, in their order, in one step of the undo history. The last
    /// text inserted is selected.
    pub fn replace_ranges(&mut self, parts: &[(Range<usize>, String)]) {
        let (Some((first, _)), Some((last, last_text))) = (parts.first(), parts.last()) else {
            return;
        };
        let span = first.start..last.end;
        let mut text = String::with_capacity(span.len());
        let mut from = span.start;
        for (range, new) in parts {
            text.push_str(&self.text[from..range.start]);
            text.push_str(new);
            from = range.end;
        }
        let end = span.start + text.len();
        let after = Selection {
            anchor: end - last_text.len(),
            head: end,
        };
        // From the last one to the first, so that each place is that of the text before.
        for (range, new) in parts.iter().rev() {
            self.track(range.start, range.len(), new);
        }
        self.replace_tracked(span, &text, after, false);
        self.preferred_column = None;
    }

    /// Replaces whole lines, with their line breaks, by `text`, and puts the cursor at the start.
    pub fn replace_lines(&mut self, lines: Range<u32>, text: &str) {
        let span = self.line_span(lines);
        let start = span.start;
        self.replace(span, text, Selection::cursor(start), false);
        self.preferred_column = None;
    }

    /// When the edit was made that undo takes back. Edits of every text count up together.
    pub fn undo_order(&self) -> Option<u64> {
        self.undo
            .last()
            .and_then(|step| step.last())
            .map(|edit| edit.order)
    }

    /// When the edit was made that redo brings back.
    pub fn redo_order(&self) -> Option<u64> {
        self.redo
            .last()
            .and_then(|step| step.last())
            .map(|edit| edit.order)
    }

    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else {
            return false;
        };
        for edit in step.iter().rev() {
            let range = edit.at..edit.at + edit.inserted.len();
            self.track(edit.at, edit.inserted.len(), &edit.removed);
            self.record(TextChange::Replace {
                at: edit.at,
                removed: edit.inserted.len(),
                inserted: edit.removed.len(),
            });
            self.text.replace_range(range, &edit.removed);
            self.update_lines(edit.at, edit.inserted.len(), edit.removed.len());
        }
        self.selection = step[0].before;
        self.redo.push(step);
        self.typing = false;
        self.moves += 1;
        self.version += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        for edit in &step {
            let range = edit.at..edit.at + edit.removed.len();
            self.track(edit.at, edit.removed.len(), &edit.inserted);
            self.record(TextChange::Replace {
                at: edit.at,
                removed: edit.removed.len(),
                inserted: edit.inserted.len(),
            });
            self.text.replace_range(range, &edit.inserted);
            self.update_lines(edit.at, edit.removed.len(), edit.inserted.len());
        }
        self.selection = step[step.len() - 1].after;
        self.undo.push(step);
        self.typing = false;
        self.moves += 1;
        self.version += 1;
        true
    }

    /// Adds a step to the undo history that changes no text, for a choice that goes with it.
    pub fn mark_step(&mut self) {
        let edit = Edit {
            at: self.selection.head,
            removed: String::new(),
            inserted: String::new(),
            before: self.selection,
            after: self.selection,
            order: EDITS.fetch_add(1, Ordering::Relaxed),
        };
        self.redo.clear();
        self.undo.push(vec![edit]);
        self.typing = false;
        self.version += 1;
    }

    /// Starts a group: the edits until `end_group` are undone and redone as one step.
    pub fn begin_group(&mut self) {
        self.group = Some(self.undo.len());
        self.typing = false;
    }

    /// Ends the group that `begin_group` started.
    pub fn end_group(&mut self) {
        let Some(start) = self.group.take() else {
            return;
        };
        if self.undo.len() > start + 1 {
            let edits: Vec<Edit> = self.undo.drain(start..).flatten().collect();
            self.undo.push(edits);
        }
    }

    /// Number of steps that undo can take back.
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }

    /// How many times undo and redo changed the text, to tell them from new edits.
    pub fn undo_moves(&self) -> u64 {
        self.moves
    }

    pub fn select_all(&mut self) {
        self.selection = Selection {
            anchor: 0,
            head: self.text.len(),
        };
        self.typing = false;
    }

    /// Selects the word, whitespace run or character at a byte.
    pub fn select_word_at(&mut self, pos: usize) {
        let pos = self.snap(pos);
        let Some(c) = self.text[pos..].chars().next() else {
            self.selection = Selection::cursor(pos);
            return;
        };
        let kind = class(c);
        let start = self.text[..pos]
            .char_indices()
            .rev()
            .take_while(|(_, c)| class(*c) == kind)
            .last()
            .map_or(pos, |(i, _)| i);
        let end = self.text[pos..]
            .char_indices()
            .find(|(_, c)| class(*c) != kind)
            .map_or(self.text.len(), |(i, _)| pos + i);
        self.selection = Selection {
            anchor: start,
            head: end,
        };
        self.typing = false;
    }

    /// Selects a whole line with its line break.
    pub fn select_line(&mut self, line: usize) {
        let span = self.line_span(line as u32..line as u32 + 1);
        self.selection = Selection {
            anchor: span.start,
            head: span.end,
        };
        self.typing = false;
    }

    /// Moves the cursor. With `select`, the anchor stays and the selection grows.
    pub fn move_cursor(&mut self, motion: Motion, select: bool) {
        let head = self.selection.head;
        let collapse = !select && !self.selection.is_empty();
        let new_head = match motion {
            Motion::Left if collapse => self.selection.range().start,
            Motion::Right if collapse => self.selection.range().end,
            Motion::Left => self.prev_boundary(head),
            Motion::Right => self.next_boundary(head),
            Motion::WordLeft => self.word_left(head),
            Motion::WordRight => self.word_right(head),
            Motion::Up => self.vertical(-1),
            Motion::Down => self.vertical(1),
            Motion::PageUp(lines) => self.vertical(-(lines as isize)),
            Motion::PageDown(lines) => self.vertical(lines as isize),
            Motion::LineStart | Motion::LineEnd
                if self.lines.is_empty() || self.after_last_line(head) =>
            {
                head
            }
            Motion::LineStart => {
                let (line, col) = self.line_col(head);
                let text = self.line(line.min(self.lines.len().saturating_sub(1)));
                let indent = text.len() - text.trim_start().len();
                let target = if col == indent { 0 } else { indent };
                self.pos(line, target)
            }
            Motion::LineEnd => {
                let (line, _) = self.line_col(head);
                self.pos(line, usize::MAX)
            }
            Motion::DocStart => 0,
            Motion::DocEnd => self.text.len(),
        };
        if !matches!(
            motion,
            Motion::Up | Motion::Down | Motion::PageUp(_) | Motion::PageDown(_)
        ) {
            self.preferred_column = None;
        }
        self.selection.head = new_head;
        if !select {
            self.selection.anchor = new_head;
        }
        self.typing = false;
    }

    /// Moves the cursor by rows of the screen, for lines that wrap at `cols` columns: down if
    /// `rows` is positive. The column in the row stays, as Up and Down keep it in a line.
    pub fn move_rows(&mut self, rows: isize, cols: usize, select: bool) {
        let rows_of = |editor: &Editor, line: usize| -> isize {
            crate::text::wrapped_rows(editor.line(line), Some(cols)) as isize
        };
        let wrap = Some(cols);
        let (line, col) = self.line_col(self.selection.head);
        let new_head = if self.lines.is_empty() {
            0
        } else {
            // The line, the row in it and the column in the row
            let (line, mut row, column) = if self.after_last_line(self.selection.head) {
                (self.lines.len(), 0, 0)
            } else {
                let visual = self.visual_column(line, col);
                let text = self.line(line);
                // The end of the last row is in that row.
                let row =
                    (crate::text::row_of(text, visual, wrap) as isize).min(rows_of(self, line) - 1);
                let start = crate::text::row_start(text, row as usize, wrap);
                (line, row, visual - start)
            };
            let column = self.preferred_column.unwrap_or(column);
            self.preferred_column = Some(column);
            let (mut line, last) = (line as isize, self.lines.len() as isize - 1);
            row += rows;
            while row < 0 && line > 0 {
                line -= 1;
                row += rows_of(self, line as usize);
            }
            while line <= last && row >= rows_of(self, line as usize) {
                row -= rows_of(self, line as usize);
                line += 1;
            }
            if row < 0 {
                0
            } else if line > last {
                self.text.len()
            } else {
                let line = line as usize;
                let text = self.line(line);
                let row = row as usize;
                let start = crate::text::row_start(text, row, wrap);
                // The end of the row, which is the start of the next one
                let end = crate::text::row_start(text, row + 1, wrap)
                    .min(crate::text::expanded_index(text, text.len()));
                let mut col = self.col_at_visual(line, (start + column).min(end));
                // The place after the last character of a row is the start of the next row, so
                // the cursor goes before that character. The last row has a place at its end.
                let last_row = rows_of(self, line) as usize - 1;
                let row_of_col =
                    crate::text::row_of(text, crate::text::expanded_index(text, col), wrap);
                if row_of_col < row {
                    // A tab that starts in the row before: the cursor goes after it.
                    col += text[col..].chars().next().map_or(0, char::len_utf8);
                } else if row < last_row && row_of_col > row {
                    col = crate::text::cells(text)
                        .nth(end.saturating_sub(1))
                        .map_or(col, |cell| cell.byte);
                }
                self.pos(line, col)
            }
        };
        self.selection.head = new_head;
        if !select {
            self.selection.anchor = new_head;
        }
        self.typing = false;
    }

    /// Places the cursor at a byte, or extends the selection to it.
    pub fn click(&mut self, pos: usize, select: bool) {
        let pos = self.snap(pos);
        self.selection.head = pos;
        if !select {
            self.selection.anchor = pos;
        }
        self.preferred_column = None;
        self.typing = false;
    }

    fn vertical(&mut self, lines: isize) -> usize {
        let (line, column) = self.place(self.selection.head);
        let column = self.preferred_column.unwrap_or(column);
        self.preferred_column = Some(column);
        let last = self.lines.len().saturating_sub(1) as isize;
        let target = line as isize + lines;
        if target < 0 {
            return 0;
        }
        if target > last {
            return self.text.len();
        }
        let target = target as usize;
        self.pos(target, self.col_at_visual(target, column))
    }

    fn snap(&self, pos: usize) -> usize {
        let mut pos = pos.min(self.text.len());
        while !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        // A position between \r and \n moves before the \r.
        if pos > 0
            && self.text.as_bytes()[pos - 1] == b'\r'
            && self.text.as_bytes().get(pos) == Some(&b'\n')
        {
            pos -= 1;
        }
        pos
    }

    fn snap_selection(&mut self) {
        self.selection.anchor = self.snap(self.selection.anchor);
        self.selection.head = self.snap(self.selection.head);
    }

    fn prev_boundary(&self, pos: usize) -> usize {
        if self.text[..pos].ends_with("\r\n") {
            return pos - 2;
        }
        self.text[..pos]
            .chars()
            .next_back()
            .map_or(0, |c| pos - c.len_utf8())
    }

    fn next_boundary(&self, pos: usize) -> usize {
        if self.text[pos..].starts_with("\r\n") {
            return pos + 2;
        }
        self.text[pos..]
            .chars()
            .next()
            .map_or(pos, |c| pos + c.len_utf8())
    }

    fn word_left(&self, pos: usize) -> usize {
        let mut chars = self.text[..pos].char_indices().rev().peekable();
        let Some(&(_, first)) = chars.peek() else {
            return 0;
        };
        if class(first) == CharClass::LineBreak {
            return self.prev_boundary(pos);
        }
        while chars
            .peek()
            .is_some_and(|(_, c)| class(*c) == CharClass::Space)
        {
            chars.next();
        }
        let Some(&(_, c)) = chars.peek() else {
            return 0;
        };
        let kind = class(c);
        if kind == CharClass::LineBreak {
            return chars.peek().map_or(0, |(i, c)| i + c.len_utf8());
        }
        let mut start = pos;
        while let Some(&(i, c)) = chars.peek() {
            if class(c) != kind {
                break;
            }
            start = i;
            chars.next();
        }
        start
    }

    fn word_right(&self, pos: usize) -> usize {
        let rest = &self.text[pos..];
        let mut chars = rest.char_indices().peekable();
        let Some(&(_, first)) = chars.peek() else {
            return pos;
        };
        if class(first) == CharClass::LineBreak {
            return self.next_boundary(pos);
        }
        let kind = class(first);
        while chars.peek().is_some_and(|(_, c)| class(*c) == kind) {
            chars.next();
        }
        while chars
            .peek()
            .is_some_and(|(_, c)| class(*c) == CharClass::Space)
        {
            chars.next();
        }
        chars.peek().map_or(self.text.len(), |(i, _)| pos + i)
    }
}

/// The most common line break of a text.
fn main_line_break(text: &str) -> Option<&'static str> {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let cr = text.matches('\r').count() - crlf;
    if crlf + lf + cr == 0 {
        None
    } else if crlf > lf && crlf >= cr {
        Some("\r\n")
    } else if cr > lf && cr > crlf {
        Some("\r")
    } else {
        Some("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str, cursor: usize) -> Editor {
        let mut e = Editor::new(text.to_string());
        e.selection = Selection::cursor(cursor);
        e
    }

    #[test]
    fn lines_follow_every_kind_of_change() {
        // Changes at the start, middle and end, that add and remove line breaks of every kind,
        // and join or split a CR and an LF.
        let mut e = Editor::new("one\r\ntwo\nthree\rfour\n\nsix\r\n".to_string());
        let edits: [(usize, usize, &str); 12] = [
            (0, 0, "zero\n"),
            (3, 2, ""),
            (8, 1, "\r"),
            (9, 0, "\n"),
            (12, 3, "a\nb\r\nc"),
            (0, 4, ""),
            (5, 0, "\r"),
            (6, 0, "\n"),
            (4, 6, "x"),
            (2, 0, "\n\n\n"),
            (0, 0, "\r"),
            (1, 0, "\n"),
        ];
        for (at, removed, inserted) in edits {
            let at = at.min(e.text().len());
            let end = (at + removed).min(e.text().len());
            e.selection = Selection {
                anchor: at,
                head: end,
            };
            e.insert(inserted);
            assert_eq!(e.lines(), line_ranges(e.text()), "{:?}", e.text());
        }
        while e.undo() {
            assert_eq!(e.lines(), line_ranges(e.text()), "{:?}", e.text());
        }
        while e.redo() {
            assert_eq!(e.lines(), line_ranges(e.text()), "{:?}", e.text());
        }
    }

    #[test]
    fn lines_follow_many_random_changes() {
        // A fixed sequence of pseudo-random changes, made of letters and line breaks.
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let pieces = ["a", "\n", "\r", "\r\n", "bc", "\n\n", "", "x\ry"];
        let mut e = Editor::new("start\r\nmiddle\nend".to_string());
        for _ in 0..2000 {
            let len = e.text().len();
            let at = next(len + 1);
            let end = (at + next(4)).min(len);
            if !e.text().is_char_boundary(at) || !e.text().is_char_boundary(end) {
                continue;
            }
            e.selection = Selection {
                anchor: at,
                head: end,
            };
            e.insert(pieces[next(pieces.len())]);
            assert_eq!(e.lines(), line_ranges(e.text()), "{:?}", e.text());
        }
    }

    #[test]
    fn values_per_line_follow_changes() {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let pieces = ["a", "\n", "\r\n", "\r", "0123456789", "", "x\ny"];
        let mut e = Editor::new("short\nlonger line\n\nend".to_string());
        let lengths =
            |e: &Editor| -> Vec<usize> { (0..e.lines().len()).map(|l| e.line(l).len()).collect() };
        let mut values = lengths(&e);
        let (mut edits, mut updated) = (0, 0);
        for _ in 0..2000 {
            let version = e.version();
            let len = e.text().len();
            let at = next(len + 1);
            let end = (at + next(5)).min(len);
            if !e.text().is_char_boundary(at) || !e.text().is_char_boundary(end) {
                continue;
            }
            e.selection = Selection {
                anchor: at,
                head: end,
            };
            e.insert(pieces[next(pieces.len())]);
            let full = lengths(&e);
            edits += 1;
            if let Some(values) = e.update_per_line(&values, version, str::len) {
                assert_eq!(values, full, "{:?}", e.text());
                updated += 1;
            }
            values = full;
        }
        // Nearly every change updates the values instead of reading every line again.
        assert!(updated * 10 >= edits * 9, "{updated} of {edits}");
    }

    #[test]
    fn up_and_down_by_rows_of_wrapped_lines() {
        // At 4 columns: "abcdefghij" takes 3 rows, "xy" one, "klmnop" two.
        let mut e = Editor::new("abcdefghij\nxy\nklmnop".to_string());
        e.click(1, false);
        e.move_rows(1, 4, false);
        assert_eq!(e.line_col(e.selection.head), (0, 5));
        e.move_rows(1, 4, false);
        assert_eq!(e.line_col(e.selection.head), (0, 9));
        // The short line takes the column at its end, and the next line gets it back.
        e.move_rows(1, 4, false);
        assert_eq!(e.line_col(e.selection.head), (1, 1));
        e.move_rows(1, 4, false);
        assert_eq!(e.line_col(e.selection.head), (2, 1));
        e.move_rows(1, 4, true);
        assert_eq!(e.line_col(e.selection.head), (2, 5));
        assert_eq!(e.selected_text(), "lmno");
        e.move_rows(1, 4, false);
        assert_eq!(e.selection.head, e.text().len());
        e.move_rows(-3, 4, false);
        assert_eq!(e.line_col(e.selection.head), (0, 9));
        e.move_rows(-10, 4, false);
        assert_eq!(e.selection.head, 0);
    }

    #[test]
    fn up_goes_on_past_rows_that_are_full() {
        // At 10 columns: a line with a full row under rows that are full, and wide characters
        for above in ["x".repeat(25), "\u{6f22}".repeat(13), "a\t".repeat(9)] {
            let text = format!("{above}\n{}\n", "y".repeat(10));
            let mut e = editor(&text, text.len() - 1);
            let rows = crate::text::wrapped_rows(&above, Some(10)) as usize;
            let mut heads = Vec::new();
            for _ in 0..rows {
                e.move_rows(-1, 10, false);
                heads.push(e.selection.head);
            }
            assert!(heads.windows(2).all(|w| w[1] < w[0]), "{above:?} {heads:?}");
            let row = |e: &Editor| {
                let index = crate::text::expanded_index(e.line(0), e.selection.head);
                crate::text::row_of(e.line(0), index, Some(10))
            };
            assert_eq!(row(&e), 0);
            for expected in 1..rows {
                e.move_rows(1, 10, false);
                assert_eq!(row(&e), expected, "{above:?}");
            }
        }
    }

    #[test]
    fn changes_since_a_version() {
        let mut e = Editor::new("a\nb\n".to_string());
        let start = e.version();
        e.insert("x");
        e.insert("y");
        assert_eq!(e.changes_since(start).map(|c| c.len()), Some(2));
        assert_eq!(e.changes_since(e.version()), Some(Vec::new()));
        e.set_text("new".to_string());
        assert_eq!(e.changes_since(start), None);
        let start = e.version();
        for _ in 0..LOG_LEN + 5 {
            e.insert("z");
        }
        assert_eq!(e.changes_since(start), None);
        assert_eq!(e.changes_since(e.version() - 3).map(|c| c.len()), Some(3));
    }

    #[test]
    fn typing_and_undo() {
        let mut e = editor("ab\n", 1);
        for c in ["x", "y", "z"] {
            e.insert(c);
        }
        assert_eq!(e.text(), "axyzb\n");
        assert_eq!(e.selection, Selection::cursor(4));
        assert!(e.undo());
        assert_eq!(e.text(), "ab\n");
        assert_eq!(e.selection, Selection::cursor(1));
        assert!(e.redo());
        assert_eq!(e.text(), "axyzb\n");
        assert!(!e.redo());
    }

    #[test]
    fn moving_ends_a_typing_run() {
        let mut e = editor("ab", 0);
        e.insert("x");
        e.move_cursor(Motion::Right, false);
        e.insert("y");
        assert_eq!(e.text(), "xayb");
        e.undo();
        assert_eq!(e.text(), "xab");
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut e = editor("hello world", 0);
        e.selection = Selection {
            anchor: 6,
            head: 11,
        };
        e.insert("there");
        assert_eq!(e.text(), "hello there");
        e.undo();
        assert_eq!(e.text(), "hello world");
        assert_eq!(e.selected_text(), "world");
    }

    #[test]
    fn backspace_and_delete() {
        let mut e = editor("one two\r\nthree", 9);
        e.backspace(false);
        assert_eq!(e.text(), "one twothree");
        e.backspace(true);
        assert_eq!(e.text(), "one three");
        e.delete(true);
        assert_eq!(e.text(), "one ");
        e.move_cursor(Motion::DocStart, false);
        e.delete(false);
        assert_eq!(e.text(), "ne ");
    }

    #[test]
    fn newline_uses_the_line_break_of_the_text() {
        let mut e = editor("a\r\nb\r\n", 1);
        e.newline();
        assert_eq!(e.text(), "a\r\n\r\nb\r\n");
        let mut lf = editor("a\nb", 1);
        lf.newline();
        assert_eq!(lf.text(), "a\n\nb");
    }

    #[test]
    fn up_and_down_keep_the_column() {
        let mut e = editor("abcdef\nab\nabcdef\n", 5);
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.line_col(e.selection.head), (1, 2));
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.line_col(e.selection.head), (2, 5));
        e.move_cursor(Motion::Up, true);
        assert_eq!(e.selected_text(), "\nabcde");
    }

    #[test]
    fn up_and_down_count_tabs_as_columns() {
        let mut e = editor("\tx\n12345\n", 1);
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.line_col(e.selection.head), (1, 4));
    }

    #[test]
    fn word_motion() {
        let mut e = editor("let value = 42; // done", 0);
        let mut stops = Vec::new();
        for _ in 0..6 {
            e.move_cursor(Motion::WordRight, false);
            stops.push(e.selection.head);
        }
        assert_eq!(stops, [4, 10, 12, 14, 16, 19]);
        e.move_cursor(Motion::WordLeft, false);
        assert_eq!(e.selection.head, 16);
    }

    #[test]
    fn a_new_line_keeps_the_indentation() {
        let after = |text: &str, pos: usize| {
            let mut editor = Editor::new(text.to_string());
            editor.click(pos, false);
            editor.newline();
            let head = editor.selection.head;
            let text = editor.text().to_string();
            assert!(editor.undo());
            (text, head)
        };
        assert_eq!(after("    a\nb\n", 5), ("    a\n    \nb\n".into(), 10));
        assert_eq!(after("\t a b", 4), ("\t a \n\t b".into(), 7));
        assert_eq!(after("  a\r\n", 3), ("  a\r\n  \r\n".into(), 7));
        // In the indentation the line keeps its place.
        assert_eq!(after("    a", 2), ("  \n    a".into(), 5));
        assert_eq!(after("    a", 0), ("\n    a".into(), 1));
        // A line of spaces alone is left empty.
        assert_eq!(after("  a\n  \nb", 6), ("  a\n\n  \nb".into(), 7));
        assert_eq!(after("  a\n", 4), ("  a\n\n".into(), 5));
        assert_eq!(after("", 0), ("\n".into(), 1));
    }

    #[test]
    fn line_start_toggles_between_indent_and_column_zero() {
        let mut e = editor("    code\n", 6);
        e.move_cursor(Motion::LineStart, false);
        assert_eq!(e.selection.head, 4);
        e.move_cursor(Motion::LineStart, false);
        assert_eq!(e.selection.head, 0);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.selection.head, 8);
    }

    #[test]
    fn crlf_is_one_step() {
        let mut e = editor("a\r\nb", 1);
        e.move_cursor(Motion::Right, false);
        assert_eq!(e.selection.head, 3);
        e.move_cursor(Motion::Left, false);
        assert_eq!(e.selection.head, 1);
        e.click(2, false);
        assert_eq!(e.selection.head, 1);
    }

    #[test]
    fn replace_lines_for_block_transfer() {
        let mut e = editor("1\n2\n3\n4\n", 0);
        e.replace_lines(1..3, "two\nthree\nmore\n");
        assert_eq!(e.text(), "1\ntwo\nthree\nmore\n4\n");
        assert_eq!(e.lines_text(1..4), "two\nthree\nmore\n");
        e.replace_lines(4..4, "inserted\n");
        assert_eq!(e.text(), "1\ntwo\nthree\nmore\ninserted\n4\n");
        e.undo();
        e.undo();
        assert_eq!(e.text(), "1\n2\n3\n4\n");
        e.replace_lines(4..4, "end\n");
        assert_eq!(e.text(), "1\n2\n3\n4\nend\n");
    }

    #[test]
    fn select_word_and_line() {
        let mut e = editor("foo bar_baz(1)\nnext\n", 0);
        e.select_word_at(6);
        assert_eq!(e.selected_text(), "bar_baz");
        e.select_line(0);
        assert_eq!(e.selected_text(), "foo bar_baz(1)\n");
        e.select_all();
        assert_eq!(e.selected_text().len(), e.text().len());
    }

    #[test]
    fn multibyte_characters() {
        let mut e = editor("caffè!", 6);
        e.move_cursor(Motion::Left, false);
        assert_eq!(e.selection.head, 4);
        e.backspace(false);
        assert_eq!(e.text(), "cafè!");
        assert_eq!(e.selection.head, 3);
        // Byte 4 is inside è.
        e.click(4, false);
        assert_eq!(e.selection.head, 3);
    }

    #[test]
    fn visual_columns() {
        let e = editor("a\tb\n", 0);
        assert_eq!(e.visual_column(0, 2), 4);
        assert_eq!(e.col_at_visual(0, 4), 2);
        assert_eq!(e.col_at_visual(0, 3), 2);
        assert_eq!(e.col_at_visual(0, 1), 1);
        assert_eq!(e.col_at_visual(0, 99), 3);
    }

    #[test]
    fn tracked_changes() {
        let mut e = editor("abc", 1);
        e.insert("x");
        assert!(e.take_changes().is_empty());
        e.track_changes();
        e.insert("y");
        e.undo();
        e.redo();
        e.set_text("new".to_string());
        let changes: Vec<TextChange> = e.take_changes().iter().map(|edit| edit.change).collect();
        assert_eq!(
            changes,
            [
                TextChange::Replace {
                    at: 2,
                    removed: 0,
                    inserted: 1
                },
                // Typed characters are one undo step: "xy" at 1.
                TextChange::Replace {
                    at: 1,
                    removed: 2,
                    inserted: 0
                },
                TextChange::Replace {
                    at: 1,
                    removed: 0,
                    inserted: 2
                },
                TextChange::Reset,
            ]
        );
        assert!(e.take_changes().is_empty());
    }

    #[test]
    fn home_and_end_stay_on_the_line() {
        let mut e = editor("ab\ncd\n\nef\n", 4);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.selection.head, 5);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.selection.head, 5);
        // The empty line
        e.selection = Selection::cursor(6);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.selection.head, 6);
        // The end of the text is on an empty line after the last line break.
        e.move_cursor(Motion::DocEnd, false);
        for motion in [Motion::LineEnd, Motion::LineStart] {
            e.move_cursor(motion, false);
            assert_eq!(e.selection.head, 10);
        }
        e.move_cursor(Motion::Up, false);
        assert_eq!(e.line_col(e.selection.head), (3, 0));
        e.move_cursor(Motion::Down, false);
        assert_eq!(e.selection.head, 10);
        e.move_rows(-1, 80, false);
        assert_eq!(e.line_col(e.selection.head), (3, 0));
        e.move_rows(1, 80, false);
        assert_eq!(e.selection.head, 10);
    }

    #[test]
    fn tab_inserts_the_indentation_of_the_text() {
        // Four columns without indented lines
        let mut e = editor("a\n", 1);
        e.tab();
        assert_eq!(e.text(), "a   \n");
        e.selection = Selection::cursor(5);
        e.tab();
        assert_eq!(e.text(), "a   \n    ");
        // Two columns
        let mut e = editor("a:\n  b:\n    c\n", 0);
        e.tab();
        assert_eq!(e.text(), "  a:\n  b:\n    c\n");
        // Tabs
        let mut e = editor("a\n\tb\n", 0);
        e.tab();
        assert_eq!(e.text(), "\ta\n\tb\n");
        assert_eq!(e.selection, Selection::cursor(1));
    }

    #[test]
    fn tab_indents_the_selected_lines() {
        let mut e = editor("a\r\n\r\n  b\r\nc\r\n", 0);
        // From inside "a" to the start of "c", which stays as it is
        e.selection = Selection {
            anchor: 1,
            head: 10,
        };
        e.tab();
        assert_eq!(e.text(), "  a\r\n\r\n    b\r\nc\r\n");
        assert_eq!(
            e.selection,
            Selection {
                anchor: 3,
                head: 14
            }
        );
        e.unindent();
        assert_eq!(e.text(), "a\r\n\r\n  b\r\nc\r\n");
        assert_eq!(e.selected_text(), "\r\n\r\n  b\r\n");
        e.undo();
        e.undo();
        assert_eq!(e.text(), "a\r\n\r\n  b\r\nc\r\n");
        assert_eq!(e.undo_depth(), 0);
    }

    #[test]
    fn unindent_takes_one_step_from_the_line() {
        let mut e = editor("a\n  b\n     c\n\td", 11);
        e.unindent();
        assert_eq!(e.text(), "a\n  b\n    c\n\td");
        assert_eq!(e.selection, Selection::cursor(10));
        e.unindent();
        assert_eq!(e.text(), "a\n  b\n  c\n\td");
        e.selection = Selection::cursor(e.text().len());
        e.unindent();
        assert_eq!(e.text(), "a\n  b\n  c\nd");
        let version = e.version();
        e.unindent();
        assert_eq!(e.version(), version);
    }

    #[test]
    fn change_to_replaces_only_what_differs() {
        for (old, new) in [
            ("a\nb\nc\n", "a\nB\nc\n"),
            ("aaa", "aa"),
            ("aa", "aaaa"),
            ("x\r\ny", "x\ny"),
            ("caff\u{e8}\n", "caff\u{e9}\n"),
            ("", "new\n"),
            ("old\n", ""),
            ("same", "same"),
        ] {
            let mut e = editor(old, old.len());
            e.change_to(new);
            assert_eq!(e.text(), new);
            assert_eq!(e.lines(), line_ranges(new));
            while e.undo() {}
            assert_eq!(e.text(), old);
        }
    }

    #[test]
    fn empty_text() {
        let mut e = editor("", 0);
        e.move_cursor(Motion::Down, false);
        e.backspace(false);
        e.move_cursor(Motion::LineStart, false);
        e.move_cursor(Motion::LineEnd, false);
        assert_eq!(e.selection, Selection::cursor(0));
        e.insert("x");
        assert_eq!(e.text(), "x");
        assert_eq!(e.line_col(1), (0, 1));
    }
    #[test]
    fn the_cursor_passes_a_tab_that_two_rows_have() {
        let text = format!("{}\t{}", "x".repeat(18), "y".repeat(60));
        let mut e = editor(&text, 0);
        let mut seen = vec![0];
        for _ in 0..4 {
            e.move_rows(1, 20, false);
            assert!(e.selection.head > *seen.last().unwrap(), "{seen:?}");
            seen.push(e.selection.head);
        }
    }

    #[test]
    fn a_text_from_disk_gives_its_line_breaks() {
        let mut e = editor("a\nb\n", 0);
        e.change_to("a\r\nb\r\nc\r\n");
        e.newline();
        assert_eq!(e.text(), "\r\na\r\nb\r\nc\r\n");
    }
}
