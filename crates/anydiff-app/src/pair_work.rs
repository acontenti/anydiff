//! Work on the files of a folder comparison on background threads.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use anydiff_core::{Entry, Pair, Source};

/// How many files are read at the same time.
const MAX_THREADS: usize = 4;

/// How often the window shows new results.
const REPAINT: Duration = Duration::from_millis(100);

/// Files that are larger together are left out.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

/// The results of a function for pairs of files, by the index of the pair. They come in any
/// order. Dropping this ends the work.
pub struct PairWork<T> {
    receiver: Receiver<(usize, T)>,
    done: bool,
}

impl<T: Send + 'static> PairWork<T> {
    /// Calls `work` with the bytes of the left and the right file of each pair. A missing file is
    /// empty. A pair with a file that cannot be read is left out, as one that gives None.
    pub fn start(
        sides: [Arc<Source>; 2],
        pairs: Vec<(usize, Pair)>,
        ctx: &egui::Context,
        work: impl Fn(Vec<u8>, Vec<u8>) -> Option<T> + Clone + Send + 'static,
    ) -> PairWork<T> {
        let (sender, receiver) = channel();
        let pairs: Arc<[(usize, Pair)]> = pairs.into();
        let next = Arc::new(AtomicUsize::new(0));
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        for _ in 0..(cores / 2).clamp(1, MAX_THREADS).min(pairs.len()) {
            let (sides, pairs, next) = (sides.clone(), Arc::clone(&pairs), Arc::clone(&next));
            let (sender, ctx, work) = (sender.clone(), ctx.clone(), work.clone());
            std::thread::spawn(move || {
                let readers = [sides[0].reader(), sides[1].reader()];
                while let Some((index, pair)) = pairs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let read = |side: usize, entry: &Option<Entry>| match entry {
                        Some(entry) => readers[side].read(entry).ok(),
                        None => Some(Vec::new()),
                    };
                    let bytes = read(0, &pair.left).zip(read(1, &pair.right));
                    let Some(result) = bytes.and_then(|(left, right)| work(left, right)) else {
                        continue;
                    };
                    if sender.send((*index, result)).is_err() {
                        return;
                    }
                    ctx.request_repaint_after(REPAINT);
                }
                drop(sender);
                ctx.request_repaint_after(REPAINT);
            });
        }
        PairWork {
            receiver,
            done: false,
        }
    }

    /// The results since the last call.
    pub fn ready(&mut self) -> Vec<(usize, T)> {
        let mut results = Vec::new();
        loop {
            match self.receiver.try_recv() {
                Ok(result) => results.push(result),
                Err(TryRecvError::Empty) => return results,
                Err(TryRecvError::Disconnected) => {
                    self.done = true;
                    return results;
                }
            }
        }
    }

    /// True once `ready` gave every result.
    pub fn done(&self) -> bool {
        self.done
    }
}
