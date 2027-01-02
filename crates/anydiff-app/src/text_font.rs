//! The fonts of the system that the text of the files can have.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use fontique::{
    Collection, CollectionOptions, FontStyle, FontWeight, FontWidth, SourceInfo, SourceKind,
};
use read_fonts::{FontRef, TableProvider};

/// A font with characters of one width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFont {
    pub name: String,
    pub path: PathBuf,
    /// The place of the font in its file.
    pub index: u32,
}

impl TextFont {
    /// The font as one value of the settings: the place in the file, the file and the name.
    pub fn to_text(&self) -> Option<String> {
        let path = self.path.to_str()?;
        let text = format!("{}|{path}|{}", self.index, self.name);
        (!text.contains(['\n', '\r']) && !path.contains('|')).then_some(text)
    }

    /// Reads a value of `to_text`.
    pub fn from_text(text: &str) -> Option<TextFont> {
        let mut parts = text.splitn(3, '|');
        Some(TextFont {
            index: parts.next()?.parse().ok()?,
            path: PathBuf::from(parts.next()?),
            name: parts.next().filter(|name| !name.is_empty())?.to_string(),
        })
    }

    /// The bytes of the file, if it still has a font for text.
    pub fn read(&self) -> Option<Vec<u8>> {
        let bytes = std::fs::read(&self.path).ok()?;
        has_one_width(&bytes, self.index).then_some(bytes)
    }
}

/// True if a font has Latin letters, all of the same width.
fn has_one_width(bytes: &[u8], index: u32) -> bool {
    let width = |font: &FontRef, c: char| {
        let glyph = font.cmap().ok()?.map_codepoint(c)?;
        font.hmtx().ok()?.advance(glyph)
    };
    FontRef::from_index(bytes, index).is_ok_and(|font| {
        // A damaged font can have no size.
        if !font.head().is_ok_and(|head| head.units_per_em() > 0) {
            return false;
        }
        // A font of symbols has them in the place of letters. The first bit is for Latin ones.
        if font
            .os2()
            .is_ok_and(|table| table.ul_unicode_range_1() & 1 == 0)
        {
            return false;
        }
        let narrow = width(&font, 'i');
        narrow.is_some_and(|w| w > 0) && ['W', '0', '.'].iter().all(|&c| width(&font, c) == narrow)
    })
}

/// The fonts of the system for text, by name. This reads many files.
pub fn list() -> Vec<TextFont> {
    let mut system = Collection::new(CollectionOptions {
        shared: false,
        system_fonts: true,
    });
    let names: Vec<String> = system.family_names().map(str::to_string).collect();
    let mut fonts: Vec<TextFont> = names
        .into_iter()
        // The names with a dot are fonts that macOS hides.
        .filter(|name| !name.starts_with(['.', '@']))
        .filter_map(|name| {
            let family = system.family_by_name(&name)?;
            let (width, style) = (FontWidth::NORMAL, FontStyle::Normal);
            let font = family.match_font(width, style, FontWeight::NORMAL, false)?;
            let path = file_of(font.source())?;
            let data = font.load(None)?;
            has_one_width(data.as_ref(), font.index()).then(|| TextFont {
                name,
                path: path.to_path_buf(),
                index: font.index(),
            })
        })
        .collect();
    // A font can have a name for each language: the one in ASCII comes first and stays.
    fonts.sort_by_key(|font| (!font.name.is_ascii(), font.name.to_lowercase()));
    let mut seen = HashSet::new();
    fonts.retain(|font| seen.insert((font.path.clone(), font.index)));
    fonts
}

fn file_of(source: &SourceInfo) -> Option<&Path> {
    match source.kind() {
        SourceKind::Path(path) => Some(path),
        SourceKind::Memory(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_is_a_value_of_the_settings() {
        let font = TextFont {
            name: "Mono | Two".to_string(),
            path: PathBuf::from("/fonts/mono = a.ttc"),
            index: 3,
        };
        let text = font.to_text().unwrap();
        assert_eq!(TextFont::from_text(&text), Some(font));
        for text in ["", "x|/a.ttf|A", "0|/a.ttf", "0|/a.ttf|"] {
            assert_eq!(TextFont::from_text(text), None, "{text}");
        }
    }

    #[test]
    fn a_file_that_is_no_font_is_not_used() {
        let font = TextFont {
            name: "Cargo".to_string(),
            path: Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
            index: 0,
        };
        assert_eq!(font.read(), None);
        assert!(!has_one_width(&[], 0));
    }

    #[test]
    fn the_listed_fonts_can_be_read() {
        for font in list() {
            assert!(font.read().is_some(), "{font:?}");
        }
    }
}
