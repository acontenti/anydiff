# <img src="assets/anydiff.svg" width="32" height="32" alt=""> anydiff

A desktop tool to compare and merge files and folders. Each side is a path on disk or a path at any point of a Git repository: a branch, a tag, a commit or the staged files. The two sides can also come from two different repositories.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/window-dark.png">
  <img alt="The anydiff window with two versions of a folder and one of their files side by side" src="docs/images/window-light.png">
</picture>

## Features

- Side by side and unified views, with syntax colors and changed words marked.
- Free editing of files on disk. The comparison is updated while you type.
- Three-way merge with a choice for each change. It also works as the merge tool of Git.
- A list of the files with merge conflicts of a repository. Each one opens as a merge, and a button marks it as resolved.
- Folder comparison that finds moved and renamed files. Each file opens in a tab of the folder's group.
- Search in all the files of a folder comparison.
- Rules that leave out files or pair files at different paths.
- History of a file or folder that follows renames, and the author of each line.
- Images side by side, with a line to drag between them, or as one image with the different pixels in red. Other binary files are shown in hexadecimal.
- A mode that prints a unified diff, a list of changed files or JSON to the terminal.
- One executable for Windows, macOS and Linux, written in Rust with [egui](https://github.com/emilk/egui).

## Install

Download the archive for your system from the [releases](https://github.com/acontenti/anydiff/releases) and put the `anydiff` executable in a folder on the `PATH`. On macOS, move `anydiff.app` to the Applications folder.

| Archive | Platform |
| --- | --- |
| `anydiff-VERSION-windows-x64.zip` | Windows on x64 |
| `anydiff-VERSION-windows-arm64.zip` | Windows on ARM |
| `anydiff-VERSION-macos-universal.tar.gz` | macOS on Apple Silicon and Intel |
| `anydiff-VERSION-linux-x64.tar.gz` | Linux on x64, glibc 2.35 or later |
| `anydiff-VERSION-linux-arm64.tar.gz` | Linux on ARM64, glibc 2.35 or later |

Each release also has a `SHA256SUMS` file.

- To open the window on Windows without a terminal, use `anydiffw.exe`. On Windows 10, and on Windows 11 before version 24H2, `anydiff.exe` shows a terminal for a moment.
- On Windows, `anydiff --explorer-menu add` adds "Compare with anydiff" to the menu of a right click on files and folders. The settings have an option for it too.
- On Linux the window needs `libxkbcommon-x11` for X11, or `libwayland-client` for Wayland, and OpenGL. Desktop installations have them. On Debian and Ubuntu the packages are `libxkbcommon-x11-0` and `libgl1`.
- On macOS the app is not signed by a developer that Apple knows, so macOS does not open it the first time. Then click Open Anyway in System Settings, under Privacy & Security, as [Apple describes](https://support.apple.com/en-us/102445).
- To use the `anydiff` command in a macOS terminal, run `sudo ln -s /Applications/anydiff.app/Contents/MacOS/anydiff /usr/local/bin/anydiff`.

To build it from source, install Rust 1.95 or later and run:

```
cargo install --git https://github.com/acontenti/anydiff anydiff
```

## Quick start

```
anydiff                                   # start screen
anydiff .                                 # uncommitted changes
anydiff main...feature                    # changes of a branch
anydiff old.txt new.txt                   # two files
anydiff src@v1.0 src                      # a folder at a tag and on disk
anydiff src/main.rs@HEAD~3 src/main.rs    # a file three commits ago
anydiff ../other-repo/src@main src@main   # two repositories
anydiff mine.txt base.txt theirs.txt --output result.txt
anydiff --print old.txt new.txt           # unified diff in the terminal
anydiff --history src/lexer.rs            # commits that changed a file
anydiff --conflicts                       # files with merge conflicts
```

`PATH@REV` is a path at a Git revision. `REV` is a branch, a tag, a commit, `HEAD~2`, or `index` for the staged version.

A comparison opens in a new tab of the window that had the focus last. `--new-window` opens a new window, and `--wait` also waits until it is closed.

## Use with Git

```
anydiff --setup-git
```

This makes anydiff the tool of `git difftool` and `git mergetool` for all your repositories. It prints the settings that it writes in the global configuration of Git, and the values that they had.

- `git difftool` opens the changed files one after the other. `git difftool --dir-diff` compares them all at once, as two folders.
- `git mergetool` opens each file with conflicts as a three-way merge.

## Documentation

- [Command line](docs/command-line.md) lists the commands, locators and options, with the rules for folders, the history and the merge.
- [Window](docs/window.md) describes the tabs, editing, merge, folders and keyboard shortcuts.
- [Contributing](CONTRIBUTING.md) explains how to build and test anydiff.

## License

Copyright (c) 2026 Alessandro Contenti

anydiff is released under the [MIT License](LICENSE). The licenses of the crates it uses are in [third-party-licenses.txt](assets/third-party-licenses.txt).
