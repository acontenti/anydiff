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
