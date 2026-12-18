use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use gix::bstr::{BStr, ByteSlice};
use gix::object::tree::EntryKind;
use gix::{ObjectId, ThreadSafeRepository};

use crate::content::{self, Content};
use crate::locator::{Locator, Rev};
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeKind {
    File,
    Dir,
    Symlink,
    Submodule,
}

/// A file inside a folder `Source`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Path relative to the folder, with `/` as separator.
    pub path: String,
    pub kind: NodeKind,
    /// The Git blob id. Only entries read from Git have it.
    pub id: Option<ObjectId>,
}

/// An opened `Locator`: a file or folder on disk, in a commit or in the index.
pub struct Source {
    locator: Locator,
    kind: NodeKind,
    origin: Origin,
}

enum Origin {
    Disk {
        path: PathBuf,
        writable: bool,
    },
    Commit {
        repo: ThreadSafeRepository,
        commit: ObjectId,
        /// Blob or tree id of the path.
        id: ObjectId,
    },
    Index {
        repo: ThreadSafeRepository,
        /// Path relative to the working tree. Empty for the root.
        rel: String,
        /// Blob id for a file. None for a folder.
        id: Option<ObjectId>,
    },
}

impl Source {
    pub fn open(locator: &Locator) -> Result<Source> {
        match &locator.rev {
            None => open_disk(locator),
            Some(rev) => open_git(locator, rev),
        }
    }

    pub fn locator(&self) -> &Locator {
        &self.locator
    }

    pub fn kind(&self) -> NodeKind {
        self.kind
    }

    /// True only for a file or folder on disk that the user can write.
    pub fn is_writable(&self) -> bool {
        matches!(self.origin, Origin::Disk { writable: true, .. })
    }

    /// The absolute path on disk. None for Git sources.
    pub fn disk_path(&self) -> Option<&Path> {
        match &self.origin {
            Origin::Disk { path, .. } => Some(path),
            _ => None,
        }
    }

    /// The commit that a `Rev::Commit` resolved to.
    pub fn commit_id(&self) -> Option<ObjectId> {
        match &self.origin {
            Origin::Commit { commit, .. } => Some(*commit),
            _ => None,
        }
    }

    /// Reads the bytes of a file.
    /// A symlink in Git gives its target path.
    /// A submodule gives the line `Subproject commit <id>`, as `git diff` shows it.
    pub fn read(&self) -> Result<Vec<u8>> {
        if self.kind == NodeKind::Dir {
            return Err(Error::IsDir(self.locator.to_string()));
        }
        let (repo, id) = match &self.origin {
            Origin::Disk { path, .. } => {
                return fs::read(path).map_err(|source| Error::Io {
                    path: path.clone(),
                    source,
                });
            }
            Origin::Commit { repo, id, .. } => (repo, *id),
            Origin::Index { repo, id, .. } => (repo, id.expect("index file has a blob id")),
        };
        if self.kind == NodeKind::Submodule {
            return Ok(format!("Subproject commit {id}\n").into_bytes());
        }
        read_blob(repo, id)
    }

    /// Reads and decodes a file.
    pub fn read_content(&self) -> Result<Content> {
        Ok(content::decode(self.read()?))
    }

    /// Lists every file under a folder, recursively, sorted by path.
    ///
    /// A folder on disk skips `.git` and the files that `.gitignore` and `.ignore` exclude.
    /// The index lists only unconflicted entries.
    pub fn list(&self) -> Result<Vec<Entry>> {
        if self.kind != NodeKind::Dir {
            return Err(Error::NotDir(self.locator.to_string()));
        }
        let mut entries = match &self.origin {
            Origin::Disk { path, .. } => list_disk(path)?,
            Origin::Commit { repo, id, .. } => list_tree(repo, *id)?,
            Origin::Index { repo, rel, .. } => list_index(repo, rel)?,
        };
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }
}

fn open_disk(locator: &Locator) -> Result<Source> {
    let path = &locator.path;
    let meta = fs::metadata(path).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            Error::NotFound(locator.to_string())
        } else {
            Error::Io {
                path: path.clone(),
                source,
            }
        }
    })?;
    let path = dunce::canonicalize(path).map_err(|source| Error::Io {
        path: path.clone(),
        source,
    })?;
    let kind = if meta.is_dir() {
        NodeKind::Dir
    } else {
        NodeKind::File
    };
    Ok(Source {
        locator: locator.clone(),
        kind,
        origin: Origin::Disk {
            path,
            writable: !meta.permissions().readonly(),
        },
    })
}

fn open_git(locator: &Locator, rev: &Rev) -> Result<Source> {
    let (repo, rel) = discover(&locator.path)?;
    let not_found = || Error::NotFound(locator.to_string());
    match rev {
        Rev::Commit(spec) => {
            let (commit_id, kind, id) =
                resolve_in_commit(&repo, spec, &rel)?.ok_or_else(not_found)?;
            Ok(Source {
                locator: locator.clone(),
                kind,
                origin: Origin::Commit {
                    commit: commit_id,
                    id,
                    repo: repo.into_sync(),
                },
            })
        }
        Rev::Index => {
            let index = repo.index_or_empty().map_err(git_err)?;
            let (kind, id) = if rel.is_empty() {
                (NodeKind::Dir, None)
            } else if let Some(entry) = index.entry_by_path(rel.as_bytes().as_bstr()) {
                let kind = entry
                    .mode
                    .to_tree_entry_mode()
                    .map_or(NodeKind::File, |mode| node_kind(mode.kind()));
                (kind, Some(entry.id))
            } else if index
                .prefixed_entries(format!("{rel}/").as_bytes().as_bstr())
                .is_some_and(|entries| !entries.is_empty())
            {
                (NodeKind::Dir, None)
            } else {
                return Err(not_found());
            };
            drop(index);
            Ok(Source {
                locator: locator.clone(),
                kind,
                origin: Origin::Index {
                    repo: repo.into_sync(),
                    rel,
                    id,
                },
            })
        }
    }
}

/// Returns the commit, and the kind and object id of `rel` in it. None if `rel` is not in the commit.
fn resolve_in_commit(
    repo: &gix::Repository,
    spec: &str,
    rel: &str,
) -> Result<Option<(ObjectId, NodeKind, ObjectId)>> {
    let bad_rev = |message: String| Error::BadRevision {
        rev: spec.to_string(),
        message,
    };
    let commit = repo
        .rev_parse_single(spec)
        .map_err(|e| bad_rev(e.to_string()))?
        .object()
        .map_err(git_err)?
        .peel_to_commit()
        .map_err(|e| bad_rev(e.to_string()))?;
    let tree = commit.tree().map_err(git_err)?;
    if rel.is_empty() {
        return Ok(Some((commit.id, NodeKind::Dir, tree.id)));
    }
    let entry = tree.lookup_entry_by_path(rel).map_err(git_err)?;
    Ok(entry.map(|entry| (commit.id, node_kind(entry.mode().kind()), entry.object_id())))
}

/// Finds the repository that contains `path` and the path relative to its working tree.
/// The path itself does not need to exist, so a file deleted from disk can still be read from a commit.
fn discover(path: &Path) -> Result<(gix::Repository, String)> {
    let io_err = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let absolute = std::path::absolute(path).map_err(io_err)?;
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(existing.file_name().unwrap_or_default());
        existing = existing
            .parent()
            .ok_or_else(|| Error::NoRepository(path.to_path_buf()))?;
    }
    let mut full = dunce::canonicalize(existing).map_err(io_err)?;
    let start = if full.is_dir() {
        full.clone()
    } else {
        full.parent().unwrap_or(&full).to_path_buf()
    };
    for name in missing.into_iter().rev() {
        full.push(name);
    }

    let repo = gix::discover(&start).map_err(|_| Error::NoRepository(path.to_path_buf()))?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::NoRepository(path.to_path_buf()))?;
    let workdir = dunce::canonicalize(workdir).map_err(io_err)?;
    let rel = full
        .strip_prefix(&workdir)
        .map_err(|_| Error::NoRepository(path.to_path_buf()))?;

    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(name) => parts.push(
                name.to_str()
                    .ok_or_else(|| Error::NonUtf8Path(path.to_path_buf()))?,
            ),
            Component::CurDir => {}
            _ => return Err(Error::NoRepository(path.to_path_buf())),
        }
    }
    Ok((repo, parts.join("/")))
}

fn node_kind(kind: EntryKind) -> NodeKind {
    match kind {
        EntryKind::Tree => NodeKind::Dir,
        EntryKind::Blob | EntryKind::BlobExecutable => NodeKind::File,
        EntryKind::Link => NodeKind::Symlink,
        EntryKind::Commit => NodeKind::Submodule,
    }
}

fn read_blob(repo: &ThreadSafeRepository, id: ObjectId) -> Result<Vec<u8>> {
    let repo = repo.to_thread_local();
    let mut blob = repo.find_blob(id).map_err(git_err)?;
    Ok(blob.take_data())
}

fn list_disk(root: &Path) -> Result<Vec<Entry>> {
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    let mut entries = Vec::new();
    for item in walker {
        let item = item.map_err(|e| Error::Io {
            path: root.to_path_buf(),
            source: io::Error::other(e),
        })?;
        let Some(file_type) = item.file_type() else {
            continue;
        };
        let kind = if file_type.is_symlink() {
            NodeKind::Symlink
        } else if file_type.is_file() {
            NodeKind::File
        } else {
            continue;
        };
        let rel = item
            .path()
            .strip_prefix(root)
            .expect("walked path is under root");
        let mut parts = Vec::new();
        for component in rel.components() {
            parts.push(
                component
                    .as_os_str()
                    .to_str()
                    .ok_or_else(|| Error::NonUtf8Path(item.path().to_path_buf()))?,
            );
        }
        entries.push(Entry {
            path: parts.join("/"),
            kind,
            id: None,
        });
    }
    Ok(entries)
}

fn list_tree(repo: &ThreadSafeRepository, tree_id: ObjectId) -> Result<Vec<Entry>> {
    let repo = repo.to_thread_local();
    let tree = repo.find_tree(tree_id).map_err(git_err)?;
    let records = tree.traverse().breadthfirst.files().map_err(git_err)?;
    Ok(records
        .into_iter()
        .filter(|record| !record.mode.is_tree())
        .map(|record| Entry {
            path: record.filepath.to_str_lossy().into_owned(),
            kind: node_kind(record.mode.kind()),
            id: Some(record.oid),
        })
        .collect())
}

fn list_index(repo: &ThreadSafeRepository, rel: &str) -> Result<Vec<Entry>> {
    let repo = repo.to_thread_local();
    let index = repo.index_or_empty().map_err(git_err)?;
    let prefix = if rel.is_empty() {
        String::new()
    } else {
        format!("{rel}/")
    };
    let entries = index
        .prefixed_entries(prefix.as_bytes().as_bstr())
        .unwrap_or_default();
    Ok(entries
        .iter()
        .filter(|entry| entry.stage_raw() == 0)
        .map(|entry| {
            let full: &BStr = entry.path(&index);
            let kind = entry
                .mode
                .to_tree_entry_mode()
                .map_or(NodeKind::File, |mode| node_kind(mode.kind()));
            Entry {
                path: full[prefix.len()..].to_str_lossy().into_owned(),
                kind,
                id: Some(entry.id),
            }
        })
        .collect())
}

fn git_err(err: impl std::fmt::Display) -> Error {
    Error::Git(err.to_string())
}
