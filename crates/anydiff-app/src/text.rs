use std::ops::Range;

use anydiff_core::diff::{split_line_break, split_lines};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};

use std::cell::Cell;

thread_local! {
    /// Columns from one tab stop to the next, as the user chose it. The window draws on one
    /// thread; each test that draws a window has its own.
    static TAB_WIDTH: Cell<usize> = const { Cell::new(4) };
}

/// The widths of a tab that the user can choose.
pub const TAB_WIDTHS: [usize; 3] = [2, 4, 8];

/// Columns from one tab stop to the next.
pub fn tab_width() -> usize {
    TAB_WIDTH.get()
}

/// Sets the columns from one tab stop to the next, for every view of the window.
pub fn set_tab_width(width: usize) {
    TAB_WIDTH.set(width.clamp(1, 16));
}

/// Columns that a character takes on the screen: two for the wide characters of Chinese,
/// Japanese and Korean, and one for the others.
pub fn char_columns(c: char) -> usize {
    use unicode_width::UnicodeWidthChar;
    if c.width() == Some(2) { 2 } else { 1 }
}

/// A character of a line as `line_job` lays it out, after tabs became spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextCell {
    /// Byte offset of the character in the line. The spaces of a tab have the offset of the tab.
    pub byte: usize,
    /// The character drawn: a space for each column of a tab.
    pub shown: char,
    /// Index of the character in the tab-expanded line.
    pub index: usize,
    /// Columns on the screen before the character.
    pub column: usize,
    /// Columns that the character takes.
    pub width: usize,
}

/// The characters of a line as `line_job` lays them out. A tab is a space for each column up to
/// the next multiple of `tab_width()` columns.
pub fn cells(line: &str) -> Cells<'_> {
    Cells {
        chars: line.char_indices(),
        tab: None,
        index: 0,
        column: 0,
    }
}

/// The iterator of [`cells`].
pub struct Cells<'a> {
    chars: std::str::CharIndices<'a>,
    /// The byte of a tab and the spaces of it still to come.
    tab: Option<(usize, usize)>,
    index: usize,
    column: usize,
}

impl Iterator for Cells<'_> {
    type Item = TextCell;

    fn next(&mut self) -> Option<TextCell> {
        let (byte, shown) = match self.tab {
            Some((byte, left)) => {
                self.tab = (left > 1).then_some((byte, left - 1));
                (byte, ' ')
            }
            None => {
                let (byte, c) = self.chars.next()?;
                if c == '\t' {
                    let spaces = tab_width() - self.column % tab_width();
                    self.tab = (spaces > 1).then_some((byte, spaces - 1));
                    (byte, ' ')
                } else {
                    (byte, c)
                }
            }
        };
        let width = char_columns(shown);
        let cell = TextCell {
            byte,
            shown,
            index: self.index,
            column: self.column,
            width,
        };
        self.index += 1;
        self.column += width;
        Some(cell)
    }
}

/// Indexes of the tab-expanded line where the rows after the first one start, for a line
/// wrapped at `cols` columns. A row ends before a character that does not fit in it.
pub fn row_breaks(line: &str, cols: usize) -> impl Iterator<Item = usize> + '_ {
    let mut in_row = 0;
    cells(line).filter_map(move |cell| {
        let breaks = in_row > 0 && in_row + cell.width > cols;
        if breaks {
            in_row = 0;
        }
        in_row += cell.width;
        breaks.then_some(cell.index)
    })
}

/// Columns that a line takes on the screen, with tabs expanded.
pub fn line_columns(line: &str) -> usize {
    cells(line).map(|cell| cell.width).sum()
}

/// Draws a dot for each space and an arrow for each tab of a line, faint over the text.
/// `pos_of` gives the top left corner of the character at an index of the text laid out by
/// `line_job`. `cell` is the width of one column. A line wrapped at `wrap` columns ends a tab
/// at its row.
pub fn paint_whitespace(
    painter: &egui::Painter,
    line: &str,
    pos_of: impl Fn(usize) -> egui::Pos2,
    cell: f32,
    height: f32,
    wrap: Option<usize>,
    color: Color32,
) {
    let breaks: Vec<usize> = wrap.map_or_else(Vec::new, |cols| row_breaks(line, cols).collect());
    let (clip, top) = (painter.clip_rect(), pos_of(0).y);
    let mut cells = cells(line).peekable();
    for (byte, c) in line.char_indices() {
        let first = cells.next().expect("a cell for each character");
        // The spaces of a tab
        let mut count = 1;
        while cells.peek().is_some_and(|next| next.byte == byte) {
            cells.next();
            count += 1;
        }
        if c != ' ' && c != '\t' {
            continue;
        }
        let rows_before = breaks.partition_point(|&start| start <= first.index);
        let row_top = top + rows_before as f32 * height;
        if row_top > clip.bottom() {
            break;
        }
        if row_top + height < clip.top() {
            continue;
        }
        let in_row = breaks
            .get(rows_before)
            .map_or(count, |&start| count.min(start - first.index));
        let top_left = pos_of(first.index + rows_before);
        let middle = top_left.y + height / 2.0;
        let (left, right) = (top_left.x, top_left.x + in_row as f32 * cell);
        if c == ' ' {
            painter.circle_filled(egui::pos2((left + right) / 2.0, middle), 1.0, color);
        } else {
            let (start, end) = (left + 2.0, (right - 2.0).max(left + 4.0));
            let stroke = egui::Stroke::new(1.0, color);
            painter.line_segment([egui::pos2(start, middle), egui::pos2(end, middle)], stroke);
            let head = (height * 0.18).min(3.0);
            for dy in [-head, head] {
                painter.line_segment(
                    [egui::pos2(end - head, middle + dy), egui::pos2(end, middle)],
                    stroke,
                );
            }
        }
    }
}

/// Rows that a line takes when it is wrapped at `wrap` columns: one at least.
pub fn wrapped_rows(line: &str, wrap: Option<usize>) -> u32 {
    match wrap {
        None => 1,
        Some(cols) => 1 + row_breaks(line, cols).count() as u32,
    }
}

/// The row of a wrapped line that has the character at an index of the tab-expanded line.
/// The index of the end of a row is the start of the next one.
pub fn row_of(line: &str, index: usize, wrap: Option<usize>) -> usize {
    wrap.map_or(0, |cols| {
        row_breaks(line, cols)
            .take_while(|&start| start <= index)
            .count()
    })
}

/// The index of the tab-expanded line where a row of a wrapped line starts.
pub fn row_start(line: &str, row: usize, wrap: Option<usize>) -> usize {
    match (row, wrap) {
        (0, _) | (_, None) => 0,
        (row, Some(cols)) => row_breaks(line, cols).nth(row - 1).unwrap_or(usize::MAX),
    }
}

/// Index in the text laid out by `line_job` of an index of the tab-expanded line:
/// a wrapped line has a line break before each row after the first.
pub fn galley_index(line: &str, expanded: usize, wrap: Option<usize>) -> usize {
    expanded + row_of(line, expanded, wrap)
}

/// Index of the tab-expanded line of an index in the text laid out by `line_job`.
/// The line break at the end of a row counts as the start of the next row.
pub fn expanded_from_galley(line: &str, index: usize, wrap: Option<usize>) -> usize {
    let Some(cols) = wrap else {
        return index;
    };
    // The k-th row start, counted from 1, is at its index plus k in the laid out text.
    let breaks = row_breaks(line, cols)
        .enumerate()
        .take_while(|&(k, start)| index > start + k)
        .count();
    index - breaks
}

/// Byte ranges of the lines of a text, without line breaks.
/// Line indexes are the same as in `anydiff_core::diff`.
pub fn line_ranges(text: &str) -> Vec<Range<usize>> {
    let base = text.as_ptr() as usize;
    split_lines(text)
        .into_iter()
        .map(|line| {
            let start = line.as_ptr() as usize - base;
            let (body, _) = split_line_break(line);
            start..start + body.len()
        })
        .collect()
}

/// A colored byte range of a line.
pub type Styles = [(Range<u32>, Color32)];

/// Builds the text of one line with syntax colors.
/// `backgrounds` are the colors under the text outside and inside the changed `words`.
/// Each color of the text is readable on its background.
/// Tabs become spaces up to the next multiple of `tab_width()` columns. With `wrap`, a line
/// break goes before each `wrap` columns, so that the rows are those of `wrapped_rows`.
pub fn line_job(
    line: &str,
    syntax: &Styles,
    words: &[Range<u32>],
    backgrounds: [Color32; 2],
    default_color: Color32,
    font: &FontId,
    wrap: Option<usize>,
) -> LayoutJob {
    let len = line.len() as u32;
    let mut cuts: Vec<u32> = vec![0, len];
    for (range, _) in syntax {
        cuts.extend([range.start.min(len), range.end.min(len)]);
    }
    for range in words {
        cuts.extend([range.start.min(len), range.end.min(len)]);
    }
    cuts.retain(|&cut| line.is_char_boundary(cut as usize));
    cuts.sort_unstable();
    cuts.dedup();

    let mut job = LayoutJob::default();
    let mut cells = cells(line).peekable();
    let mut in_row = 0;
    // The ranges are in order, so each part of the line goes on from the range of the one before.
    let (mut syntax, mut words) = (syntax.iter().peekable(), words.iter().peekable());
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start == end {
            continue;
        }
        while syntax.next_if(|(range, _)| range.end <= start).is_some() {}
        let color = syntax
            .peek()
            .filter(|(range, _)| range.start <= start)
            .map_or(default_color, |(_, color)| *color);
        while words.next_if(|word| word.end <= start).is_some() {}
        let in_word = words.peek().is_some_and(|word| word.start <= start);
        let mut segment = String::new();
        // A wrapped line breaks before each character that does not fit in its row,
        // as `row_breaks` finds them.
        while let Some(cell) = cells.next_if(|cell| (cell.byte as u32) < end) {
            if wrap.is_some_and(|cols| in_row > 0 && in_row + cell.width > cols) {
                segment.push('\n');
                in_row = 0;
            }
            segment.push(cell.shown);
            in_row += cell.width;
        }
        job.append(
            &segment,
            0.0,
            TextFormat {
                font_id: font.clone(),
                color: crate::colors::readable(color, backgrounds[usize::from(in_word)]),
                ..Default::default()
            },
        );
    }
    job
}

/// Character index in the tab-expanded line of a byte offset in the line.
pub fn expanded_index(line: &str, byte: usize) -> usize {
    cells(line).take_while(|cell| cell.byte < byte).count()
}

/// `expanded_index` of each byte of a line, and of its end.
pub fn expanded_indexes(line: &str) -> Vec<u32> {
    let mut indexes = vec![0; line.len() + 1];
    for cell in cells(line) {
        indexes[cell.byte + 1] += 1;
    }
    for i in 1..indexes.len() {
        indexes[i] += indexes[i - 1];
    }
    indexes
}

/// Byte offset of a character index in the tab-expanded line.
/// An index inside the spaces of a tab goes to the nearer side of the tab.
pub fn byte_at_expanded(line: &str, index: usize) -> usize {
    let mut cells = cells(line).peekable();
    while let Some(first) = cells.next() {
        let mut count = 1;
        while cells.peek().is_some_and(|next| next.byte == first.byte) {
            cells.next();
            count += 1;
        }
        if first.index + count > index {
            return if index - first.index > count / 2 {
                first.byte + line[first.byte..].chars().next().map_or(1, char::len_utf8)
            } else {
                first.byte
            };
        }
    }
    line.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_width_can_change() {
        assert_eq!(expanded_index("\tx", 1), 4);
        set_tab_width(8);
        assert_eq!(expanded_index("\tx", 1), 8);
        assert_eq!(expanded_index("ab\tx", 3), 8);
        assert_eq!(byte_at_expanded("\tx", 8), 1);
        set_tab_width(2);
        assert_eq!(expanded_index("a\tx", 2), 2);
        set_tab_width(4);
    }

    #[test]
    fn line_ranges_exclude_line_breaks() {
        let text = "ab\r\ncd\nef";
        let ranges = line_ranges(text);
        assert_eq!(ranges, [0..2, 4..6, 7..9]);
        assert_eq!(&text[ranges[1].clone()], "cd");
    }

    fn texts(job: &LayoutJob) -> Vec<&str> {
        job.sections
            .iter()
            .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect()
    }

    #[test]
    fn splits_at_syntax() {
        let font = FontId::monospace(12.0);
        let job = line_job(
            "let x = 1;",
            &[(0..3, Color32::RED)],
            std::slice::from_ref(&(4..5)),
            [Color32::TRANSPARENT; 2],
            Color32::WHITE,
            &font,
            None,
        );
        // Sections of the same color are joined.
        assert_eq!(texts(&job), ["let", " x = 1;"]);
        assert_eq!(job.sections[0].format.color, Color32::RED);
        assert_eq!(job.sections[1].format.color, Color32::WHITE);
    }

    #[test]
    fn text_on_a_change_is_readable() {
        let font = FontId::monospace(12.0);
        let comment = Color32::from_rgb(0x65, 0x73, 0x7e);
        let backgrounds = [
            Color32::from_rgb(0x38, 0x55, 0x70),
            Color32::from_rgb(0x4b, 0x72, 0x9a),
        ];
        let job = line_job(
            "// a b",
            &[(0..6, comment)],
            std::slice::from_ref(&(5..6)),
            backgrounds,
            Color32::WHITE,
            &font,
            None,
        );
        assert_eq!(texts(&job), ["// a ", "b"]);
        for (section, background) in job.sections.iter().zip(backgrounds) {
            assert_ne!(section.format.color, comment);
            assert!(crate::colors::contrast(section.format.color, background) >= 3.5);
        }
    }

    #[test]
    fn expanded_indexes() {
        let line = "a\tè\tb";
        assert_eq!(expanded_index(line, 0), 0);
        assert_eq!(expanded_index(line, 2), 4);
        assert_eq!(expanded_index(line, 4), 5);
        assert_eq!(expanded_index(line, 5), 8);
        let all: Vec<u32> = (0..=line.len())
            .map(|byte| expanded_index(line, byte) as u32)
            .collect();
        assert_eq!(super::expanded_indexes(line), all);
        assert_eq!(byte_at_expanded(line, 4), 2);
        assert_eq!(byte_at_expanded(line, 2), 1);
        assert_eq!(byte_at_expanded(line, 3), 2);
        assert_eq!(byte_at_expanded(line, 8), 5);
        assert_eq!(byte_at_expanded(line, 99), line.len());
    }

    #[test]
    fn expands_tabs() {
        let font = FontId::monospace(12.0);
        let job = line_job(
            "\ta\tb",
            &[],
            &[],
            [Color32::TRANSPARENT; 2],
            Color32::WHITE,
            &font,
            None,
        );
        assert_eq!(job.text, "    a   b");
    }

    #[test]
    fn wraps_at_columns() {
        let font = FontId::monospace(12.0);
        let job = line_job(
            "abcdefg",
            &[],
            &[],
            [Color32::TRANSPARENT; 2],
            Color32::WHITE,
            &font,
            Some(3),
        );
        assert_eq!(job.text, "abc\ndef\ng");
        assert_eq!(wrapped_rows("abcdefg", Some(3)), 3);
        assert_eq!(wrapped_rows("abcdef", Some(3)), 2);
        assert_eq!(wrapped_rows("", Some(3)), 1);
        // A tab goes on in the next row.
        let job = line_job(
            "ab\tc",
            &[],
            &[],
            [Color32::TRANSPARENT; 2],
            Color32::WHITE,
            &font,
            Some(3),
        );
        assert_eq!(job.text, "ab \n c");
        // Indexes of the expanded line and of the laid out text.
        let line = "abcdefg";
        assert_eq!(galley_index(line, 3, Some(3)), 4);
        assert_eq!(galley_index(line, 7, Some(3)), 9);
        assert_eq!(expanded_from_galley(line, 4, Some(3)), 3);
        assert_eq!(expanded_from_galley(line, 3, Some(3)), 3);
        assert_eq!(expanded_from_galley(line, 9, Some(3)), 7);
        assert_eq!(row_of(line, 2, Some(3)), 0);
        assert_eq!(row_of(line, 3, Some(3)), 1);
        assert_eq!(row_start(line, 2, Some(3)), 6);
    }

    #[test]
    fn wide_characters_take_two_columns() {
        let font = FontId::monospace(12.0);
        let job = |line: &str, wrap| {
            line_job(
                line,
                &[],
                &[],
                [Color32::TRANSPARENT; 2],
                Color32::WHITE,
                &font,
                wrap,
            )
            .text
        };
        // A row ends before a character that does not fit in it.
        assert_eq!(job("a漢字b", Some(3)), "a漢\n字b");
        assert_eq!(wrapped_rows("a漢字b", Some(3)), 2);
        assert_eq!(job("漢字漢", Some(5)), "漢字\n漢");
        assert_eq!(row_breaks("漢字漢", 5).collect::<Vec<_>>(), [2]);
        assert_eq!(galley_index("漢字漢", 2, Some(5)), 3);
        assert_eq!(expanded_from_galley("漢字漢", 3, Some(5)), 2);
        assert_eq!(line_columns("漢字漢"), 6);
        // A tab goes to the next stop of screen columns.
        assert_eq!(job("漢\tx", None), "漢  x");
        assert_eq!(expanded_index("漢\tx", "漢\t".len()), 3);
        assert_eq!(byte_at_expanded("漢\tx", 3), "漢\t".len());
        assert_eq!(line_columns("漢\tx"), 5);
    }

    #[test]
    fn ignores_ranges_inside_characters() {
        let font = FontId::monospace(12.0);
        let job = line_job(
            "è",
            &[],
            std::slice::from_ref(&(0..1)),
            [Color32::TRANSPARENT; 2],
            Color32::WHITE,
            &font,
            None,
        );
        assert_eq!(job.text, "è");
    }
}
