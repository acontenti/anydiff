use egui::Color32;

use crate::layout::HunkKind;

/// Diff colors for the dark and the light theme.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub inserted: Color32,
    pub inserted_word: Color32,
    pub deleted: Color32,
    pub deleted_word: Color32,
    pub modified: Color32,
    pub modified_word: Color32,
    pub conflict: Color32,
    pub conflict_word: Color32,
    pub moved: Color32,
    pub moved_word: Color32,
    pub line_number: Color32,
    pub text: Color32,
    pub gutter: Color32,
    /// Outline of the current change.
    pub current: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Palette {
                inserted: Color32::from_rgb(0x29, 0x44, 0x36),
                inserted_word: Color32::from_rgb(0x3a, 0x6b, 0x46),
                deleted: Color32::from_rgb(0x48, 0x4a, 0x4a),
                deleted_word: Color32::from_rgb(0x6a, 0x6c, 0x6c),
                modified: Color32::from_rgb(0x38, 0x55, 0x70),
                modified_word: Color32::from_rgb(0x4b, 0x72, 0x9a),
                conflict: Color32::from_rgb(0x5c, 0x33, 0x33),
                conflict_word: Color32::from_rgb(0x8a, 0x47, 0x47),
                moved: Color32::from_rgb(0x45, 0x3a, 0x5e),
                moved_word: Color32::from_rgb(0x64, 0x54, 0x88),
                line_number: Color32::from_rgb(0x80, 0x80, 0x80),
                text: Color32::from_rgb(0xd4, 0xd4, 0xd4),
                gutter: Color32::from_rgb(0x2b, 0x2d, 0x30),
                current: Color32::from_rgb(0xe8, 0xb3, 0x3c),
            }
        } else {
            Palette {
                inserted: Color32::from_rgb(0xd5, 0xf0, 0xd5),
                inserted_word: Color32::from_rgb(0xa8, 0xdc, 0xa8),
                deleted: Color32::from_rgb(0xe3, 0xe3, 0xe3),
                deleted_word: Color32::from_rgb(0xc6, 0xc6, 0xc6),
                modified: Color32::from_rgb(0xd6, 0xe6, 0xf7),
                modified_word: Color32::from_rgb(0xa9, 0xc8, 0xeb),
                conflict: Color32::from_rgb(0xf7, 0xd7, 0xd7),
                conflict_word: Color32::from_rgb(0xe8, 0xa8, 0xa8),
                moved: Color32::from_rgb(0xea, 0xe0, 0xf7),
                moved_word: Color32::from_rgb(0xd0, 0xbd, 0xec),
                line_number: Color32::from_rgb(0x99, 0x99, 0x99),
                text: Color32::from_rgb(0x20, 0x20, 0x20),
                gutter: Color32::from_rgb(0xf0, 0xf0, 0xf0),
                current: Color32::from_rgb(0xd0, 0x8a, 0x00),
            }
        }
    }

    pub fn block(&self, kind: HunkKind) -> Color32 {
        match kind {
            HunkKind::Inserted => self.inserted,
            HunkKind::Deleted => self.deleted,
            HunkKind::Modified => self.modified,
            HunkKind::Conflict => self.conflict,
        }
    }

    pub fn word(&self, kind: HunkKind) -> Color32 {
        match kind {
            HunkKind::Inserted => self.inserted_word,
            HunkKind::Deleted => self.deleted_word,
            HunkKind::Modified => self.modified_word,
            HunkKind::Conflict => self.conflict_word,
        }
    }
}

/// Smallest contrast of text on the background of a change.
/// It is about that of a comment of the dark syntax theme on the dark window.
const MIN_CONTRAST: f32 = 3.5;

/// Relative luminance of a color, as WCAG 2 defines it.
fn luminance(color: Color32) -> f32 {
    let channel = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
}

/// Contrast ratio of two colors, from 1 to 21, as WCAG 2 defines it.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The color of text on `background`, mixed toward white or black until it is readable.
/// A transparent background leaves the color as it is.
pub fn readable(color: Color32, background: Color32) -> Color32 {
    if background.a() == 0 {
        return color;
    }
    let target = if luminance(color) >= luminance(background) {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    (0..=10)
        .map(|step| color.lerp_to_gamma(target, step as f32 / 10.0))
        .find(|&mixed| contrast(mixed, background) >= MIN_CONTRAST)
        .unwrap_or(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_of_black_and_white() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 0.01);
    }

    #[test]
    fn text_on_changes_is_readable() {
        let comment = Color32::from_rgb(0x65, 0x73, 0x7e);
        for dark in [true, false] {
            let palette = Palette::new(dark);
            for kind in [
                HunkKind::Inserted,
                HunkKind::Deleted,
                HunkKind::Modified,
                HunkKind::Conflict,
            ] {
                for background in [palette.block(kind), palette.word(kind)] {
                    for color in [comment, palette.text] {
                        let shown = readable(color, background);
                        assert!(contrast(shown, background) >= MIN_CONTRAST);
                    }
                }
            }
            for background in [palette.moved, palette.moved_word] {
                assert!(contrast(palette.text, background) >= MIN_CONTRAST);
            }
        }
    }

    #[test]
    fn readable_colors_stay_the_same() {
        let palette = Palette::new(true);
        assert_eq!(readable(palette.text, palette.modified), palette.text);
        let comment = Color32::from_rgb(0x65, 0x73, 0x7e);
        assert_eq!(readable(comment, Color32::TRANSPARENT), comment);
    }
}
