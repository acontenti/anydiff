//! The commit that each line of a file comes from.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::content::{Content, decode};
use crate::diff::{DiffOptions, line_changes, split_lines};
use crate::locator::Rev;

/// A commit that lines of a file come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameCommit {
    pub commit: CommitInfo,
    /// Path of the file in this commit, relative to the working tree.
    pub path: String,
    /// Path in the first parent. None if the file was not there.
    pub old_path: Option<String>,
}

/// The commit of each line of a text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Blame {
    /// The working tree that the paths are relative to.
    pub root: PathBuf,
    pub commits: Vec<BlameCommit>,
    /// The index in `commits` for each line. None for a line that is in no commit.
    pub lines: Vec<Option<u32>>,
}

/// Lines of the blamed text that are in a version of the file, in the same order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Region {
    /// The first line in the blamed text.
    line: u32,
    /// The first line in the version.
    here: u32,
    len: u32,
}

/// A version of the file, and the lines that come from it or from a commit before it.
struct Suspect {
    text: Arc<str>,
    regions: Vec<Region>,
}

/// Splits `regions` of a version into the lines that `changes` has and the lines that are equal
/// before it, moved to their places there. `changes` are the changed lines before and here.
fn split(regions: &[Region], changes: &[(Range<u32>, Range<u32>)]) -> (Vec<Region>, Vec<Region>) {
    let (mut kept, mut passed) = (Vec::new(), Vec::new());
    for region in regions {
        let end = region.here + region.len;
        let mut here = region.here;
        // The first change that ends after the start of the region
        let first = changes.partition_point(|(_, new)| new.end <= here);
        // How far the equal lines after the changes so far are moved
        let mut shift = match first.checked_sub(1).map(|index| &changes[index]) {
            Some((old, new)) => i64::from(old.end) - i64::from(new.end),
            None => 0,
        };
        let part = |from: u32, to: u32, shift: i64| Region {
            line: region.line + from - region.here,
            here: (i64::from(from) + shift) as u32,
            len: to - from,
        };
        for (old, new) in &changes[first..] {
            if here >= end || new.start >= end {
                break;
            }
            if new.start > here {
                passed.push(part(here, new.start, shift));
                here = new.start;
            }
            let to = new.end.min(end);
            if to > here {
                kept.push(part(here, to, 0));
                here = to;
            }
            shift = i64::from(old.end) - i64::from(new.end);
        }
        if here < end {
            passed.push(part(here, end, shift));
        }
    }
    (kept, passed)
}

/// Finds the commit of each line of `text`, the text of `source` with the edits that are not
/// saved. The lines of a source on disk or in the index come from `HEAD`, during a merge also from
/// the commits that are merged, or from no commit. Lines are followed through the renames of the
/// file, also those that are not committed, and through every parent of a merge. A change of the
/// line ending alone does not count. `go_on` is asked before each commit: false ends the search
/// with an error.
pub fn blame(source: &Source, text: &str, go_on: &dyn Fn() -> bool) -> Result<Blame> {
    let unsupported = || Error::Unsupported("blame needs a file in a Git repository".to_string());
    let (repo, rel) = discover(&source.locator().path)?;
    let root = repo.workdir().ok_or_else(unsupported)?;
    let root = dunce::canonicalize(root).unwrap_or(root.to_path_buf());
    let repo = repo.into_sync();
    let options = HistoryOptions::default();
    let walker = Walker::new(&repo, false, &options)?;
    let starts: Vec<(ObjectId, String)> = match source.commit_path() {
        Some((_, commit, path)) => vec![(commit, path.to_string())],
        None => uncommitted_starts(&walker.local, source.locator())
            .into_iter()
            .map(|commit| (commit, rel.clone()))
            .collect(),
    };
    let total = split_lines(text).len() as u32;
    let mut blame = Blame {
        root,
        commits: Vec::new(),
        lines: vec![None; total as usize],
    };

    let mut queue = BinaryHeap::new();
    let mut suspects: HashMap<(ObjectId, String), Suspect> = HashMap::new();
    let mut order = 0;
    let mut add = |queue: &mut BinaryHeap<Queued>,
                   suspects: &mut HashMap<(ObjectId, String), Suspect>,
                   id: ObjectId,
                   path: String,
                   text: Arc<str>,
                   regions: Vec<Region>|
     -> Result<()> {
        if regions.is_empty() {
            return Ok(());
        }
        if let Some(suspect) = suspects.get_mut(&(id, path.clone())) {
            suspect.regions.extend(regions);
            return Ok(());
        }
        suspects.insert((id, path.clone()), Suspect { text, regions });
        order += 1;
        let time = walker.commit_data(id)?.time;
        queue.push(Queued {
            time,
            order,
            id,
            path,
        });
        Ok(())
    };
    let compare = DiffOptions::default();
    // The lines that no start has yet
    let mut rest = vec![Region {
        line: 0,
        here: 0,
        len: total,
    }];
    for (commit, mut path) in starts {
        let tree = walker.commit_data(commit)?.tree;
        let mut found = walker.lookup(tree, &path)?;
        if found.is_none()
            && source.commit_id().is_none()
            && let Some(old) = path_before(&blame.root, commit, &path, source.disk_path().is_some())
        {
            found = walker.lookup(tree, &old)?;
            path = old;
        }
        let Some((kind, id)) = found else {
            continue;
        };
        let Some(committed) = walker.text(kind, id)? else {
            continue;
        };
        let changes = line_changes(&committed, text, &compare);
        let (kept, regions) = split(&rest, &changes);
        rest = kept;
        add(&mut queue, &mut suspects, commit, path, committed, regions)?;
    }

    while let Some(Queued { id, path, .. }) = queue.pop() {
        if !go_on() {
            return Err(Error::Unsupported("the search was stopped".to_string()));
        }
        let Some(Suspect { text, mut regions }) = suspects.remove(&(id, path.clone())) else {
            continue;
        };
        let data = walker.commit_data(id)?;
        let Some((_, blob)) = walker.lookup(data.tree, &path)? else {
            continue;
        };
        let mut parents = Vec::new();
        for &parent in &data.parents {
            let tree = walker.commit_data(parent)?.tree;
            parents.push((parent, tree, walker.lookup(tree, &path)?));
        }
        // A parent with the same file has every line.
        let same = parents
            .iter()
            .find(|(_, _, found)| found.is_some_and(|(_, id)| id == blob));
        if let Some(&(parent, ..)) = same {
            add(&mut queue, &mut suspects, parent, path, text, regions)?;
            continue;
        }
        let mut old_path = None;
        for (index, (parent, tree, found)) in parents.into_iter().enumerate() {
            // The first parent also gives the path before this commit.
            if regions.is_empty() && index > 0 {
                break;
            }
            let (parent_path, found) = match found {
                Some(found) if found.0 != EntryKind::Tree => (path.clone(), Some(found)),
                _ => match walker.find_old_path(tree, data.tree, &path)? {
                    Some(old) => {
                        let found = walker.lookup(tree, &old)?;
                        (old, found)
                    }
                    None => continue,
                },
            };
            if index == 0 {
                old_path = Some(parent_path.clone());
            }
            let Some((kind, blob)) = found else {
                continue;
            };
            let Some(before) = walker.text(kind, blob)? else {
                continue;
            };
            let (kept, passed) = split(&regions, &line_changes(&before, &text, &compare));
            regions = kept;
            add(
                &mut queue,
                &mut suspects,
                parent,
                parent_path,
                before,
                passed,
            )?;
        }
        if regions.is_empty() {
            continue;
        }
        let index = blame.commits.len() as u32;
        let commit = walker.local.find_commit(id).map_err(git_err)?;
        blame.commits.push(BlameCommit {
            commit: commit_info(&walker.shallow, &commit)?,
            path,
            old_path,
        });
        for region in regions {
            let lines = region.line as usize..(region.line + region.len) as usize;
            blame.lines[lines].fill(Some(index));
        }
    }
    Ok(blame)
}

/// The commits that the lines of a file on disk, in the index or of a conflict can come from.
fn uncommitted_starts(repo: &gix::Repository, locator: &Locator) -> Vec<ObjectId> {
    let commit = |name: &str| Some(repo.rev_parse_single(name).ok()?.detach());
    let head = commit("HEAD");
    let merged = commit("MERGE_HEAD");
    let picked = || commit("CHERRY_PICK_HEAD").or_else(|| commit("REBASE_HEAD"));
    let starts = match locator.rev {
        Some(Rev::Stage(1)) => match (head, merged) {
            (Some(head), Some(merged)) => [
                repo.merge_base(head, merged).ok().map(|id| id.detach()),
                None,
            ],
            _ => [
                commit("CHERRY_PICK_HEAD^")
                    .or_else(|| commit("REBASE_HEAD^"))
                    .or_else(|| commit("REVERT_HEAD")),
                None,
            ],
        },
        Some(Rev::Stage(3)) => [
            merged.or_else(picked).or_else(|| commit("REVERT_HEAD^")),
            None,
        ],
        Some(Rev::Stage(_)) => [head, None],
        _ => [head, merged],
    };
    starts.into_iter().flatten().collect()
}

/// The path in a commit of a file that was renamed since, in the index or on disk. None also if
/// the renames cannot be found, as with a file that another program locks.
fn path_before(root: &Path, commit: ObjectId, path: &str, on_disk: bool) -> Option<String> {
    let before = Source::open(&Locator::at_rev(root, &commit.to_string())).ok()?;
    let index = Locator::at_rev(root, "index");
    let sides = [Some(index), on_disk.then(|| Locator::disk(root))];
    sides.into_iter().flatten().find_map(|side| {
        let now = Source::open(&side).ok()?;
        let comparison = compare(&before, &now, &CompareOptions::default()).ok()?;
        old_file(&comparison.pairs, path)
    })
}

impl Walker<'_> {
    /// The text of a file. None if it is not text, or is not in a partial clone.
    fn text(&self, kind: EntryKind, id: ObjectId) -> Result<Option<Arc<str>>> {
        if matches!(kind, EntryKind::Tree | EntryKind::Commit) {
            return Ok(None);
        }
        let blob = match self.local.find_blob(id) {
            Ok(mut blob) => blob.take_data(),
            Err(error) => match object_err(&self.local, id, error) {
                Error::Missing(_) => return Ok(None),
                error => return Err(error),
            },
        };
        Ok(match decode(blob) {
            Content::Text { text, .. } => Some(text.into()),
            Content::Binary(_) => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(line: u32, here: u32, len: u32) -> Region {
        Region { line, here, len }
    }

    #[test]
    fn regions_split_at_the_changes() {
        // Lines 2..4 are new, line 6 took the place of two lines, and line 9 lost one before it.
        let changes = [(2..2, 2..4), (4..6, 6..7), (8..9, 9..9)];
        let (kept, passed) = split(&[region(0, 0, 12)], &changes);
        assert_eq!(kept, [region(2, 2, 2), region(6, 6, 1)]);
        assert_eq!(
            passed,
            [
                region(0, 0, 2),
                region(4, 2, 2),
                region(7, 6, 2),
                region(9, 9, 3)
            ]
        );
        // Parts of the text, in other places of the blamed text
        let (kept, passed) = split(&[region(10, 3, 2), region(20, 8, 1)], &changes);
        assert_eq!(kept, [region(10, 3, 1)]);
        assert_eq!(passed, [region(11, 2, 1), region(20, 7, 1)]);
    }
}
