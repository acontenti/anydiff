use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use gix::bstr::ByteSlice;
use gix::object::tree::EntryKind;
use gix::{ObjectId, ThreadSafeRepository};

use crate::compare::{CompareOptions, Pair, Status, compare_trees};
use crate::locator::Locator;
use crate::source::{Entry, NodeKind, Source, git_err, node_kind, tree_files};
use crate::{Error, Result};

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

/// A commit that changed the file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub commit: CommitInfo,
    /// Path of the file or folder in this commit, relative to the working tree. Empty for the root folder.
    pub path: String,
    /// Changes against the first parent, with paths relative to the working tree.
    /// A file has one change. A folder has one change per changed file.
    pub changes: Vec<Pair>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
/// A source on disk starts at `HEAD`. Each commit is compared with its parents.
/// A commit with the same content as one of its parents at the same path is skipped,
/// and only that parent is followed, as in `git log`.
/// When the path does not exist in a parent, a rename is searched in the whole commit,
/// with the same rules as `compare`. A folder follows the old folder that most of its moved files come from.
pub fn history(source: &Source, options: &HistoryOptions) -> Result<Vec<HistoryEntry>> {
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
    let walker = Walker {
        repo,
        local: repo.to_thread_local(),
        is_dir: source.kind() == NodeKind::Dir,
        options,
        commits: RefCell::default(),
        lookups: RefCell::default(),
    };
    walker.run(start, path.to_string())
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
}

/// Kind and id of a file or folder in a tree.
type Target = (EntryKind, ObjectId);

#[derive(Clone)]
struct CommitData {
    time: i64,
    tree: ObjectId,
    parents: Vec<ObjectId>,
}

impl Walker<'_> {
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
                commit: commit_info(&commit)?,
                path: path.clone(),
                changes,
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
            time: commit.time().map_err(git_err)?.seconds,
            tree: commit.tree_id().map_err(git_err)?.detach(),
            parents: commit.parent_ids().map(|id| id.detach()).collect(),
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
        let found = self.local.find_tree(tree).map_err(git_err)?;
        let entry = found.lookup_entry_by_path(path).map_err(git_err)?;
        let result = entry.map(|e| (e.mode().kind(), e.object_id()));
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
        let moved = comparison
            .pairs
            .iter()
            .filter(|p| matches!(p.status, Status::Moved | Status::MovedModified));
        if !self.is_dir {
            return Ok(moved
                .filter(|p| p.right.as_ref().is_some_and(|e| e.path == path))
                .find_map(|p| p.left.as_ref().map(|e| e.path.clone())));
        }

        let prefix = format!("{path}/");
        let mut votes: HashMap<String, usize> = HashMap::new();
        for pair in moved {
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
        let Some((old_folder, count)) = votes
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        else {
            return Ok(None);
        };
        let (_, folder_id) = self
            .lookup(tree, path)?
            .expect("folder exists in this commit");
        let files = tree_files(&self.local, folder_id, "")?.len();
        let is_folder_in_parent = self
            .lookup(parent_tree, &old_folder)?
            .is_some_and(|(kind, _)| kind == EntryKind::Tree);
        Ok((count * 2 >= files && is_folder_in_parent).then_some(old_folder))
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
            };
            let Some((old_path, old_kind, old_id)) = old else {
                return Ok(vec![Pair {
                    left: None,
                    right: Some(right),
                    status: Status::OnlyRight,
                    similarity: None,
                }]);
            };
            let left = Entry {
                path: old_path.to_string(),
                kind: node_kind(old_kind),
                id: Some(old_id),
            };
            let (status, similarity) = match (old_path == path, old_id == target) {
                (true, _) => (Status::Modified, None),
                (false, true) => (Status::Moved, None),
                (false, false) => (Status::MovedModified, self.similarity(old_id, target)?),
            };
            return Ok(vec![Pair {
                left: Some(left),
                right: Some(right),
                status,
                similarity,
            }]);
        }

        let prefix = |base: &str, rel: &str| {
            if base.is_empty() {
                rel.to_string()
            } else {
                format!("{base}/{rel}")
            }
        };
        let Some((old_path, _, old_id)) = old else {
            return Ok(tree_files(&self.local, target, &prefix(path, ""))?
                .into_iter()
                .map(|entry| Pair {
                    left: None,
                    right: Some(entry),
                    status: Status::OnlyRight,
                    similarity: None,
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
                        }),
                );
            }
            pairs.sort_by(|a, b| a.path().cmp(b.path()));
        }
        Ok(pairs
            .into_iter()
            .filter(|pair| moved_folder || pair.status != Status::Equal)
            .map(|mut pair| {
                if pair.status == Status::Equal {
                    pair.status = Status::Moved;
                }
                if let Some(left) = &mut pair.left {
                    left.path = prefix(old_path, &left.path);
                }
                if let Some(right) = &mut pair.right {
                    right.path = prefix(path, &right.path);
                }
                pair
            })
            .collect())
    }

    fn similarity(&self, old: ObjectId, new: ObjectId) -> Result<Option<u8>> {
        use crate::similarity::{Fingerprint, normalize};
        let read =
            |id| -> Result<Vec<u8>> { Ok(self.local.find_blob(id).map_err(git_err)?.take_data()) };
        let (a, b) = (read(old)?, read(new)?);
        let score = Fingerprint::new(&normalize(&a)).similarity(&Fingerprint::new(&normalize(&b)));
        Ok(Some(score))
    }
}

fn commit_info(commit: &gix::Commit<'_>) -> Result<CommitInfo> {
    let author = commit.author().map_err(git_err)?;
    let time = author.time().map_err(git_err)?;
    let summary = commit
        .message()
        .map_err(git_err)?
        .summary()
        .to_str_lossy()
        .into_owned();
    Ok(CommitInfo {
        id: commit.id,
        parents: commit.parent_ids().map(|id| id.detach()).collect(),
        author_name: author.name.to_str_lossy().trim().to_string(),
        author_email: author.email.to_str_lossy().trim().to_string(),
        time: time.seconds,
        offset: time.offset,
        summary,
    })
}
