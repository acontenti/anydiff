use std::collections::HashMap;

use gix::ObjectId;
use gix::bstr::ByteSlice;
use gix::object::tree::EntryKind;

use crate::Result;
use crate::source::{Entry, git_err, node_kind, object_err, tree_files};

/// A folder with the same tree id on both sides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqualFolder {
    /// Path relative to the compared folders, without a trailing `/`.
    pub path: String,
    /// Number of files under the folder, recursively.
    pub files: usize,
}

/// The files of two trees that are not inside an equal folder.
pub(crate) struct TreeDiff {
    pub left: Vec<Entry>,
    pub right: Vec<Entry>,
    /// Indexes into `left` and `right` of files with the same path.
    pub same_path: Vec<(usize, usize)>,
    pub equal_folders: Vec<EqualFolder>,
}

pub(crate) struct Item {
    pub name: String,
    pub kind: EntryKind,
    pub id: ObjectId,
}

/// Compares two trees level by level, like `git diff-tree`.
/// A sub-folder with the same tree id on both sides is not opened.
/// The trees can be in different repositories with the same hash kind.
pub(crate) fn diff_trees(
    left_repo: &gix::Repository,
    left_tree: ObjectId,
    right_repo: &gix::Repository,
    right_tree: ObjectId,
) -> Result<TreeDiff> {
    let mut walker = Walker {
        left_repo,
        right_repo,
        out: TreeDiff {
            left: Vec::new(),
            right: Vec::new(),
            same_path: Vec::new(),
            equal_folders: Vec::new(),
        },
    };
    if left_tree == right_tree {
        let files = count_files(left_repo, left_tree)?;
        walker.out.equal_folders.push(EqualFolder {
            path: String::new(),
            files,
        });
    } else {
        walker.walk(left_tree, right_tree, "")?;
    }
    Ok(walker.out)
}

struct Walker<'a> {
    left_repo: &'a gix::Repository,
    right_repo: &'a gix::Repository,
    out: TreeDiff,
}

impl Walker<'_> {
    fn walk(&mut self, left_tree: ObjectId, right_tree: ObjectId, prefix: &str) -> Result<()> {
        let left_items = read_tree(self.left_repo, left_tree)?;
        let right_items = read_tree(self.right_repo, right_tree)?;
        let right_by_name: HashMap<&str, usize> = right_items
            .iter()
            .enumerate()
            .map(|(j, item)| (item.name.as_str(), j))
            .collect();
        let mut right_seen = vec![false; right_items.len()];

        for left in &left_items {
            let path = format!("{prefix}{}", left.name);
            let Some(&j) = right_by_name.get(left.name.as_str()) else {
                self.add_left(left, &path)?;
                continue;
            };
            right_seen[j] = true;
            let right = &right_items[j];
            match (left.kind == EntryKind::Tree, right.kind == EntryKind::Tree) {
                (true, true) if left.id == right.id => {
                    let files = count_files(self.left_repo, left.id)?;
                    self.out.equal_folders.push(EqualFolder { path, files });
                }
                (true, true) => self.walk(left.id, right.id, &format!("{path}/"))?,
                (false, false) => {
                    self.out.left.push(file_entry(left, path.clone()));
                    self.out.right.push(file_entry(right, path));
                    self.out
                        .same_path
                        .push((self.out.left.len() - 1, self.out.right.len() - 1));
                }
                _ => {
                    self.add_left(left, &path)?;
                    self.add_right(right, &path)?;
                }
            }
        }
        for (right, seen) in right_items.iter().zip(right_seen) {
            if !seen {
                let path = format!("{prefix}{}", right.name);
                self.add_right(right, &path)?;
            }
        }
        Ok(())
    }

    fn add_left(&mut self, item: &Item, path: &str) -> Result<()> {
        if item.kind == EntryKind::Tree {
            let files = tree_files(self.left_repo, item.id, &format!("{path}/"))?;
            self.out.left.extend(files);
        } else {
            self.out.left.push(file_entry(item, path.to_string()));
        }
        Ok(())
    }

    fn add_right(&mut self, item: &Item, path: &str) -> Result<()> {
        if item.kind == EntryKind::Tree {
            let files = tree_files(self.right_repo, item.id, &format!("{path}/"))?;
            self.out.right.extend(files);
        } else {
            self.out.right.push(file_entry(item, path.to_string()));
        }
        Ok(())
    }
}

fn file_entry(item: &Item, path: String) -> Entry {
    Entry {
        path,
        kind: node_kind(item.kind),
        id: Some(item.id),
        executable: item.kind == EntryKind::BlobExecutable,
    }
}

pub(crate) fn read_tree(repo: &gix::Repository, id: ObjectId) -> Result<Vec<Item>> {
    let tree = repo.find_tree(id).map_err(|e| object_err(repo, id, e))?;
    let decoded = tree.decode().map_err(git_err)?;
    Ok(decoded
        .entries
        .iter()
        .map(|entry| Item {
            name: entry.filename.to_str_lossy().into_owned(),
            kind: entry.mode.kind(),
            id: entry.oid.to_owned(),
        })
        .collect())
}

/// Number of files under a tree, recursively.
fn count_files(repo: &gix::Repository, id: ObjectId) -> Result<usize> {
    let mut count = 0;
    let mut stack = vec![id];
    while let Some(id) = stack.pop() {
        let tree = repo.find_tree(id).map_err(|e| object_err(repo, id, e))?;
        for entry in tree.decode().map_err(git_err)?.entries {
            if entry.mode.is_tree() {
                stack.push(entry.oid.to_owned());
            } else {
                count += 1;
            }
        }
    }
    Ok(count)
}
