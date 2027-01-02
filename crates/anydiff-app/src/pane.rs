use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anydiff_core::content::{decode, encode, missing_character};
use anydiff_core::{Content, LineEnding, TextFormat};

use crate::editor::Editor;
use crate::highlight::{Highlight, LineStyles};
use crate::merge_file::{Followed, Written};

/// One side of a file comparison.
#[derive(Default)]
pub struct FileInput {
    pub label: String,
    /// Path shown in the header. Its extension selects the syntax colors.
    pub path: PathBuf,
    /// The revision and commit for a side from Git, shown in the header.
    pub revision: Option<String>,
    /// None if the file does not exist on this side.
    pub content: Option<Content>,
    /// The file on disk for a side that can be edited and saved.
    /// It does not need to exist: saving creates it.
    pub disk_path: Option<PathBuf>,
    /// The bytes that `content` was read from, for a side with a `disk_path`. None if the file
    /// did not exist. A change of the file after that is a change to load or to ask about.
    pub disk_bytes: Option<Vec<u8>>,
    /// The content is the path that a symbolic link points to.
    pub link: bool,
    /// The file is executable. None if that is not known.
    pub executable: Option<bool>,
    /// The hash that [`raw_hash`] gives for the bytes of the file.
    pub raw_hash: Option<u64>,
}

/// A hash of bytes that are not UTF-8. The text of these may not give back the same bytes.
pub fn raw_hash(bytes: &[u8]) -> Option<u64> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    if std::str::from_utf8(bytes).is_ok() {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}

/// Reads a file. None if it does not exist. A file that exists and cannot be read, as while
/// another program locks it, is an error.
pub fn read_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The file on disk behind an editable pane.
pub struct DiskFile {
    pub path: PathBuf,
    /// Bytes on disk when the file was loaded or last saved. None if the file did not exist.
    bytes: Option<Vec<u8>>,
    /// Modification time and size seen last.
    stamp: Option<(SystemTime, u64)>,
    last_check: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// The file on disk changed after it was loaded or last saved.
    Conflict,
    /// The text came from bytes that its encoding cannot reproduce.
    Lossy,
    /// The text has a character that the encoding of the file does not have.
    Encoding(char),
    Io(String),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SaveOptions {
    pub overwrite_changes: bool,
    pub allow_lossy: bool,
    /// Change the file to UTF-8 if its encoding does not have every character of the text.
    pub change_to_utf8: bool,
}

/// Time between checks for changes of the file on disk.
const DISK_CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// Syntax colors are computed again after the text has not changed for this long.
const HIGHLIGHT_DELAY: Duration = Duration::from_millis(300);

pub struct Pane {
    pub label: String,
    pub path: PathBuf,
    pub revision: Option<String>,
    pub editor: Editor,
    /// Shown instead of the text for a binary file, or a missing file that cannot be created.
    pub note: Option<String>,
    pub format: TextFormat,
    pub lossless: bool,
    /// The text is the path that a symbolic link points to.
    pub link: bool,
    /// The file is executable. None if that is not known.
    pub executable: Option<bool>,
    /// The hash of [`raw_hash`], and the version of the text that has it.
    raw_hash: (u64, Option<u64>),
    pub disk: Option<DiskFile>,
    /// What a merge wrote to the file, if that is not the text of the pane.
    pub(crate) written: Option<Written>,
    /// How the text followed the last change of that file. The merge takes it.
    pub(crate) followed: Option<Followed>,
    saved_version: u64,
    /// The file on disk changed while the pane has unsaved edits.
    pub changed_on_disk: bool,
    pub words: HashMap<u32, Vec<Range<u32>>>,
    /// Colors being computed, with the editor version and whether they are for a dark theme.
    highlight: Option<(u64, bool, Highlight)>,
    styles: Option<Arc<LineStyles>>,
    seen_version: u64,
    changed_at: Instant,
    /// When the last colouring started, and how many started, for the tests.
    started_at: Instant,
    pub(crate) highlights_started: usize,
    /// Editor version and the visual width of the longest line.
    /// The version of the text and the width of a tab that the widths of the lines were measured
    /// for, the widths, and the widest.
    columns: std::cell::RefCell<(u64, usize, Vec<u32>, usize)>,
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn default_format() -> TextFormat {
    TextFormat {
        encoding: encoding_rs::UTF_8,
        bom: false,
        line_ending: LineEnding::Lf,
    }
}

impl Pane {
    /// `fallback` is the format of a new file, usually the format of the other side.
    pub fn new(input: FileInput, fallback: Option<TextFormat>) -> Pane {
        // Without a stamp the first check compares the bytes.
        let disk = input.disk_path.map(|path| DiskFile {
            bytes: input.disk_bytes,
            stamp: None,
            path,
            last_check: Instant::now(),
        });
        let (text, note, format, lossless) = match input.content {
            None if disk.is_some() => (
                String::new(),
                None,
                fallback.unwrap_or_else(default_format),
                true,
            ),
            None => (
                String::new(),
                Some("No file on this side".to_string()),
                default_format(),
                true,
            ),
            Some(Content::Binary(bytes)) => (
                String::new(),
                Some(format!("Binary file, {} bytes", bytes.len())),
                default_format(),
                true,
            ),
            Some(Content::Text {
                text,
                format,
                lossless,
            }) => (text, None, format, lossless),
        };
        let disk = if note.is_some() { None } else { disk };
        let mut editor = Editor::new(text);
        // A file without line breaks gets those of the other side.
        match fallback.map(|format| format.line_ending) {
            Some(LineEnding::CrLf) => editor.set_line_break("\r\n"),
            Some(LineEnding::Cr) => editor.set_line_break("\r"),
            _ => {}
        }
        Pane {
            executable: input.executable,
            raw_hash: (editor.version(), input.raw_hash),
            label: input.label,
            path: input.path,
            revision: input.revision,
            editor,
            note,
            format,
            lossless,
            link: input.link,
            disk,
            written: None,
            followed: None,
            saved_version: 0,
            changed_on_disk: false,
            words: HashMap::new(),
            highlight: None,
            styles: None,
            seen_version: 0,
            changed_at: Instant::now(),
            started_at: Instant::now()
                .checked_sub(HIGHLIGHT_DELAY)
                .unwrap_or_else(Instant::now),
            highlights_started: 0,
            columns: std::cell::RefCell::new((u64::MAX, 0, Vec::new(), 0)),
        }
    }

    pub fn writable(&self) -> bool {
        self.disk.is_some()
    }

    pub fn is_dirty(&self) -> bool {
        self.writable() && self.editor.version() != self.saved_version
    }

    /// Marks the text as not saved, for a text that is not the file on disk, such as a merge result.
    pub fn mark_unsaved(&mut self) {
        self.saved_version = u64::MAX;
    }

    pub fn is_new_file(&self) -> bool {
        self.disk.as_ref().is_some_and(|d| d.bytes.is_none())
    }

    /// True if the file does not exist on this side and nothing is written for it.
    pub fn is_missing(&self) -> bool {
        let no_file = self.disk.is_none() && self.note.is_some();
        (no_file || self.is_new_file()) && self.editor.text().is_empty()
    }

    /// The name of the file, without its folder.
    pub fn file_name(&self) -> String {
        let name = self.path.file_name();
        name.map_or_else(
            || self.label.clone(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// The folder of the file, if the path has one.
    pub fn folder(&self) -> Option<&Path> {
        let parent = self.path.parent();
        parent.filter(|parent| !parent.as_os_str().is_empty())
    }

    /// Encoding, BOM and line endings.
    pub fn info(&self) -> String {
        if self.note.is_some() {
            return String::new();
        }
        let eol = match anydiff_core::content::line_ending(self.editor.text()) {
            LineEnding::None => "no line break",
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
            LineEnding::Mixed => "mixed line breaks",
        };
        format!("{} · {eol}", self.encoding_name())
    }

    pub fn encoding_name(&self) -> String {
        let bom = if self.format.bom { " with BOM" } else { "" };
        format!("{}{bom}", self.format.encoding.name())
    }

    /// True if two files that were not edited have the same bytes, for texts that may not give them
    /// back. None if that is not known.
    pub fn same_bytes(one: &Pane, other: &Pane) -> Option<bool> {
        let hash = |pane: &Pane| {
            let (version, hash) = pane.raw_hash;
            hash.filter(|_| version == pane.editor.version())
        };
        Some(hash(one)? == hash(other)?)
    }

    /// Visual width of the longest line in columns, with tabs expanded. After one change of the
    /// text, only the widths of the lines around it are measured again.
    pub fn max_columns(&self) -> usize {
        let (version, tab) = (self.editor.version(), crate::text::tab_width());
        let mut cache = self.columns.borrow_mut();
        let (cached, cached_tab, widths, max) = &mut *cache;
        if (*cached, *cached_tab) == (version, tab) {
            return *max;
        }
        let width = |line: &str| crate::text::line_columns(line) as u32;
        let updated = (*cached_tab == tab)
            .then(|| self.editor.update_per_line(widths, *cached, width))
            .flatten();
        *widths = updated.unwrap_or_else(|| {
            (0..self.editor.lines().len())
                .map(|line| width(self.editor.line(line)))
                .collect()
        });
        *max = widths.iter().copied().max().unwrap_or(0) as usize;
        (*cached, *cached_tab) = (version, tab);
        *max
    }

    /// The syntax colors. They are computed again on a background thread
    /// once the text has not changed for `HIGHLIGHT_DELAY`.
    pub fn styles(&mut self, ctx: &egui::Context, dark: bool) -> Option<Arc<LineStyles>> {
        if self.note.is_some() {
            return None;
        }
        let version = self.editor.version();
        if version != self.seen_version {
            self.seen_version = version;
            self.changed_at = Instant::now();
        }
        let current = self.highlight.as_ref().map(|(v, d, _)| (*v, *d));
        if current != Some((version, dark)) {
            let theme_changed = current.is_some_and(|(_, d)| d != dark);
            // Colors of another count of lines would land on the wrong lines: no waiting then,
            // as after the buttons that copy blocks, or after undo. Still one colouring at a
            // time and not more often than the delay, so that typing in a large text does not
            // start one for each key.
            let lines_moved = self
                .styles
                .as_ref()
                .is_some_and(|styles| styles.len() != self.editor.lines().len());
            let running = self
                .highlight
                .as_ref()
                .is_some_and(|(_, _, highlight)| highlight.get().is_none());
            let soon = lines_moved && !running && self.started_at.elapsed() >= HIGHLIGHT_DELAY;
            if current.is_none()
                || theme_changed
                || soon
                || self.changed_at.elapsed() >= HIGHLIGHT_DELAY
            {
                self.started_at = Instant::now();
                self.highlights_started += 1;
                let highlight = Highlight::start(
                    self.editor.text().to_string(),
                    &self.path,
                    dark,
                    ctx.clone(),
                );
                self.highlight = Some((version, dark, highlight));
            } else {
                ctx.request_repaint_after(HIGHLIGHT_DELAY);
            }
        }
        if let Some(styles) = self.highlight.as_ref().and_then(|(_, _, h)| h.get()) {
            self.styles = Some(styles);
        }
        self.styles.clone()
    }

    /// Writes the text to the file, or that of `other` in its place.
    pub(crate) fn save(
        &mut self,
        options: SaveOptions,
        other: Option<Written>,
    ) -> Result<(), SaveError> {
        let Some(disk) = &mut self.disk else {
            return Err(SaveError::Io("this side is read-only".to_string()));
        };
        if !self.lossless && !options.allow_lossy {
            return Err(SaveError::Lossy);
        }
        let io_error = |e| SaveError::Io(format!("{}: {e}", disk.path.display()));
        if !options.overwrite_changes && read_file(&disk.path).map_err(io_error)? != disk.bytes {
            return Err(SaveError::Conflict);
        }
        let text = match &other {
            Some(written) => &written.text,
            None => self.editor.text(),
        };
        if let Some(c) = missing_character(text, &self.format) {
            if !options.change_to_utf8 {
                return Err(SaveError::Encoding(c));
            }
            self.format.encoding = encoding_rs::UTF_8;
            self.format.bom = false;
        }
        let bytes = encode(text, &self.format);
        if let Some(parent) = disk.path.parent() {
            fs::create_dir_all(parent).map_err(|e| SaveError::Io(e.to_string()))?;
        }
        fs::write(&disk.path, &bytes).map_err(io_error)?;
        disk.bytes = Some(bytes);
        disk.stamp = stamp(&disk.path);
        self.saved_version = self.editor.version();
        self.written = other;
        self.lossless = true;
        self.changed_on_disk = false;
        Ok(())
    }

    /// Checks the file on disk once per `DISK_CHECK_INTERVAL`.
    /// A changed file is loaded again if the pane has no unsaved edits.
    /// Returns true if the text was loaded again.
    pub fn check_disk(&mut self, ctx: &egui::Context) -> bool {
        let Some(disk) = &mut self.disk else {
            return false;
        };
        ctx.request_repaint_after(DISK_CHECK_INTERVAL);
        if disk.last_check.elapsed() < DISK_CHECK_INTERVAL {
            return false;
        }
        disk.last_check = Instant::now();
        let current = stamp(&disk.path);
        if current.is_some() && current == disk.stamp {
            return false;
        }
        // A file that cannot be read now is read again at the next check.
        let Ok(bytes) = read_file(&disk.path) else {
            return false;
        };
        disk.stamp = current;
        if bytes == disk.bytes {
            return false;
        }
        if self.is_dirty() {
            self.changed_on_disk = true;
            false
        } else {
            self.reload()
        }
    }

    /// Loads the file from disk again and drops unsaved edits. Returns true if the text changed.
    pub fn reload(&mut self) -> bool {
        let Some(disk) = &mut self.disk else {
            return false;
        };
        let Ok(bytes) = read_file(&disk.path) else {
            return false;
        };
        disk.stamp = stamp(&disk.path);
        disk.bytes = bytes.clone();
        self.changed_on_disk = false;
        // The result of a merge stays when its file is deleted, and counts as not saved.
        if bytes.is_none() && self.editor.tracks_changes() {
            self.saved_version = u64::MAX;
            return false;
        }
        let hash = bytes.as_deref().and_then(raw_hash);
        match bytes.map(decode) {
            Some(Content::Text {
                text,
                format,
                lossless,
            }) => {
                // The changes of a merge follow the edits of the result.
                if let Some(written) = self.written.take() {
                    let followed = written.follow(text);
                    self.editor.change_to(&followed.result);
                    self.written = (!followed.open.is_empty()).then(|| followed.written.clone());
                    self.followed = Some(followed);
                } else if self.editor.tracks_changes() {
                    self.editor.change_to(&text);
                } else {
                    self.editor.set_text(text);
                }
                self.format = format;
                self.lossless = lossless;
            }
            Some(Content::Binary(bytes)) => {
                self.editor.set_text(String::new());
                self.note = Some(format!("Binary file, {} bytes", bytes.len()));
                self.disk = None;
            }
            None => self.editor.set_text(String::new()),
        }
        self.saved_version = self.editor.version();
        self.raw_hash = (self.saved_version, hash);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane_for(path: &Path) -> Pane {
        let bytes = fs::read(path).ok();
        let content = bytes.clone().map(decode);
        Pane::new(
            FileInput {
                label: "test".to_string(),
                path: path.to_path_buf(),
                revision: None,
                content,
                disk_path: Some(path.to_path_buf()),
                disk_bytes: bytes,
                ..FileInput::default()
            },
            None,
        )
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anydiff-pane-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn typing_new_lines_starts_one_colouring_at_a_time() {
        let dir = temp_dir("colouring");
        let path = dir.join("a.rs");
        let text: String = (0..2_000).map(|i| format!("let x{i} = {i};\n")).collect();
        fs::write(&path, &text).unwrap();
        let mut pane = pane_for(&path);
        let ctx = egui::Context::default();
        // The first colours, which the new lines then make stale.
        for _ in 0..500 {
            if pane.styles(&ctx, true).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(pane.styles(&ctx, true).is_some());
        let before = pane.highlights_started;
        // Some lines typed quickly, each with Enter, while the colours are worked out.
        for _ in 0..20 {
            pane.editor.insert("x");
            pane.editor.newline();
            pane.styles(&ctx, true);
        }
        let started = pane.highlights_started - before;
        assert!(started <= 2, "{started}");
    }

    #[test]
    fn saves_with_the_same_encoding_and_line_breaks() {
        let dir = temp_dir("encoding");
        let path = dir.join("a.txt");
        let mut original = vec![0xFF, 0xFE];
        for unit in "uno\r\ndue\r\n".encode_utf16() {
            original.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(&path, &original).unwrap();
        let mut pane = pane_for(&path);
        pane.editor.selection = crate::editor::Selection::cursor(3);
        pane.editor.newline();
        pane.editor.insert("tre");
        assert!(pane.is_dirty());
        pane.save(SaveOptions::default(), None).unwrap();
        assert!(!pane.is_dirty());
        let saved = decode(fs::read(&path).unwrap());
        let Content::Text { text, format, .. } = saved else {
            panic!("expected text");
        };
        assert_eq!(text, "uno\r\ntre\r\ndue\r\n");
        assert_eq!(format.encoding, encoding_rs::UTF_16LE);
        assert!(format.bom);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_refuses_to_overwrite_a_changed_file() {
        let dir = temp_dir("conflict");
        let path = dir.join("a.txt");
        fs::write(&path, "one\n").unwrap();
        let mut pane = pane_for(&path);
        pane.editor.insert("mine ");
        fs::write(&path, "theirs\n").unwrap();
        assert_eq!(
            pane.save(SaveOptions::default(), None),
            Err(SaveError::Conflict)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs\n");
        pane.save(
            SaveOptions {
                overwrite_changes: true,
                ..SaveOptions::default()
            },
            None,
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine one\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_creates_a_missing_file() {
        let dir = temp_dir("create");
        let path = dir.join("sub/new.txt");
        let mut pane = pane_for(&path);
        assert!(pane.writable());
        assert!(pane.is_new_file());
        pane.editor.insert("hello\n");
        pane.save(SaveOptions::default(), None).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "hello\n");
        assert!(!pane.is_new_file());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lossy_text_needs_permission() {
        let dir = temp_dir("lossy");
        let path = dir.join("a.txt");
        fs::write(&path, [b'a', 0xFF, 0xFE, 0xFD, b'\n']).unwrap();
        let mut pane = pane_for(&path);
        if pane.lossless {
            // The detector found an encoding that keeps these bytes.
            fs::remove_dir_all(dir).unwrap();
            return;
        }
        assert_eq!(
            pane.save(SaveOptions::default(), None),
            Err(SaveError::Lossy)
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reload_takes_the_disk_version() {
        let dir = temp_dir("reload");
        let path = dir.join("a.txt");
        fs::write(&path, "one\n").unwrap();
        let mut pane = pane_for(&path);
        pane.editor.insert("x");
        fs::write(&path, "two\n").unwrap();
        assert!(pane.reload());
        assert_eq!(pane.editor.text(), "two\n");
        assert!(!pane.is_dirty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_file_locked_by_another_program_keeps_its_text() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp_dir("locked");
        let path = dir.join("a.txt");
        fs::write(&path, "one\n").unwrap();
        let mut pane = pane_for(&path);
        fs::write(&path, "two\n").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(!pane.reload());
        assert_eq!(pane.editor.text(), "one\n");
        pane.editor.insert("x");
        assert!(matches!(
            pane.save(SaveOptions::default(), None),
            Err(SaveError::Io(_))
        ));
        drop(lock);
        assert!(pane.reload());
        assert_eq!(pane.editor.text(), "two\n");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn read_only_side() {
        let pane = Pane::new(
            FileInput {
                label: "a@HEAD".to_string(),
                path: "a.txt".into(),
                revision: Some("HEAD".to_string()),
                content: Some(decode(b"a\n".to_vec())),
                disk_path: None,
                disk_bytes: None,
                ..FileInput::default()
            },
            None,
        );
        assert!(!pane.writable());
        assert_eq!(pane.info(), "UTF-8 · LF");
    }
}
