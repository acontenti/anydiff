use std::fmt;
use std::path::{Path, PathBuf};

/// The version of a path in a Git repository.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Rev {
    /// Any revision that Git resolves to a commit: branch, tag, hash, `HEAD~2`, `main@{1}`.
    Commit(String),
    /// The staged version.
    Index,
}

impl Rev {
    /// Reads `index` as the staged version and any other text as a commit.
    pub fn parse(text: &str) -> Self {
        if text == "index" {
            Rev::Index
        } else {
            Rev::Commit(text.to_string())
        }
    }
}

impl fmt::Display for Rev {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rev::Commit(spec) => f.write_str(spec),
            Rev::Index => f.write_str("index"),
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
    /// The text after `@@` is a revision that can have an `@`, as the tag `pkg@1.0`.
    /// An empty `PATH` is the current folder.
    pub fn parse(text: &str) -> Self {
        if Path::new(text).exists() {
            return Locator::disk(text);
        }
        if let Some((path, rev)) = text.split_once("@@")
            && !rev.is_empty()
            && !rev.starts_with('{')
        {
            return Locator::at_rev(if path.is_empty() { "." } else { path }, rev);
        }
        let split = text
            .match_indices('@')
            .map(|(i, _)| i)
            .rev()
            .find(|&i| !text[i + 1..].starts_with('{'));
        match split {
            Some(i) if i + 1 < text.len() => {
                let path = if i == 0 { "." } else { &text[..i] };
                Locator::at_rev(path, &text[i + 1..])
            }
            _ => Locator::disk(text),
        }
    }
}

impl fmt::Display for Locator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.path.display())?;
        if let Some(rev) = &self.rev {
            // An `@` in the name of the revision would split it.
            let name = rev.to_string();
            let splits = name
                .match_indices('@')
                .any(|(i, _)| !name[i + 1..].starts_with('{'));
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
