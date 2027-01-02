use std::collections::{BinaryHeap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gix::ObjectId;
use gix::bstr::ByteSlice;
use gix::object::tree::EntryKind;
use gix::revision::walk::Sorting;
use gix::traverse::commit::simple::CommitTimeOrder;

use crate::compare::{CompareOptions, Pair, Status, compare_trees};
use crate::history::{
    CommitDetails, CommitInfo, commit_details, commit_info, parents, shallow_commits,
};
use crate::source::{discover, find_revision, git_err, tree_files};
use crate::{Error, Result};

/// A Git repository with a working tree, to list the branches, tags and commits a side can show.
pub struct Repository {
    repo: gix::ThreadSafeRepository,
    root: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Branch,
    Remote,
    Tag,
}

/// A branch, remote branch or tag, and the commit it points to.
#[derive(Debug, Clone)]
pub struct Reference {
    /// Short name, as `main`, `origin/main` or `v1.0`.
    pub name: String,
    pub kind: RefKind,
    pub commit: CommitInfo,
}

/// A file that a merge, a rebase or a similar command left with a conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Path relative to the working tree, with `/`.
    pub path: String,
    /// The blobs of the base, ours and theirs. None where the file does not exist.
    pub stages: [Option<ObjectId>; 3],
    /// False if a version is a symbolic link or a submodule.
    pub is_file: bool,
}

impl Conflict {
    pub fn has_both_sides(&self) -> bool {
        self.stages[1].is_some() && self.stages[2].is_some()
    }

    /// The state of the file, as `git status` names it.
    pub fn state(&self) -> &'static str {
        match self.stages.map(|stage| stage.is_some()) {
            [true, true, true] => "both modified",
            [false, true, true] => "both added",
            [true, true, false] => "deleted by them",
            [true, false, true] => "deleted by us",
            [false, true, false] => "added by us",
            [false, false, true] => "added by them",
            [_, false, false] => "both deleted",
        }
    }
}

impl Repository {
    /// False if a file on disk is as the command that left the conflicts wrote it. Git writes the
    /// message of the commit after the files. True if that cannot be known.
    pub fn is_edited_since_conflict(&self, path: &Path) -> bool {
        let message = self.repo.to_thread_local().git_dir().join("MERGE_MSG");
        let time = |path: &Path| path.metadata().and_then(|file| file.modified()).ok();
        match (time(path), time(&message)) {
            (Some(file), Some(message)) => file > message + Duration::from_secs(1),
            _ => true,
        }
    }

    /// The files with a conflict, sorted by path.
    pub fn conflicts(&self) -> Result<Vec<Conflict>> {
        let repo = self.repo.to_thread_local();
        let index = repo.index_or_empty().map_err(git_err)?;
        let mut conflicts: Vec<Conflict> = Vec::new();
        for entry in index.entries() {
            let stage = entry.stage_raw() as usize;
            if stage == 0 {
                continue;
            }
            let path = entry.path(&index).to_str_lossy().into_owned();
            // The versions of a file are next to each other.
            if conflicts.last().is_none_or(|last| last.path != path) {
                conflicts.push(Conflict {
                    path,
                    stages: [None; 3],
                    is_file: true,
                });
            }
            if let Some(conflict) = conflicts.last_mut() {
                let kind = entry.mode.to_tree_entry_mode().map(|mode| mode.kind());
                conflict.stages[stage - 1] = Some(entry.id);
                conflict.is_file &=
                    matches!(kind, Some(EntryKind::Blob | EntryKind::BlobExecutable));
            }
        }
        Ok(conflicts)
    }

    /// The repository that contains `path`, and the path relative to its working tree with `/`.
    /// The path does not need to exist.
    pub fn discover(path: &Path) -> Result<(Repository, String)> {
        let (repo, rel) = discover(path)?;
        let root = repo
            .workdir()
            .map(|dir| dunce::canonicalize(dir).unwrap_or(dir.to_path_buf()))
            .ok_or_else(|| Error::NoRepository(path.to_path_buf()))?;
        Ok((
            Repository {
                repo: repo.into_sync(),
                root,
            },
            rel,
        ))
    }

    /// The working tree.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The branch that `HEAD` points to. None if `HEAD` is detached.
    pub fn head_branch(&self) -> Option<String> {
        let name = self.repo.to_thread_local().head_name().ok()??;
        Some(name.shorten().to_string())
    }

    /// The commit of `HEAD`. None before the first commit.
    pub fn head(&self) -> Option<ObjectId> {
        Some(self.repo.to_thread_local().head_id().ok()?.detach())
    }

    /// The whole message of a commit, and who committed it.
    pub fn details(&self, id: ObjectId) -> Result<CommitDetails> {
        let repo = self.repo.to_thread_local();
        let commit = repo.find_commit(id).map_err(git_err)?;
        Ok(commit_details(&commit))
    }

    /// The files that a commit changed against its first parent, in the whole repository.
    pub fn changes(&self, id: ObjectId) -> Result<Vec<Pair>> {
        let repo = self.repo.to_thread_local();
        let tree = |id: ObjectId| -> Result<ObjectId> {
            let commit = repo.find_commit(id).map_err(git_err)?;
            Ok(commit.tree_id().map_err(git_err)?.detach())
        };
        let commit = repo.find_commit(id).map_err(git_err)?;
        let Some(&parent) = parents(&shallow_commits(&repo)?, &commit).first() else {
            let files = tree_files(&repo, tree(id)?, "")?;
            return Ok(files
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
        let options = CompareOptions::default();
        let mut pairs =
            compare_trees(&self.repo, tree(parent)?, &self.repo, tree(id)?, &options)?.pairs;
        pairs.retain(|pair| pair.status != Status::Equal);
        Ok(pairs)
    }

    /// Local branches, remote branches and tags, in this order.
    /// Each group has the newest commit first. Tags of objects that are not commits are left out.
    pub fn references(&self) -> Result<Vec<Reference>> {
        let repo = self.repo.to_thread_local();
        let shallow = shallow_commits(&repo)?;
        let platform = repo.references().map_err(git_err)?;
        let groups = [
            (RefKind::Branch, platform.local_branches().map_err(git_err)?),
            (
                RefKind::Remote,
                platform.remote_branches().map_err(git_err)?,
            ),
            (RefKind::Tag, platform.tags().map_err(git_err)?),
        ];
        let mut all = Vec::new();
        for (kind, iter) in groups {
            let mut group = Vec::new();
            for reference in iter {
                let mut reference = reference.map_err(|e| Error::Git(e.to_string()))?;
                let name = reference.name().shorten().to_string();
                // The default branch of a remote, as origin/HEAD, repeats another branch
                if kind == RefKind::Remote && name.ends_with("/HEAD") {
                    continue;
                }
                let Ok(commit) = reference.peel_to_commit() else {
                    continue;
                };
                group.push(Reference {
                    name,
                    kind,
                    commit: commit_info(&shallow, &commit)?,
                });
            }
            group.sort_by(|a, b| {
                b.commit
                    .time
                    .cmp(&a.commit.time)
                    .then_with(|| a.name.cmp(&b.name))
            });
            all.extend(group);
        }
        Ok(all)
    }

    /// The commits reachable from `rev`, newest commit time first.
    /// Skips the first `skip` and returns at most `limit`.
    pub fn commits(&self, rev: &str, skip: usize, limit: usize) -> Result<Vec<CommitInfo>> {
        let repo = self.repo.to_thread_local();
        let start = self.resolve(rev)?;
        let walk = repo
            .rev_walk([start])
            .sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst))
            .all();
        let shallow = shallow_commits(&repo)?;
        let ids = walk.map_err(git_err).and_then(|walk| {
            walk.skip(skip)
                .take(limit)
                .map(|info| Ok(info.map_err(git_err)?.id))
                .collect::<Result<Vec<ObjectId>>>()
        });
        let ids = match ids {
            Ok(ids) => ids,
            // The walk stops at a commit that it cannot read in full.
            Err(_) => walk_damaged(&repo, &shallow, start, skip, limit)?,
        };
        ids.into_iter()
            .map(|id| {
                let commit = repo.find_commit(id).map_err(git_err)?;
                commit_info(&shallow, &commit)
            })
            .collect()
    }

    /// The commit that a revision names, as a branch, tag, hash or `HEAD~2`.
    pub fn resolve(&self, rev: &str) -> Result<ObjectId> {
        let repo = self.repo.to_thread_local();
        let bad_rev = |message: String| Error::BadRevision {
            rev: rev.to_string(),
            message,
        };
        let commit = find_revision(&repo, rev)
            .map_err(bad_rev)?
            .object()
            .map_err(git_err)?
            .peel_to_commit()
            .map_err(|e| bad_rev(e.to_string()))?;
        Ok(commit.id)
    }

    /// The commit of a revision with its author, date and message.
    pub fn commit(&self, rev: &str) -> Result<CommitInfo> {
        let id = self.resolve(rev)?;
        let repo = self.repo.to_thread_local();
        let commit = repo.find_commit(id).map_err(git_err)?;
        commit_info(&shallow_commits(&repo)?, &commit)
    }
}

/// The commits reachable from `start`, newest commit time first, reading only the parents and the
/// time of each. A time that cannot be read is 0, as in Git.
fn walk_damaged(
    repo: &gix::Repository,
    shallow: &HashSet<ObjectId>,
    start: ObjectId,
    skip: usize,
    limit: usize,
) -> Result<Vec<ObjectId>> {
    let time = |id: ObjectId| -> Result<i64> {
        let commit = repo.find_commit(id).map_err(git_err)?;
        Ok(commit.time().map_or(0, |time| time.seconds))
    };
    let mut queue = BinaryHeap::from([(time(start)?, start)]);
    let mut seen = HashSet::from([start]);
    let mut ids = Vec::new();
    while ids.len() < skip.saturating_add(limit)
        && let Some((_, id)) = queue.pop()
    {
        ids.push(id);
        let commit = repo.find_commit(id).map_err(git_err)?;
        for parent in parents(shallow, &commit) {
            if seen.insert(parent) {
                queue.push((time(parent)?, parent));
            }
        }
    }
    ids.drain(..skip.min(ids.len()));
    Ok(ids)
}
