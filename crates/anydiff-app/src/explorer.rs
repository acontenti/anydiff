//! The item of anydiff in the menu that Explorer shows for a file or a folder.

use std::path::{Path, PathBuf};

use windows_registry::{CURRENT_USER, Key};

/// The name of the item.
pub const ITEM: &str = "Compare with anydiff";

/// The option of the command line that takes the file or folder of the menu.
pub const OPTION: &str = "--from-explorer";

/// The registry keys of the user for the menu of files and that of folders.
const KEYS: [&str; 2] = [
    r"Software\Classes\*\shell\anydiff",
    r"Software\Classes\Directory\shell\anydiff",
];

/// Adds the item to the menus, or changes it to start this program.
pub fn add() -> Result<(), String> {
    add_to(CURRENT_USER, &program()?).map_err(|e| e.to_string())
}

/// Removes the item from the menus.
pub fn remove() -> Result<(), String> {
    remove_from(CURRENT_USER).map_err(|e| e.to_string())
}

/// True if the menus have the item and it starts this program.
pub fn is_added() -> bool {
    program().is_ok_and(|program| is_in(CURRENT_USER, &program))
}

fn program() -> Result<String, String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(without_console(program).display().to_string())
}

/// The `anydiffw.exe` in the folder of this program, if it is there: Windows opens no console
/// for it.
fn without_console(program: PathBuf) -> PathBuf {
    let other = program.with_file_name("anydiffw.exe");
    if other.is_file() { other } else { program }
}

fn command(program: &str) -> String {
    format!(r#""{program}" {OPTION} "%1""#)
}

fn add_to(root: &Key, program: &str) -> windows_registry::Result<()> {
    for key in KEYS {
        let item = root.create(key)?;
        item.set_string("MUIVerb", ITEM)?;
        item.set_string("Icon", format!(r#""{program}",0"#))?;
        item.create("command")?.set_string("", command(program))?;
    }
    Ok(())
}

fn remove_from(root: &Key) -> windows_registry::Result<()> {
    for key in KEYS {
        if root.open(key).is_ok() {
            root.remove_tree(key)?;
        }
    }
    Ok(())
}

fn is_in(root: &Key, program: &str) -> bool {
    KEYS.iter().all(|key| {
        root.open(Path::new(key).join("command").to_string_lossy())
            .and_then(|key| key.get_string(""))
            // The same program can be started with other letter case in its path.
            .is_ok_and(|text| text.to_lowercase() == command(program).to_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_without_a_console_is_used_if_it_is_there() {
        let dir = std::env::temp_dir().join(format!("anydiff-explorer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (program, other) = (dir.join("anydiff.exe"), dir.join("anydiffw.exe"));
        assert_eq!(without_console(program.clone()), program);
        std::fs::write(&other, "").unwrap();
        assert_eq!(without_console(program), other);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_item_is_added_changed_and_removed() {
        let path = format!(r"Software\anydiff-test-{}", std::process::id());
        let root = CURRENT_USER.create(&path).unwrap();
        let (old, new) = (r"C:\old\anydiff.exe", r"C:\a b\anydiff.exe");
        assert!(!is_in(&root, new));
        remove_from(&root).unwrap();

        add_to(&root, old).unwrap();
        assert!(is_in(&root, old));
        assert!(!is_in(&root, new));
        add_to(&root, new).unwrap();
        assert!(is_in(&root, new));
        assert!(is_in(&root, r"c:\A B\anydiff.exe"));
        let command = root
            .open(r"Software\Classes\Directory\shell\anydiff\command")
            .unwrap();
        assert_eq!(
            command.get_string("").unwrap(),
            r#""C:\a b\anydiff.exe" --from-explorer "%1""#
        );

        remove_from(&root).unwrap();
        assert!(!is_in(&root, new));
        assert!(root.open(r"Software\Classes\*\shell\anydiff").is_err());
        CURRENT_USER.remove_tree(&path).unwrap();
    }
}
