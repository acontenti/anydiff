use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context, Result, bail};

/// Makes anydiff the tool of `git difftool` and `git mergetool` in the global configuration of
/// Git. Prints each setting, with the value that it replaces.
pub fn run() -> Result<()> {
    let program = program()?;
    let settings = [
        ("diff.tool", "anydiff".to_string()),
        (
            "difftool.anydiff.cmd",
            format!(r#"{program} --wait "$LOCAL" "$REMOTE""#),
        ),
        ("difftool.prompt", "false".to_string()),
        ("merge.tool", "anydiff".to_string()),
        (
            "mergetool.anydiff.cmd",
            format!(r#"{program} --wait "$LOCAL" "$BASE" "$REMOTE" --output "$MERGED""#),
        ),
        ("mergetool.anydiff.trustExitCode", "true".to_string()),
    ];
    for (name, value) in settings {
        let old = git(&["--get-all", name])?;
        let old = String::from_utf8_lossy(&old.stdout).trim_end().to_string();
        if old == value {
            println!("{name} = {value}");
            continue;
        }
        let set = git(&["--replace-all", name, &value])?;
        if !set.status.success() {
            bail!(
                "Git cannot set {name}: {}",
                String::from_utf8_lossy(&set.stderr).trim()
            );
        }
        if old.is_empty() {
            println!("{name} = {value}");
        } else {
            println!("{name} = {value}  (it was {})", old.replace('\n', ", "));
        }
    }
    Ok(())
}

fn git(args: &[&str]) -> Result<Output> {
    Command::new("git")
        .args(["config", "--global"])
        .args(args)
        .output()
        .context("cannot run git")
}

/// How the shell of Git starts this program: by its name if that is the one on the `PATH`, or by
/// its full path.
fn program() -> Result<String> {
    let program = std::env::current_exe()?;
    let found = std::env::var_os("PATH").and_then(|path| first_on_path(&path));
    let real = |path: &Path| path.canonicalize().ok();
    if let Some(found) = found
        && real(&found).is_some_and(|found| Some(found) == real(&program))
    {
        return Ok("anydiff".to_string());
    }
    let path = program.display().to_string();
    // Git runs the command in a POSIX shell, also on Windows.
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path
    };
    Ok(quoted(&path))
}

/// The file that the command `anydiff` runs. An entry that is not absolute, such as an empty one,
/// is another folder for Git.
fn first_on_path(path: &std::ffi::OsStr) -> Option<PathBuf> {
    let name = format!("anydiff{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|file| file.is_file())
}

/// A word of a POSIX shell.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}
