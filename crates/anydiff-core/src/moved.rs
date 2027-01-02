use std::collections::HashMap;
use std::ops::Range;

use crate::diff::{DiffOptions, Hunk, line_key, split_lines};

/// Lines that a comparison removes at one place and adds at another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedBlock {
    /// Removed lines of the left text, 0-based, end exclusive.
    pub left: Range<u32>,
    /// The same lines, added in the right text.
    pub right: Range<u32>,
}

/// Letters and digits that a moved block has at least, as `git diff --color-moved` counts them.
const MIN_LETTERS: usize = 20;

/// A line that was added at more places than this starts no block. It can be inside one.
const MAX_PLACES: usize = 16;

/// A block with more lines than this and too few letters is left out as a whole.
const LONG_BLOCK: usize = 32;

/// Finds the removed lines of `hunks` that were added elsewhere. The lines are equal as `options`
/// compare them. No line is in two blocks. The blocks are in the order of the left text.
pub fn moved_blocks(
    left: &str,
    right: &str,
    hunks: &[Hunk],
    options: &DiffOptions,
) -> Vec<MovedBlock> {
    if hunks.iter().all(|h| h.left.is_empty()) || hunks.iter().all(|h| h.right.is_empty()) {
        return Vec::new();
    }
    let (left_lines, right_lines) = (split_lines(left), split_lines(right));
    let mut ids = HashMap::new();
    // The ids of the changed lines of a side. Equal lines have the same id.
    let mut changed = |lines: &[&str], side: fn(&Hunk) -> &Range<u32>| -> Vec<Option<usize>> {
        let mut found = vec![None; lines.len()];
        for line in hunks.iter().flat_map(|hunk| side(hunk).clone()) {
            let key = line_key(lines[line as usize], options).into_owned();
            let next = ids.len();
            found[line as usize] = Some(*ids.entry(key).or_insert(next));
        }
        found
    };
    let mut removed = changed(&left_lines, |hunk| &hunk.left);
    let mut added = changed(&right_lines, |hunk| &hunk.right);
    let mut places: HashMap<usize, Vec<usize>> = HashMap::new();
    for (line, id) in added.iter().enumerate() {
        if let Some(id) = id {
            places.entry(*id).or_default().push(line);
        }
    }
    let letters = |range: Range<usize>| -> usize {
        let count = |line: &&str| line.chars().filter(|c| c.is_alphanumeric()).count();
        left_lines[range].iter().map(count).sum()
    };

    let mut blocks = Vec::new();
    let mut line = 0;
    while line < removed.len() {
        let found = removed[line]
            .and_then(|id| places.get(&id))
            .filter(|places| places.len() <= MAX_PLACES)
            .into_iter()
            .flatten()
            .filter(|&&place| added[place] == removed[line])
            .map(|&place| {
                let same = |(a, b): &(&Option<usize>, &Option<usize>)| a.is_some() && a == b;
                let before = removed[..line]
                    .iter()
                    .rev()
                    .zip(added[..place].iter().rev());
                let after = removed[line..].iter().zip(&added[place..]);
                (
                    before.take_while(same).count(),
                    after.take_while(same).count(),
                    place,
                )
            })
            // The longest block, and the first one of two that are as long
            .rev()
            .max_by_key(|(before, after, _)| before + after);
        let Some((before, after, place)) = found else {
            line += 1;
            continue;
        };
        let block = line - before..line + after;
        if letters(block.clone()) < MIN_LETTERS {
            // Each line of a long block finds the same block again.
            line = match block.len() > LONG_BLOCK {
                true => block.end,
                false => line + 1,
            };
            continue;
        }
        let target = place - before..place + after;
        removed[block.clone()].fill(None);
        added[target.clone()].fill(None);
        line = block.end;
        blocks.push(MovedBlock {
            left: block.start as u32..block.end as u32,
            right: target.start as u32..target.end as u32,
        });
    }
    blocks.sort_by_key(|block| block.left.start);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{Whitespace, diff};

    fn blocks(left: &str, right: &str, options: &DiffOptions) -> Vec<(Range<u32>, Range<u32>)> {
        let hunks = diff(left, right, options).hunks;
        moved_blocks(left, right, &hunks, options)
            .into_iter()
            .map(|block| (block.left, block.right))
            .collect()
    }

    const HELPER: &str = "fn helper(value: usize) {\n    print(value);\n}\n";
    const REST: &str = "one\ntwo\nthree\nfour\nfive\nsix\n";

    #[test]
    fn a_block_that_moved() {
        let left = format!("{HELPER}{REST}");
        let right = format!("{REST}{HELPER}");
        let options = DiffOptions::default();
        assert_eq!(blocks(&left, &right, &options), [(0..3, 6..9)]);
        assert_eq!(blocks(&right, &left, &options), [(6..9, 0..3)]);
        assert!(blocks(&left, &left, &options).is_empty());
    }

    #[test]
    fn short_lines_are_not_moved() {
        let left = format!("}}\n\n{REST}");
        let right = format!("{REST}}}\n\n");
        assert!(blocks(&left, &right, &DiffOptions::default()).is_empty());
    }

    #[test]
    fn lines_are_equal_as_the_options_compare_them() {
        let left = format!("{HELPER}{REST}");
        let indented = HELPER.replace("fn", "  fn").replace("    ", "      ");
        let right = format!("{REST}{}", indented.replace("}\n", "  }\n"));
        assert!(blocks(&left, &right, &DiffOptions::default()).is_empty());
        let trim = DiffOptions {
            whitespace: Whitespace::Trim,
            ..DiffOptions::default()
        };
        assert_eq!(blocks(&left, &right, &trim), [(0..3, 6..9)]);
    }

    #[test]
    fn each_line_is_in_one_block() {
        let left = format!("{HELPER}{REST}");
        let right = format!("{REST}{HELPER}\n{HELPER}");
        let options = DiffOptions::default();
        assert_eq!(blocks(&left, &right, &options), [(0..3, 6..9)]);
        let left = format!("{HELPER}\n{HELPER}{REST}");
        let right = format!("{REST}{HELPER}");
        assert_eq!(blocks(&left, &right, &options), [(0..3, 6..9)]);
    }

    #[test]
    fn a_block_starts_at_a_line_that_many_places_have() {
        let many = "}\n".repeat(MAX_PLACES + 1);
        let left = format!("}}\n{HELPER}{REST}");
        let right = format!("{REST}{many}{HELPER}");
        let found = blocks(&left, &right, &DiffOptions::default());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, 0..4);
    }

    #[test]
    fn many_equal_lines_take_little_time() {
        let line = "the same line of the text again\n";
        let left = format!("{}{REST}", line.repeat(20_000));
        let right = format!("{REST}{}", line.repeat(20_000));
        let hunks = diff(&left, &right, &DiffOptions::default()).hunks;
        let start = std::time::Instant::now();
        moved_blocks(&left, &right, &hunks, &DiffOptions::default());
        // Lines that differ and have no letters
        let signs: String = (0..40_000)
            .map(|i| format!("{i:016b}\n").replace('0', "-").replace('1', "+"))
            .collect();
        let all = Hunk {
            left: 0..40_000,
            right: 0..40_000,
            left_spans: Vec::new(),
            right_spans: Vec::new(),
        };
        assert!(moved_blocks(&signs, &signs, &[all], &DiffOptions::default()).is_empty());
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }
}
