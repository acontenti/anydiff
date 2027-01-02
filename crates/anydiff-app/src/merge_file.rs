//! The file of a merge that was saved with changes that wait for a choice.

use std::ops::Range;

use anydiff_core::DiffOptions;
use anydiff_core::diff::{line_changes, split_lines};

/// What the user chose for one side of a merge change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    /// Not chosen yet: the change of this side waits.
    Open,
    /// Its lines were copied into the result.
    Taken,
    /// Left out, or done by an edit of the result. Also a side without a change.
    Closed,
}

/// A change that waited when the file was written.
#[derive(Debug, Clone)]
pub(crate) struct Block {
    pub change: usize,
    pub choices: [Choice; 2],
    /// Its whole lines in the file, in bytes of the text.
    pub range: Range<usize>,
    /// The lines of the result in their place.
    pub result: String,
}

/// The text of the file, which is not the result where changes wait.
#[derive(Debug, Clone)]
pub(crate) struct Written {
    pub text: String,
    pub blocks: Vec<Block>,
}

/// The result after another program changed the file.
#[derive(Debug)]
pub(crate) struct Followed {
    pub result: String,
    /// The changes that wait, with their choices and their place in the result.
    pub open: Vec<(usize, [Choice; 2], Range<usize>)>,
    /// The changes whose lines are different in the file. They keep those of the file.
    pub closed: Vec<usize>,
    pub written: Written,
}

/// The byte where each line starts, and the end of the text.
fn line_starts(text: &str) -> Vec<usize> {
    let mut at = 0;
    let mut starts = vec![0];
    for line in split_lines(text) {
        at += line.len();
        starts.push(at);
    }
    starts
}

impl Written {
    /// Puts what another program changed in the file into the result.
    pub fn follow(&self, disk: String) -> Followed {
        let options = DiffOptions {
            ignore_line_endings: false,
            ..DiffOptions::default()
        };
        let changes = line_changes(&self.text, &disk, &options);
        let (old_starts, starts) = (line_starts(&self.text), line_starts(&disk));
        let line_of = |byte: usize| old_starts.partition_point(|&start| start < byte) as u32;
        let (mut result, mut at) = (String::with_capacity(disk.len()), 0);
        let (mut open, mut closed, mut blocks) = (Vec::new(), Vec::new(), Vec::new());
        for block in &self.blocks {
            let lines = line_of(block.range.start)..line_of(block.range.end);
            let touched = |old: &Range<u32>| old.start < lines.end && lines.start < old.end;
            if changes.iter().any(|(old, _)| touched(old)) {
                closed.push(block.change);
                continue;
            }
            let before = changes.iter().filter(|(old, _)| old.end <= lines.start);
            let moved: i64 = before
                .map(|(old, new)| new.len() as i64 - old.len() as i64)
                .sum();
            let place = |line: u32| starts[(i64::from(line) + moved) as usize];
            let range = place(lines.start)..place(lines.end);
            result.push_str(&disk[at..range.start]);
            at = range.end;
            let start = result.len();
            result.push_str(&block.result);
            // Another program can have added lines after the end of the file.
            if at < disk.len() && !block.result.is_empty() && !block.result.ends_with(['\n', '\r'])
            {
                result.push_str(if disk.contains("\r\n") { "\r\n" } else { "\n" });
            }
            open.push((block.change, block.choices, start..result.len()));
            blocks.push(Block {
                range,
                result: result[start..].to_string(),
                ..block.clone()
            });
        }
        result.push_str(&disk[at..]);
        Followed {
            result,
            open,
            closed,
            written: Written { text: disk, blocks },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_of_another_program_go_into_the_result() {
        let block = |change: usize, range: Range<usize>, result: &str| Block {
            change,
            choices: [Choice::Open; 2],
            range,
            result: result.to_string(),
        };
        let first = "<<<<<<< l\nL\n=======\nR\n>>>>>>> r\n";
        let text = format!("a\n{first}b\nnew\nc\n");
        let end = 2 + first.len();
        let written = Written {
            blocks: vec![block(0, 2..end, "base\n"), block(1, end + 2..end + 6, "")],
            text: text.clone(),
        };
        let follow = |disk: &str| {
            let followed = written.follow(disk.to_string());
            let open: Vec<(usize, String)> = followed
                .open
                .iter()
                .map(|(change, _, range)| (*change, followed.result[range.clone()].to_string()))
                .collect();
            (followed.result, open, followed.closed)
        };
        let both = vec![(0, "base\n".to_string()), (1, String::new())];
        assert_eq!(
            follow(&text),
            ("a\nbase\nb\nc\n".to_string(), both.clone(), vec![])
        );
        // Lines before, between and after the blocks
        let edited = format!("top\na\n{first}B\nmore\nnew\nc\nend\n");
        assert_eq!(
            follow(&edited),
            ("top\na\nbase\nB\nmore\nc\nend\n".to_string(), both, vec![])
        );
        // The conflict was resolved by hand, and the added line is gone.
        assert_eq!(
            follow("a\nby hand\nb\nc\n"),
            ("a\nby hand\nb\nc\n".to_string(), vec![], vec![0, 1])
        );
        // A second step starts from the file of the first one.
        let next = written
            .follow(edited)
            .written
            .follow(format!("{first}new\n"));
        assert_eq!(next.result, "base\n");
        assert_eq!(next.open.len(), 2);
    }
}
