use std::fmt;
use std::path::{Path, PathBuf};

/// The version of a path in a Git repository.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Rev {
    /// Any revision that Git resolves to a commit: branch, tag, hash, `HEAD~2`, `main@{1}`.
    /// `A...B` is their merge base.
    Commit(String),
    /// The staged version.
    Index,
    /// A version of a file with a conflict, as Git numbers them in `:1:PATH`: 1 is the base, 2 is
    /// ours and 3 is theirs.
    Stage(u8),
}

impl Rev {
    /// Reads `index` as the staged version, `:1`, `:2` and `:3` as a version of a conflict, and any
    /// other text as a commit.
    pub fn parse(text: &str) -> Self {
        match text {
            "index" => Rev::Index,
            ":1" => Rev::Stage(1),
            ":2" => Rev::Stage(2),
            ":3" => Rev::Stage(3),
            _ => Rev::Commit(text.to_string()),
        }
    }
}

impl fmt::Display for Rev {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rev::Commit(spec) => f.write_str(spec),
            Rev::Index => f.write_str("index"),
            Rev::Stage(stage) => write!(f, ":{stage}"),
        }
    }
}

/// One side of a comparison: a path on disk, or a path at a revision of the repository that contains it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Locator {
    pub path: PathBuf,
    pub rev: Option<Rev>,
}

impl Locator {
    pub fn disk(path: impl Into<PathBuf>) -> Self {
        Locator {
            path: path.into(),
            rev: None,
        }
    }

    pub fn at_rev(path: impl Into<PathBuf>, rev: &str) -> Self {
        Locator {
            path: path.into(),
            rev: Some(Rev::parse(rev)),
        }
    }

    /// Parses `PATH`, `PATH@REV` or `PATH@@REV`.
    ///
    /// Text that names an existing path is a disk path, also when it contains `@`.
    /// Otherwise the text after the last `@` is the revision.
    /// An `@` followed by `{` belongs to the revision, as in `main@{1}`.
    /// The text after the last `@@` is a revision that can have an `@`, as the tag `pkg@1.0`.
    /// Only if the text before the last `@` exists on disk, that `@` splits it.
    /// With more than one `@@`, as in `src@@a@@b`, the last one splits the text that has a
    /// revision of the repository after it, and a path on disk before it if there is such a one.
    /// An empty `PATH` is the current folder.
    pub fn parse(text: &str) -> Self {
        if Path::new(text).exists() {
            return Locator::disk(text);
        }
        let last = text
            .match_indices('@')
            .map(|(i, _)| i)
            .rev()
            .find(|&i| !text[i + 1..].starts_with('{'));
        let path_before = |i: usize| if i == 0 { "." } else { &text[..i] };
        // Where more than two `@` follow each other, the first two are the ones that split.
        let starts_rev = |i: usize| !matches!(text[i + 2..].chars().next(), None | Some('{'));
        let mut doubles: Vec<usize> = text
            .match_indices("@@")
            .map(|(i, _)| i)
            .filter(|&i| !text[..i].ends_with('@'))
            .collect();
        if doubles.last().is_some_and(|&i| !starts_rev(i)) {
            doubles.clear();
        }
        doubles.retain(|&i| starts_rev(i));
        if let Some(&last_double) = doubles.last()
            && !last.is_some_and(|last| Path::new(&text[..last]).exists())
        {
            let split = match doubles.as_slice() {
                [only] => *only,
                _ => {
                    let on_disk = |i: usize| Path::new(path_before(i)).exists();
                    let in_git = |i: usize| {
                        let path = Path::new(path_before(i));
                        crate::source::has_revision(path, &text[i + 2..])
                    };
                    let last = |test: &dyn Fn(usize) -> bool| {
                        doubles.iter().rev().copied().find(|&i| test(i))
                    };
                    last(&|i| on_disk(i) && in_git(i))
                        .or_else(|| last(&in_git))
                        .or_else(|| last(&on_disk))
                        .unwrap_or(last_double)
                }
            };
            return Locator::at_rev(path_before(split), &text[split + 2..]);
        }
        match last {
            Some(i) if i + 1 < text.len() => Locator::at_rev(path_before(i), &text[i + 1..]),
            _ => Locator::disk(text),
        }
    }
}

/// The two sides of a comparison with one locator.
///
/// - A path on disk is compared with the last commit.
/// - `PATH@A...B` compares the merge base with `B`, and `PATH@A..B` compares both, as in
///   `git diff`. Without `PATH@` they are for the current folder. A missing end is `HEAD`.
/// - A path at any other revision is compared with the same path on disk.
pub fn sides_of_one(text: &str) -> [Locator; 2] {
    let here = Path::new(text);
    // A file that was deleted from disk can have an `@` or `...` in its path.
    if text.contains(['@', '.']) && !here.exists() && crate::source::is_in_head(here) {
        return [Locator::at_rev(text, "HEAD"), Locator::disk(text)];
    }
    let mut locator = Locator::parse(text);
    if locator.rev.is_none() && !locator.path.exists() && is_range(text) {
        locator = Locator::at_rev(".", text);
    }
    let Some(Rev::Commit(rev)) = &locator.rev else {
        let disk = Locator::disk(&locator.path);
        return match locator.rev {
            None => [Locator::at_rev(&locator.path, "HEAD"), disk],
            Some(_) => [locator, disk],
        };
    };
    let at = |rev: &str| Locator::at_rev(&locator.path, if rev.is_empty() { "HEAD" } else { rev });
    if let Some((_, to)) = rev.split_once("...") {
        let to = at(to);
        return [locator, to];
    }
    if let Some((from, to)) = rev.split_once("..") {
        return [at(from), at(to)];
    }
    let disk = Locator::disk(&locator.path);
    [locator, disk]
}

/// Reads the sides of a comparison that were written as texts. A path on disk next to the same
/// path in Git is that path, also if it was deleted and has an `@`.
pub fn parse_sides<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<Locator> {
    let texts: Vec<&str> = texts.into_iter().collect();
    let mut sides: Vec<Locator> = texts.iter().map(|text| Locator::parse(text)).collect();
    if let [left, right] = texts.as_slice() {
        for (text, other, side) in [(left, 1, 0), (right, 0, 1)] {
            if sides[other].rev.is_some() && sides[other].path == Path::new(text) {
                sides[side] = Locator::disk(text);
            }
        }
    }
    sides
}

/// True for `A...B`, and for `A..B` if the current repository has both.
fn is_range(text: &str) -> bool {
    if text.contains("...") {
        return true;
    }
    let has = |rev: &str| {
        let rev = if rev.is_empty() { "HEAD" } else { rev };
        crate::source::has_revision(Path::new("."), rev)
    };
    text.split_once("..")
        .is_some_and(|(from, to)| has(from) && has(to))
}

impl fmt::Display for Locator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.path.display())?;
        if let Some(rev) = &self.rev {
            // An `@` in the name of the revision, or an `@@` in the path, would split the text.
            let name = rev.to_string();
            let path = self.path.to_string_lossy();
            let splits = name
                .match_indices('@')
                .any(|(i, _)| !name[i + 1..].starts_with('{'))
                || path.contains("@@");
            write!(f, "{}{name}", if splits { "@@" } else { "@" })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_without_rev() {
        assert_eq!(
            Locator::parse("no/such/file.txt"),
            Locator::disk("no/such/file.txt")
        );
    }

    #[test]
    fn path_with_rev() {
        assert_eq!(
            Locator::parse("src/a.cpp@main"),
            Locator::at_rev("src/a.cpp", "main")
        );
        assert_eq!(
            Locator::parse(r"C:\work\proj\src@feature/x"),
            Locator::at_rev(r"C:\work\proj\src", "feature/x")
        );
    }

    #[test]
    fn versions_of_a_conflict() {
        for stage in 1..=3 {
            let text = format!("src/a.cpp@:{stage}");
            let locator = Locator::parse(&text);
            assert_eq!(locator.rev, Some(Rev::Stage(stage)));
            assert_eq!(locator.to_string(), text);
        }
    }

    #[test]
    fn last_at_splits() {
        assert_eq!(
            Locator::parse("node_modules/@types/node@v2"),
            Locator::at_rev("node_modules/@types/node", "v2")
        );
    }

    #[test]
    fn two_at_signs_start_a_rev_with_an_at_sign() {
        assert_eq!(
            Locator::parse("src/a.cpp@@pkg@1.0.0"),
            Locator::at_rev("src/a.cpp", "pkg@1.0.0")
        );
        for rev in [
            "pkg@1.0.0",
            "@scope/pkg@2",
            "main@{1}",
            "@{-1}",
            "main",
            "@",
        ] {
            let locator = Locator::at_rev("no/such/a.txt", rev);
            assert_eq!(Locator::parse(&locator.to_string()), locator, "{locator}");
        }
        let locator = Locator::at_rev("no/we@@ird/a.txt", "HEAD~1");
        assert_eq!(locator.to_string(), "no/we@@ird/a.txt@@HEAD~1");
        assert_eq!(Locator::parse(&locator.to_string()), locator);
        // The folder of this file exists with an `@@` in its name.
        let folder = std::env::temp_dir().join(format!("anydiff@@{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let text = format!("{}@HEAD", folder.display());
        assert_eq!(Locator::parse(&text), Locator::at_rev(&folder, "HEAD"));
        std::fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn reflog_braces_stay_in_rev() {
        assert_eq!(
            Locator::parse("a.txt@main@{1}"),
            Locator::at_rev("a.txt", "main@{1}")
        );
        assert_eq!(
            Locator::parse("a.txt@@{-1}"),
            Locator::at_rev("a.txt", "@{-1}")
        );
    }

    #[test]
    fn index_and_empty_path() {
        assert_eq!(Locator::parse("a.txt@index").rev, Some(Rev::Index));
        assert_eq!(Locator::parse("@HEAD"), Locator::at_rev(".", "HEAD"));
    }

    #[test]
    fn trailing_at_is_part_of_path() {
        assert_eq!(Locator::parse("a.txt@"), Locator::disk("a.txt@"));
    }

    #[test]
    fn existing_path_with_at_is_disk() {
        let dir = std::env::temp_dir().join(format!("anydiff-at@{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.to_str().unwrap();
        assert_eq!(Locator::parse(text), Locator::disk(text));
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn display_round_trips() {
        for text in ["src/a.cpp@main", "a.txt@index", "a.txt@main@{1}"] {
            assert_eq!(Locator::parse(text).to_string(), text);
        }
    }
}
