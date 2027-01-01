//! The text and options of the find bar, and the texts that replace its matches.

use std::cell::RefCell;
use std::ops::Range;

use regex::{Captures, Regex, RegexBuilder};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
}

/// The pattern of a query with its options, or the error of the regular expression.
type Compiled = (String, FindOptions, Result<Regex, String>);

#[derive(Default)]
pub struct FindBar {
    pub query: String,
    pub options: FindOptions,
    /// The query field takes the focus in the next frame.
    pub focus: bool,
    /// The row with the replacement is shown.
    pub replace: bool,
    pub replacement: String,
    pub focus_replacement: bool,
    compiled: RefCell<Option<Compiled>>,
}

impl FindBar {
    pub fn new(options: FindOptions) -> FindBar {
        FindBar {
            options,
            ..FindBar::default()
        }
    }

    /// The pattern of the query, compiled once for each text and options. None for an empty query.
    pub fn regex(&self) -> Option<Result<Regex, String>> {
        if self.query.is_empty() {
            return None;
        }
        let mut compiled = self.compiled.borrow_mut();
        if let Some((query, options, regex)) = &*compiled
            && *query == self.query
            && *options == self.options
        {
            return Some(regex.clone());
        }
        let regex = compile(&self.query, self.options);
        *compiled = Some((self.query.clone(), self.options, regex.clone()));
        Some(regex)
    }

    /// The matches in `text` that `places` has, with the text that replaces each one.
    /// Line breaks of the replacement are `line_break`.
    pub fn replacements(
        &self,
        text: &str,
        line_break: &str,
        places: impl Fn(&Range<usize>) -> bool,
    ) -> Vec<(Range<usize>, String)> {
        let Some(Ok(regex)) = self.regex() else {
            return Vec::new();
        };
        regex
            .captures_iter(text)
            .filter_map(|captures| {
                let range = captures.get(0)?.range();
                if range.is_empty() || !places(&range) {
                    return None;
                }
                let new = match self.options.regex {
                    true => expand(&self.replacement, &captures, line_break),
                    false => self.replacement.clone(),
                };
                Some((range, new))
            })
            .collect()
    }
}

/// The buttons of the options of a search.
pub fn option_buttons(ui: &mut egui::Ui, options: &mut FindOptions) {
    for (on, text, name) in [
        (&mut options.match_case, "Aa", "Match case"),
        (&mut options.whole_word, "ab", "Match whole word"),
        (&mut options.regex, ".*", "Use regular expression"),
    ] {
        let option = ui.selectable_label(*on, text).on_hover_text(name);
        option.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, name));
        if option.clicked() {
            *on = !*on;
        }
    }
}

fn compile(query: &str, options: FindOptions) -> Result<Regex, String> {
    let pattern = match options.regex {
        true => query.to_string(),
        false => regex::escape(query),
    };
    let build = |pattern: &str| {
        RegexBuilder::new(pattern)
            .case_insensitive(!options.match_case)
            .multi_line(true)
            .crlf(true)
            .build()
            .map_err(|error| error.to_string())
    };
    // The error names the pattern of the user, not the one with the word boundaries.
    let regex = build(&pattern)?;
    let pattern = match options.regex {
        true => any_line_break(&pattern),
        false => pattern,
    };
    match options.whole_word {
        // The half boundaries are for a match that starts or ends with no character of a word.
        true => build(&format!(
            r"(?:\b{{start-half}}|\b)(?:{pattern})(?:\b{{end-half}}|\b)"
        )),
        false if options.regex => build(&pattern),
        false => Ok(regex),
    }
}

/// A pattern whose `\n` is any line break, as the lines of a text can end with CRLF. A CR counts
/// alone only without an LF after it. In a set of characters `\n` is both characters.
fn any_line_break(pattern: &str) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars();
    // How many sets are open, and whether the last one has no character yet
    let (mut sets, mut empty) = (0, false);
    while let Some(c) = chars.next() {
        let starts = empty;
        empty = false;
        match c {
            '\\' => match chars.next() {
                Some('n') if sets > 0 => out.push_str(r"\r\n"),
                Some('n') => out.push_str(r"(?:\r\n|\n|(?mR:\r^))"),
                next => {
                    out.push('\\');
                    out.extend(next);
                }
            },
            _ => {
                match c {
                    '[' => (sets, empty) = (sets + 1, true),
                    '^' => empty = starts,
                    // A `]` that is the first character of a set does not end it.
                    ']' if !starts && sets > 0 => sets -= 1,
                    _ => {}
                }
                out.push(c);
            }
        }
    }
    out
}

/// The replacement with its `$1`, `$&` and `$$`, and the escapes `\n`, `\t` and `\\`.
fn expand(replacement: &str, captures: &Captures, line_break: &str) -> String {
    let mut out = String::new();
    let mut rest = replacement;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        let next = rest.chars().next();
        match (c, next) {
            ('$', Some('$')) => out.push('$'),
            ('$', Some('&')) => out.push_str(&captures[0]),
            ('$', Some('0'..='9')) => {
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                // As many digits as make the number of a group
                let group = (1..=digits.min(3)).rev().find_map(|n| {
                    let group: usize = rest[..n].parse().ok()?;
                    (group < captures.len()).then_some((n, group))
                });
                let Some((n, group)) = group else {
                    out.push('$');
                    continue;
                };
                out.push_str(captures.get(group).map_or("", |m| m.as_str()));
                rest = &rest[n..];
                continue;
            }
            ('\\', Some('n')) => out.push_str(line_break),
            ('\\', Some('t')) => out.push('\t'),
            ('\\', Some('\\')) => out.push('\\'),
            _ => {
                out.push(c);
                continue;
            }
        }
        rest = &rest[1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(query: &str, replacement: &str, options: FindOptions) -> FindBar {
        FindBar {
            query: query.to_string(),
            replacement: replacement.to_string(),
            options,
            ..FindBar::default()
        }
    }

    const PLAIN: FindOptions = FindOptions {
        match_case: false,
        whole_word: false,
        regex: false,
    };
    const REGEX: FindOptions = FindOptions {
        regex: true,
        ..PLAIN
    };

    fn replaced(bar: &FindBar, text: &str) -> String {
        let mut text = text.to_string();
        let parts = bar.replacements(&text, "\r\n", |_| true);
        for (range, new) in parts.into_iter().rev() {
            text.replace_range(range, &new);
        }
        text
    }

    #[test]
    fn options_choose_the_matches() {
        let count = |query, options, text: &str| {
            let regex = bar(query, "", options).regex().unwrap().unwrap();
            regex.find_iter(text).count()
        };
        assert_eq!(count("a.b", PLAIN, "a.b A.B axb"), 2);
        let case = FindOptions {
            match_case: true,
            ..PLAIN
        };
        assert_eq!(count("a.b", case, "a.b A.B axb"), 1);
        assert_eq!(count("a.b", REGEX, "a.b A.B axb"), 3);
        let word = FindOptions {
            whole_word: true,
            ..PLAIN
        };
        assert_eq!(count("on", word, "on one on_ (on) on"), 3);
        // A word boundary next to a character that is in no word
        assert_eq!(count("$x", word, "$x a$x $xy"), 2);
        let both = FindOptions {
            whole_word: true,
            ..REGEX
        };
        assert_eq!(count("a|b", both, "a b ab"), 2);
        assert_eq!(count("^b$", REGEX, "a\r\nb\r\nb"), 2);
        let error = bar("(", "", both).regex().unwrap().unwrap_err();
        assert!(error.contains("unclosed group") && !error.contains("start-half"));
        assert!(bar("", "", REGEX).regex().is_none());
    }

    #[test]
    fn replacements_use_groups_only_with_regular_expressions() {
        assert_eq!(replaced(&bar("a", "$1\\n", PLAIN), "a b"), "$1\\n b");
        let swap = bar(r"(\w+)=(\w+)", "$2=$1", REGEX);
        assert_eq!(replaced(&swap, "a=1, b=2"), "1=a, 2=b");
        assert_eq!(
            replaced(&bar("(a)", "$10 $$1 $& $3", REGEX), "a"),
            "a0 $1 a $3"
        );
        assert_eq!(
            replaced(&bar(", ", "\\n\\t\\\\", REGEX), "a, b"),
            "a\r\n\t\\b"
        );
        // A line break of the query is that of the text, whatever it is.
        assert_eq!(replaced(&bar(r"\n", ",", REGEX), "a\r\nb\nc"), "a,b,c");
        assert_eq!(
            replaced(&bar(r"b\n\n", "-\\n", REGEX), "b\r\n\r\nc"),
            "-\r\nc"
        );
        assert_eq!(replaced(&bar(r"[\n,]\\n", "-", REGEX), ",\\n"), "-");
        let blank = bar(r"\n\n", ",", REGEX);
        assert_eq!(replaced(&blank, "a\r\nb\r\n\r\nc"), "a\r\nb,c");
        assert_eq!(replaced(&blank, "a\nb\n\nc\r\rd"), "a\nb,c,d");
        let rest = bar(r"a[^\n]*", "X", REGEX);
        assert_eq!(replaced(&rest, "abc\r\nb"), "X\r\nb");
        let set = bar(r"[[:digit:]\n]+", "-", REGEX);
        assert_eq!(replaced(&set, "a1\r\n2(b)"), "a-(b)");
        assert_eq!(replaced(&bar(r"[]\n]+", "-", REGEX), "a]\r\nb"), "a-b");
        // Empty matches are not replaced.
        assert_eq!(replaced(&bar("x*", "-", REGEX), "axxb"), "a-b");
    }
}
