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

/// Draws a dot for each space and an arrow for each tab of a line, faint over the text.
/// `pos_of` gives the top left corner of the character at an index of the tab-expanded line;
/// `cell` is the width of one column. A line wrapped at `wrap` columns ends a tab at its row.
pub fn paint_whitespace(
    painter: &egui::Painter,
    line: &str,
    pos_of: impl Fn(usize) -> egui::Pos2,
    cell: f32,
    height: f32,
    wrap: Option<usize>,
    color: Color32,
) {
    let mut column = 0;
    for c in line.chars() {
        let cells = if c == '\t' {
            tab_width() - column % tab_width()
        } else {
            1
        };
        if c == ' ' || c == '\t' {
            let top_left = pos_of(column);
            let middle = top_left.y + height / 2.0;
            let in_row = wrap.map_or(cells, |cols| cells.min(cols - column % cols));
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
        column += cells;
    }
}

/// Rows that a line takes when it is wrapped at `wrap` columns: one at least.
pub fn wrapped_rows(line: &str, wrap: Option<usize>) -> u32 {
    match wrap {
        None => 1,
        Some(cols) => expanded_index(line, usize::MAX).div_ceil(cols).max(1) as u32,
    }
}

/// Index in the text laid out by `line_job` of an index of the tab-expanded line:
/// a wrapped line has a line break before each row after the first.
pub fn galley_index(expanded: usize, wrap: Option<usize>) -> usize {
    match wrap {
        None => expanded,
        Some(cols) => expanded + expanded / cols,
    }
}

/// Index of the tab-expanded line of an index in the text laid out by `line_job`.
/// The line break at the end of a row counts as the start of the next row.
pub fn expanded_from_galley(index: usize, wrap: Option<usize>) -> usize {
    match wrap {
        None => index,
        Some(cols) => index - index / (cols + 1),
    }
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
    let mut column = 0;
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start == end {
            continue;
        }
        let color = syntax
            .iter()
            .find(|(range, _)| range.start <= start && start < range.end)
            .map_or(default_color, |(_, color)| *color);
        let in_word = words.iter().any(|w| w.start <= start && start < w.end);
        let mut segment = String::new();
        // A wrapped line breaks before each column that starts a row.
        let push = |segment: &mut String, c: char, column: &mut usize| {
            if wrap.is_some_and(|cols| *column > 0 && column.is_multiple_of(cols)) {
                segment.push('\n');
            }
            segment.push(c);
            *column += 1;
        };
        for c in line[start as usize..end as usize].chars() {
            if c == '\t' {
                let tab = tab_width();
                for _ in 0..tab - column % tab {
                    push(&mut segment, ' ', &mut column);
                }
            } else {
                push(&mut segment, c, &mut column);
            }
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
    let mut index = 0;
    for (i, c) in line.char_indices() {
        if i >= byte {
            break;
        }
        index += if c == '\t' {
            tab_width() - index % tab_width()
        } else {
            1
        };
    }
    index
}

/// Byte offset of a character index in the tab-expanded line.
/// An index inside the spaces of a tab goes to the nearer side of the tab.
pub fn byte_at_expanded(line: &str, index: usize) -> usize {
    let mut expanded = 0;
    for (i, c) in line.char_indices() {
        let width = if c == '\t' {
            tab_width() - expanded % tab_width()
        } else {
            1
        };
        if expanded + width > index {
            return if index - expanded > width / 2 {
                i + c.len_utf8()
            } else {
                i
            };
        }
        expanded += width;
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
        assert_eq!(galley_index(3, Some(3)), 4);
        assert_eq!(galley_index(7, Some(3)), 9);
        assert_eq!(expanded_from_galley(4, Some(3)), 3);
        assert_eq!(expanded_from_galley(3, Some(3)), 3);
        assert_eq!(expanded_from_galley(9, Some(3)), 7);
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
