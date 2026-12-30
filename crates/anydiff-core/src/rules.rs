use std::borrow::Cow;

use globset::{GlobBuilder, GlobMatcher};

use crate::{Error, Result};

/// Rules for the paths of a folder comparison: which files take part, and which files pair.
/// Paths are relative to the compared folders, with `/` between folders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathRules {
    /// Only files that match one of these patterns take part, if there are any.
    pub include: Vec<String>,
    /// Files that match one of these patterns do not take part.
    pub exclude: Vec<String>,
    /// A left folder and a right folder. The files under them pair by path as if they were in
    /// the same folder.
    pub maps: Vec<(String, String)>,
    /// A left file and a right file that pair whatever their names and content.
    pub pairs: Vec<(String, String)>,
}

impl PathRules {
    pub fn is_empty(&self) -> bool {
        self.include.is_empty()
            && self.exclude.is_empty()
            && self.maps.is_empty()
            && self.pairs.is_empty()
    }

    /// The rules for the same comparison with the left and right sides exchanged.
    pub fn swapped(&self) -> PathRules {
        let swap = |list: &[(String, String)]| {
            list.iter()
                .map(|(left, right)| (right.clone(), left.clone()))
                .collect()
        };
        PathRules {
            include: self.include.clone(),
            exclude: self.exclude.clone(),
            maps: swap(&self.maps),
            pairs: swap(&self.pairs),
        }
    }

    /// Checks that every pattern is valid.
    pub fn check(&self) -> Result<()> {
        self.compile().map(|_| ())
    }

    /// The path on the other side of a file that is only on one side, where the maps pair it.
    /// `path` is on the left side if `from_left`.
    pub fn other_path(&self, path: &str, from_left: bool) -> String {
        let rules = if from_left {
            self.compile()
        } else {
            self.swapped().compile()
        };
        rules.map_or_else(
            |_| path.to_string(),
            |rules| rules.mapped(path).into_owned(),
        )
    }

    pub(crate) fn compile(&self) -> Result<CompiledRules> {
        let patterns = |list: &[String]| -> Result<Vec<Pattern>> {
            list.iter().map(|text| Pattern::new(text)).collect()
        };
        let mut maps: Vec<(String, String)> = self
            .maps
            .iter()
            .map(|(left, right)| (clean(left), clean(right)))
            .collect();
        // The longest left folder wins when several contain a file.
        maps.sort_by_key(|(left, _)| std::cmp::Reverse(left.len()));
        Ok(CompiledRules {
            include: patterns(&self.include)?,
            exclude: patterns(&self.exclude)?,
            maps,
            pairs: self
                .pairs
                .iter()
                .map(|(left, right)| (clean(left), clean(right)))
                .collect(),
        })
    }
}

/// A path of a rule with `/` between folders and no `/` or `./` at the ends. The compared folder
/// itself, `.`, is empty.
fn clean(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./").trim_matches('/');
    if path == "." { "" } else { path }.to_string()
}

/// True if a path is `folder` or a path in it. The empty folder has every path.
pub(crate) fn is_under(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A pattern of `--include` or `--exclude`.
#[derive(Debug)]
struct Pattern {
    matcher: GlobMatcher,
    /// A pattern without `/` matches the name of a file or folder at any depth.
    name_only: bool,
}

impl Pattern {
    fn new(text: &str) -> Result<Pattern> {
        let cleaned = clean(text);
        let glob = GlobBuilder::new(&cleaned)
            .literal_separator(true)
            .case_insensitive(true)
            .backslash_escape(false)
            .build()
            .map_err(|e| Error::Pattern {
                pattern: text.to_string(),
                message: e.kind().to_string(),
            })?;
        Ok(Pattern {
            matcher: glob.compile_matcher(),
            name_only: !cleaned.contains('/'),
        })
    }

    /// True if the pattern matches the path or one of the folders it is in.
    fn matches(&self, path: &str) -> bool {
        if self.name_only {
            return path.split('/').any(|name| self.matcher.is_match(name));
        }
        path.match_indices('/')
            .map(|(end, _)| &path[..end])
            .chain(std::iter::once(path))
            .any(|part| self.matcher.is_match(part))
    }
}

#[derive(Debug)]
pub(crate) struct CompiledRules {
    include: Vec<Pattern>,
    exclude: Vec<Pattern>,
    maps: Vec<(String, String)>,
    pub(crate) pairs: Vec<(String, String)>,
}

impl CompiledRules {
    /// True if a file takes part in the comparison.
    pub(crate) fn keeps(&self, path: &str) -> bool {
        (self.include.is_empty() || self.include.iter().any(|p| p.matches(path)))
            && !self.exclude.iter().any(|p| p.matches(path))
    }

    /// The path that a left file pairs at by path: under a mapped folder, the same path under
    /// the right folder.
    pub(crate) fn mapped<'a>(&self, path: &'a str) -> Cow<'a, str> {
        for (left, right) in &self.maps {
            let rest = if left.is_empty() {
                Some(path)
            } else if path == left {
                Some("")
            } else {
                path.strip_prefix(left.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
            };
            if let Some(rest) = rest {
                return Cow::Owned(match (right.is_empty(), rest.is_empty()) {
                    (true, _) => rest.to_string(),
                    (false, true) => right.clone(),
                    (false, false) => format!("{right}/{rest}"),
                });
            }
        }
        Cow::Borrowed(path)
    }

    /// The left folders of the maps.
    pub(crate) fn map_folders(&self) -> impl Iterator<Item = &(String, String)> {
        self.maps.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(include: &[&str], exclude: &[&str]) -> CompiledRules {
        PathRules {
            include: include.iter().map(ToString::to_string).collect(),
            exclude: exclude.iter().map(ToString::to_string).collect(),
            ..PathRules::default()
        }
        .compile()
        .unwrap()
    }

    #[test]
    fn patterns_with_a_slash_match_from_the_top() {
        let rules = rules(&[], &["Icons/**", "src/*.rs"]);
        assert!(!rules.keeps("Icons/a.png"));
        assert!(!rules.keeps("icons/deep/b.png"));
        assert!(!rules.keeps("src/main.rs"));
        assert!(rules.keeps("src/deep/main.rs"));
        assert!(rules.keeps("other/Icons/a.png"));
    }

    #[test]
    fn patterns_without_a_slash_match_names_at_any_depth() {
        let rules = rules(&[], &["*.md", "bin"]);
        assert!(!rules.keeps("README.md"));
        assert!(!rules.keeps("docs/guide.md"));
        assert!(!rules.keeps("src/bin/tool.rs"));
        assert!(rules.keeps("src/binary.rs"));
    }

    #[test]
    fn a_folder_pattern_takes_its_files() {
        let rules = rules(&["src"], &["src/generated"]);
        assert!(rules.keeps("src/main.rs"));
        assert!(!rules.keeps("src/generated/a.rs"));
        assert!(!rules.keeps("tests/a.rs"));
    }

    #[test]
    fn bad_patterns_are_errors() {
        let rules = PathRules {
            include: vec!["src/[".to_string()],
            ..PathRules::default()
        };
        assert!(rules.check().is_err());
    }

    #[test]
    fn maps_move_left_paths() {
        let rules = PathRules {
            maps: vec![
                ("Plugins/Sim".to_string(), "Sim".to_string()),
                ("Plugins".to_string(), "Other".to_string()),
                ("lib\\".to_string(), String::new()),
            ],
            ..PathRules::default()
        }
        .compile()
        .unwrap();
        assert_eq!(rules.mapped("Plugins/Sim/a.cs"), "Sim/a.cs");
        assert_eq!(rules.mapped("Plugins/b.cs"), "Other/b.cs");
        assert_eq!(rules.mapped("lib/c.cs"), "c.cs");
        assert_eq!(rules.mapped("Plugins2/d.cs"), "Plugins2/d.cs");
    }

    #[test]
    fn a_dot_is_the_compared_folder() {
        let rules = |left: &str, right: &str| PathRules {
            maps: vec![(left.to_string(), right.to_string())],
            ..PathRules::default()
        };
        assert_eq!(rules("src", ".").other_path("src/a.rs", true), "a.rs");
        assert_eq!(rules("src", ".").other_path("a.rs", false), "src/a.rs");
        assert_eq!(rules("./", "src").other_path("a.rs", true), "src/a.rs");
    }

    #[test]
    fn swapped_rules_exchange_the_sides() {
        let rules = PathRules {
            maps: vec![("a".to_string(), "b".to_string())],
            pairs: vec![("x.sln".to_string(), "y.sln".to_string())],
            ..PathRules::default()
        };
        let swapped = rules.swapped();
        assert_eq!(swapped.maps, [("b".to_string(), "a".to_string())]);
        assert_eq!(swapped.pairs, [("y.sln".to_string(), "x.sln".to_string())]);
    }
}
