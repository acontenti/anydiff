//! Three-way merge of texts, line by line, as `diff3` and Git do it.

use std::ops::Range;

use crate::content::{LineEnding, line_ending};
use crate::diff::{DiffOptions, line_hunks, line_key, split_line_break, split_lines};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChunkKind {
    /// The same lines on the three sides.
    Equal,
    /// Only the left side changed the base.
    Left,
    /// Only the right side changed the base.
    Right,
    /// Both sides made the same change.
    Both,
    /// Both sides changed the same lines, or lines next to each other, in different ways.
    Conflict,
}

/// A run of lines that is equal on the three sides, or a change of one side or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeChunk {
    pub kind: ChunkKind,
    pub left: Range<u32>,
    pub base: Range<u32>,
    pub right: Range<u32>,
}

/// The chunks of a merge and the text that applies every change that is not a conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// Every line of the three texts is in exactly one chunk, in order.
    pub chunks: Vec<MergeChunk>,
    /// The base with the changes of `Left`, `Right` and `Both` chunks.
    /// A conflict keeps the lines of the base.
    pub text: String,
    /// Byte range of each chunk in `text`.
    pub ranges: Vec<Range<usize>>,
    /// The base with the line breaks that the sides gave to its lines, where they do not count.
    pub base: String,
    /// The line break of every line of the result, if the texts have different ones that do not
    /// count: that of the side that changed the line breaks of the base.
    pub line_break: Option<&'static str>,
}

/// A line with another line break. A line without one, at the end of a text, stays as it is.
fn with_line_break(out: &mut String, line: &str, line_break: Option<&str>) {
    match (split_line_break(line), line_break) {
        ((body, old), Some(new)) if !old.is_empty() => {
            out.push_str(body);
            out.push_str(new);
        }
        _ => out.push_str(line),
    }
}

/// The line break of a line that is the same on the three sides: that of the side that changed it.
fn changed_line_break<'a>(left: &'a str, base: &str, right: &'a str) -> Option<&'a str> {
    let base = split_line_break(base).1;
    [left, right]
        .into_iter()
        .map(|line| split_line_break(line).1)
        .find(|line_break| !line_break.is_empty() && *line_break != base)
}

/// The line break of the result, for `Merge::line_break`.
fn merged_line_break(
    left: &str,
    base: &str,
    right: &str,
    options: &DiffOptions,
) -> Option<&'static str> {
    if !options.ignore_line_endings {
        return None;
    }
    let endings = [left, base, right].map(line_ending);
    if endings.contains(&LineEnding::Mixed) {
        return None;
    }
    let [left, base, right] = endings;
    let changed = |side: LineEnding| side != LineEnding::None && side != base;
    let result = match (changed(left), changed(right)) {
        (false, false) => return None,
        (true, _) => left,
        (false, true) => right,
    };
    match result {
        LineEnding::CrLf => Some("\r\n"),
        LineEnding::Cr => Some("\r"),
        _ => Some("\n"),
    }
}

impl Merge {
    pub fn conflicts(&self) -> usize {
        self.chunks
            .iter()
            .filter(|c| c.kind == ChunkKind::Conflict)
            .count()
    }

    /// The merged text with each conflict between markers, as `git merge-file` writes it:
    /// `<<<<<<< left`, the left lines, `=======`, the right lines and `>>>>>>> right`.
    /// Lines that both sides have at the start or the end of a conflict go outside the markers.
    /// The texts and labels are those of the merge.
    pub fn text_with_markers(
        &self,
        left: &str,
        base: &str,
        right: &str,
        labels: [&str; 2],
    ) -> String {
        let (left_lines, right_lines) = (split_lines(left), split_lines(right));
        let line_break = self.line_break.unwrap_or(match line_ending(base) {
            LineEnding::CrLf => "\r\n",
            _ => "\n",
        });
        let mut out = String::with_capacity(self.text.len());
        for (chunk, range) in self.chunks.iter().zip(&self.ranges) {
            if chunk.kind != ChunkKind::Conflict {
                out.push_str(&self.text[range.clone()]);
                continue;
            }
            let left = &left_lines[chunk.left.start as usize..chunk.left.end as usize];
            let right = &right_lines[chunk.right.start as usize..chunk.right.end as usize];
            push_conflict(&mut out, [left, right], labels, self.line_break, line_break);
        }
        out
    }
}

/// Writes the left and right lines of a conflict between markers, as [`Merge::text_with_markers`].
/// The lines get the line break `of_lines`, or keep their own. The markers have `line_break`.
pub fn push_conflict(
    out: &mut String,
    [mut left, mut right]: [&[&str]; 2],
    labels: [&str; 2],
    of_lines: Option<&str>,
    line_break: &str,
) {
    let end_line = |out: &mut String| {
        if !out.is_empty() && !out.ends_with(['\n', '\r']) {
            out.push_str(line_break);
        }
    };
    let push_lines = |out: &mut String, lines: &[&str]| {
        for line in lines {
            with_line_break(out, line, of_lines);
        }
        end_line(out);
    };
    let same = |(a, b): &(&&str, &&str)| {
        let ((a, a_break), (b, b_break)) = (split_line_break(a), split_line_break(b));
        let same_break = match of_lines {
            Some(_) => a_break.is_empty() == b_break.is_empty(),
            None => a_break == b_break,
        };
        a == b && same_break
    };
    end_line(out);
    let before = left.iter().zip(right).take_while(same).count();
    push_lines(out, &left[..before]);
    (left, right) = (&left[before..], &right[before..]);
    let after = left
        .iter()
        .rev()
        .zip(right.iter().rev())
        .take_while(same)
        .count();
    let end = &left[left.len() - after..];
    (left, right) = (&left[..left.len() - after], &right[..right.len() - after]);
    out.push_str(&format!("<<<<<<< {}{line_break}", labels[0]));
    push_lines(out, left);
    out.push_str(&format!("======={line_break}"));
    push_lines(out, right);
    out.push_str(&format!(">>>>>>> {}{line_break}", labels[1]));
    for line in end {
        with_line_break(out, line, of_lines);
    }
}

/// Merges the changes from `base` to `left` and from `base` to `right`.
///
/// Changes of the two sides that overlap or touch form one chunk. The chunk is a conflict
/// unless both sides have the same lines there. `options` decide which lines are equal.
pub fn merge(left: &str, base: &str, right: &str, options: &DiffOptions) -> Merge {
    let (left_lines, base_lines, right_lines) =
        (split_lines(left), split_lines(base), split_lines(right));
    let to_left = line_hunks(&base_lines, &left_lines, options);
    let to_right = line_hunks(&base_lines, &right_lines, options);

    let mut chunks = Vec::new();
    let (mut i, mut j) = (0, 0);
    // Base line where the next chunk starts, and how far each side is ahead of the base there.
    let mut pos = 0u32;
    let (mut left_shift, mut right_shift) = (0i64, 0i64);
    let shifted = |line: u32, shift: i64| (i64::from(line) + shift) as u32;
    loop {
        let start = match (to_left.get(i), to_right.get(j)) {
            (Some(a), Some(b)) => a.0.start.min(b.0.start),
            (Some(a), None) => a.0.start,
            (None, Some(b)) => b.0.start,
            (None, None) => break,
        };
        if start > pos {
            chunks.push(MergeChunk {
                kind: ChunkKind::Equal,
                left: shifted(pos, left_shift)..shifted(start, left_shift),
                base: pos..start,
                right: shifted(pos, right_shift)..shifted(start, right_shift),
            });
        }
        // Take every hunk of either side that overlaps or touches the region.
        let (first_left, first_right) = (i, j);
        let mut end = start;
        loop {
            let mut grew = false;
            while let Some(hunk) = to_left.get(i).filter(|h| h.0.start <= end) {
                end = end.max(hunk.0.end);
                i += 1;
                grew = true;
            }
            while let Some(hunk) = to_right.get(j).filter(|h| h.0.start <= end) {
                end = end.max(hunk.0.end);
                j += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        let side =
            |hunks: &[(Range<u32>, Range<u32>)], shift: i64| match (hunks.first(), hunks.last()) {
                (Some(first), Some(last)) => {
                    (first.1.start - (first.0.start - start))..(last.1.end + (end - last.0.end))
                }
                _ => shifted(start, shift)..shifted(end, shift),
            };
        let left_range = side(&to_left[first_left..i], left_shift);
        let right_range = side(&to_right[first_right..j], right_shift);
        let kind = match (i > first_left, j > first_right) {
            (true, false) => ChunkKind::Left,
            (false, true) => ChunkKind::Right,
            _ => {
                let lines = |lines: &[&str], range: &Range<u32>| {
                    lines[range.start as usize..range.end as usize]
                        .iter()
                        .map(|line| line_key(line, options).into_owned())
                        .collect::<Vec<_>>()
                };
                if lines(&left_lines, &left_range) == lines(&right_lines, &right_range) {
                    ChunkKind::Both
                } else {
                    ChunkKind::Conflict
                }
            }
        };
        left_shift = i64::from(left_range.end) - i64::from(end);
        right_shift = i64::from(right_range.end) - i64::from(end);
        chunks.push(MergeChunk {
            kind,
            left: left_range,
            base: start..end,
            right: right_range,
        });
        pos = end;
    }
    let base_len = base_lines.len() as u32;
    if pos < base_len || chunks.is_empty() {
        chunks.push(MergeChunk {
            kind: ChunkKind::Equal,
            left: shifted(pos, left_shift)..left_lines.len() as u32,
            base: pos..base_len,
            right: shifted(pos, right_shift)..right_lines.len() as u32,
        });
    }

    let line_break = merged_line_break(left, base, right, options);
    let mut new_base = String::with_capacity(base.len());
    for chunk in &chunks {
        for (i, line) in base_lines[chunk.base.start as usize..chunk.base.end as usize]
            .iter()
            .enumerate()
        {
            let of_line = if line_break.is_none() && chunk.kind == ChunkKind::Equal {
                let (l, r) = (
                    chunk.left.start as usize + i,
                    chunk.right.start as usize + i,
                );
                changed_line_break(left_lines[l], line, right_lines[r])
            } else {
                line_break
            };
            with_line_break(&mut new_base, line, of_line);
        }
    }
    let base_lines = split_lines(&new_base);
    let mut text = String::with_capacity(base.len().max(left.len()).max(right.len()));
    let mut ranges = Vec::with_capacity(chunks.len());
    for chunk in &chunks {
        let (lines, range) = match chunk.kind {
            ChunkKind::Equal | ChunkKind::Conflict => (&base_lines, &chunk.base),
            ChunkKind::Left | ChunkKind::Both => (&left_lines, &chunk.left),
            ChunkKind::Right => (&right_lines, &chunk.right),
        };
        let start = text.len();
        for line in &lines[range.start as usize..range.end as usize] {
            with_line_break(&mut text, line, line_break);
        }
        ranges.push(start..text.len());
    }
    Merge {
        chunks,
        text,
        ranges,
        base: new_base,
        line_break,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(left: &str, base: &str, right: &str) -> Merge {
        merge(left, base, right, &DiffOptions::default())
    }

    #[test]
    fn the_result_has_the_line_breaks_of_the_side_that_changed_them() {
        let crlf = |text: &str| text.replace('\n', "\r\n");
        let base = "a\nb\nc\nd\n";
        let (left, right) = ("A\nb\nc\nd\n", "a\nb\nc\nD\n");
        let result = "A\nb\nc\nD\n";
        assert_eq!(merged(&crlf(left), base, &crlf(right)).text, crlf(result));
        assert_eq!(merged(&crlf(left), base, right).text, crlf(result));
        assert_eq!(merged(left, base, &crlf(right)).text, crlf(result));
        assert_eq!(merged(left, &crlf(base), &crlf(right)).text, result);
        // Where they count, they are a change like the others.
        let strict = DiffOptions {
            ignore_line_endings: false,
            ..DiffOptions::default()
        };
        assert_eq!(merge(&crlf(base), base, base, &strict).text, crlf(base));
        let merge = merged(&crlf("L\n"), "a\n", "R\n");
        assert_eq!(
            merge.text_with_markers(&crlf("L\n"), "a\n", "R\n", ["l", "r"]),
            crlf("<<<<<<< l\nL\n=======\nR\n>>>>>>> r\n")
        );
    }

    #[test]
    fn mixed_line_breaks_follow_each_line() {
        let crlf = |text: &str| text.replace('\n', "\r\n");
        // One line of the left kept LF.
        let m = merged("A\r\nb\nc\r\nd\r\n", "a\nb\nc\nd\n", "a\r\nb\r\nc\r\nD\r\n");
        assert_eq!(m.text, "A\r\nb\r\nc\r\nD\r\n");
        // The left made a mixed base the same everywhere.
        let base = "a\r\nb\nc\r\nd\r\n";
        let m = merged(&crlf("a\nb\nc\nd\n"), base, "a\r\nb\nc\r\nD\r\n");
        assert_eq!(m.text, crlf("a\nb\nc\nD\n"));
        assert_eq!(m.base, crlf("a\nb\nc\nd\n"));
        // Nobody changed them.
        assert_eq!(merged(base, base, base).text, base);
    }

    #[test]
    fn a_missing_final_line_break_stays_in_the_conflict() {
        for line_break in ["\n", "\r\n"] {
            let right = format!("X{line_break}z");
            let m = merged("A\nz\n", "a\nz\n", &right);
            let text = m.text_with_markers("A\nz\n", "a\nz\n", &right, ["l", "r"]);
            let expected = "<<<<<<< l\nA\nz\n=======\nX\nz\n>>>>>>> r\n";
            assert_eq!(text, expected.replace('\n', line_break));
        }
    }

    fn kinds(merge: &Merge) -> Vec<ChunkKind> {
        merge.chunks.iter().map(|c| c.kind).collect()
    }

    /// Checks that the chunks cover every line of the three sides in order.
    fn check_cover(merge: &Merge, left: &str, base: &str, right: &str) {
        let mut ends = (0, 0, 0);
        for chunk in &merge.chunks {
            assert_eq!(
                (chunk.left.start, chunk.base.start, chunk.right.start),
                ends
            );
            ends = (chunk.left.end, chunk.base.end, chunk.right.end);
        }
        let len = |text: &str| split_lines(text).len() as u32;
        assert_eq!(ends, (len(left), len(base), len(right)));
        assert_eq!(merge.ranges.last().map_or(0, |r| r.end), merge.text.len());
    }

    #[test]
    fn no_changes() {
        let m = merged("a\nb\n", "a\nb\n", "a\nb\n");
        assert_eq!(kinds(&m), [ChunkKind::Equal]);
        assert_eq!(m.text, "a\nb\n");
        assert_eq!(m.conflicts(), 0);
    }

    #[test]
    fn changes_in_different_places_merge() {
        let base = "a\nb\nc\nd\ne\n";
        let left = "A\nb\nc\nd\ne\n";
        let right = "a\nb\nc\nd\nE\nf\n";
        let m = merged(left, base, right);
        check_cover(&m, left, base, right);
        assert_eq!(
            kinds(&m),
            [ChunkKind::Left, ChunkKind::Equal, ChunkKind::Right]
        );
        assert_eq!(m.text, "A\nb\nc\nd\nE\nf\n");
        assert_eq!(m.chunks[2].base, 4..5);
        assert_eq!(m.chunks[2].right, 4..6);
        assert_eq!(&m.text[m.ranges[2].clone()], "E\nf\n");
    }

    #[test]
    fn same_change_on_both_sides() {
        let m = merged("a\nX\nc\n", "a\nb\nc\n", "a\nX\nc\n");
        assert_eq!(
            kinds(&m),
            [ChunkKind::Equal, ChunkKind::Both, ChunkKind::Equal]
        );
        assert_eq!(m.text, "a\nX\nc\n");
    }

    #[test]
    fn different_changes_of_the_same_lines_conflict() {
        let base = "a\nb\nc\n";
        let left = "a\nL\nc\n";
        let right = "a\nR\nR2\nc\n";
        let m = merged(left, base, right);
        check_cover(&m, left, base, right);
        assert_eq!(
            kinds(&m),
            [ChunkKind::Equal, ChunkKind::Conflict, ChunkKind::Equal]
        );
        assert_eq!(m.conflicts(), 1);
        // The conflict keeps the base lines.
        assert_eq!(m.text, base);
        assert_eq!(m.chunks[1].left, 1..2);
        assert_eq!(m.chunks[1].right, 1..3);
        assert_eq!(m.chunks[2].right, 3..4);
    }

    #[test]
    fn changes_next_to_each_other_conflict() {
        let base = "a\nb\nc\nd\n";
        let left = "a\nB\nc\nd\n";
        let right = "a\nb\nC\nd\n";
        let m = merged(left, base, right);
        check_cover(&m, left, base, right);
        assert_eq!(
            kinds(&m),
            [ChunkKind::Equal, ChunkKind::Conflict, ChunkKind::Equal]
        );
        assert_eq!(m.chunks[1].base, 1..3);
    }

    #[test]
    fn insertions_at_the_same_place_conflict() {
        let base = "a\nb\n";
        let left = "a\nx\nb\n";
        let right = "a\ny\nb\n";
        let m = merged(left, base, right);
        check_cover(&m, left, base, right);
        assert_eq!(
            kinds(&m),
            [ChunkKind::Equal, ChunkKind::Conflict, ChunkKind::Equal]
        );
        assert_eq!(m.chunks[1].base, 1..1);
        assert_eq!(m.text, base);
    }

    #[test]
    fn deletion_and_insertion_elsewhere() {
        let base = "a\nb\nc\nd\ne\nf\n";
        let left = "a\nc\nd\ne\nf\n";
        let right = "a\nb\nc\nd\ne\nf\ng\n";
        let m = merged(left, base, right);
        check_cover(&m, left, base, right);
        assert_eq!(m.text, "a\nc\nd\ne\nf\ng\n");
        assert_eq!(m.conflicts(), 0);
    }

    #[test]
    fn empty_texts() {
        let m = merged("", "", "");
        assert_eq!(kinds(&m), [ChunkKind::Equal]);
        assert_eq!(m.text, "");
        let m = merged("a\n", "", "");
        assert_eq!(kinds(&m), [ChunkKind::Left]);
        assert_eq!(m.text, "a\n");
        let m = merged("a\n", "", "b\n");
        assert_eq!(kinds(&m), [ChunkKind::Conflict]);
        assert_eq!(m.text, "");
    }

    #[test]
    fn line_endings_follow_the_options() {
        let base = "a\nb\n";
        let left = "a\r\nb\r\n";
        let right = "a\nB\n";
        let m = merged(left, base, right);
        assert_eq!(kinds(&m), [ChunkKind::Equal, ChunkKind::Right]);
        let strict = DiffOptions {
            ignore_line_endings: false,
            ..DiffOptions::default()
        };
        let m = merge(left, base, right, &strict);
        assert_eq!(kinds(&m), [ChunkKind::Conflict]);
    }

    #[test]
    fn markers_like_git() {
        let base = "a\nb\nc\n";
        let left = "a\nL\nc\n";
        let right = "a\nR\nc";
        let m = merged(left, base, right);
        assert_eq!(
            m.text_with_markers(left, base, right, ["ours", "theirs"]),
            // The same bytes as git merge-file: c has no line break on the right, so it differs.
            "a\n<<<<<<< ours\nL\nc\n=======\nR\nc\n>>>>>>> theirs\n"
        );
        // Both sides added the same lines around their own.
        let (left, right) = ("a\nx\nL\ny\nb\n", "a\nx\nR\ny\nb\n");
        let both = merged(left, "a\nb\n", right);
        assert_eq!(
            both.text_with_markers(left, "a\nb\n", right, ["ours", "theirs"]),
            "a\nx\n<<<<<<< ours\nL\n=======\nR\n>>>>>>> theirs\ny\nb\n"
        );
        let clean = merged("a\nb\n", "a\n", "a\n");
        assert_eq!(
            clean.text_with_markers("a\nb\n", "a\n", "a\n", ["l", "r"]),
            "a\nb\n"
        );
    }

    #[test]
    fn many_changes_keep_the_shifts() {
        let base: String = (0..30).map(|i| format!("{i}\n")).collect();
        let edit = |text: &str, line: usize, new: &str| {
            let mut lines: Vec<String> = text.lines().map(|l| format!("{l}\n")).collect();
            lines.splice(line..line + 1, new.lines().map(|l| format!("{l}\n")));
            lines.concat()
        };
        let left = edit(&edit(&base, 20, "L20\nL20b\nL20c"), 3, "L3\nL3b");
        let right = edit(&edit(&base, 25, ""), 10, "R10\nR10b\nR10c\nR10d");
        let m = merged(&left, &base, &right);
        check_cover(&m, &left, &base, &right);
        assert_eq!(m.conflicts(), 0);
        let expected = edit(
            &edit(
                &edit(&edit(&base, 25, ""), 20, "L20\nL20b\nL20c"),
                10,
                "R10\nR10b\nR10c\nR10d",
            ),
            3,
            "L3\nL3b",
        );
        assert_eq!(m.text, expected);
    }
}
