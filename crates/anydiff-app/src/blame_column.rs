//! The author and the date of each line of the two sides of a file comparison.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use anydiff_core::diff::line_changes;
use anydiff_core::history::blame;
use anydiff_core::{Blame, BlameCommit, DiffOptions, Locator, Source};

use crate::editor::Editor;

/// Digits of the text that the column is as wide as.
pub const WIDTH_IN_DIGITS: f32 = 22.0;

/// The blame of one side.
struct Side {
    job: Option<Receiver<Result<Blame, String>>>,
    /// The text that the blame is of.
    text: Arc<str>,
    blame: Result<Blame, String>,
    /// The commit of each line of the text of the editor at `version`.
    lines: Vec<Option<u32>>,
    version: u64,
}

/// The blame of both sides. Dropping it ends the search.
pub struct BlameColumns {
    sides: [Option<Side>; 2],
    stop: Arc<AtomicBool>,
}

impl Drop for BlameColumns {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl BlameColumns {
    /// Starts to look for the commits of the lines. A side without an editor has no file.
    pub fn start(
        locators: &[Locator; 2],
        editors: [Option<&Editor>; 2],
        ctx: &egui::Context,
    ) -> BlameColumns {
        let stop = Arc::new(AtomicBool::new(false));
        let side = |index: usize| {
            let text: Arc<str> = editors[index]?.text().into();
            let (sender, receiver) = channel();
            let (locator, job_text) = (locators[index].clone(), Arc::clone(&text));
            let (ctx, stop) = (ctx.clone(), Arc::clone(&stop));
            std::thread::spawn(move || {
                let go_on = || !stop.load(Ordering::Relaxed);
                let found = Source::open(&locator).and_then(|s| blame(&s, &job_text, &go_on));
                let _ = sender.send(found.map_err(|error| error.to_string()));
                ctx.request_repaint();
            });
            Some(Side {
                job: Some(receiver),
                text,
                blame: Ok(Blame::default()),
                lines: Vec::new(),
                version: u64::MAX,
            })
        };
        BlameColumns {
            sides: [side(0), side(1)],
            stop,
        }
    }

    /// Takes what the search found, and follows the edits. Returns the error if no side has a
    /// blame.
    pub fn update(&mut self, editors: [&Editor; 2]) -> Option<String> {
        let mut errors = Vec::new();
        for (side, editor) in self.sides.iter_mut().zip(editors) {
            let Some(side) = side else {
                continue;
            };
            if let Some(job) = &side.job
                && let Ok(blame) = job.try_recv()
            {
                side.job = None;
                side.version = u64::MAX;
                side.blame = blame;
            }
            if side.job.is_none() && side.version != editor.version() {
                side.version = editor.version();
                side.follow(editor.text());
            }
            errors.push(side.blame.as_ref().err());
        }
        let first = errors.first().copied().flatten()?;
        errors.iter().all(Option::is_some).then(|| first.clone())
    }

    pub fn is_loading(&self, side: usize) -> bool {
        self.sides[side]
            .as_ref()
            .is_some_and(|side| side.job.is_some())
    }

    /// True if the column of a side is on the screen.
    pub fn is_shown(&self, side: usize) -> bool {
        self.sides[side]
            .as_ref()
            .is_some_and(|side| side.job.is_some() || side.blame.is_ok())
    }

    /// The commit of a line. None for a line that is in no commit.
    pub fn commit(&self, side: usize, line: usize) -> Option<&BlameCommit> {
        let side = self.sides[side].as_ref()?;
        let index = (*side.lines.get(line)?)?;
        side.blame.as_ref().ok()?.commits.get(index as usize)
    }

    /// The versions of the file before and after the commit of a line.
    pub fn versions(&self, side: usize, line: usize) -> Option<[Locator; 2]> {
        let commit = self.commit(side, line)?;
        let root = &self.sides[side].as_ref()?.blame.as_ref().ok()?.root;
        let old_path = commit.old_path.as_deref().unwrap_or(&commit.path);
        Some(crate::history_panel::commit_versions(
            root,
            &commit.commit,
            old_path,
            &commit.path,
        ))
    }
}

impl Side {
    /// Gives the lines of `text` the commits of the equal lines of the text of the blame.
    fn follow(&mut self, text: &str) {
        let Ok(blame) = &self.blame else {
            return;
        };
        self.lines.clear();
        let mut old = 0;
        for (before, after) in line_changes(&self.text, text, &DiffOptions::default()) {
            self.lines
                .extend_from_slice(&blame.lines[old..before.start as usize]);
            self.lines.resize(after.end as usize, None);
            old = before.end as usize;
        }
        self.lines.extend_from_slice(&blame.lines[old..]);
    }
}
