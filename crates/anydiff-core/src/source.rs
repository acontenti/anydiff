use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use gix::bstr::{BStr, ByteSlice};
use gix::object::tree::EntryKind;
use gix::{ObjectId, ThreadSafeRepository};

use crate::content::{self, Content};
use crate::locator::{Locator, Rev, sides_of_one};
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
    /// Git has the file as a program that can be run. Always false for entries on disk, where
    /// the file itself says it.
    pub executable: bool,
}

/// An opened `Locator`: a file or folder on disk, in a commit or in the index.
pub struct Source {
    locator: Locator,
    kind: NodeKind,
    origin: Origin,
}

#[derive(Clone)]
enum Origin {
    Disk {
        path: PathBuf,
        writable: bool,
    },
    Commit {
        repo: ThreadSafeRepository,
        commit: ObjectId,
        /// Path relative to the working tree. Empty for the root.
        rel: String,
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
    /// A folder with no files: the side of a folder that does not exist there,
    /// as before the commit that added it. For a file it is the null device, which is empty.
    Empty,
}

impl Source {
    pub fn open(locator: &Locator) -> Result<Source> {
        match &locator.rev {
            None => open_disk(locator),
            Some(rev) => open_git(locator, rev),
        }
    }

    /// An empty folder in place of `locator`, for a side where the folder does not exist,
    /// such as before the commit that added it. Every file of the other side is then added.
    pub fn empty_folder(locator: &Locator) -> Source {
        Source {
            locator: locator.clone(),
            kind: NodeKind::Dir,
            origin: Origin::Empty,
        }
    }

    /// Opens the two sides of a comparison with one locator, as [`sides_of_one`] gives them.
    pub fn open_one(text: &str) -> Result<[Source; 2]> {
        let [left, right] = sides_of_one(text);
        Source::open_pair(&left, &right, true)
    }

    /// Opens the two sides of a comparison. With `missing_ok` a side without the file or folder
    /// that the other side has is empty.
    ///
    /// Against a link in Git, a link on disk is the path that it points to. An empty folder on
    /// disk is the same as the submodule in Git that it is for.
    pub fn open_pair(left: &Locator, right: &Locator, missing_ok: bool) -> Result<[Source; 2]> {
        let one = Source::open(left);
        let other = on_disk_as_in_git(right, Source::open(right), &one);
        let one = on_disk_as_in_git(left, one, &other);
        match (one, other) {
            (Ok(left), Ok(right)) => Ok([left, right]),
            (Err(error), Ok(source)) if missing_ok && is_missing(left, &error) => {
                Ok([Source::missing(left, source.kind), source])
            }
            (Ok(source), Err(error)) if missing_ok && is_missing(right, &error) => {
                let missing = Source::missing(right, source.kind);
                Ok([source, missing])
            }
            // The path is nowhere.
            (Err(error), Err(nowhere)) if is_missing(left, &error) => Err(nowhere),
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    }

    /// An empty side in the place of a file or folder that the other side has.
    fn missing(locator: &Locator, kind: NodeKind) -> Source {
        Source {
            kind: match kind {
                NodeKind::Dir => NodeKind::Dir,
                _ => NodeKind::File,
            },
            ..Source::empty_folder(locator)
        }
    }

    /// True for the empty side of a file or folder that does not exist there.
    pub fn is_missing(&self) -> bool {
        matches!(self.origin, Origin::Empty) && !is_null_device(&self.locator.path)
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

    /// True if Git has the file as executable, or the system for a file on disk. None for anything
    /// else, and for a file on disk on Windows, which has no such mark.
    pub fn is_executable(&self) -> Option<bool> {
        if self.kind != NodeKind::File {
            return None;
        }
        match &self.origin {
            #[cfg(unix)]
            Origin::Disk { path, .. } => {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(path).ok()?.permissions().mode();
                Some(mode & 0o100 != 0)
            }
            #[cfg(not(unix))]
            Origin::Disk { .. } => None,
            Origin::Commit {
                repo, commit, rel, ..
            } => {
                let repo = repo.to_thread_local();
                let tree = repo.find_commit(*commit).ok()?.tree().ok()?;
                let entry = tree.lookup_entry_by_path(rel).ok()??;
                Some(entry.mode().kind() == EntryKind::BlobExecutable)
            }
            Origin::Index { repo, rel, .. } => {
                let repo = repo.to_thread_local();
                let index = repo.index_or_empty().ok()?;
                let entry = index.entry_by_path(rel.as_str().into())?;
                Some(entry.mode == gix::index::entry::Mode::FILE_EXECUTABLE)
            }
            Origin::Empty => None,
        }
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
            Origin::Disk { path, .. } if self.kind == NodeKind::Symlink => {
                return link_text(path);
            }
            Origin::Disk { path, .. } if self.kind == NodeKind::Submodule => {
                return Ok(submodule_text(None, path));
            }
            Origin::Disk { path, .. } => {
                return fs::read(path).map_err(|source| Error::Io {
                    path: path.clone(),
                    source,
                });
            }
            Origin::Commit { repo, id, .. } => (repo, *id),
            Origin::Index { repo, id, .. } => (repo, id.expect("index file has a blob id")),
            Origin::Empty => return Ok(Vec::new()),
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
    /// The index lists a file with a conflict as the current branch has it.
    pub fn list(&self) -> Result<Vec<Entry>> {
        Ok(self.list_with_metadata()?.0)
    }

    /// Like `list`, with the file system metadata of each entry on disk from the folder scan.
    pub(crate) fn list_with_metadata(&self) -> Result<(Vec<Entry>, Vec<Option<fs::Metadata>>)> {
        if self.kind != NodeKind::Dir {
            return Err(Error::NotDir(self.locator.to_string()));
        }
        let mut entries: Vec<(Entry, Option<fs::Metadata>)> = match &self.origin {
            Origin::Disk { path, .. } => list_disk(path)?,
            Origin::Commit { repo, id, .. } => without_metadata(list_tree(repo, *id)?),
            Origin::Index { repo, rel, .. } => without_metadata(list_index(repo, rel)?),
            Origin::Empty => Vec::new(),
        };
        entries.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        Ok(entries.into_iter().unzip())
    }

    /// Returns a reader for the entries of this folder.
    /// Create one reader per thread to read entries in parallel.
    pub fn reader(&self) -> EntryReader<'_> {
        match &self.origin {
            Origin::Disk { path, .. } => EntryReader {
                disk_root: Some(path),
                repo: None,
            },
            Origin::Commit { repo, .. } | Origin::Index { repo, .. } => EntryReader::for_repo(repo),
            Origin::Empty => EntryReader {
                disk_root: None,
                repo: None,
            },
        }
    }

    /// The working tree of the repository that contains the source. None outside a repository.
    pub fn repository_root(&self) -> Option<PathBuf> {
        match &self.origin {
            Origin::Commit { repo, .. } | Origin::Index { repo, .. } => repo
                .work_dir()
                .map(|dir| dunce::canonicalize(dir).unwrap_or(dir.to_path_buf())),
            Origin::Disk { path, .. } => {
                let (repo, _) = discover(path).ok()?;
                let dir = repo.workdir()?;
                Some(dunce::canonicalize(dir).unwrap_or(dir.to_path_buf()))
            }
            Origin::Empty => None,
        }
    }

    /// The repository, commit and path relative to the working tree of a source in a commit.
    pub(crate) fn commit_path(&self) -> Option<(&ThreadSafeRepository, ObjectId, &str)> {
        match &self.origin {
            Origin::Commit {
                repo, commit, rel, ..
            } => Some((repo, *commit, rel)),
            _ => None,
        }
    }

    /// The repository and path relative to the working tree of a source in the index.
    pub(crate) fn index_path(&self) -> Option<(&ThreadSafeRepository, &str)> {
        match &self.origin {
            Origin::Index { repo, rel, .. } => Some((repo, rel)),
            _ => None,
        }
    }

    /// The blob or tree id of a source in a commit, or the blob id of a file in the index.
    pub(crate) fn git_id(&self) -> Option<ObjectId> {
        match &self.origin {
            Origin::Commit { id, .. } => Some(*id),
            Origin::Index { id, .. } => *id,
            Origin::Disk { .. } | Origin::Empty => None,
        }
    }

    /// The repository and tree id of a folder in a commit.
    pub(crate) fn tree(&self) -> Option<(gix::Repository, ObjectId)> {
        match &self.origin {
            Origin::Commit { repo, id, .. } if self.kind == NodeKind::Dir => {
                Some((repo.to_thread_local(), *id))
            }
            _ => None,
        }
    }

    /// Hash kind of the repository. SHA-1 for sources on disk.
    pub fn hash_kind(&self) -> gix::hash::Kind {
        match &self.origin {
            Origin::Disk { .. } | Origin::Empty => gix::hash::Kind::Sha1,
            Origin::Commit { commit, .. } => commit.kind(),
            Origin::Index { repo, .. } => repo.to_thread_local().object_hash(),
        }
    }
}

/// Blob ids from the Git index for files on disk that did not change since Git last wrote the index.
/// This uses the same size, time and inode checks as `git status`.
pub(crate) struct IndexStatCache {
    index: gix::worktree::Index,
    workdir: PathBuf,
    /// Path of the source folder relative to the working tree, with a trailing `/`. Empty for the root.
    prefix: String,
}

impl Source {
    /// None if the source is not a folder on disk inside a Git working tree with an index.
    pub(crate) fn index_stat_cache(&self) -> Option<IndexStatCache> {
        let Origin::Disk { path, .. } = &self.origin else {
            return None;
        };
        if self.kind != NodeKind::Dir {
            return None;
        }
        let (repo, rel) = discover(path).ok()?;
        let workdir = dunce::canonicalize(repo.workdir()?).ok()?;
        let index = repo.index().ok()?;
        let prefix = if rel.is_empty() { rel } else { rel + "/" };
        Some(IndexStatCache {
            index,
            workdir,
            prefix,
        })
    }
}

impl IndexStatCache {
    /// `metadata` is the metadata from the folder scan. On Windows it saves one file system call per file.
    pub(crate) fn blob_id(
        &self,
        entry: &Entry,
        metadata: Option<&fs::Metadata>,
    ) -> Option<ObjectId> {
        use gix::index::entry::stat;

        if entry.kind != NodeKind::File {
            return None;
        }
        let full = format!("{}{}", self.prefix, entry.path);
        let index_entry = self.index.entry_by_path(full.as_bytes().as_bstr())?;
        let is_file = index_entry
            .mode
            .to_tree_entry_mode()
            .is_some_and(|mode| matches!(mode.kind(), EntryKind::Blob | EntryKind::BlobExecutable));
        if index_entry.stage_raw() != 0 || !is_file {
            return None;
        }
        let options = stat::Options::default();
        if index_entry.stat.is_racy(self.index.timestamp(), options) {
            return None;
        }
        let disk = disk_stat(&self.workdir.join(&full), metadata)?;
        index_entry
            .stat
            .matches(&disk, options)
            .then_some(index_entry.id)
    }
}

/// The index stat of a file on disk. On Windows it has only times and size, as in gix, so the scan metadata is enough.
#[cfg(windows)]
pub(crate) fn disk_stat(
    path: &Path,
    metadata: Option<&fs::Metadata>,
) -> Option<gix::index::entry::Stat> {
    use std::time::UNIX_EPOCH;
    let Some(meta) = metadata else {
        let meta = gix::index::fs::Metadata::from_path_no_follow(path).ok()?;
        return gix::index::entry::Stat::from_fs(&meta).ok();
    };
    Some(gix::index::entry::Stat {
        mtime: meta.modified().unwrap_or(UNIX_EPOCH).try_into().ok()?,
        ctime: meta.created().unwrap_or(UNIX_EPOCH).try_into().ok()?,
        dev: 0,
        ino: 0,
        uid: 0,
        gid: 0,
        size: meta.len() as u32,
    })
}

#[cfg(not(windows))]
pub(crate) fn disk_stat(
    path: &Path,
    _metadata: Option<&fs::Metadata>,
) -> Option<gix::index::entry::Stat> {
    let meta = gix::index::fs::Metadata::from_path_no_follow(path).ok()?;
    gix::index::entry::Stat::from_fs(&meta).ok()
}

fn without_metadata(entries: Vec<Entry>) -> Vec<(Entry, Option<fs::Metadata>)> {
    entries.into_iter().map(|entry| (entry, None)).collect()
}

/// Reads entries that `Source::list` returned.
pub struct EntryReader<'a> {
    /// The folder that entry paths are relative to, for a source on disk.
    disk_root: Option<&'a Path>,
    repo: Option<gix::Repository>,
}

impl EntryReader<'_> {
    /// A reader for entries with blob ids in `repo`.
    pub(crate) fn for_repo(repo: &ThreadSafeRepository) -> EntryReader<'static> {
        EntryReader {
            disk_root: None,
            repo: Some(repo.to_thread_local()),
        }
    }

    /// The size of the content of a file, without reading it. None if it is not known.
    pub fn size(&self, entry: &Entry) -> Option<u64> {
        match (self.disk_root, &self.repo) {
            (Some(root), _) => {
                let metadata = fs::symlink_metadata(root.join(&entry.path)).ok()?;
                Some(metadata.len())
            }
            (_, Some(repo)) => Some(repo.find_header(entry.id?).ok()?.size()),
            (None, None) => None,
        }
    }

    /// Reads the bytes of an entry, with the same rules as `Source::read`.
    /// A symlink on disk gives its target path.
    pub fn read(&self, entry: &Entry) -> Result<Vec<u8>> {
        match (self.disk_root, &self.repo) {
            (Some(root), _) => {
                let path = root.join(&entry.path);
                let io_err = |source| Error::Io {
                    path: path.clone(),
                    source,
                };
                if entry.kind == NodeKind::Submodule {
                    return Ok(submodule_text(entry.id, &path));
                }
                if entry.kind == NodeKind::Symlink {
                    link_text(&path)
                } else {
                    fs::read(&path).map_err(io_err)
                }
            }
            (_, Some(repo)) => {
                let id = entry
                    .id
                    .ok_or_else(|| Error::Git(format!("{} has no blob id", entry.path)))?;
                if entry.kind == NodeKind::Submodule {
                    return Ok(format!("Subproject commit {id}\n").into_bytes());
                }
                let mut blob = repo.find_blob(id).map_err(|e| object_err(repo, id, e))?;
                Ok(blob.take_data())
            }
            (None, None) => unreachable!("a reader has a folder or a repository"),
        }
    }
}

/// A submodule on disk, as `git diff` shows it. `id` is its commit if it has no changes.
fn submodule_text(id: Option<ObjectId>, path: &Path) -> Vec<u8> {
    let state = || crate::compare::submodule_state(path);
    let text = match id.map(|id| (id, true)).or_else(state) {
        Some((id, true)) => id.to_string(),
        Some((id, false)) => format!("{id}-dirty"),
        None => String::new(),
    };
    format!("Subproject commit {text}\n").into_bytes()
}

/// The path that a link on disk points to, as Git keeps it.
fn link_text(path: &Path) -> Result<Vec<u8>> {
    let target = fs::read_link(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(target.to_string_lossy().replace('\\', "/").into_bytes())
}

/// True if a side did not open because the file or folder, or any commit, is not there. Any other
/// error, such as a branch that was deleted, is an error also for a side that can be missing.
fn is_missing(locator: &Locator, error: &Error) -> bool {
    if matches!(error, Error::NotFound(_)) {
        return true;
    }
    let (Some(Rev::Commit(rev)), Ok((repo, _))) = (&locator.rev, discover(&locator.path)) else {
        return false;
    };
    if rev == "HEAD" {
        return repo.head_id().is_err();
    }
    // The history names the parent of its first commit so. A shallow clone has an id for it, and
    // not the commit.
    let id = rev
        .strip_suffix('^')
        .filter(|id| id.bytes().all(|b| b.is_ascii_hexdigit()));
    let commit = id.and_then(|id| {
        let object = find_revision(&repo, id).ok()?.object().ok()?;
        object.peel_to_commit().ok()
    });
    commit.is_some_and(|commit| {
        let shallow = crate::history::shallow_commits(&repo).unwrap_or_default();
        crate::history::parents(&shallow, &commit).is_empty()
    })
}

/// The side `source` of `locator`, for a comparison with `other`. A side on disk is a link or a
/// submodule as Git has it, if the other side is the same path in Git or is a link or submodule.
fn on_disk_as_in_git(
    locator: &Locator,
    source: Result<Source>,
    other: &Result<Source>,
) -> Result<Source> {
    let path = &locator.path;
    let (None, Ok(other)) = (&locator.rev, other) else {
        return source;
    };
    let on_disk = |kind: NodeKind| Source {
        locator: locator.clone(),
        kind,
        origin: Origin::Disk {
            path: std::path::absolute(path).unwrap_or(path.clone()),
            writable: false,
        },
    };
    if path.is_symlink() {
        // A link from outside leads to a file of a repository. It is not in that repository.
        let in_git = other.commit_path().map(|(_, _, rel)| rel);
        let in_git = in_git.or(other.index_path().map(|(_, rel)| rel));
        let same = in_git.is_some() && in_git == repository_path(path, true).as_deref();
        if other.kind == NodeKind::Symlink || (same && other.kind == NodeKind::File) {
            return Ok(on_disk(NodeKind::Symlink));
        }
    }
    if other.kind != NodeKind::Submodule {
        return source;
    }
    if path.join(".git").exists() {
        return Ok(on_disk(NodeKind::Submodule));
    }
    if fs::read_dir(path).is_ok_and(|mut dir| dir.next().is_none()) {
        // Without its files the submodule is at the commit of the index.
        let index = Source::open(&Locator::at_rev(path, "index"));
        return Ok(Source {
            locator: locator.clone(),
            kind: NodeKind::Submodule,
            origin: index.map_or_else(|_| other.origin.clone(), |index| index.origin),
        });
    }
    source
}

fn open_disk(locator: &Locator) -> Result<Source> {
    let path = &locator.path;
    if is_null_device(path) {
        return Ok(Source {
            locator: locator.clone(),
            kind: NodeKind::File,
            origin: Origin::Empty,
        });
    }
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

/// True for `/dev/null`, and for `nul` on Windows.
/// Git passes it for the missing side of an added or deleted file.
pub fn is_null_device(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text == "/dev/null"
        || (cfg!(windows)
            && (text.eq_ignore_ascii_case("nul") || text.eq_ignore_ascii_case(r"\\.\nul")))
}

fn open_git(locator: &Locator, rev: &Rev) -> Result<Source> {
    let mut error = Error::NotFound(locator.to_string());
    let repositories = discover_in_git(&locator.path)?;
    let innermost = repositories.last().map(|(repo, _)| repo.clone());
    for (repo, spellings) in repositories {
        for rel in spellings {
            match open_in(&repo, locator, rev, rel) {
                Ok(Some(source)) => return Ok(source),
                Ok(None) => error = Error::NotFound(locator.to_string()),
                Err(other) => {
                    error = other;
                    break;
                }
            }
        }
    }
    // A folder that is a submodule now can be a folder of the outer repository in the revision.
    let mut repo = innermost;
    while let Some(inner) = repo {
        repo = inner
            .workdir()
            .and_then(Path::parent)
            .and_then(|outside| discover(outside).ok())
            .map(|(outer, _)| outer);
        if let Some(outer) = &repo
            && let Some(rel) = written_in(outer, &locator.path)
        {
            match open_in(outer, locator, rev, rel) {
                Ok(Some(source)) => return Ok(source),
                // The revision is of this repository, which did not have the submodule then.
                Ok(None) if had_no_submodule(outer, &inner, rev) => {
                    error = Error::NotFound(locator.to_string());
                }
                Ok(None) | Err(_) => {}
            }
        }
    }
    Err(error)
}

/// True if a repository is a submodule in the index of the one around it, and was not there in a
/// revision of that one.
fn had_no_submodule(outer: &gix::Repository, inner: &gix::Repository, rev: &Rev) -> bool {
    let (Some(workdir), Ok(index)) = (inner.workdir(), outer.index_or_empty()) else {
        return false;
    };
    let (Some(rel), Rev::Commit(rev)) = (written_in(outer, workdir), rev) else {
        return false;
    };
    let entry = index.entry_by_path(rel.as_bytes().as_bstr());
    entry.is_some_and(|entry| entry.mode.is_submodule())
        && matches!(resolve_in_commit(outer, rev, &rel), Ok(None))
}

/// Opens the path `rel` of a repository at a revision. None if the revision does not have it.
fn open_in(
    repo: &gix::Repository,
    locator: &Locator,
    rev: &Rev,
    rel: String,
) -> Result<Option<Source>> {
    let (kind, origin) = match rev {
        Rev::Commit(spec) => {
            let Some((commit, kind, id)) = resolve_in_commit(repo, spec, &rel)? else {
                return Ok(None);
            };
            let repo = repo.clone().into_sync();
            (
                kind,
                Origin::Commit {
                    commit,
                    rel,
                    id,
                    repo,
                },
            )
        }
        Rev::Index => {
            let index = repo.index_or_empty().map_err(git_err)?;
            let (kind, id) = if rel.is_empty() {
                (NodeKind::Dir, None)
            } else if let Some(entry) = index
                .entry_by_path(rel.as_bytes().as_bstr())
                .filter(|entry| matches!(entry.stage_raw(), 0 | 2))
            {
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
                return Ok(None);
            };
            let repo = repo.clone().into_sync();
            (kind, Origin::Index { repo, rel, id })
        }
        Rev::Stage(stage) => {
            use gix::index::entry::Stage;
            let stage = match stage {
                1 => Stage::Base,
                2 => Stage::Ours,
                _ => Stage::Theirs,
            };
            let index = repo.index_or_empty().map_err(git_err)?;
            let Some(entry) = index.entry_by_path_and_stage(rel.as_bytes().as_bstr(), stage) else {
                return Ok(None);
            };
            let mode = entry.mode.to_tree_entry_mode();
            let kind = mode.map_or(NodeKind::File, |mode| node_kind(mode.kind()));
            let id = Some(entry.id);
            let repo = repo.clone().into_sync();
            (kind, Origin::Index { repo, rel, id })
        }
    };
    Ok(Some(Source {
        locator: locator.clone(),
        kind,
        origin,
    }))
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
    let commit = find_revision(repo, spec)
        .map_err(bad_rev)?
        .object()
        .map_err(git_err)?
        .peel_to_commit()
        .map_err(|e| bad_rev(e.to_string()))?;
    let tree_id = commit.tree_id().map_err(git_err)?.detach();
    let tree = repo
        .find_tree(tree_id)
        .map_err(|e| object_err(repo, tree_id, e))?;
    if rel.is_empty() {
        return Ok(Some((commit.id, NodeKind::Dir, tree.id)));
    }
    let found = lookup_in_tree(tree, rel)?;
    Ok(found.map(|(kind, id)| (commit.id, node_kind(kind), id)))
}

/// The object that a revision names, as `rev_parse_single`. `A...B` is their merge base. That one does not find a short id of
/// more than 20 bytes among the loose objects.
pub(crate) fn find_revision<'a>(
    repo: &'a gix::Repository,
    spec: &str,
) -> std::result::Result<gix::Id<'a>, String> {
    if let Some((one, other)) = spec.split_once("...") {
        let commit = |name: &str| -> std::result::Result<ObjectId, String> {
            let name = if name.is_empty() { "HEAD" } else { name };
            let object = find_revision(repo, name)?.object();
            let commit = object.map_err(|e| e.to_string())?.peel_to_commit();
            Ok(commit.map_err(|e| e.to_string())?.id)
        };
        return repo
            .merge_base(commit(one)?, commit(other)?)
            .map_err(|e| e.to_string());
    }
    repo.rev_parse_single(spec).or_else(|error| {
        with_loose_id(repo, spec)
            .and_then(|spec| repo.rev_parse_single(spec.as_str()).ok())
            .ok_or_else(|| error.to_string())
    })
}

/// A revision with its short id in full, if exactly one loose object has it.
fn with_loose_id(repo: &gix::Repository, spec: &str) -> Option<String> {
    let digits = spec.bytes().take_while(u8::is_ascii_hexdigit).count();
    let (short, rest) = spec.split_at(digits);
    if digits < 4
        || digits >= repo.object_hash().len_in_hex()
        || rest.starts_with(|c: char| c.is_alphanumeric())
    {
        return None;
    }
    let short = short.to_ascii_lowercase();
    let (folder, start) = short.split_at(2);
    let files = fs::read_dir(repo.common_dir().join("objects").join(folder)).ok()?;
    let mut found = files.filter_map(|file| {
        let name = file.ok()?.file_name().into_string().ok()?;
        name.starts_with(start).then_some(name)
    });
    let name = found.next()?;
    found
        .next()
        .is_none()
        .then(|| format!("{folder}{name}{rest}"))
}

/// Kind and id of a path in a tree. None if the tree does not have it, also where a file or a
/// submodule is in the place of a folder of the path.
pub(crate) fn lookup_in_tree(
    mut tree: gix::Tree<'_>,
    path: &str,
) -> Result<Option<(EntryKind, ObjectId)>> {
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let Some(entry) = tree.find_entry(part) else {
            return Ok(None);
        };
        let kind = entry.mode().kind();
        if parts.peek().is_none() {
            return Ok(Some((kind, entry.object_id())));
        }
        if kind != EntryKind::Tree {
            return Ok(None);
        }
        let id = entry.object_id();
        let next = entry
            .object()
            .map_err(|e| object_err(tree.repo, id, e))?
            .into_tree();
        tree = next;
    }
    Ok(None)
}

/// A path as it is written, relative to the working tree of a repository. None if no folder of it
/// is the working tree.
fn written_in(repo: &gix::Repository, path: &Path) -> Option<String> {
    let absolute = std::path::absolute(path).ok()?;
    let workdir = dunce::canonicalize(repo.workdir()?).ok()?;
    let root = absolute
        .ancestors()
        .find(|dir| dunce::canonicalize(dir).is_ok_and(|dir| dir == workdir))?;
    let parts: Option<Vec<&str>> = absolute
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    Some(parts?.join("/"))
}

/// The repositories that can contain `path`, each with the paths that it can have there, relative
/// to the working tree. The path is first as it is written, then as the disk has it now: the disk
/// can have another letter case, and it follows symbolic links, which Git stores as links.
fn discover_in_git(path: &Path) -> Result<Vec<(gix::Repository, Vec<String>)>> {
    let absolute = std::path::absolute(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut found = Vec::new();
    // A link belongs to the repository of its folder. What it points to can be anywhere.
    let mut prefixes: Vec<&Path> = absolute.ancestors().collect();
    prefixes.reverse();
    for prefix in prefixes {
        if fs::symlink_metadata(prefix).is_ok_and(|meta| meta.is_symlink())
            && let Some(parent) = prefix.parent()
            && let Ok((repo, _)) = discover(parent)
            && let Some(rel) = written_in(&repo, &absolute)
        {
            found.push((repo, vec![rel]));
        }
    }
    match discover(path) {
        Ok((repo, on_disk)) => {
            let mut spellings: Vec<String> = written_in(&repo, &absolute).into_iter().collect();
            if !spellings.contains(&on_disk) {
                spellings.push(on_disk);
            }
            found.push((repo, spellings));
        }
        Err(error) if found.is_empty() => return Err(error),
        Err(_) => {}
    }
    Ok(found)
}

/// True if the last commit has a path.
pub(crate) fn is_in_head(path: &Path) -> bool {
    Source::open(&Locator::at_rev(path, "HEAD")).is_ok()
}

/// True if the repository of a path has a revision.
pub(crate) fn has_revision(path: &Path, rev: &str) -> bool {
    Rev::parse(rev) == Rev::Index
        || discover(path).is_ok_and(|(repo, _)| find_revision(&repo, rev).is_ok())
}

/// A path relative to the working tree of its repository, with `/` between folders. None outside
/// a repository. The path does not need to exist. With `link` a symbolic link is itself, and not
/// the file that it points to.
pub fn repository_path(path: &Path, link: bool) -> Option<String> {
    if link && path.is_symlink() {
        let path = std::path::absolute(path).ok()?;
        let (_, folder) = discover(path.parent()?).ok()?;
        let name = path.file_name()?.to_str()?;
        return Some(match folder.as_str() {
            "" => name.to_string(),
            folder => format!("{folder}/{name}"),
        });
    }
    discover(path).ok().map(|(_, rel)| rel)
}

/// Finds the repository that contains `path` and the path relative to its working tree.
/// The path itself does not need to exist, so a file deleted from disk can still be read from a commit.
pub(crate) fn discover(path: &Path) -> Result<(gix::Repository, String)> {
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

    let repo = open_repository(&start).ok_or_else(|| Error::NoRepository(path.to_path_buf()))?;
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

/// Repositories opened in this process, by canonical working tree.
static REPOSITORIES: std::sync::Mutex<Vec<(PathBuf, ThreadSafeRepository)>> =
    std::sync::Mutex::new(Vec::new());

/// Opens the repository that contains the canonical folder `start`.
/// A repository opened before is reused, unless a nested repository is between it and `start`.
fn open_repository(start: &Path) -> Option<gix::Repository> {
    let mut cache = REPOSITORIES.lock().unwrap_or_else(|e| e.into_inner());
    for (workdir, repo) in cache.iter() {
        if start.starts_with(workdir) && !has_nested_repository(start, workdir) {
            return Some(repo.to_thread_local());
        }
    }
    let trust = gix::sec::trust::Mapping {
        full: open_options(gix::sec::Trust::Full),
        reduced: open_options(gix::sec::Trust::Reduced),
    };
    let repo = ThreadSafeRepository::discover_opts(start, Default::default(), trust)
        .ok()?
        .to_thread_local();
    if let Some(workdir) = repo.workdir().and_then(|w| dunce::canonicalize(w).ok()) {
        cache.push((workdir, repo.clone().into_sync()));
    }
    Some(repo)
}

/// The default gix options without Git's system configuration.
/// On Windows gix starts `git --exec-path` to find that file, which takes about 25 ms.
/// anydiff reads objects, trees and the index, and needs no setting from that file.
fn open_options(level: gix::sec::Trust) -> gix::open::Options {
    use gix::sec::trust::DefaultForLevel;
    let mut options = gix::open::Options::default_for_level(level);
    options.permissions.config.system = false;
    options
}

/// True if a folder from `start` up to `workdir`, `workdir` excluded, has a `.git` entry.
fn has_nested_repository(start: &Path, workdir: &Path) -> bool {
    start
        .ancestors()
        .take_while(|dir| *dir != workdir)
        .any(|dir| dir.join(".git").exists())
}

pub(crate) fn node_kind(kind: EntryKind) -> NodeKind {
    match kind {
        EntryKind::Tree => NodeKind::Dir,
        EntryKind::Blob | EntryKind::BlobExecutable => NodeKind::File,
        EntryKind::Link => NodeKind::Symlink,
        EntryKind::Commit => NodeKind::Submodule,
    }
}

fn read_blob(repo: &ThreadSafeRepository, id: ObjectId) -> Result<Vec<u8>> {
    let repo = repo.to_thread_local();
    let mut blob = repo.find_blob(id).map_err(|e| object_err(&repo, id, e))?;
    Ok(blob.take_data())
}

/// Scans a folder with one thread per CPU. The result is not sorted.
/// The files of a folder on disk that Git does not ignore, and those that it tracks although they
/// are ignored. A folder where every file is ignored, such as one with build results, has them all.
fn list_disk(root: &Path) -> Result<Vec<(Entry, Option<fs::Metadata>)>> {
    let (mut files, repositories) = walk_disk(root, true)?;
    add_tracked(root, &repositories, &mut files);
    if files.is_empty() {
        return Ok(walk_disk(root, false)?.0);
    }
    Ok(files)
}

/// Adds the files in the index of Git that are on disk and not in `files`.
fn add_tracked(
    root: &Path,
    repositories: &[PathBuf],
    files: &mut Vec<(Entry, Option<fs::Metadata>)>,
) {
    let mut tracked = Vec::new();
    let nested = repositories.iter().map(PathBuf::as_path);
    for folder in std::iter::once(root).chain(nested.filter(|folder| *folder != root)) {
        let Some(prefix) = folder.strip_prefix(root).ok().and_then(Path::to_str) else {
            continue;
        };
        let prefix = prefix.replace(std::path::MAIN_SEPARATOR, "/");
        if let Ok((repo, rel)) = discover(folder)
            && let Ok(entries) = list_index(&repo.into_sync(), &rel)
        {
            tracked.extend(entries.into_iter().map(|mut entry| {
                if !prefix.is_empty() {
                    entry.path = format!("{prefix}/{}", entry.path);
                }
                entry
            }));
        }
    }
    // Windows and macOS find a file under a name in another letter case.
    let name = |path: &str| match cfg!(any(windows, target_os = "macos")) {
        true => path.to_lowercase(),
        false => path.to_string(),
    };
    let listed: std::collections::HashSet<String> =
        files.iter().map(|(entry, _)| name(&entry.path)).collect();
    let links: std::collections::HashSet<String> = files
        .iter()
        .filter(|(entry, _)| entry.kind == NodeKind::Symlink)
        .map(|(entry, _)| entry.path.clone())
        .collect();
    for entry in tracked {
        if entry.kind == NodeKind::Submodule || listed.contains(&name(&entry.path)) {
            continue;
        }
        // A link in the place of a folder has the files of another folder.
        let mut folders = entry.path.match_indices('/').map(|(i, _)| &entry.path[..i]);
        if folders.any(|folder| links.contains(folder)) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(root.join(&entry.path)) else {
            continue;
        };
        let kind = match meta.file_type() {
            kind if kind.is_symlink() => NodeKind::Symlink,
            kind if kind.is_file() => NodeKind::File,
            _ => continue,
        };
        files.push((
            Entry {
                path: entry.path,
                kind,
                id: None,
                executable: false,
            },
            Some(meta),
        ));
    }
}

/// Every file under a folder on disk, without those that `.gitignore` excludes if `ignores`.
type DiskFiles = Vec<(Entry, Option<fs::Metadata>)>;

/// The files under a folder, and the folders that are repositories.
fn walk_disk(root: &Path, ignores: bool) -> Result<(DiskFiles, Vec<PathBuf>)> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let repositories = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let found = repositories.clone();
    ignore::WalkBuilder::new(root)
        .standard_filters(ignores)
        .hidden(false)
        .filter_entry(move |entry| {
            if entry.file_name() != ".git" {
                return true;
            }
            let mut found = found.lock().unwrap_or_else(|e| e.into_inner());
            found.extend(entry.path().parent().map(Path::to_path_buf));
            false
        })
        .build_parallel()
        .run(|| {
            let sender = sender.clone();
            Box::new(move |item| {
                if let Some(result) = disk_entry(root, item) {
                    let _ = sender.send(result);
                }
                ignore::WalkState::Continue
            })
        });
    drop(sender);
    let files = receiver.into_iter().collect::<Result<_>>()?;
    let mut repositories = repositories.lock().unwrap_or_else(|e| e.into_inner());
    Ok((files, std::mem::take(&mut *repositories)))
}

fn disk_entry(
    root: &Path,
    item: std::result::Result<ignore::DirEntry, ignore::Error>,
) -> Option<Result<(Entry, Option<fs::Metadata>)>> {
    let item = match item {
        Ok(item) => item,
        Err(err) => {
            return Some(Err(Error::Io {
                path: root.to_path_buf(),
                source: io::Error::other(err),
            }));
        }
    };
    let file_type = item.file_type()?;
    let kind = if file_type.is_symlink() {
        NodeKind::Symlink
    } else if file_type.is_file() {
        NodeKind::File
    } else {
        return None;
    };
    let rel = item
        .path()
        .strip_prefix(root)
        .expect("walked path is under root");
    let mut parts = Vec::new();
    for component in rel.components() {
        match component.as_os_str().to_str() {
            Some(part) => parts.push(part),
            None => return Some(Err(Error::NonUtf8Path(item.path().to_path_buf()))),
        }
    }
    let entry = Entry {
        path: parts.join("/"),
        kind,
        id: None,
        executable: false,
    };
    Some(Ok((entry, item.metadata().ok())))
}

fn list_tree(repo: &ThreadSafeRepository, tree_id: ObjectId) -> Result<Vec<Entry>> {
    tree_files(&repo.to_thread_local(), tree_id, "")
}

/// Every file under a tree, with `prefix` before each path.
pub(crate) fn tree_files(
    repo: &gix::Repository,
    tree_id: ObjectId,
    prefix: &str,
) -> Result<Vec<Entry>> {
    let tree = repo
        .find_tree(tree_id)
        .map_err(|e| object_err(repo, tree_id, e))?;
    let records = tree.traverse().breadthfirst.files().map_err(git_err)?;
    Ok(records
        .into_iter()
        .filter(|record| !record.mode.is_tree())
        .map(|record| Entry {
            path: format!("{prefix}{}", record.filepath.to_str_lossy()),
            kind: node_kind(record.mode.kind()),
            id: Some(record.oid),
            executable: record.mode.kind() == EntryKind::BlobExecutable,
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
    // A file with a conflict has a version for each side. The one of the current branch, stage 2,
    // counts.
    Ok(entries
        .iter()
        .filter(|entry| matches!(entry.stage_raw(), 0 | 2))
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
                executable: entry.mode == gix::index::entry::Mode::FILE_EXECUTABLE,
            }
        })
        .collect())
}

/// The error of an object that could not be read. A clone made with `--filter` does not have all
/// the objects, and Git gets them when it needs them.
pub(crate) fn object_err(
    repo: &gix::Repository,
    id: ObjectId,
    err: impl std::fmt::Display,
) -> Error {
    let config = repo.config_snapshot();
    let partial = repo.remote_names().iter().any(|name| {
        let option = format!("remote.{}.promisor", name.to_str_lossy());
        config.boolean(option.as_str()) == Some(true)
    });
    if partial && !repo.has_object(id) {
        Error::Missing(id)
    } else {
        git_err(err)
    }
}

pub(crate) fn git_err(err: impl std::fmt::Display) -> Error {
    Error::Git(err.to_string())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use anydiff_testutil::TestRepo;

    use super::*;

    fn set_old_mtime(path: &Path) {
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    #[test]
    fn the_null_device_is_an_empty_read_only_file() {
        let mut paths = vec![PathBuf::from("/dev/null")];
        if cfg!(windows) {
            paths.extend(["nul", "NUL", r"\\.\nul"].map(PathBuf::from));
            // The window gets the absolute path of each side.
            paths.push(std::path::absolute("nul").unwrap());
        }
        for path in paths {
            let source = Source::open(&Locator::disk(&path)).unwrap();
            let path = path.display();
            assert_eq!(source.kind(), NodeKind::File, "{path}");
            assert_eq!(source.read().unwrap(), b"", "{path}");
            assert!(!source.is_writable(), "{path}");
            assert_eq!(source.disk_path(), None, "{path}");
        }
    }

    #[test]
    fn index_stat_cache_gives_blob_id_of_unchanged_file() {
        let repo = TestRepo::new();
        repo.write("sub/a.txt", "a\n");
        set_old_mtime(&repo.path().join("sub/a.txt"));
        repo.commit("a");

        let source = Source::open(&Locator::disk(repo.path().join("sub"))).unwrap();
        let cache = source.index_stat_cache().unwrap();
        let entry = &source.list().unwrap()[0];
        let blob = repo.git(&["rev-parse", "HEAD:sub/a.txt"]);
        assert_eq!(cache.blob_id(entry, None).unwrap().to_string(), blob);
        let (entries, metadata) = source.list_with_metadata().unwrap();
        assert!(metadata[0].is_some());
        assert_eq!(
            cache
                .blob_id(&entries[0], metadata[0].as_ref())
                .unwrap()
                .to_string(),
            blob
        );

        repo.write("sub/a.txt", "changed\n");
        set_old_mtime(&repo.path().join("sub/a.txt"));
        assert_eq!(cache.blob_id(entry, None), None);
    }

    #[test]
    fn no_index_stat_cache_outside_a_repository() {
        let dir = std::env::temp_dir().join(format!("anydiff-nocache-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let source = Source::open(&Locator::disk(&dir)).unwrap();
        assert!(source.index_stat_cache().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
