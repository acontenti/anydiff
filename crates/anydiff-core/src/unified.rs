use std::fmt::Write;
use std::ops::Range;

use crate::diff::{Hunk, TextDiff, split_line_break, split_lines};

/// Hunks that are close together, with the unchanged lines around them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// Left lines, unchanged lines included.
    pub left: Range<u32>,
    /// Right lines, unchanged lines included.
    pub right: Range<u32>,
    /// Indexes into `TextDiff::hunks`.
    pub hunks: Range<usize>,
}

/// Groups hunks with `context` unchanged lines around them.
/// Two hunks are in the same group if at most `2 * context` unchanged lines are between them.
pub fn groups(hunks: &[Hunk], left_len: u32, right_len: u32, context: u32) -> Vec<Group> {
    let mut groups = Vec::new();
    let mut i = 0;
    while i < hunks.len() {
        let first = &hunks[i];
        let mut j = i;
        while j + 1 < hunks.len()
            && hunks[j + 1].left.start - hunks[j].left.end <= context.saturating_mul(2)
        {
            j += 1;
        }
        let last = &hunks[j];
        let before = context.min(first.left.start).min(first.right.start);
        let after = context
            .min(left_len - last.left.end)
            .min(right_len - last.right.end);
        groups.push(Group {
            left: first.left.start - before..last.left.end + after,
            right: first.right.start - before..last.right.end + after,
            hunks: i..j + 1,
        });
        i = j + 1;
    }
    groups
}

/// The groups of a printed diff, and the blocks that they index: the changed blocks, and the
/// ignored ones near them, whose lines a patch needs too.
pub fn printed_groups(
    diff: &TextDiff,
    left_len: u32,
    right_len: u32,
    context: u32,
) -> (Vec<Group>, Vec<Hunk>) {
    let mut blocks: Vec<(bool, &Hunk)> = diff.hunks.iter().map(|hunk| (true, hunk)).collect();
    blocks.extend(diff.ignored.iter().map(|hunk| (false, hunk)));
    blocks.sort_by_key(|(_, hunk)| (hunk.left.start, hunk.right.start));
    let hunks: Vec<Hunk> = blocks.iter().map(|(_, hunk)| (*hunk).clone()).collect();
    let mut groups = groups(&hunks, left_len, right_len, context);
    groups.retain(|group| {
        blocks[group.hunks.clone()]
            .iter()
            .any(|(counts, _)| *counts)
    });
    (groups, hunks)
}

/// The end of a printed line. A line break with CR keeps it, so that the diff works as a patch.
/// Added lines get the line break of the left text where the difference is ignored.
pub fn line_end(line_break: &str, added: bool, diff: &TextDiff) -> &'static str {
    let line_break = match diff.left_line_break {
        Some(left) if added && !line_break.is_empty() => left,
        _ => line_break,
    };
    if line_break == "\r\n" { "\r\n" } else { "\n" }
}

/// One line of unified diff output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnifiedLine {
    /// The `@@ -l,n +l,n @@` line of a group.
    Header(Range<u32>, Range<u32>),
    Context {
        left: u32,
    },
    Removed {
        left: u32,
    },
    Added {
        right: u32,
    },
}

/// Lists the lines of a group in unified diff order.
pub fn group_lines(group: &Group, hunks: &[Hunk]) -> Vec<UnifiedLine> {
    let mut lines = vec![UnifiedLine::Header(group.left.clone(), group.right.clone())];
    let mut left = group.left.start;
    for hunk in &hunks[group.hunks.clone()] {
        lines.extend((left..hunk.left.start).map(|left| UnifiedLine::Context { left }));
        lines.extend(hunk.left.clone().map(|left| UnifiedLine::Removed { left }));
        lines.extend(hunk.right.clone().map(|right| UnifiedLine::Added { right }));
        left = hunk.left.end;
    }
    lines.extend((left..group.left.end).map(|left| UnifiedLine::Context { left }));
    lines
}

/// Formats the `@@` line. A range of one line has no count. An empty range starts at the line before it.
pub fn header(left: &Range<u32>, right: &Range<u32>) -> String {
    fn side(range: &Range<u32>) -> String {
        let count = range.end - range.start;
        let start = if count == 0 {
            range.start
        } else {
            range.start + 1
        };
        if count == 1 {
            start.to_string()
        } else {
            format!("{start},{count}")
        }
    }
    format!("@@ -{} +{} @@", side(left), side(right))
}

/// Writes a unified diff. Returns an empty string if there are no hunks.
pub fn unified(
    left: &str,
    right: &str,
    diff: &TextDiff,
    context: u32,
    left_label: &str,
    right_label: &str,
) -> String {
    if diff.hunks.is_empty() {
        return String::new();
    }
    let left_lines = split_lines(left);
    let right_lines = split_lines(right);
    let mut out = format!("--- {left_label}\n+++ {right_label}\n");
    let (groups, hunks) = printed_groups(
        diff,
        left_lines.len() as u32,
        right_lines.len() as u32,
        context,
    );
    for group in groups {
        for line in group_lines(&group, &hunks) {
            let (prefix, text) = match line {
                UnifiedLine::Header(l, r) => {
                    writeln!(out, "{}", header(&l, &r)).unwrap();
                    continue;
                }
                UnifiedLine::Context { left } => (' ', left_lines[left as usize]),
                UnifiedLine::Removed { left } => ('-', left_lines[left as usize]),
                UnifiedLine::Added { right } => ('+', right_lines[right as usize]),
            };
            let (body, line_break) = split_line_break(text);
            write!(
                out,
                "{prefix}{body}{}",
                line_end(line_break, prefix == '+', diff)
            )
            .unwrap();
            if line_break.is_empty() {
                out.push_str("\\ No newline at end of file\n");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DiffOptions, diff};

    fn unified_default(left: &str, right: &str, context: u32) -> String {
        let result = diff(left, right, &DiffOptions::default());
        unified(left, right, &result, context, "a", "b")
    }

    #[test]
    fn empty_when_equal() {
        assert_eq!(unified_default("a\n", "a\n", 3), "");
    }

    #[test]
    fn one_change_with_context() {
        let left = "1\n2\n3\n4\n5\n6\n7\n";
        let right = "1\n2\n3\nfour\n5\n6\n7\n";
        assert_eq!(
            unified_default(left, right, 2),
            "--- a\n+++ b\n@@ -2,5 +2,5 @@\n 2\n 3\n-4\n+four\n 5\n 6\n"
        );
    }

    #[test]
    fn close_hunks_share_a_group() {
        let left = "1\n2\n3\n4\n5\n";
        let right = "one\n2\n3\n4\nfive\n";
        let headers = |context| {
            unified_default(left, right, context)
                .lines()
                .filter(|line| line.starts_with("@@"))
                .count()
        };
        assert_eq!(headers(2), 1);
        assert_eq!(headers(1), 2);
        let out = unified_default(left, right, 0);
        assert_eq!(
            out,
            "--- a\n+++ b\n@@ -1 +1 @@\n-1\n+one\n@@ -5 +5 @@\n-5\n+five\n"
        );
    }

    #[test]
    fn insertion_and_removal_headers() {
        assert_eq!(
            unified_default("a\n", "a\nb\n", 0),
            "--- a\n+++ b\n@@ -1,0 +2 @@\n+b\n"
        );
        assert_eq!(
            unified_default("", "a\n", 0),
            "--- a\n+++ b\n@@ -0,0 +1 @@\n+a\n"
        );
        assert_eq!(
            unified_default("a\n", "", 0),
            "--- a\n+++ b\n@@ -1 +0,0 @@\n-a\n"
        );
    }

    #[test]
    fn lines_keep_their_line_breaks() {
        assert_eq!(
            unified_default("a\r\nb\r\n", "a\r\nB\r\n", 3),
            "--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\r\n-b\r\n+B\r\n"
        );
        // The difference in line breaks is ignored: a patch leaves those of the left text.
        assert_eq!(
            unified_default("a\r\nb\r\n", "a\nB\n", 3),
            "--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\r\n-b\r\n+B\r\n"
        );
        assert_eq!(
            unified_default("a\nb\n", "a\r\nB\r\n", 3),
            "--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\n-b\n+B\n"
        );
    }

    #[test]
    fn ignored_lines_near_a_change_are_in_the_diff() {
        let options = DiffOptions {
            ignore_lines: Some(crate::diff::LinePattern::new("^#").unwrap()),
            ..DiffOptions::default()
        };
        let print = |left: &str, right: &str| {
            unified(left, right, &diff(left, right, &options), 1, "a", "b")
        };
        assert_eq!(
            print("1\n2\n3\n", "one\n2\n#n\n3\n"),
            "--- a\n+++ b\n@@ -1,3 +1,4 @@\n-1\n+one\n 2\n+#n\n 3\n"
        );
        // Away from a change they are left out.
        let out = print("1\n2\n3\n4\n5\n6\n", "one\n2\n3\n4\n5\n#n\n6\n");
        assert_eq!(out, "--- a\n+++ b\n@@ -1,2 +1,2 @@\n-1\n+one\n 2\n");
    }

    #[test]
    fn missing_final_line_break() {
        assert_eq!(
            unified_default("a\nb", "a\nb\n", 3),
            "--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b\n"
        );
    }

    #[test]
    fn matches_git_on_a_small_file() {
        let left = "fn main() {\n    let a = 1;\n    let b = 2;\n    println!(\"{}\", a + b);\n}\n";
        let right = "fn main() {\n    let a = 1;\n    let b = 3;\n    let c = 4;\n    println!(\"{}\", a + b + c);\n}\n";
        let expected = "\
--- a
+++ b
@@ -1,5 +1,6 @@
 fn main() {
     let a = 1;
-    let b = 2;
-    println!(\"{}\", a + b);
+    let b = 3;
+    let c = 4;
+    println!(\"{}\", a + b + c);
 }
";
        assert_eq!(unified_default(left, right, 3), expected);
    }
}
