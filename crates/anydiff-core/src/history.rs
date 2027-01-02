use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use gix::bstr::ByteSlice;
use gix::object::tree::EntryKind;
use gix::{ObjectId, ThreadSafeRepository};

use crate::compare::{CompareOptions, Pair, PairedBy, Status, compare, compare_trees};
use crate::locator::Locator;
use crate::similarity::normalize;
use crate::source::{
    Entry, NodeKind, Source, discover, git_err, lookup_in_tree, node_kind, object_err, tree_files,
};
use crate::{Error, Result};

mod blame;

pub use blame::{Blame, BlameCommit, blame};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub id: ObjectId,
    pub parents: Vec<ObjectId>,
    pub author_name: String,
    pub author_email: String,
    /// Author time in seconds since the Unix epoch.
    pub time: i64,
    /// Author time zone offset in seconds.
    pub offset: i32,
    /// First line of the message.
    pub summary: String,
}

impl CommitInfo {
    /// The author time in the author's time zone, as `2026-01-31T14:05:09+01:00`.
    pub fn date_time(&self) -> String {
        date_time(self.time, self.offset)
    }
}

/// What a commit has besides its `CommitInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetails {
    /// The whole message, without the line breaks at its end.
    pub message: String,
    pub committer_name: String,
    pub committer_email: String,
    /// The time of the commit, as `CommitInfo::date_time`. Empty if it cannot be read.
    pub committed: String,
}

/// A time in seconds since the Unix epoch, in a time zone with this offset in seconds.
fn date_time(time: i64, offset: i32) -> String {
    let local = time.saturating_add(i64::from(offset));
    let (days, secs) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.unsigned_abs();
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60,
        offset / 3600,
        offset % 3600 / 60
    )
}

/// Converts days since 1970-01-01 to a Gregorian date, with the algorithm of Howard Hinnant.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// A commit that changed the file or folder, or the staged changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// None for the changes staged in the index, against `HEAD`.
    pub commit: Option<CommitInfo>,
    /// Path of the file or folder in this commit, relative to the working tree. Empty for the root folder.
    pub path: String,
    /// Path in the first parent, or in `HEAD` for the staged changes. None if it was not there.
    pub old_path: Option<String>,
    /// Changes against the first parent, or against `HEAD` for the staged changes,
    /// with paths relative to the working tree.
    /// A file has one change. A folder has one change per changed file.
    pub changes: Vec<Pair>,
    /// True if the path is new here, and a partial clone did not have the content of files that
    /// it could come from. The history ends here then, maybe too early.
    pub missing_content: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryOptions {
    /// Stop after this many entries.
    pub max_entries: Option<usize>,
    /// Follow the file or folder to its path before a rename.
    pub follow: bool,
    /// Options for finding renames.
    pub compare: CompareOptions,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        HistoryOptions {
            max_entries: None,
            follow: true,
            compare: CompareOptions::default(),
        }
    }
}

/// Lists the commits that changed a file or folder, newest first by committer time.
///
/// A source on disk starts at `HEAD`. A source in the index starts with the staged changes,
/// if there are any, and goes on at `HEAD`, following a rename in the index.
/// Each commit is compared with its parents.
/// A commit with the same content as one of its parents at the same path is skipped,
/// and only that parent is followed, as in `git log`.
/// When the path does not exist in a parent, a rename is searched in the whole commit,
/// with the same rules as `compare`. A folder follows the old folder that most of its moved files come from.
pub fn history(source: &Source, options: &HistoryOptions) -> Result<Vec<HistoryEntry>> {
    if let Some((repo, path)) = source.index_path() {
        return staged_history(source, repo, path, options);
    }
    let head;
    let source = match source.commit_path() {
        Some(_) => source,
        None if source.disk_path().is_some() => {
            head = Source::open(&Locator::at_rev(&source.locator().path, "HEAD"))?;
            &head
        }
        None => {
            return Err(Error::Unsupported(
                "history needs a commit or a path on disk".to_string(),
            ));
        }
    };
    let (repo, start, path) = source.commit_path().expect("checked above");
    Walker::new(repo, source.kind() == NodeKind::Dir, options)?.run(start, path.to_string())
}

/// The changes of a file or folder on disk that are not staged: against the index, with paths
/// relative to the working tree. A file that Git does not track is a new one.
pub fn unstaged_changes(source: &Source, options: &CompareOptions) -> Result<Vec<Pair>> {
    let path = &source.locator().path;
    let (_, rel) = discover(path)?;
    let index = match Source::open(&Locator::at_rev(path, "index")) {
        Ok(index) if index.kind() == source.kind() => Some(index),
        Ok(_) | Err(Error::NotFound(_)) => None,
        Err(error) => return Err(error),
    };
    let file = |path: String, source: &Source| Entry {
        path,
        kind: source.kind(),
        id: source.git_id(),
        executable: false,
    };
    let new = |right: Entry| Pair {
        left: None,
        right: Some(right),
        status: Status::OnlyRight,
        similarity: None,
        paired_by: None,
    };
    if source.kind() == NodeKind::Dir {
        return Ok(match index {
            Some(index) => relocate(compare(&index, source, options)?.pairs, &rel, &rel),
            None => source
                .list()?
                .into_iter()
                .map(|mut entry| {
                    entry.path = join(&rel, &entry.path);
                    new(entry)
                })
                .collect(),
        });
    }
    let Some(index) = index else {
        return Ok(vec![new(file(rel, source))]);
    };
    let (staged, disk) = (index.read()?, source.read()?);
    if normalize(&staged) == normalize(&disk) {
        return Ok(Vec::new());
    }
    Ok(vec![Pair {
        left: Some(file(rel.clone(), &index)),
        right: Some(file(rel, source)),
        status: Status::Modified,
        similarity: None,
        paired_by: Some(PairedBy::Path),
    }])
}

/// The staged changes of a file or folder in the index, then its history from `HEAD`.
fn staged_history(
    source: &Source,
    repo: &ThreadSafeRepository,
    path: &str,
    options: &HistoryOptions,
) -> Result<Vec<HistoryEntry>> {
    let is_dir = source.kind() == NodeKind::Dir;
    let walker = Walker::new(repo, is_dir, options)?;
    let head = match walker.local.head_commit() {
        Ok(commit) => Some(commit.id),
        Err(_) => None,
    };
    let at = |rev: &str, rel: &str| -> Result<Locator> {
        let root = repo
            .work_dir()
            .ok_or_else(|| Error::Unsupported("history needs a working tree".to_string()))?;
        Ok(Locator::at_rev(root.join(rel), rev))
    };
    let open_at_head = |rel: &str| -> Result<Option<Source>> {
        if head.is_none() {
            return Ok(None);
        }
        match Source::open(&at("HEAD", rel)?) {
            Ok(found) if (found.kind() == NodeKind::Dir) == is_dir => Ok(Some(found)),
            Ok(_) | Err(Error::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    };

    // The path at HEAD: the same path, or the old path of a rename in the index.
    let mut old_path = open_at_head(path)?.map(|_| path.to_string());
    let mut moved_file = None;
    if old_path.is_none() && options.follow && head.is_some() {
        let comparison = compare(
            &Source::open(&at("HEAD", "")?)?,
            &Source::open(&at("index", "")?)?,
            &options.compare,
        )?;
        if is_dir {
            let files = source.list()?.len();
            old_path = old_folder(&comparison.pairs, path, files)
                .filter(|old| open_at_head(old).is_ok_and(|found| found.is_some()));
        } else {
            moved_file = comparison.pairs.into_iter().find(|p| {
                matches!(p.status, Status::Moved | Status::MovedModified)
                    && p.right.as_ref().is_some_and(|e| e.path == path)
            });
            old_path = moved_file
                .as_ref()
                .and_then(|p| p.left.as_ref().map(|e| e.path.clone()));
        }
    }

    let entry = |path: &str, kind: NodeKind, id: Option<ObjectId>| Entry {
        path: path.to_string(),
        kind,
        id,
        executable: false,
    };
    let changes = match (&old_path, is_dir) {
        (Some(old), true) => {
            let before = open_at_head(old)?.expect("the old folder exists at HEAD");
            relocate(compare(&before, source, &options.compare)?.pairs, old, path)
        }
        (Some(_), false) if moved_file.is_some() => moved_file.into_iter().collect(),
        (Some(_), false) => {
            let before = open_at_head(path)?.expect("the file exists at HEAD");
            if before.git_id() == source.git_id() {
                Vec::new()
            } else {
                vec![Pair {
                    left: Some(entry(path, before.kind(), before.git_id())),
                    right: Some(entry(path, source.kind(), source.git_id())),
                    status: Status::Modified,
                    similarity: None,
                    paired_by: Some(PairedBy::Path),
                }]
            }
        }
        (None, true) => source
            .list()?
            .into_iter()
            .map(|mut file| {
                file.path = join(path, &file.path);
                Pair {
                    left: None,
                    right: Some(file),
                    status: Status::OnlyRight,
                    similarity: None,
                    paired_by: None,
                }
            })
            .collect(),
        (None, false) => vec![Pair {
            left: None,
            right: Some(entry(path, source.kind(), source.git_id())),
            status: Status::OnlyRight,
            similarity: None,
            paired_by: None,
        }],
    };

    let mut entries = Vec::new();
    if !changes.is_empty() {
        entries.push(HistoryEntry {
            commit: None,
            path: path.to_string(),
            old_path: old_path.clone(),
            changes,
            missing_content: false,
        });
    }
    if let (Some(head), Some(old)) = (head, old_path) {
        let options = HistoryOptions {
            max_entries: options
                .max_entries
                .map(|max| max.saturating_sub(entries.len())),
            ..options.clone()
        };
        if options.max_entries != Some(0) {
            let walker = Walker::new(repo, is_dir, &options)?;
            entries.extend(walker.run(head, old)?);
        }
    }
    Ok(entries)
}

fn join(base: &str, rel: &str) -> String {
    match (base.is_empty(), rel.is_empty()) {
        (true, _) => rel.to_string(),
        (_, true) => base.to_string(),
        _ => format!("{base}/{rel}"),
    }
}

/// Puts the pairs of a comparison of two folders under their paths, and marks equal files of a moved folder as moved.
fn relocate(pairs: Vec<Pair>, old_path: &str, path: &str) -> Vec<Pair> {
    let moved_folder = old_path != path;
    pairs
        .into_iter()
        .filter(|pair| moved_folder || pair.status != Status::Equal)
        .map(|mut pair| {
            if pair.status == Status::Equal {
                pair.status = Status::Moved;
            }
            if let Some(left) = &mut pair.left {
                left.path = join(old_path, &left.path);
            }
            if let Some(right) = &mut pair.right {
                right.path = join(path, &right.path);
            }
            pair
        })
        .collect()
}

/// The old path of a file that a comparison of the whole repository found moved to `path`.
fn old_file(pairs: &[Pair], path: &str) -> Option<String> {
    pairs
        .iter()
        .filter(|p| matches!(p.status, Status::Moved | Status::MovedModified))
        .filter(|p| p.right.as_ref().is_some_and(|e| e.path == path))
        .find_map(|p| p.left.as_ref().map(|e| e.path.clone()))
}

/// The old folder that most of the moved files of folder `path` come from,
/// if they are at least half of its `files`.
fn old_folder(pairs: &[Pair], path: &str, files: usize) -> Option<String> {
    let prefix = format!("{path}/");
    let mut votes: HashMap<String, usize> = HashMap::new();
    for pair in pairs
        .iter()
        .filter(|p| matches!(p.status, Status::Moved | Status::MovedModified))
    {
        let (Some(left), Some(right)) = (&pair.left, &pair.right) else {
            continue;
        };
        let Some(rel) = right.path.strip_prefix(&prefix) else {
            continue;
        };
        let old_folder = if left.path == rel {
            Some(String::new())
        } else {
            left.path
                .strip_suffix(rel)
                .and_then(|p| p.strip_suffix('/'))
                .map(str::to_string)
        };
        if let Some(old_folder) = old_folder {
            *votes.entry(old_folder).or_default() += 1;
        }
    }
    let (old_folder, count) = votes
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))?;
    (count * 2 >= files).then_some(old_folder)
}

struct Queued {
    time: i64,
    order: u64,
    id: ObjectId,
    path: String,
}

impl Ord for Queued {
    /// Newest commit first. Commits with the same time come out in the order they were queued.
    fn cmp(&self, other: &Self) -> Ordering {
        self.time
            .cmp(&other.time)
            .then(other.order.cmp(&self.order))
    }
}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Queued {}

struct Parent {
    id: ObjectId,
    tree: ObjectId,
    /// Kind and id of the target at the same path in the parent.
    same_path: Option<(EntryKind, ObjectId)>,
}

struct Walker<'a> {
    repo: &'a ThreadSafeRepository,
    local: gix::Repository,
    is_dir: bool,
    options: &'a HistoryOptions,
    /// Committer time, tree and parents of each commit read so far.
    commits: RefCell<HashMap<ObjectId, CommitData>>,
    /// Results of `lookup`. A parent's lookup is reused when the parent is walked.
    lookups: RefCell<HashMap<(ObjectId, String), Option<Target>>>,
    /// The last search for an old path found nothing, and did not have all the content.
    missing_content: Cell<bool>,
    shallow: HashSet<ObjectId>,
}

/// Kind and id of a file or folder in a tree.
type Target = (EntryKind, ObjectId);

#[derive(Clone)]
struct CommitData {
    time: i64,
    tree: ObjectId,
    parents: Vec<ObjectId>,
}

impl<'a> Walker<'a> {
    fn new(
        repo: &'a ThreadSafeRepository,
        is_dir: bool,
        options: &'a HistoryOptions,
    ) -> Result<Self> {
        let local = repo.to_thread_local();
        Ok(Walker {
            repo,
            shallow: shallow_commits(&local)?,
            local,
            is_dir,
            options,
            commits: RefCell::default(),
            lookups: RefCell::default(),
            missing_content: Cell::new(false),
        })
    }

    fn run(&self, start: ObjectId, path: String) -> Result<Vec<HistoryEntry>> {
        let mut entries = Vec::new();
        let mut queue = BinaryHeap::new();
        let mut queued = HashSet::new();
        let mut order = 0;
        let mut push = |queue: &mut BinaryHeap<Queued>, id: ObjectId, path: String| -> Result<()> {
            if queued.insert(id) {
                let time = self.commit_data(id)?.time;
                order += 1;
                queue.push(Queued {
                    time,
                    order,
                    id,
                    path,
                });
            }
            Ok(())
        };
        push(&mut queue, start, path)?;

        while let Some(Queued { id, path, .. }) = queue.pop() {
            if self
                .options
                .max_entries
                .is_some_and(|max| entries.len() >= max)
            {
                break;
            }
            let data = self.commit_data(id)?;
            let tree = data.tree;
            let Some((kind, target)) = self.lookup(tree, &path)? else {
                continue;
            };
            let mut parents = Vec::new();
            for &parent_id in &data.parents {
                let parent_tree = self.commit_data(parent_id)?.tree;
                parents.push(Parent {
                    id: parent_id,
                    tree: parent_tree,
                    same_path: self.lookup(parent_tree, &path)?,
                });
            }
            if let Some(parent) = parents
                .iter()
                .find(|p| p.same_path.is_some_and(|(k, t)| k == kind && t == target))
            {
                push(&mut queue, parent.id, path)?;
                continue;
            }

            let mut parent_paths = Vec::new();
            let mut first_change = None;
            for (i, parent) in parents.iter().enumerate() {
                let same_kind = parent
                    .same_path
                    .is_some_and(|(k, _)| (k == EntryKind::Tree) == self.is_dir);
                let parent_path = if same_kind {
                    Some(path.clone())
                } else if self.options.follow {
                    self.find_old_path(parent.tree, tree, &path)?
                } else {
                    None
                };
                if i == 0 {
                    first_change = Some(parent_path.clone());
                }
                parent_paths.push(parent_path);
            }
            let changes = match (&first_change, parents.first()) {
                (Some(old_path), Some(parent)) => {
                    self.changes(Some((parent.tree, old_path.as_deref())), tree, &path)?
                }
                _ => self.changes(None, tree, &path)?,
            };
            let commit = self.local.find_commit(id).map_err(git_err)?;
            entries.push(HistoryEntry {
                commit: Some(commit_info(&self.shallow, &commit)?),
                path: path.clone(),
                old_path: first_change.flatten(),
                changes,
                missing_content: self.missing_content.take(),
            });
            for (parent, parent_path) in parents.iter().zip(parent_paths) {
                if let Some(parent_path) = parent_path {
                    push(&mut queue, parent.id, parent_path)?;
                }
            }
        }
        Ok(entries)
    }

    fn commit_data(&self, id: ObjectId) -> Result<CommitData> {
        if let Some(data) = self.commits.borrow().get(&id) {
            return Ok(data.clone());
        }
        let commit = self.local.find_commit(id).map_err(git_err)?;
        let data = CommitData {
            // A date that cannot be read does not stop the history.
            time: commit.time().map_or(0, |time| time.seconds),
            tree: commit.tree_id().map_err(git_err)?.detach(),
            parents: parents(&self.shallow, &commit),
        };
        self.commits.borrow_mut().insert(id, data.clone());
        Ok(data)
    }

    /// Kind and id of `path` in a tree. The empty path is the tree itself.
    fn lookup(&self, tree: ObjectId, path: &str) -> Result<Option<(EntryKind, ObjectId)>> {
        if path.is_empty() {
            return Ok(Some((EntryKind::Tree, tree)));
        }
        let key = (tree, path.to_string());
        if let Some(result) = self.lookups.borrow().get(&key) {
            return Ok(*result);
        }
        let found = self
            .local
            .find_tree(tree)
            .map_err(|e| object_err(&self.local, tree, e))?;
        let result = lookup_in_tree(found, path)?;
        self.lookups.borrow_mut().insert(key, result);
        Ok(result)
    }

    /// The path of the target in the parent commit, found through the renames of the whole commit.
    fn find_old_path(
        &self,
        parent_tree: ObjectId,
        tree: ObjectId,
        path: &str,
    ) -> Result<Option<String>> {
        let comparison = compare_trees(
            self.repo,
            parent_tree,
            self.repo,
            tree,
            &self.options.compare,
        )?;
        if !self.is_dir {
            let old = old_file(&comparison.pairs, path);
            self.missing_content
                .set(old.is_none() && comparison.missing_content);
            return Ok(old);
        }
        let (_, folder_id) = self
            .lookup(tree, path)?
            .expect("folder exists in this commit");
        let files = tree_files(&self.local, folder_id, "")?.len();
        let Some(old_folder) = old_folder(&comparison.pairs, path, files) else {
            self.missing_content.set(comparison.missing_content);
            return Ok(None);
        };
        let is_folder_in_parent = self
            .lookup(parent_tree, &old_folder)?
            .is_some_and(|(kind, _)| kind == EntryKind::Tree);
        Ok(is_folder_in_parent.then_some(old_folder))
    }

    /// Changes from the target in the parent at `old_path`, or from nothing, to the target in this commit.
    fn changes(
        &self,
        parent: Option<(ObjectId, Option<&str>)>,
        tree: ObjectId,
        path: &str,
    ) -> Result<Vec<Pair>> {
        let (kind, target) = self
            .lookup(tree, path)?
            .expect("target exists in this commit");
        let old = match parent {
            Some((parent_tree, Some(old_path))) => self
                .lookup(parent_tree, old_path)?
                .map(|(old_kind, old_id)| (old_path, old_kind, old_id)),
            _ => None,
        };

        if !self.is_dir {
            let right = Entry {
                path: path.to_string(),
                kind: node_kind(kind),
                id: Some(target),
                executable: kind == EntryKind::BlobExecutable,
            };
            let Some((old_path, old_kind, old_id)) = old else {
                return Ok(vec![Pair {
                    left: None,
                    right: Some(right),
                    status: Status::OnlyRight,
                    similarity: None,
                    paired_by: None,
                }]);
            };
            let left = Entry {
                path: old_path.to_string(),
                kind: node_kind(old_kind),
                id: Some(old_id),
                executable: old_kind == EntryKind::BlobExecutable,
            };
            let (status, similarity) = match (old_path == path, old_id == target) {
                (true, _) => (Status::Modified, None),
                (false, true) => (Status::Moved, None),
                (false, false) => (Status::MovedModified, self.similarity(old_id, target)?),
            };
            let paired_by = match status {
                Status::Moved => PairedBy::Content,
                Status::MovedModified => PairedBy::Similarity,
                _ => PairedBy::Path,
            };
            return Ok(vec![Pair {
                left: Some(left),
                right: Some(right),
                status,
                similarity,
                paired_by: Some(paired_by),
            }]);
        }

        let Some((old_path, _, old_id)) = old else {
            let base = if path.is_empty() {
                String::new()
            } else {
                format!("{path}/")
            };
            return Ok(tree_files(&self.local, target, &base)?
                .into_iter()
                .map(|entry| Pair {
                    left: None,
                    right: Some(entry),
                    status: Status::OnlyRight,
                    similarity: None,
                    paired_by: None,
                })
                .collect());
        };
        let comparison =
            compare_trees(self.repo, old_id, self.repo, target, &self.options.compare)?;
        let moved_folder = old_path != path;
        let mut pairs = comparison.pairs;
        if moved_folder {
            // Equal files of a renamed folder are moved files.
            for folder in &comparison.equal_folders {
                let (_, id) = self
                    .lookup(target, &folder.path)?
                    .expect("equal folder exists in this commit");
                let base = if folder.path.is_empty() {
                    String::new()
                } else {
                    format!("{}/", folder.path)
                };
                pairs.extend(
                    tree_files(&self.local, id, &base)?
                        .into_iter()
                        .map(|entry| Pair {
                            left: Some(entry.clone()),
                            right: Some(entry),
                            status: Status::Equal,
                            similarity: None,
                            paired_by: Some(PairedBy::Path),
                        }),
                );
            }
            pairs.sort_by(|a, b| a.path().cmp(b.path()));
        }
        Ok(relocate(pairs, old_path, path))
    }

    fn similarity(&self, old: ObjectId, new: ObjectId) -> Result<Option<u8>> {
        use crate::similarity::Fingerprint;
        let read = |id| -> Result<Vec<u8>> {
            let blob = self.local.find_blob(id);
            Ok(blob
                .map_err(|e| object_err(&self.local, id, e))?
                .take_data())
        };
        let (a, b) = match (read(old), read(new)) {
            (Err(Error::Missing(_)), _) | (_, Err(Error::Missing(_))) => return Ok(None),
            (a, b) => (a?, b?),
        };
        let score = Fingerprint::new(&normalize(&a)).similarity(&Fingerprint::new(&normalize(&b)));
        Ok(Some(score))
    }
}

/// The oldest commits of a shallow clone. They have parents that the clone does not have, and count
/// as commits without parents, as in Git. Empty for a full repository.
pub(crate) fn shallow_commits(repo: &gix::Repository) -> Result<HashSet<ObjectId>> {
    let shallow = repo.shallow_commits().map_err(git_err)?;
    Ok(shallow.map_or_else(HashSet::new, |commits| commits.iter().copied().collect()))
}

pub(crate) fn parents(shallow: &HashSet<ObjectId>, commit: &gix::Commit<'_>) -> Vec<ObjectId> {
    if shallow.contains(&commit.id) {
        return Vec::new();
    }
    commit.parent_ids().map(|id| id.detach()).collect()
}

/// `shallow` is what `shallow_commits` gives for the repository.
pub(crate) fn commit_info(
    shallow: &HashSet<ObjectId>,
    commit: &gix::Commit<'_>,
) -> Result<CommitInfo> {
    let (author_name, author_email, summary, time) = match (commit.author(), commit.message()) {
        (Ok(author), Ok(message)) => (
            author.name.to_str_lossy().trim().to_string(),
            author.email.to_str_lossy().trim().to_string(),
            message.summary().to_str_lossy().into_owned(),
            author.time().unwrap_or_default(),
        ),
        // Old tools wrote commits that gix does not read, as with a broken date.
        _ => read_damaged(&commit.data.to_str_lossy()),
    };
    Ok(CommitInfo {
        id: commit.id,
        parents: parents(shallow, commit),
        author_name,
        author_email,
        time: time.seconds,
        offset: time.offset,
        summary,
    })
}

pub(crate) fn commit_details(commit: &gix::Commit<'_>) -> CommitDetails {
    let text = commit.data.to_str_lossy();
    let (header, message) = text.split_once("\n\n").unwrap_or((&text, ""));
    let line = header
        .lines()
        .find_map(|line| line.strip_prefix("committer "));
    let (name, email, time) = signature(line.unwrap_or_default());
    CommitDetails {
        message: message.trim_end().to_string(),
        committer_name: name,
        committer_email: email,
        committed: time.map_or_else(String::new, |time| date_time(time.seconds, time.offset)),
    }
}

/// The name, email and time of an author or committer, as `Name <email> 1700000000 +0100`.
fn signature(line: &str) -> (String, String, Option<gix::date::Time>) {
    let (name, rest) = line.split_once('<').unwrap_or((line, ""));
    let (email, time) = rest.split_once('>').unwrap_or((rest, ""));
    (
        name.trim().to_string(),
        email.trim().to_string(),
        gix::date::parse_header(time.trim()),
    )
}

/// The name and email of the author, the first line of the message and the author time, from the
/// text of a commit.
fn read_damaged(text: &str) -> (String, String, String, gix::date::Time) {
    let (header, message) = text.split_once("\n\n").unwrap_or((text, ""));
    let author = header
        .lines()
        .find_map(|line| line.strip_prefix("author "))
        .unwrap_or_default();
    let (name, email, time) = signature(author);
    let summary = message.trim_start().lines().next().unwrap_or_default();
    (
        name,
        email,
        summary.trim().to_string(),
        time.unwrap_or_default(),
    )
}

#[cfg(test)]
mod date_tests {
    use super::CommitInfo;

    fn commit(time: i64, offset: i32) -> CommitInfo {
        CommitInfo {
            id: gix::ObjectId::from_hex(&[b'0'; 40]).unwrap(),
            parents: Vec::new(),
            author_name: String::new(),
            author_email: String::new(),
            time,
            offset,
            summary: String::new(),
        }
    }

    #[test]
    fn formats_dates() {
        assert_eq!(commit(0, 0).date_time(), "1970-01-01T00:00:00+00:00");
        assert_eq!(
            commit(1_767_225_600, 0).date_time(),
            "2026-01-01T00:00:00+00:00"
        );
        assert_eq!(
            commit(1_709_164_800, 3600).date_time(),
            "2024-02-29T01:00:00+01:00"
        );
        assert!(commit(i64::MAX, 3600).date_time().ends_with("+01:00"));
        assert_eq!(commit(0, -16_200).date_time(), "1969-12-31T19:30:00-04:30");
    }
}
