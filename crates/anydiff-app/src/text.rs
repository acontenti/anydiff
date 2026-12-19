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
/// `x_of` gives the left edge of the character at a byte offset; `y` is the top of the row.
pub fn paint_whitespace(
    painter: &egui::Painter,
    line: &str,
    x_of: impl Fn(usize) -> f32,
    y: f32,
    height: f32,
    color: Color32,
) {
    let middle = y + height / 2.0;
    for (i, c) in line.char_indices() {
        let (left, right) = match c {
            ' ' | '\t' => (x_of(i), x_of(i + 1)),
            _ => continue,
        };
        if c == ' ' {
            painter.circle_filled(egui::pos2((left + right) / 2.0, middle), 1.0, color);
        } else {
            let (start, end) = (left + 2.0, (right - 2.0).max(left + 4.0));
            let stroke = egui::Stroke::new(1.0, color);
            painter.line_segment([egui::pos2(start, middle), egui::pos2(end, middle)], stroke);
            let head = (height * 0.18).min(3.0);
            painter.line_segment(
                [
                    egui::pos2(end - head, middle - head),
                    egui::pos2(end, middle),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(end - head, middle + head),
                    egui::pos2(end, middle),
                ],
                stroke,
            );
        }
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

/// Builds the text of one line with syntax colors and a background on changed words.
/// Tabs become spaces up to the next multiple of `tab_width()` columns.
pub fn line_job(
    line: &str,
    syntax: &Styles,
    words: &[Range<u32>],
    word_background: Color32,
    default_color: Color32,
    font: &FontId,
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
        for c in line[start as usize..end as usize].chars() {
            if c == '\t' {
                let tab = tab_width();
                let spaces = tab - column % tab;
                segment.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            } else {
                segment.push(c);
                column += 1;
            }
        }
        job.append(
            &segment,
            0.0,
            TextFormat {
                font_id: font.clone(),
                color,
                background: if in_word {
                    word_background
                } else {
                    Color32::TRANSPARENT
                },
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

    fn texts(job: &LayoutJob) -> Vec<(String, bool)> {
        job.sections
            .iter()
            .map(|s| {
                (
                    job.text[s.byte_range.start.0..s.byte_range.end.0].to_string(),
                    s.format.background != Color32::TRANSPARENT,
                )
            })
            .collect()
    }

    #[test]
    fn splits_at_words_and_syntax() {
        let font = FontId::monospace(12.0);
        let job = line_job(
            "let x = 1;",
            &[(0..3, Color32::RED)],
            std::slice::from_ref(&(4..5)),
            Color32::BLUE,
            Color32::WHITE,
            &font,
        );
        assert_eq!(
            texts(&job),
            [
                ("let".to_string(), false),
                (" ".to_string(), false),
                ("x".to_string(), true),
                (" = 1;".to_string(), false),
            ]
        );
        assert_eq!(job.sections[0].format.color, Color32::RED);
        assert_eq!(job.sections[3].format.color, Color32::WHITE);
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
        let job = line_job("\ta\tb", &[], &[], Color32::BLUE, Color32::WHITE, &font);
        assert_eq!(job.text, "    a   b");
    }

    #[test]
    fn ignores_ranges_inside_characters() {
        let font = FontId::monospace(12.0);
        let job = line_job(
            "è",
            &[],
            std::slice::from_ref(&(0..1)),
            Color32::BLUE,
            Color32::WHITE,
            &font,
        );
        assert_eq!(job.text, "è");
    }
}
