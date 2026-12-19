use std::ops::Range;

use anydiff_core::TextDiff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkKind {
    Inserted,
    Deleted,
    Modified,
    /// A conflict of a merge that is not resolved.
    Conflict,
}

/// Line ranges of each hunk, without the word spans.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Blocks {
    pub left_len: u32,
    pub right_len: u32,
    pub hunks: Vec<(Range<u32>, Range<u32>)>,
}

impl Blocks {
    pub fn new(diff: &TextDiff, left_len: u32, right_len: u32) -> Self {
        Blocks {
            left_len,
            right_len,
            hunks: diff
                .hunks
                .iter()
                .map(|h| (h.left.clone(), h.right.clone()))
                .collect(),
        }
    }

    pub fn kind(&self, index: usize) -> HunkKind {
        let (left, right) = &self.hunks[index];
        match (left.is_empty(), right.is_empty()) {
            (true, _) => HunkKind::Inserted,
            (_, true) => HunkKind::Deleted,
            _ => HunkKind::Modified,
        }
    }

    pub fn range(&self, index: usize, side: Side) -> &Range<u32> {
        let (left, right) = &self.hunks[index];
        match side {
            Side::Left => left,
            Side::Right => right,
        }
    }

    pub fn len(&self, side: Side) -> u32 {
        match side {
            Side::Left => self.left_len,
            Side::Right => self.right_len,
        }
    }

    /// Maps a line position on one side to the other side.
    /// Unchanged lines map one to one. A position inside a hunk maps to the same fraction of the other hunk.
    pub fn map(&self, from: Side, position: f32) -> f32 {
        let to = from.other();
        let mut from_done = 0.0;
        let mut to_done = 0.0;
        for index in 0..self.hunks.len() {
            let (a, b) = (self.range(index, from), self.range(index, to));
            let (a_start, a_end) = (a.start as f32, a.end as f32);
            let (b_start, b_end) = (b.start as f32, b.end as f32);
            if position < a_start {
                return to_done + (position - from_done);
            }
            if position < a_end {
                let fraction = (position - a_start) / (a_end - a_start);
                return b_start + fraction * (b_end - b_start);
            }
            from_done = a_end;
            to_done = b_end;
        }
        (to_done + (position - from_done)).min(self.len(to) as f32)
    }

    /// The first hunk that starts after `line` on `side`, or the first hunk at all if `line` is before every hunk.
    pub fn next(&self, side: Side, line: u32) -> Option<usize> {
        (0..self.hunks.len()).find(|&i| self.range(i, side).start > line)
    }

    /// The last hunk that starts before `line` on `side`.
    pub fn previous(&self, side: Side, line: u32) -> Option<usize> {
        (0..self.hunks.len())
            .rev()
            .find(|&i| self.range(i, side).start < line)
    }

    /// First line of a hunk on `side`.
    pub fn start(&self, index: usize, side: Side) -> u32 {
        self.range(index, side).start
    }

    /// The hunk that contains `line` on `side`, if any.
    pub fn at(&self, side: Side, line: u32) -> Option<usize> {
        (0..self.hunks.len()).find(|&i| self.range(i, side).contains(&line))
    }
}

/// The line offset of the other side that keeps the line at the middle of the view aligned.
pub fn follow_offset(blocks: &Blocks, master: Side, master_offset: f32, visible_lines: f32) -> f32 {
    let middle = master_offset + visible_lines / 2.0;
    blocks.map(master, middle) - visible_lines / 2.0
}

/// Keeps an offset between the first line and the last full page.
pub fn clamp_offset(offset: f32, total_lines: u32, visible_lines: f32) -> f32 {
    let max = (total_lines as f32 - visible_lines + 1.0).max(0.0);
    offset.clamp(0.0, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Left has 10 lines, right has 12.
    /// Lines 2..4 on the left became 2..5 on the right, and two lines were inserted at left 7, right 8..10.
    fn blocks() -> Blocks {
        Blocks {
            left_len: 10,
            right_len: 12,
            hunks: vec![(2..4, 2..5), (7..7, 8..10)],
        }
    }

    #[test]
    fn maps_unchanged_lines_one_to_one() {
        let b = blocks();
        assert_eq!(b.map(Side::Left, 1.0), 1.0);
        assert_eq!(b.map(Side::Left, 5.0), 6.0);
        assert_eq!(b.map(Side::Right, 6.0), 5.0);
        assert_eq!(b.map(Side::Left, 8.0), 11.0);
    }

    #[test]
    fn maps_inside_hunks_by_fraction() {
        let b = blocks();
        assert_eq!(b.map(Side::Left, 3.0), 3.5);
        assert_eq!(b.map(Side::Right, 3.5), 3.0);
        assert_eq!(b.map(Side::Right, 9.0), 7.0);
    }

    #[test]
    fn maps_past_the_end() {
        let b = blocks();
        assert_eq!(b.map(Side::Left, 10.0), 12.0);
        assert_eq!(b.map(Side::Left, 20.0), 12.0);
    }

    #[test]
    fn navigation() {
        let b = blocks();
        assert_eq!(b.next(Side::Left, 0), Some(0));
        assert_eq!(b.next(Side::Left, 2), Some(1));
        assert_eq!(b.next(Side::Left, 7), None);
        assert_eq!(b.previous(Side::Right, 9), Some(1));
        assert_eq!(b.previous(Side::Right, 8), Some(0));
        assert_eq!(b.previous(Side::Right, 2), None);
        assert_eq!(b.at(Side::Right, 4), Some(0));
        assert_eq!(b.at(Side::Left, 7), None);
    }

    #[test]
    fn kinds() {
        let b = Blocks {
            left_len: 5,
            right_len: 5,
            hunks: vec![(0..1, 0..1), (2..2, 2..3), (3..4, 4..4)],
        };
        assert_eq!(b.kind(0), HunkKind::Modified);
        assert_eq!(b.kind(1), HunkKind::Inserted);
        assert_eq!(b.kind(2), HunkKind::Deleted);
    }

    #[test]
    fn follow_keeps_the_middle_aligned() {
        let b = blocks();
        assert_eq!(follow_offset(&b, Side::Left, 0.0, 4.0), 0.0);
        assert_eq!(follow_offset(&b, Side::Left, 3.0, 4.0), 4.0);
    }

    #[test]
    fn clamps_offsets() {
        assert_eq!(clamp_offset(-3.0, 100, 20.0), 0.0);
        assert_eq!(clamp_offset(500.0, 100, 20.0), 81.0);
        assert_eq!(clamp_offset(5.0, 10, 20.0), 0.0);
    }
}
