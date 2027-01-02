//! Opening files with other programs of the system.

use std::path::Path;
use std::process::Command;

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

/// Adds a file to the index of the repository with the working tree `root`, as `git add` does.
/// A file that is not on disk is removed from the index. `path` is relative to `root`.
pub fn git_add(root: &Path, path: &str) -> Result<(), String> {
    git(root, &["add", "--", path]).map(drop)
}

/// Writes the version of ours, or of `theirs`, of a file with a conflict, and adds it to the index.
pub fn git_take(root: &Path, path: &str, theirs: bool) -> Result<(), String> {
    let (side, stage) = match theirs {
        true => ("--theirs", "3"),
        false => ("--ours", "2"),
    };
    // Lines of `MODE ID STAGE<tab>PATH`
    let stages = git(root, &["ls-files", "--stage", "--", path])?;
    let mode = stages.lines().find_map(|line| {
        let mut fields = line.split(['\t', ' ']);
        let mode = fields.next()?;
        (fields.nth(1)? == stage).then(|| mode.to_string())
    });
    git(root, &["checkout", side, "--", path])?;
    git_add(root, path)?;
    // Without `core.fileMode`, as on Windows, `git add` keeps the mode of ours.
    let chmod = match mode.as_deref() {
        Some("100755") => "--chmod=+x",
        Some("100644") => "--chmod=-x",
        _ => return Ok(()),
    };
    git(root, &["update-index", chmod, "--", path]).map(drop)
}

/// Runs a Git command and returns what it prints.
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command
        .arg("--literal-pathspecs")
        .args(args)
        .current_dir(root)
        .stdin(std::process::Stdio::null());
    // A git command that started this window can have set them for another repository.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
        command.env_remove(name);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|e| format!("Cannot run git: {e}"))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
    }
}
