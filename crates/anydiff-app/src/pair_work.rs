//! Work on the files of a folder comparison on background threads.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use anydiff_core::{Entry, Pair, Source};

/// How many files are read at the same time.
const MAX_THREADS: usize = 4;

/// How often the window shows new results.
const REPAINT: Duration = Duration::from_millis(100);

/// Files that are larger together are left out.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// The results of a function for pairs of files, by the index of the pair. They come in any
/// order. Dropping this ends the work.
pub struct PairWork<T> {
    receiver: Receiver<(usize, T)>,
    done: bool,
    stop: Arc<AtomicBool>,
}

impl<T> Drop for PairWork<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl<T: Send + 'static> PairWork<T> {
    /// Calls `work` with the bytes of the left and the right file of each pair. A missing file is
    /// empty. A pair with a file that cannot be read is left out, as one that gives None.
    /// Files that are larger than `MAX_BYTES` together are not read. `large` gets a number that is
    /// another one when they change.
    pub fn start(
        sides: [Arc<Source>; 2],
        pairs: Vec<(usize, Pair)>,
        ctx: &egui::Context,
        work: impl Fn(Vec<u8>, Vec<u8>) -> Option<T> + Clone + Send + 'static,
        large: fn(u64) -> Option<T>,
    ) -> PairWork<T> {
        let (sender, receiver) = channel();
        let pairs: Arc<[(usize, Pair)]> = pairs.into();
        let next = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        for _ in 0..(cores / 2).clamp(1, MAX_THREADS).min(pairs.len()) {
            let (sides, pairs, next) = (sides.clone(), Arc::clone(&pairs), Arc::clone(&next));
            let (sender, ctx, work) = (sender.clone(), ctx.clone(), work.clone());
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                let readers = [sides[0].reader(), sides[1].reader()];
                while let Some((index, pair)) = pairs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let size = |side: usize, entry: &Option<Entry>| {
                        let size = entry.as_ref().and_then(|entry| readers[side].size(entry));
                        size.unwrap_or(0)
                    };
                    if size(0, &pair.left).saturating_add(size(1, &pair.right)) > MAX_BYTES {
                        let sizes = [size(0, &pair.left), size(1, &pair.right)];
                        let stamp = stamp(&sides, pair, sizes);
                        if let Some(result) = large(stamp)
                            && sender.send((*index, result)).is_err()
                        {
                            return;
                        }
                        continue;
                    }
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
            stop,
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

/// A number for the sizes, the ids and the times of change of two files.
fn stamp(sides: &[Arc<Source>; 2], pair: &Pair, sizes: [u64; 2]) -> u64 {
    let mut hasher = DefaultHasher::new();
    sizes.hash(&mut hasher);
    for (side, entry) in sides.iter().zip([&pair.left, &pair.right]) {
        let Some(entry) = entry else {
            continue;
        };
        entry.id.hash(&mut hasher);
        let path = side.disk_path().map(|root| root.join(&entry.path));
        let time = path.and_then(|path| path.metadata().ok()?.modified().ok());
        time.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use anydiff_core::{CompareOptions, Locator, compare::compare};
    use anydiff_testutil::TestRepo;

    use super::*;

    #[test]
    fn work_that_is_dropped_ends() {
        let repo = TestRepo::new();
        for i in 0..200 {
            repo.write(&format!("a/{i}.txt"), "1\n");
            repo.write(&format!("b/{i}.txt"), "2\n");
        }
        let open = |name: &str| Source::open(&Locator::disk(repo.path().join(name))).unwrap();
        let (left, right) = (open("a"), open("b"));
        let pairs = compare(&left, &right, &CompareOptions::default())
            .unwrap()
            .pairs;
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        let work = PairWork::<()>::start(
            [Arc::new(left), Arc::new(right)],
            pairs.into_iter().enumerate().collect(),
            &egui::Context::default(),
            move |_, _| {
                seen.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(5));
                None
            },
            |_| None,
        );
        std::thread::sleep(Duration::from_millis(30));
        drop(work);
        std::thread::sleep(Duration::from_millis(50));
        let after = count.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(count.load(Ordering::Relaxed), after);
        assert!(after < 200, "{after}");
    }
}
