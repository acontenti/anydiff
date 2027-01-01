//! Counts the added and removed lines of the files of a folder comparison, in the background.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use anydiff_core::content::decode;
use anydiff_core::diff::count_changes;
use anydiff_core::{Content, DiffOptions, Pair, Source, Status};

use crate::pair_work::{MAX_BYTES, PairWork};

/// Added and removed lines of a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineCounts {
    pub added: u32,
    pub removed: u32,
}

/// What the counter found in the two files of a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counted {
    /// None for a file that is not text.
    pub lines: Option<LineCounts>,
    /// Another number for another content of the two files.
    pub content: u64,
}

/// Counts the lines of the changed files of two folders. Dropping it ends the work.
pub struct LineCounter {
    /// The options that the lines are compared with.
    pub options: DiffOptions,
    work: PairWork<Counted>,
}

impl LineCounter {
    pub fn start(
        sides: [Arc<Source>; 2],
        pairs: &[Pair],
        options: DiffOptions,
        ctx: &egui::Context,
    ) -> LineCounter {
        let changed = |pair: &Pair| !matches!(pair.status, Status::Equal | Status::Moved);
        let pairs = (pairs.iter().cloned().enumerate())
            .filter(|(_, pair)| changed(pair))
            .collect();
        let work = PairWork::start(sides, pairs, ctx, move |left, right| {
            let mut hasher = DefaultHasher::new();
            (&left, &right).hash(&mut hasher);
            Some(Counted {
                content: hasher.finish(),
                lines: count(left, right, &options),
            })
        });
        LineCounter { options, work }
    }

    /// What is ready since the last call, by the index of the pair.
    pub fn ready(&mut self) -> Vec<(usize, Counted)> {
        self.work.ready()
    }
}

fn count(left: Vec<u8>, right: Vec<u8>, options: &DiffOptions) -> Option<LineCounts> {
    if left.len() + right.len() > MAX_BYTES {
        return None;
    }
    match (decode(left), decode(right)) {
        (Content::Text { text: left, .. }, Content::Text { text: right, .. }) => {
            let (added, removed) = count_changes(&left, &right, options);
            Some(LineCounts { added, removed })
        }
        _ => None,
    }
}
