//! Counts the added and removed lines of the files of a folder comparison, in the background.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use anydiff_core::content::decode;
use anydiff_core::diff::count_changes;
use anydiff_core::{Content, DiffOptions, Entry, Pair, Source, Status};

/// How many files are read at the same time.
const MAX_THREADS: usize = 4;

/// Files that are larger together are not compared.
const MAX_BYTES: usize = 32 * 1024 * 1024;

/// How often the window shows new counts.
const REPAINT: Duration = Duration::from_millis(100);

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
    receiver: Receiver<(usize, Counted)>,
}

impl LineCounter {
    pub fn start(
        sides: [Arc<Source>; 2],
        pairs: &[Pair],
        options: DiffOptions,
        ctx: &egui::Context,
    ) -> LineCounter {
        let (sender, receiver) = channel();
        let changed = |pair: &Pair| !matches!(pair.status, Status::Equal | Status::Moved);
        let work: Arc<[(usize, Pair)]> = (pairs.iter().cloned().enumerate())
            .filter(|(_, pair)| changed(pair))
            .collect();
        let next = Arc::new(AtomicUsize::new(0));
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        for _ in 0..(cores / 2).clamp(1, MAX_THREADS).min(work.len()) {
            let (sides, work, next) = (sides.clone(), Arc::clone(&work), Arc::clone(&next));
            let (sender, ctx) = (sender.clone(), ctx.clone());
            std::thread::spawn(move || {
                let readers = [sides[0].reader(), sides[1].reader()];
                while let Some((index, pair)) = work.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let read = |side: usize, entry: &Option<Entry>| match entry {
                        Some(entry) => readers[side].read(entry).ok(),
                        None => Some(Vec::new()),
                    };
                    let texts = read(0, &pair.left).zip(read(1, &pair.right));
                    let Some((left, right)) = texts else {
                        continue;
                    };
                    let mut hasher = DefaultHasher::new();
                    (&left, &right).hash(&mut hasher);
                    let counted = Counted {
                        content: hasher.finish(),
                        lines: count(left, right, &options),
                    };
                    if sender.send((*index, counted)).is_err() {
                        return;
                    }
                    ctx.request_repaint_after(REPAINT);
                }
            });
        }
        LineCounter { options, receiver }
    }

    /// What is ready since the last call, by the index of the pair. Files that cannot be read are
    /// left out.
    pub fn ready(&self) -> impl Iterator<Item = (usize, Counted)> {
        self.receiver.try_iter()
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
