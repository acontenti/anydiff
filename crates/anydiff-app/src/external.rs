//! Opening files with other programs of the system.

use std::path::Path;

/// What the window calls the file manager.
pub const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "Explorer"
} else {
    "file manager"
};

/// Opens a file with the default app of the system, or with `reveal`,
/// shows it in the file manager, selected where the file manager can do that.
pub fn open(path: &Path, reveal: bool) -> Result<(), String> {
    let result = if reveal {
        opener::reveal(path)
    } else {
        opener::open(path)
    };
    result.map_err(|e| format!("{}: {e}", path.display()))
}
