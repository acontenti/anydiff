use std::borrow::Cow;
use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput, Interner};

use crate::content::{LineEnding, line_ending};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Whitespace {
    #[default]
    Exact,
    /// Ignore whitespace at the start and end of each line.
    Trim,
    /// Ignore all whitespace inside lines.
    Ignore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffOptions {
    pub whitespace: Whitespace,
    /// Compare `\r\n`, `\r` and `\n` as equal.
    /// A missing line break at the end of the text is still a difference.
    pub ignore_line_endings: bool,
    /// Compare upper and lower case letters as equal.
    pub ignore_case: bool,
    /// Leave out the changes whose lines all match this pattern, as `diff -I` does.
    /// A merge does not use it.
    pub ignore_lines: Option<LinePattern>,
}

impl Default for DiffOptions {
    fn default() -> Self {
        DiffOptions {
            whitespace: Whitespace::Exact,
            ignore_line_endings: true,
            ignore_case: false,
            ignore_lines: None,
        }
    }
}

/// A regular expression for lines, compiled once and kept for the rest of the process,
/// so that options that hold it can be copied.
#[derive(Clone, Copy)]
pub struct LinePattern(&'static regex::Regex);

impl LinePattern {
    /// Compiles a pattern, or takes the one compiled before with the same text.
    pub fn new(pattern: &str) -> Result<LinePattern, regex::Error> {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};
        static COMPILED: OnceLock<Mutex<HashMap<String, &'static regex::Regex>>> = OnceLock::new();
        let mut compiled = COMPILED
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(regex) = compiled.get(pattern) {
            return Ok(LinePattern(regex));
        }
        let regex: &'static regex::Regex = Box::leak(Box::new(regex::Regex::new(pattern)?));
        compiled.insert(pattern.to_string(), regex);
        Ok(LinePattern(regex))
    }

    pub fn as_str(&self) -> &'static str {
        self.0.as_str()
    }

    /// True if the text of a line, without its line break, matches.
    pub fn matches(&self, line: &str) -> bool {
        self.0.is_match(split_line_break(line).0)
    }
}

impl PartialEq for LinePattern {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for LinePattern {}

impl std::fmt::Debug for LinePattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LinePattern({:?})", self.as_str())
    }
}

/// A changed part of one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// Line index, 0-based.
    pub line: u32,
    /// Byte range inside the line. It covers the line break only if the line break changed.
    pub bytes: Range<u32>,
}

/// A block of changed lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// Line range in the left text, 0-based, end exclusive. Empty for added lines.
    pub left: Range<u32>,
    /// Line range in the right text, 0-based, end exclusive. Empty for removed lines.
    pub right: Range<u32>,
    /// Changed words in the left lines. Empty if the hunk only adds or removes lines, or if it is too large.
    pub left_spans: Vec<Span>,
    /// Changed words in the right lines.
    pub right_spans: Vec<Span>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDiff {
    pub hunks: Vec<Hunk>,
    /// Changed blocks that are no change because of `DiffOptions::ignore_lines`. A printed diff
    /// has them where they are near other changes.
    pub ignored: Vec<Hunk>,
    /// True if the two texts use different line breaks.
    pub line_endings_differ: bool,
    /// The line break of the left text, if the two texts differ in it and that does not count.
    pub left_line_break: Option<&'static str>,
}

impl TextDiff {
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }

    /// True if the two texts use different line breaks and that does not count as a change.
    pub fn line_endings_ignored(&self) -> bool {
        self.left_line_break.is_some()
    }
}

/// What differs between two texts without a hunk, which the options leave out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IgnoredDifferences {
    pub line_endings: bool,
    pub whitespace: bool,
    pub case: bool,
    /// Lines that match `DiffOptions::ignore_lines`
    pub lines: bool,
}

impl IgnoredDifferences {
    /// `diff` is the comparison of the two texts with `options`, without a hunk.
    pub fn new(left: &str, right: &str, diff: &TextDiff, options: &DiffOptions) -> Self {
        let mut found = IgnoredDifferences {
            lines: !diff.ignored.is_empty(),
            ..Self::default()
        };
        if left == right {
            return found;
        }
        let (left, right) = (split_lines(left), split_lines(right));
        let without = [
            DiffOptions {
                ignore_line_endings: false,
                ..*options
            },
            DiffOptions {
                whitespace: Whitespace::Exact,
                ..*options
            },
            DiffOptions {
                ignore_case: false,
                ..*options
            },
        ];
        // The lines between the ignored blocks are in pairs.
        let (mut l, mut r) = (0, 0);
        let ends = diff.ignored.iter().map(|hunk| {
            let next = (hunk.left.end as usize, hunk.right.end as usize);
            (hunk.left.start as usize, next)
        });
        for (end, next) in ends.chain([(left.len(), (left.len(), right.len()))]) {
            for (a, b) in left[l..end].iter().zip(&right[r..]) {
                if a == b {
                    continue;
                }
                let differs = without.map(|options| line_key(a, &options) != line_key(b, &options));
                found.line_endings |= differs[0];
                found.whitespace |= differs[1];
                found.case |= differs[2];
            }
            (l, r) = next;
        }
        found
    }
}

/// Word diff runs only on hunks with at most this many bytes on each side.
const INLINE_MAX_BYTES: usize = 64 * 1024;

/// Splits text into lines. Each line keeps its line break. The last line has none if the text does not end with one.
pub fn split_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(&text[start..=i]);
                start = i + 1;
            }
            b'\r' => {
                let end = if bytes.get(i + 1) == Some(&b'\n') {
                    i + 1
                } else {
                    i
                };
                lines.push(&text[start..=end]);
                start = end + 1;
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    if start < bytes.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Splits a line into its text and its line break.
pub fn split_line_break(line: &str) -> (&str, &str) {
    let body = line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .or_else(|| line.strip_suffix('\r'))
        .unwrap_or(line);
    (body, &line[body.len()..])
}

/// Line ranges of the changed blocks of two lists of lines, without word spans.
pub(crate) fn line_hunks(
    left_lines: &[&str],
    right_lines: &[&str],
    options: &DiffOptions,
) -> Vec<(Range<u32>, Range<u32>)> {
    line_diff(left_lines, right_lines, options)
        .hunks()
        .map(|hunk| (hunk.before, hunk.after))
        .collect()
}

fn line_diff(left_lines: &[&str], right_lines: &[&str], options: &DiffOptions) -> Diff {
    let mut interner = Interner::new(left_lines.len() + right_lines.len());
    let before = left_lines
        .iter()
        .map(|line| interner.intern(line_key(line, options)))
        .collect();
    let after = right_lines
        .iter()
        .map(|line| interner.intern(line_key(line, options)))
        .collect();
    let input = InternedInput {
        before,
        after,
        interner,
    };
    let mut line_diff = Diff::compute(Algorithm::Histogram, &input);
    line_diff.postprocess_lines(&input);
    line_diff
}

/// The left and right line ranges of the changed blocks of two texts, also those that
/// `DiffOptions::ignore_lines` leaves out.
pub fn line_changes(
    left: &str,
    right: &str,
    options: &DiffOptions,
) -> Vec<(Range<u32>, Range<u32>)> {
    line_hunks(&split_lines(left), &split_lines(right), options)
}

/// The number of lines that are added and removed from `left` to `right`, as [`diff`] finds them.
pub fn count_changes(left: &str, right: &str, options: &DiffOptions) -> (u32, u32) {
    let (left_lines, right_lines) = (split_lines(left), split_lines(right));
    line_hunks(&left_lines, &right_lines, options)
        .into_iter()
        .filter(|(left, right)| !is_ignored(&left_lines, left, &right_lines, right, options))
        .fold((0, 0), |(added, removed), (left, right)| {
            (added + right.len() as u32, removed + left.len() as u32)
        })
}

/// True if every line of a changed block matches `DiffOptions::ignore_lines`.
fn is_ignored(
    left_lines: &[&str],
    left: &Range<u32>,
    right_lines: &[&str],
    right: &Range<u32>,
    options: &DiffOptions,
) -> bool {
    options.ignore_lines.is_some_and(|pattern| {
        let all_match = |lines: &[&str], range: &Range<u32>| {
            lines[range.start as usize..range.end as usize]
                .iter()
                .all(|line| pattern.matches(line))
        };
        all_match(left_lines, left) && all_match(right_lines, right)
    })
}

/// Compares two texts line by line, then word by word inside each changed block.
pub fn diff(left: &str, right: &str, options: &DiffOptions) -> TextDiff {
    diff_aligned(left, right, options, &[])
}

/// As [`diff`], with pairs of a left and a right line that stay side by side. The lines of a pair
/// are compared only with each other, and so are the lines before it and those after it. A pair
/// that is not after the one before it on both sides does not count.
pub fn diff_aligned(
    left: &str,
    right: &str,
    options: &DiffOptions,
    aligned: &[(u32, u32)],
) -> TextDiff {
    let left_lines = split_lines(left);
    let right_lines = split_lines(right);
    let (left_end, right_end) = (left_lines.len() as u32, right_lines.len() as u32);
    // The changed blocks of a part of both texts
    let compare = |left: Range<u32>, right: Range<u32>| {
        let part = line_hunks(
            &left_lines[left.start as usize..left.end as usize],
            &right_lines[right.start as usize..right.end as usize],
            options,
        );
        let moved = move |range: Range<u32>, by: u32| range.start + by..range.end + by;
        part.into_iter()
            .map(move |(before, after)| (moved(before, left.start), moved(after, right.start)))
    };
    let mut blocks: Vec<(Range<u32>, Range<u32>)> = Vec::new();
    let (mut l, mut r) = (0, 0);
    let pairs = aligned.iter().map(|&(a, b)| (a, b, true));
    for (a, b, pair) in pairs.chain([(left_end, right_end, false)]) {
        if a < l || b < r || a > left_end || b > right_end {
            continue;
        }
        if pair && (a == left_end || b == right_end) {
            continue;
        }
        for (left, right) in compare(l..a, r..b) {
            match blocks.last_mut() {
                // The changed lines after a pair that differs are one block with it.
                Some(last) if last.0.end == left.start && last.1.end == right.start => {
                    (last.0.end, last.1.end) = (left.end, right.end);
                }
                _ => blocks.push((left, right)),
            }
        }
        (l, r) = (a, b);
        if pair {
            blocks.extend(compare(a..a + 1, b..b + 1));
            (l, r) = (a + 1, b + 1);
        }
    }

    let (hunks, ignored) = blocks
        .into_iter()
        .map(|(left, right)| {
            let left_part = &left_lines[left.start as usize..left.end as usize];
            let right_part = &right_lines[right.start as usize..right.end as usize];
            let (left_spans, right_spans) =
                word_diff(left_part, left.start, right_part, right.start, options);
            Hunk {
                left,
                right,
                left_spans,
                right_spans,
            }
        })
        .partition(|hunk| !is_ignored(&left_lines, &hunk.left, &right_lines, &hunk.right, options));

    let (left_eol, right_eol) = (line_ending(left), line_ending(right));
    let line_endings_differ =
        left_eol != right_eol && left_eol != LineEnding::None && right_eol != LineEnding::None;
    let left_line_break = match left_eol {
        LineEnding::CrLf => "\r\n",
        _ => "\n",
    };
    TextDiff {
        hunks,
        ignored,
        line_endings_differ,
        left_line_break: (line_endings_differ && options.ignore_line_endings)
            .then_some(left_line_break),
    }
}

pub(crate) fn line_key<'a>(line: &'a str, options: &DiffOptions) -> Cow<'a, [u8]> {
    if options.whitespace == Whitespace::Exact
        && !options.ignore_line_endings
        && !options.ignore_case
    {
        return Cow::Borrowed(line.as_bytes());
    }
    let (body, line_break) = split_line_break(line);
    let body: Cow<'a, str> = match options.whitespace {
        Whitespace::Exact => Cow::Borrowed(body),
        Whitespace::Trim => Cow::Borrowed(body.trim()),
        Whitespace::Ignore if body.contains(char::is_whitespace) => {
            Cow::Owned(body.chars().filter(|c| !c.is_whitespace()).collect())
        }
        Whitespace::Ignore => Cow::Borrowed(body),
    };
    let body = if options.ignore_case && body.chars().any(char::is_uppercase) {
        Cow::Owned(body.to_lowercase())
    } else {
        body
    };
    let line_break = match line_break {
        "" => "",
        _ if options.ignore_line_endings => "\n",
        other => other,
    };
    match body {
        Cow::Borrowed(body) if line_break.is_empty() => Cow::Borrowed(body.as_bytes()),
        Cow::Borrowed(body)
            if line.as_bytes().starts_with(body.as_bytes())
                && &line[body.len()..] == line_break =>
        {
            Cow::Borrowed(line.as_bytes())
        }
        body => {
            let mut key = body.into_owned().into_bytes();
            key.extend_from_slice(line_break.as_bytes());
            Cow::Owned(key)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenClass {
    Word,
    Space,
    LineBreak,
    Other,
}

struct Token<'a> {
    line: u32,
    bytes: Range<u32>,
    text: &'a str,
}

fn char_class(c: char) -> TokenClass {
    if c == '\r' || c == '\n' {
        TokenClass::LineBreak
    } else if c.is_whitespace() {
        TokenClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        TokenClass::Word
    } else {
        TokenClass::Other
    }
}

/// Splits lines into words, whitespace runs, single punctuation characters and line breaks.
/// Whitespace and line breaks are left out when the options ignore them.
fn tokenize<'a>(lines: &[&'a str], first_line: u32, options: &DiffOptions) -> Vec<Token<'a>> {
    let mut tokens = Vec::new();
    for (offset, line) in lines.iter().enumerate() {
        let line_index = first_line + offset as u32;
        let mut chars = line.char_indices().peekable();
        while let Some((start, c)) = chars.next() {
            let class = char_class(c);
            let mut end = start + c.len_utf8();
            if class != TokenClass::Other {
                while let Some(&(next, nc)) = chars.peek() {
                    if char_class(nc) != class {
                        break;
                    }
                    end = next + nc.len_utf8();
                    chars.next();
                }
            }
            let keep = match class {
                TokenClass::Space => options.whitespace == Whitespace::Exact,
                TokenClass::LineBreak => !options.ignore_line_endings,
                TokenClass::Word | TokenClass::Other => true,
            };
            if keep {
                tokens.push(Token {
                    line: line_index,
                    bytes: start as u32..end as u32,
                    text: &line[start..end],
                });
            }
        }
    }
    tokens
}

fn word_diff(
    left: &[&str],
    left_start: u32,
    right: &[&str],
    right_start: u32,
    options: &DiffOptions,
) -> (Vec<Span>, Vec<Span>) {
    let size = |lines: &[&str]| lines.iter().map(|line| line.len()).sum::<usize>();
    if left.is_empty()
        || right.is_empty()
        || size(left) > INLINE_MAX_BYTES
        || size(right) > INLINE_MAX_BYTES
    {
        return (Vec::new(), Vec::new());
    }
    let left_tokens = tokenize(left, left_start, options);
    let right_tokens = tokenize(right, right_start, options);

    let mut interner = Interner::new(left_tokens.len() + right_tokens.len());
    let key = |text| token_key(text, options);
    let before = left_tokens
        .iter()
        .map(|t| interner.intern(key(t.text)))
        .collect();
    let after = right_tokens
        .iter()
        .map(|t| interner.intern(key(t.text)))
        .collect();
    let input = InternedInput {
        before,
        after,
        interner,
    };
    let mut token_diff = Diff::compute(Algorithm::Myers, &input);
    token_diff.postprocess_no_heuristic(&input);

    let left_changed = (0..left_tokens.len()).filter(|&i| token_diff.is_removed(i as u32));
    let right_changed = (0..right_tokens.len()).filter(|&i| token_diff.is_added(i as u32));
    (
        merge_spans(left_changed.map(|i| &left_tokens[i]), left, left_start),
        merge_spans(right_changed.map(|i| &right_tokens[i]), right, right_start),
    )
}

/// The text that a token is compared by: in lower case if the options ignore case.
fn token_key<'a>(text: &'a str, options: &DiffOptions) -> Cow<'a, str> {
    if options.ignore_case {
        Cow::Owned(text.to_lowercase())
    } else {
        Cow::Borrowed(text)
    }
}

/// Joins changed tokens on the same line when only whitespace is between them.
fn merge_spans<'a>(
    changed: impl Iterator<Item = &'a Token<'a>>,
    lines: &[&str],
    first_line: u32,
) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for token in changed {
        if let Some(last) = spans.last_mut()
            && last.line == token.line
        {
            let line = lines[(token.line - first_line) as usize];
            let gap = &line[last.bytes.end as usize..token.bytes.start as usize];
            if gap
                .chars()
                .all(|c| c.is_whitespace() && c != '\r' && c != '\n')
            {
                last.bytes.end = token.bytes.end;
                continue;
            }
        }
        spans.push(Span {
            line: token.line,
            bytes: token.bytes.clone(),
        });
    }
    spans
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_the_options_leave_out() {
        let found = |left: &str, right: &str, options: &DiffOptions| {
            let result = diff(left, right, options);
            assert!(result.hunks.is_empty(), "{left:?} {right:?}");
            let found = IgnoredDifferences::new(left, right, &result, options);
            [
                found.line_endings,
                found.whitespace,
                found.case,
                found.lines,
            ]
        };
        let default = DiffOptions::default();
        assert_eq!(found("a\nb\n", "a\nb\n", &default), [false; 4]);
        assert_eq!(
            found("a\nb\n", "a\r\nb\r\n", &default),
            [true, false, false, false]
        );
        // Both are mixed, in different lines.
        assert_eq!(
            found("a\r\nb\n", "a\nb\r\n", &default),
            [true, false, false, false]
        );
        let loose = DiffOptions {
            whitespace: Whitespace::Ignore,
            ignore_case: true,
            ignore_lines: Some(LinePattern::new("^#").unwrap()),
            ..default
        };
        assert_eq!(found("a b\n", "ab\n", &loose), [false, true, false, false]);
        assert_eq!(found("Ab\n", "aB\n", &loose), [false, false, true, false]);
        assert_eq!(
            found("#1\n#2\na\nB\n", "#3\na\nb\n", &loose),
            [false, false, true, true]
        );
    }

    #[test]
    fn ignore_case_compares_letters_without_case() {
        let options = DiffOptions {
            ignore_case: true,
            ..DiffOptions::default()
        };
        assert!(diff("Hello World\n", "hello world\n", &options).is_empty());
        let changed = diff("Hello World\n", "hello there\n", &options);
        assert_eq!(changed.hunks.len(), 1);
        // Only the word that differs in more than case is marked.
        let span = &changed.hunks[0].right_spans[0];
        assert_eq!(span.bytes, 6..11);
        assert!(!diff("Hello\n", "hello\n", &DiffOptions::default()).is_empty());
    }

    #[test]
    fn ignored_lines_drop_changes_whose_lines_all_match() {
        let options = DiffOptions {
            ignore_lines: Some(LinePattern::new("^// (Date|Version):").unwrap()),
            ..DiffOptions::default()
        };
        let left = "// Date: 1 May\ncode\n// Version: 1\nmore\nend\n";
        let right = "// Date: 2 May\ncode\n// Version: 2\nmore\nEND\n";
        let result = diff(left, right, &options);
        assert_eq!(result.hunks.len(), 1);
        assert_eq!(result.hunks[0].left, 4..5);
        // A change with one line that does not match stays whole.
        let right = "// Date: 2 May\nother code\n// Version: 1\nmore\nend\n";
        let result = diff(left, right, &options);
        assert_eq!(result.hunks.len(), 1);
        assert_eq!(result.hunks[0].left, 0..2);
        // Added and removed lines that match are left out too.
        assert!(diff("a\n", "a\n// Date: now\n", &options).is_empty());
        let right = "// Date: 2 May\ncode\n// Version: 1\nEND\nmore\n";
        assert_eq!(count_changes(left, right, &options), (1, 1));
        assert_eq!(count_changes(left, right, &DiffOptions::default()), (2, 2));
    }

    #[test]
    fn line_patterns_are_compiled_once() {
        let a = LinePattern::new("x+").unwrap();
        let b = LinePattern::new("x+").unwrap();
        assert_eq!(a, b);
        assert!(std::ptr::eq(a.0, b.0));
        assert!(LinePattern::new("(").is_err());
    }

    use super::*;

    fn ranges(diff: &TextDiff) -> Vec<(Range<u32>, Range<u32>)> {
        diff.hunks
            .iter()
            .map(|h| (h.left.clone(), h.right.clone()))
            .collect()
    }

    fn span_texts<'a>(text: &'a str, spans: &[Span]) -> Vec<&'a str> {
        let lines = split_lines(text);
        spans
            .iter()
            .map(|s| &lines[s.line as usize][s.bytes.start as usize..s.bytes.end as usize])
            .collect()
    }

    #[test]
    fn split_lines_keeps_line_breaks() {
        assert_eq!(split_lines("a\nb\r\nc\rd"), ["a\n", "b\r\n", "c\r", "d"]);
        assert_eq!(split_lines("a\n"), ["a\n"]);
        assert!(split_lines("").is_empty());
    }

    #[test]
    fn identical() {
        assert!(diff("a\nb\n", "a\nb\n", &DiffOptions::default()).is_empty());
    }

    #[test]
    fn insert_delete_modify() {
        let options = DiffOptions::default();
        assert_eq!(
            ranges(&diff("a\nc\n", "a\nb\nc\n", &options)),
            [(1..1, 1..2)]
        );
        assert_eq!(
            ranges(&diff("a\nb\nc\n", "a\nc\n", &options)),
            [(1..2, 1..1)]
        );
        assert_eq!(
            ranges(&diff("a\nb\nc\n", "a\nB\nc\n", &options)),
            [(1..2, 1..2)]
        );
    }

    #[test]
    fn aligned_lines_stay_side_by_side() {
        let options = DiffOptions::default();
        let (left, right) = ("x\na\nb\nend\n", "a\ny\nb\nend\n");
        assert_eq!(
            ranges(&diff(left, right, &options)),
            [(0..1, 0..0), (2..2, 1..2)]
        );
        // The first lines are side by side, and then `a` is no equal line.
        let aligned = diff_aligned(left, right, &options, &[(1, 1)]);
        assert_eq!(ranges(&aligned), [(0..1, 0..1), (1..2, 1..2)]);
        // Equal lines next to a pair do not take it apart.
        let equal = diff_aligned("foo\nbar\n", "new\nfoo\nbar\n", &options, &[(0, 0)]);
        assert_eq!(ranges(&equal), [(0..1, 0..2)]);
        // A pair out of order or past the end does not count.
        let aligned = diff_aligned(left, right, &options, &[(1, 1), (2, 0), (9, 9)]);
        assert_eq!(ranges(&aligned), [(0..1, 0..1), (1..2, 1..2)]);
        // A patch of it is complete.
        let text = crate::unified::unified(left, right, &aligned, 1, "a", "b");
        assert_eq!(text, "--- a\n+++ b\n@@ -1,3 +1,3 @@\n-x\n+a\n-a\n+y\n b\n");
    }

    #[test]
    fn whitespace_options() {
        let left = "fn x() {\n    a;\n}\n";
        let right = "fn x() {\n  a; \n}\n";
        let exact = DiffOptions::default();
        let trim = DiffOptions {
            whitespace: Whitespace::Trim,
            ..exact
        };
        let ignore = DiffOptions {
            whitespace: Whitespace::Ignore,
            ..exact
        };
        assert_eq!(diff(left, right, &exact).hunks.len(), 1);
        assert!(diff(left, right, &trim).is_empty());
        assert!(diff("a b\n", "ab\n", &ignore).is_empty());
        assert!(!diff("a b\n", "ab\n", &trim).is_empty());
    }

    #[test]
    fn line_endings() {
        let strict = DiffOptions {
            ignore_line_endings: false,
            ..DiffOptions::default()
        };
        let result = diff("a\r\nb\r\n", "a\nb\n", &DiffOptions::default());
        assert!(result.is_empty());
        assert!(result.line_endings_differ);
        assert_eq!(
            ranges(&diff("a\r\nb\r\n", "a\nb\n", &strict)),
            [(0..2, 0..2)]
        );
        assert!(!diff("a\n", "a\n", &strict).line_endings_differ);
    }

    #[test]
    fn missing_final_line_break_is_a_change() {
        let result = diff("a\nb", "a\nb\n", &DiffOptions::default());
        assert_eq!(ranges(&result), [(1..2, 1..2)]);
    }

    #[test]
    fn word_spans() {
        let left = "let x = 1;\n";
        let right = "let y = 1;\n";
        let result = diff(left, right, &DiffOptions::default());
        assert_eq!(span_texts(left, &result.hunks[0].left_spans), ["x"]);
        assert_eq!(span_texts(right, &result.hunks[0].right_spans), ["y"]);
    }

    #[test]
    fn word_spans_merge_over_whitespace() {
        let left = "a b c\n";
        let right = "a x y c\n";
        let result = diff(left, right, &DiffOptions::default());
        assert_eq!(span_texts(left, &result.hunks[0].left_spans), ["b"]);
        assert_eq!(span_texts(right, &result.hunks[0].right_spans), ["x y"]);
    }

    #[test]
    fn word_spans_use_byte_offsets() {
        let left = "città è bella\n";
        let right = "città era bella\n";
        let result = diff(left, right, &DiffOptions::default());
        assert_eq!(span_texts(left, &result.hunks[0].left_spans), ["è"]);
        assert_eq!(span_texts(right, &result.hunks[0].right_spans), ["era"]);
    }

    #[test]
    fn word_spans_on_line_break_change() {
        let strict = DiffOptions {
            ignore_line_endings: false,
            ..DiffOptions::default()
        };
        let left = "a\r\n";
        let right = "a\n";
        let result = diff(left, right, &strict);
        assert_eq!(span_texts(left, &result.hunks[0].left_spans), ["\r\n"]);
        assert_eq!(span_texts(right, &result.hunks[0].right_spans), ["\n"]);
    }

    #[test]
    fn no_word_spans_for_pure_insert() {
        let result = diff("a\n", "a\nb\n", &DiffOptions::default());
        assert!(result.hunks[0].left_spans.is_empty());
        assert!(result.hunks[0].right_spans.is_empty());
    }
}
