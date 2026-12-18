use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use anydiff_core::diff::split_lines;
use egui::Color32;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

/// Colored byte ranges of each line.
pub type LineStyles = Vec<Vec<(Range<u32>, Color32)>>;

/// Files larger than this are not highlighted.
const MAX_BYTES: usize = 8 * 1024 * 1024;

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    // The syntaxes of bat: those of Sublime Text and many more, such as TypeScript and TOML.
    SET.get_or_init(two_face::syntax::extra_newlines)
}

fn theme(dark: bool) -> &'static Theme {
    static THEMES: OnceLock<ThemeSet> = OnceLock::new();
    let themes = THEMES.get_or_init(ThemeSet::load_defaults);
    let name = if dark {
        "base16-ocean.dark"
    } else {
        "InspiredGitHub"
    };
    &themes.themes[name]
}

/// Syntax colors computed on a background thread.
pub struct Highlight {
    result: Arc<Mutex<Option<Arc<LineStyles>>>>,
}

impl Highlight {
    /// Starts highlighting. `path` selects the syntax by extension, or by the first line if that fails.
    pub fn start(text: String, path: &Path, dark: bool, ctx: egui::Context) -> Self {
        let result = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&result);
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_string);
        std::thread::spawn(move || {
            let styles = highlight(&text, extension.as_deref(), dark);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(styles));
            ctx.request_repaint();
        });
        Highlight { result }
    }

    /// The colors once the thread has finished.
    pub fn get(&self) -> Option<Arc<LineStyles>> {
        self.result
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

fn find_syntax<'a>(
    set: &'a SyntaxSet,
    extension: Option<&str>,
    text: &str,
) -> Option<&'a SyntaxReference> {
    extension
        .and_then(|e| set.find_syntax_by_extension(e))
        .or_else(|| set.find_syntax_by_first_line(text.lines().next().unwrap_or("")))
        .filter(|syntax| syntax.name != "Plain Text")
}

/// Highlights every line. Returns no colors for unknown syntaxes and large texts.
pub fn highlight(text: &str, extension: Option<&str>, dark: bool) -> LineStyles {
    let lines = split_lines(text);
    let set = syntaxes();
    let Some(syntax) = find_syntax(set, extension, text).filter(|_| text.len() <= MAX_BYTES) else {
        return vec![Vec::new(); lines.len()];
    };
    let mut highlighter = HighlightLines::new(syntax, theme(dark));
    lines
        .iter()
        .map(|line| {
            let Ok(regions) = highlighter.highlight_line(line, set) else {
                return Vec::new();
            };
            let mut start = 0u32;
            regions
                .into_iter()
                .map(|(style, piece)| {
                    let end = start + piece.len() as u32;
                    let c = style.foreground;
                    let range = start..end;
                    start = end;
                    (range, Color32::from_rgb(c.r, c.g, c.b))
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust() {
        let styles = highlight("fn main() {}\nlet x = 1;\n", Some("rs"), true);
        assert_eq!(styles.len(), 2);
        let colors: std::collections::HashSet<_> = styles[0].iter().map(|s| s.1).collect();
        assert!(colors.len() > 1);
        assert_eq!(styles[0].last().unwrap().0.end, 13);
    }

    #[test]
    fn highlights_typescript_and_toml() {
        for (text, extension) in [
            ("const x: number = 1;\n", "ts"),
            ("const App = () => <div />;\n", "tsx"),
            ("[package]\nname = \"x\"\n", "toml"),
        ] {
            let styles = highlight(text, Some(extension), true);
            let colors: std::collections::HashSet<_> =
                styles.iter().flatten().map(|s| s.1).collect();
            assert!(colors.len() > 1, "{extension}");
        }
    }

    #[test]
    fn unknown_syntax_has_no_colors() {
        let styles = highlight("a\nb\n", Some("nosuchextension"), true);
        assert_eq!(styles, vec![Vec::new(), Vec::new()]);
    }
}
