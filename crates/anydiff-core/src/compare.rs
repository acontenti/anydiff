use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use gix::{ObjectId, ThreadSafeRepository};
use rayon::prelude::*;

use crate::locator::Locator;
use crate::rules::{CompiledRules, PathRules, is_under};
use crate::similarity::{Fingerprint, normalize};
use crate::source::{Entry, EntryReader, NodeKind, Source};
use crate::treediff::{EqualFolder, diff_trees};
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Status {
    Equal,
    Modified,
    /// Same content at a different path.
    Moved,
    /// Similar content at a different path.
    MovedModified,
    OnlyLeft,
    OnlyRight,
}

/// Why a left file and a right file are a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PairedBy {
    /// The same path.
    Path,
    /// The same path after a map of `PathRules` moved the left path.
    Map,
    /// A pair of `PathRules`.
    Rule,
    /// The same content.
    Content,
    /// Similar content.
    Similarity,
}

/// A file of the left folder, the right folder or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub left: Option<Entry>,
    pub right: Option<Entry>,
    pub status: Status,
    /// Percent of shared content of a `MovedModified` pair.
    pub similarity: Option<u8>,
    /// Why the two files are a pair. None for a file on one side only.
    pub paired_by: Option<PairedBy>,
}

impl Pair {
    /// The right path, or the left path if the file is only on the left.
    pub fn path(&self) -> &str {
        match (&self.right, &self.left) {
            (Some(entry), _) | (None, Some(entry)) => &entry.path,
            (None, None) => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareOptions {
    /// Pair files at different paths by content.
    pub detect_moves: bool,
    /// Minimum similarity in percent of a `MovedModified` pair.
    pub threshold: u8,
    /// Similar content is not searched if unpaired left files times unpaired right files is above this.
    pub max_similarity_checks: u64,
    /// Which files take part, and which pair by rule.
    pub rules: PathRules,
}

impl Default for CompareOptions {
    fn default() -> Self {
        CompareOptions {
            detect_moves: true,
            threshold: 50,
            max_similarity_checks: 4_000_000,
            rules: PathRules::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// Sorted by `Pair::path`. Files inside `equal_folders` are not listed.
    pub pairs: Vec<Pair>,
    /// Folders with the same Git tree id on both sides, sorted by path.
    /// Only a comparison of two commits has them.
    pub equal_folders: Vec<EqualFolder>,
    /// True if there were too many unpaired files to search for similar content.
    pub similarity_skipped: bool,
    /// True if a partial clone did not have the content of files that could be moved and modified.
    pub missing_content: bool,
    /// Rules of `CompareOptions::rules` that found no file, as sentences.
    pub unused_rules: Vec<String>,
}

impl Comparison {
    /// Number of pairs with this status. `Status::Equal` also counts the files in `equal_folders`.
    pub fn count(&self, status: Status) -> usize {
        let pairs = self.pairs.iter().filter(|p| p.status == status).count();
        if status == Status::Equal {
            pairs + self.equal_folders.iter().map(|f| f.files).sum::<usize>()
        } else {
            pairs
        }
    }

    pub fn is_equal(&self) -> bool {
        self.pairs.iter().all(|p| p.status == Status::Equal)
    }
}

/// Files larger than this are not read to search for similar content.
const SIMILARITY_MAX_SIZE: usize = 8 * 1024 * 1024;

/// Blob ids of an entry. A file on disk also has the id of its content with CRLF replaced by LF,
/// so a file checked out with `core.autocrlf` matches its blob.
#[derive(Debug, Clone, Copy)]
struct Ids {
    raw: ObjectId,
    normalized: Option<ObjectId>,
}

impl Ids {
    fn matches(&self, other: &Ids) -> bool {
        let mine = [Some(self.raw), self.normalized];
        let theirs = [Some(other.raw), other.normalized];
        mine.iter()
            .flatten()
            .any(|id| theirs.iter().flatten().any(|other| other == id))
    }

    fn all(&self) -> impl Iterator<Item = ObjectId> {
        [Some(self.raw), self.normalized].into_iter().flatten()
    }

    fn is_empty_blob(&self) -> bool {
        self.raw.is_empty_blob()
    }
}

/// Files to pair, with their ids and the files that have the same path on both sides.
struct Collected {
    left: Vec<Entry>,
    right: Vec<Entry>,
    left_ids: Vec<Ids>,
    right_ids: Vec<Ids>,
    /// Pairs that do not need the content: by path, map or rule.
    same_path: Vec<(usize, usize, PairedBy)>,
    equal_folders: Vec<EqualFolder>,
}

/// Compares two folders.
///
/// Two folders in commits are compared tree by tree, and sub-folders with the same tree id are not opened.
/// Other folders are listed in full.
///
/// Files are paired in three steps:
/// 1. Same path. The pair is `Equal` if the content is the same after replacing CRLF with LF.
/// 2. Same content at different paths. A pair with the same file name wins.
/// 3. Similar content at different paths, with the similarity score that Git uses for renames.
///    The pairs with the highest score win.
///
/// Empty files are paired only by path.
///
/// With `options.rules`, the files that the patterns leave out take no part, the pairs of the
/// rules come first, and maps change the left paths of the first step. Folders are then listed
/// in full, also in commits.
pub fn compare(left: &Source, right: &Source, options: &CompareOptions) -> Result<Comparison> {
    if !options.rules.is_empty() {
        let rules = options.rules.compile()?;
        let (collected, unused_rules) = apply_rules(collect_lists(left, right)?, &rules);
        let mut comparison = pair_files(
            ReaderOf::Source(left),
            ReaderOf::Source(right),
            collected,
            options,
        )?;
        comparison.unused_rules = unused_rules;
        return Ok(comparison);
    }
    let collected = match (left.tree(), right.tree()) {
        (Some((left_repo, left_tree)), Some((right_repo, right_tree)))
            if left_tree.kind() == right_tree.kind() =>
        {
            collect_trees(&left_repo, left_tree, &right_repo, right_tree)?
        }
        _ => match (
            collect_commit_index(left, right)?,
            collect_commit_index(right, left)?,
        ) {
            (Some(collected), _) => collected,
            (_, Some(collected)) => collected.swap(),
            _ => collect_lists(left, right)?,
        },
    };
    pair_files(
        ReaderOf::Source(left),
        ReaderOf::Source(right),
        collected,
        options,
    )
}

/// Compares two Git trees, which can be in different repositories.
pub(crate) fn compare_trees(
    left_repo: &ThreadSafeRepository,
    left_tree: ObjectId,
    right_repo: &ThreadSafeRepository,
    right_tree: ObjectId,
    options: &CompareOptions,
) -> Result<Comparison> {
    let collected = collect_trees(
        &left_repo.to_thread_local(),
        left_tree,
        &right_repo.to_thread_local(),
        right_tree,
    )?;
    pair_files(
        ReaderOf::Repo(left_repo),
        ReaderOf::Repo(right_repo),
        collected,
        options,
    )
}

/// Where the files of one side are read from.
#[derive(Clone, Copy)]
enum ReaderOf<'a> {
    Source(&'a Source),
    Repo(&'a ThreadSafeRepository),
}

impl<'a> ReaderOf<'a> {
    fn reader(self) -> EntryReader<'a> {
        match self {
            ReaderOf::Source(source) => source.reader(),
            ReaderOf::Repo(repo) => EntryReader::for_repo(repo),
        }
    }
}

fn pair_files(
    left: ReaderOf<'_>,
    right: ReaderOf<'_>,
    collected: Collected,
    options: &CompareOptions,
) -> Result<Comparison> {
    let Collected {
        left: left_entries,
        right: right_entries,
        left_ids,
        right_ids,
        same_path,
        equal_folders,
    } = collected;

    let mut left_used = vec![false; left_entries.len()];
    let mut right_used = vec![false; right_entries.len()];
    let mut pairs = Vec::new();

    // Same path
    let mut modified = Vec::new();
    for &(i, j, by) in &same_path {
        left_used[i] = true;
        right_used[j] = true;
        let same =
            left_entries[i].kind == right_entries[j].kind && left_ids[i].matches(&right_ids[j]);
        if !same {
            modified.push((i, j));
        }
        pairs.push((i, j, Status::Equal, None, by));
    }
    let modified_equal =
        equal_after_normalizing(left, &left_entries, right, &right_entries, &modified)?;
    let modified: HashSet<(usize, usize)> = modified
        .into_iter()
        .zip(modified_equal)
        .filter(|(_, equal)| !equal)
        .map(|(pair, _)| pair)
        .collect();
    for pair in &mut pairs {
        if modified.contains(&(pair.0, pair.1)) {
            pair.2 = Status::Modified;
        }
    }

    let mut similarity_skipped = false;
    let missing = AtomicBool::new(false);
    if options.detect_moves {
        // Same content
        let mut right_by_id: HashMap<ObjectId, Vec<usize>> = HashMap::new();
        for (j, ids) in right_ids.iter().enumerate() {
            if !right_used[j] && !ids.is_empty_blob() {
                for id in ids.all() {
                    right_by_id.entry(id).or_default().push(j);
                }
            }
        }
        for (i, ids) in left_ids.iter().enumerate() {
            if left_used[i] || ids.is_empty_blob() {
                continue;
            }
            let mut candidates: Vec<usize> = ids
                .all()
                .flat_map(|id| right_by_id.get(&id).into_iter().flatten().copied())
                .filter(|&j| !right_used[j])
                .collect();
            candidates.sort_unstable();
            candidates.dedup();
            let name = file_name(&left_entries[i].path);
            let best = candidates
                .iter()
                .copied()
                .find(|&j| file_name(&right_entries[j].path) == name)
                .or(candidates.first().copied());
            if let Some(j) = best {
                left_used[i] = true;
                right_used[j] = true;
                pairs.push((i, j, Status::Moved, None, PairedBy::Content));
            }
        }

        // Similar content
        let unpaired = |used: &[bool], ids: &[Ids]| -> Vec<usize> {
            (0..used.len())
                .filter(|&k| !used[k] && !ids[k].is_empty_blob())
                .collect()
        };
        let left_rest = unpaired(&left_used, &left_ids);
        let right_rest = unpaired(&right_used, &right_ids);
        let checks = left_rest.len() as u64 * right_rest.len() as u64;
        if checks > options.max_similarity_checks {
            similarity_skipped = true;
        } else if checks > 0 {
            let left_prints = fingerprints(left, &left_entries, &left_rest, &missing)?;
            let right_prints = fingerprints(right, &right_entries, &right_rest, &missing)?;
            let (right_entries, right_rest, right_prints) =
                (&right_entries, &right_rest, &right_prints);
            let mut candidates: Vec<(u8, bool, usize, usize)> = left_rest
                .par_iter()
                .zip(&left_prints)
                .flat_map_iter(|(&i, left_print)| {
                    let left_name = file_name(&left_entries[i].path);
                    right_rest
                        .iter()
                        .zip(right_prints)
                        .filter_map(move |(&j, right_print)| {
                            let (lp, rp) = (left_print.as_ref()?, right_print.as_ref()?);
                            if lp.max_similarity(rp) < options.threshold {
                                return None;
                            }
                            let score = lp.similarity(rp);
                            let same_name = file_name(&right_entries[j].path) == left_name;
                            (score >= options.threshold).then_some((score, same_name, i, j))
                        })
                })
                .collect();
            candidates.sort_unstable_by(|a, b| {
                (b.0, b.1)
                    .cmp(&(a.0, a.1))
                    .then((a.2, a.3).cmp(&(b.2, b.3)))
            });
            for (score, _, i, j) in candidates {
                if left_used[i] || right_used[j] {
                    continue;
                }
                left_used[i] = true;
                right_used[j] = true;
                pairs.push((
                    i,
                    j,
                    Status::MovedModified,
                    Some(score),
                    PairedBy::Similarity,
                ));
            }
        }
    }

    let mut left_entries: Vec<Option<Entry>> = left_entries.into_iter().map(Some).collect();
    let mut right_entries: Vec<Option<Entry>> = right_entries.into_iter().map(Some).collect();
    let mut result: Vec<Pair> = pairs
        .into_iter()
        .map(|(i, j, status, similarity, by)| Pair {
            left: left_entries[i].take(),
            right: right_entries[j].take(),
            status,
            similarity,
            paired_by: Some(by),
        })
        .collect();
    result.extend(left_entries.into_iter().flatten().map(|entry| Pair {
        left: Some(entry),
        right: None,
        status: Status::OnlyLeft,
        similarity: None,
        paired_by: None,
    }));
    result.extend(right_entries.into_iter().flatten().map(|entry| Pair {
        left: None,
        right: Some(entry),
        status: Status::OnlyRight,
        similarity: None,
        paired_by: None,
    }));
    result.sort_by(|a, b| a.path().cmp(b.path()));
    Ok(Comparison {
        pairs: result,
        equal_folders,
        similarity_skipped,
        missing_content: missing.into_inner(),
        unused_rules: Vec::new(),
    })
}

fn collect_trees(
    left_repo: &gix::Repository,
    left_tree: ObjectId,
    right_repo: &gix::Repository,
    right_tree: ObjectId,
) -> Result<Collected> {
    let diff = diff_trees(left_repo, left_tree, right_repo, right_tree)?;
    let ids = |entries: &[Entry]| -> Vec<Ids> {
        entries
            .iter()
            .map(|e| Ids {
                raw: e.id.expect("tree entries have ids"),
                normalized: None,
            })
            .collect()
    };
    let mut equal_folders = diff.equal_folders;
    equal_folders.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Collected {
        left_ids: ids(&diff.left),
        right_ids: ids(&diff.right),
        left: diff.left,
        right: diff.right,
        same_path: diff
            .same_path
            .into_iter()
            .map(|(i, j)| (i, j, PairedBy::Path))
            .collect(),
        equal_folders,
    })
}

impl Collected {
    /// The same files with left and right exchanged.
    fn swap(self) -> Collected {
        Collected {
            left: self.right,
            right: self.left,
            left_ids: self.right_ids,
            right_ids: self.left_ids,
            same_path: self
                .same_path
                .into_iter()
                .map(|(i, j, by)| (j, i, by))
                .collect(),
            equal_folders: self.equal_folders,
        }
    }
}

/// Collects a folder in a commit on the left and a folder in the index on the right.
///
/// The cache tree of the index has the tree ids of the folders that did not change since Git
/// last wrote a tree from the index. A sub-folder with the same tree id in the commit is equal
/// and is not opened, as between two commits. None if the sides are of other kinds or the index
/// has no cache tree for the folder.
fn collect_commit_index(commit: &Source, index: &Source) -> Result<Option<Collected>> {
    let (Some((commit_repo, tree)), Some((index_repo, rel))) = (commit.tree(), index.index_path())
    else {
        return Ok(None);
    };
    if index.kind() != crate::source::NodeKind::Dir {
        return Ok(None);
    }
    let local = index_repo.to_thread_local();
    let file = local.index_or_empty().map_err(crate::source::git_err)?;
    // Ids of two kinds, SHA-1 and SHA-256, are different for the same content.
    if tree.kind() != local.object_hash() {
        return Ok(None);
    }
    let Some(mut node) = file.tree() else {
        return Ok(None);
    };
    for name in rel.split('/').filter(|name| !name.is_empty()) {
        match node
            .children
            .iter()
            .find(|child| child.name.as_slice() == name.as_bytes())
        {
            Some(child) => node = child,
            None => return Ok(None),
        }
    }
    let base = if rel.is_empty() {
        String::new()
    } else {
        format!("{rel}/")
    };
    // Files of the index under a folder, which are its files when the folder is equal.
    let files_under = |prefix: &str| {
        use gix::bstr::ByteSlice;
        file.prefixed_entries(format!("{base}{prefix}").as_bytes().as_bstr())
            .map_or(0, |entries| entries.len())
    };

    let mut left = Vec::new();
    let mut equal_folders = Vec::new();
    let mut stack = vec![(tree, Some(node), String::new())];
    while let Some((tree, node, prefix)) = stack.pop() {
        if let Some(node) = node
            && node.num_entries.is_some()
            && node.id == tree
        {
            equal_folders.push(EqualFolder {
                path: prefix.trim_end_matches('/').to_string(),
                files: files_under(&prefix),
            });
            continue;
        }
        for item in crate::treediff::read_tree(&commit_repo, tree)? {
            let path = format!("{prefix}{}", item.name);
            if item.kind == gix::object::tree::EntryKind::Tree {
                let child = node.and_then(|node| {
                    node.children
                        .iter()
                        .find(|child| child.name.as_slice() == item.name.as_bytes())
                });
                stack.push((item.id, child, format!("{path}/")));
            } else {
                left.push(Entry {
                    path,
                    kind: crate::source::node_kind(item.kind),
                    id: Some(item.id),
                    executable: item.kind == gix::object::tree::EntryKind::BlobExecutable,
                });
            }
        }
    }
    equal_folders.sort_by(|a, b| a.path.cmp(&b.path));
    drop(file);

    let in_equal_folder = |path: &str| {
        equal_folders.iter().any(|folder| {
            folder.path.is_empty()
                || path
                    .strip_prefix(folder.path.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    };
    let right: Vec<Entry> = index
        .list()?
        .into_iter()
        .filter(|entry| !in_equal_folder(&entry.path))
        .collect();
    left.sort_by(|a, b| a.path.cmp(&b.path));
    let ids = |entries: &[Entry]| -> Vec<Ids> {
        entries
            .iter()
            .map(|e| Ids {
                raw: e.id.expect("Git entries have ids"),
                normalized: None,
            })
            .collect()
    };
    let right_by_path: HashMap<&str, usize> = right
        .iter()
        .enumerate()
        .map(|(j, e)| (e.path.as_str(), j))
        .collect();
    let same_path = left
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            right_by_path
                .get(e.path.as_str())
                .map(|&j| (i, j, PairedBy::Path))
        })
        .collect();
    drop(right_by_path);
    Ok(Some(Collected {
        left_ids: ids(&left),
        right_ids: ids(&right),
        left,
        right,
        same_path,
        equal_folders,
    }))
}

/// Puts one entry in the place of the files of each submodule on disk that is a submodule on the
/// other side too, in a commit or in the index. Git has only the commit of a submodule.
fn fold_submodules(
    disk: &Source,
    entries: &mut Vec<Entry>,
    metadata: &mut Vec<Option<std::fs::Metadata>>,
    other: &[Entry],
) {
    let Some(root) = disk.disk_path() else {
        return;
    };
    // From the last, so that the entries before the place of each are still sorted
    let submodules = other.iter().rev();
    for submodule in submodules.filter(|e| e.kind == NodeKind::Submodule) {
        let path = root.join(&submodule.path);
        let prefix = format!("{}/", submodule.path);
        // The entries are sorted by path, so the files of a folder are together.
        let start = entries.partition_point(|e| e.path < prefix);
        let count = entries[start..]
            .iter()
            .take_while(|e| e.path.starts_with(&prefix))
            .count();
        let id = match submodule_state(&path) {
            Some((head, clean)) => clean.then_some(head),
            // The folder of a submodule that is not checked out is empty.
            // It is at the commit of the index then.
            None if count == 0 && path.is_dir() => {
                let index = Source::open(&Locator::at_rev(&path, "index")).ok();
                let id = index.filter(|index| index.kind() == NodeKind::Submodule);
                id.and_then(|index| index.git_id()).or(submodule.id)
            }
            None => continue,
        };
        let entry = Entry {
            path: submodule.path.clone(),
            kind: NodeKind::Submodule,
            id,
            executable: false,
        };
        entries.splice(start..start + count, [entry]);
        metadata.splice(start..start + count, [None]);
    }
    // A name such as `m-x` is between `m` and `m/`.
    let mut both: Vec<_> = entries.drain(..).zip(metadata.drain(..)).collect();
    both.sort_by(|a, b| a.0.path.cmp(&b.0.path));
    (*entries, *metadata) = both.into_iter().unzip();
}

/// The commit that is checked out in a submodule, and whether its files are those of the commit.
/// None if the folder is not a repository with a commit.
pub(crate) fn submodule_state(path: &std::path::Path) -> Option<(ObjectId, bool)> {
    if !path.join(".git").exists() {
        return None;
    }
    let head = Source::open(&Locator::at_rev(path, "HEAD")).ok()?;
    let id = head.commit_id()?;
    let disk = Source::open(&Locator::disk(path)).ok()?;
    let options = CompareOptions {
        detect_moves: false,
        ..CompareOptions::default()
    };
    let clean = compare(&head, &disk, &options).is_ok_and(|result| result.is_equal());
    Some((id, clean))
}

fn collect_lists(left: &Source, right: &Source) -> Result<Collected> {
    let (mut left_entries, mut left_metadata) = left.list_with_metadata()?;
    let (mut right_entries, mut right_metadata) = right.list_with_metadata()?;
    fold_submodules(left, &mut left_entries, &mut left_metadata, &right_entries);
    fold_submodules(
        right,
        &mut right_entries,
        &mut right_metadata,
        &left_entries,
    );
    let hash_kind = if left.disk_path().is_none() {
        left.hash_kind()
    } else {
        right.hash_kind()
    };
    let left_ids = content_ids(left, &left_entries, &left_metadata, hash_kind)?;
    let right_ids = content_ids(right, &right_entries, &right_metadata, hash_kind)?;
    let right_by_path: HashMap<&str, usize> = right_entries
        .iter()
        .enumerate()
        .map(|(j, e)| (e.path.as_str(), j))
        .collect();
    let same_path = left_entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            right_by_path
                .get(e.path.as_str())
                .map(|&j| (i, j, PairedBy::Path))
        })
        .collect();
    drop(right_by_path);
    Ok(Collected {
        left: left_entries,
        right: right_entries,
        left_ids,
        right_ids,
        same_path,
        equal_folders: Vec::new(),
    })
}

/// Leaves out the files that the patterns of the rules leave out, then pairs the files of the
/// rules, then the files at the same path after the maps.
/// Returns the files, and the rules that found no file.
fn apply_rules(collected: Collected, rules: &CompiledRules) -> (Collected, Vec<String>) {
    let Collected {
        left,
        right,
        left_ids,
        right_ids,
        equal_folders,
        ..
    } = collected;
    // A file that a pair of the rules names takes part, whatever the patterns.
    let named = |side: usize, path: &str| {
        rules
            .pairs
            .iter()
            .any(|pair| [&pair.0, &pair.1][side] == path)
    };
    let keep = |side: usize, entries: Vec<Entry>, ids: Vec<Ids>| -> (Vec<Entry>, Vec<Ids>) {
        entries
            .into_iter()
            .zip(ids)
            .filter(|(entry, _)| named(side, &entry.path) || rules.keeps(&entry.path))
            .unzip()
    };
    let (left, left_ids) = keep(0, left, left_ids);
    let (right, right_ids) = keep(1, right, right_ids);

    let mut unused = Vec::new();
    let mut same_path = Vec::new();
    let mut left_taken = vec![false; left.len()];
    let mut right_taken = vec![false; right.len()];
    let left_index: HashMap<&str, usize> = left
        .iter()
        .enumerate()
        .map(|(i, e)| (e.path.as_str(), i))
        .collect();
    let right_index: HashMap<&str, usize> = right
        .iter()
        .enumerate()
        .map(|(j, e)| (e.path.as_str(), j))
        .collect();
    for (l, r) in &rules.pairs {
        match (left_index.get(l.as_str()), right_index.get(r.as_str())) {
            (Some(&i), Some(&j)) if !left_taken[i] && !right_taken[j] => {
                left_taken[i] = true;
                right_taken[j] = true;
                same_path.push((i, j, PairedBy::Rule));
            }
            (None, _) => unused.push(format!("pair {l}={r}: {l} is not in the left folder")),
            (_, None) => unused.push(format!("pair {l}={r}: {r} is not in the right folder")),
            _ => unused.push(format!("pair {l}={r}: a file of it is in another pair")),
        }
    }
    for (i, entry) in left.iter().enumerate() {
        if left_taken[i] {
            continue;
        }
        let mapped = rules.mapped(&entry.path);
        if let Some(&j) = right_index.get(mapped.as_ref())
            && !right_taken[j]
        {
            left_taken[i] = true;
            right_taken[j] = true;
            let by = if mapped == entry.path.as_str() {
                PairedBy::Path
            } else {
                PairedBy::Map
            };
            same_path.push((i, j, by));
        }
    }
    for (l, r) in rules.map_folders() {
        for (side, folder, entries) in [("left", l, &left), ("right", r, &right)] {
            if !entries.iter().any(|entry| is_under(&entry.path, folder)) {
                unused.push(format!(
                    "map {}={}: no file of the {side} folder is under {}",
                    named_folder(l),
                    named_folder(r),
                    named_folder(folder)
                ));
                break;
            }
        }
    }
    drop((left_index, right_index));
    (
        Collected {
            left,
            right,
            left_ids,
            right_ids,
            same_path,
            equal_folders,
        },
        unused,
    )
}

/// The folder of a rule as the user gives it: `.` for the compared folder.
fn named_folder(folder: &str) -> &str {
    if folder.is_empty() { "." } else { folder }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Blob ids of all entries. Entries from Git have them already.
/// A file on disk that did not change since Git last wrote the index takes its id from the index.
/// Other files on disk are read and hashed in parallel.
fn content_ids(
    source: &Source,
    entries: &[Entry],
    metadata: &[Option<std::fs::Metadata>],
    hash_kind: gix::hash::Kind,
) -> Result<Vec<Ids>> {
    // An id of a repository with other ids says nothing about the content on the other side.
    let usable = |id: &ObjectId| id.kind() == hash_kind;
    if entries
        .iter()
        .all(|entry| entry.id.as_ref().is_some_and(usable))
    {
        return Ok(entries
            .iter()
            .map(|entry| Ids {
                raw: entry.id.expect("checked above"),
                normalized: None,
            })
            .collect());
    }
    let index = source.index_stat_cache();
    entries
        .par_iter()
        .zip(metadata)
        .map_init(
            || None::<EntryReader>,
            |reader, (entry, metadata)| {
                let known = entry.id.or_else(|| {
                    index
                        .as_ref()
                        .and_then(|index| index.blob_id(entry, metadata.as_ref()))
                });
                if let Some(id) = known.filter(usable) {
                    return Ok(Ids {
                        raw: id,
                        normalized: None,
                    });
                }
                let data = reader.get_or_insert_with(|| source.reader()).read(entry)?;
                let raw = blob_id(hash_kind, &data)?;
                let normalized = match normalize(&data) {
                    std::borrow::Cow::Owned(text) => Some(blob_id(hash_kind, &text)?),
                    std::borrow::Cow::Borrowed(_) => None,
                };
                Ok(Ids { raw, normalized })
            },
        )
        .collect()
}

fn blob_id(kind: gix::hash::Kind, data: &[u8]) -> Result<ObjectId> {
    gix::objs::compute_hash(kind, gix::objs::Kind::Blob, data)
        .map_err(|e| Error::Git(e.to_string()))
}

/// For each pair, true if both files have the same content after replacing CRLF with LF.
fn equal_after_normalizing(
    left: ReaderOf<'_>,
    left_entries: &[Entry],
    right: ReaderOf<'_>,
    right_entries: &[Entry],
    pairs: &[(usize, usize)],
) -> Result<Vec<bool>> {
    pairs
        .par_iter()
        .map_init(
            || (left.reader(), right.reader()),
            |(left_reader, right_reader), &(i, j)| {
                if left_entries[i].kind != right_entries[j].kind {
                    return Ok(false);
                }
                let a = left_reader.read(&left_entries[i]);
                let b = right_reader.read(&right_entries[j]);
                // Files with other ids count as modified if their content is not there.
                if let (Err(Error::Missing(_)), _) | (_, Err(Error::Missing(_))) = (&a, &b) {
                    return Ok(false);
                }
                Ok(normalize(&a?) == normalize(&b?))
            },
        )
        .collect()
}

/// Fingerprints of the given entries. None for files over `SIMILARITY_MAX_SIZE`, and for files
/// that a partial clone does not have, which set `missing`.
fn fingerprints(
    source: ReaderOf<'_>,
    entries: &[Entry],
    indexes: &[usize],
    missing: &AtomicBool,
) -> Result<Vec<Option<Fingerprint>>> {
    indexes
        .par_iter()
        .map_init(
            || source.reader(),
            |reader, &k| {
                let data = match reader.read(&entries[k]) {
                    Err(Error::Missing(_)) => {
                        missing.store(true, Ordering::Relaxed);
                        return Ok(None);
                    }
                    data => data?,
                };
                if data.len() > SIMILARITY_MAX_SIZE {
                    return Ok(None);
                }
                Ok(Some(Fingerprint::new(&normalize(&data))))
            },
        )
        .collect()
}
