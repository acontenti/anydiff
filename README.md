# anydiff

Compare files and folders on disk and in Git revisions, across branches, commits and repositories.

## Usage

```
anydiff
anydiff [OPTIONS] LEFT RIGHT
anydiff [OPTIONS] LEFT BASE RIGHT [--output FILE]
anydiff --history [OPTIONS] PATH
```

| Command | Result |
| --- | --- |
| `anydiff` | Opens a tab that chooses what to compare |
| `anydiff A B` | Opens a tab that compares two files or two folders, and returns at once |
| `anydiff --new-window A B` | Opens the comparison in a new window |
| `anydiff --wait A B` | Opens a new window and returns when it is closed |
| `anydiff --print A B` | Prints a unified diff of two files, or the list of files that differ between two folders |
| `anydiff --json A B` | Prints the same result as JSON |
| `anydiff --history L` | Prints the commits that changed a file or folder, following renames |
| `anydiff L BASE R` | Opens a tab that merges the changes from `BASE` to `L` and to `R` |
| `anydiff --print L BASE R` | Prints the merge, with conflict markers |

```
anydiff src/main.rs@HEAD~3 src/main.rs
anydiff --print src@main C:\work\other-repo\src@feature/x
anydiff --history -n 20 lib/parser/lexer.cpp
```

With `--print` and `--json` the exit code is 0 if the sides are equal, 1 if they differ and 2 on error.

`anydiff A B` checks both locators before it opens the tab or starts the window process, so errors reach the caller.

### Tabs and windows

- The comparison opens in a new tab of the anydiff window that had the focus last, and that window comes to the front. A folder comparison is a new group of tabs. An empty start screen gives its place to the new tab.
- Without an anydiff window, or with `--new-window`, the comparison opens in a new window.
- `--wait` always opens a new window, which takes no comparisons of later commands. A merge with `--wait`, as Git starts it, is the same.
- The comparison options of the command line apply to the new tab. Without them the tab takes the options of the tab shown.
- Each window takes comparisons on a named pipe on Windows, and on a socket in the runtime folder on Linux or the temporary folder on macOS. `windows.txt` in the `anydiff` folder of the data folder of the user, next to `recent.txt`, lists the windows, the one that had the focus last first.

### Locators

A locator is `PATH` for a file or folder on disk, or `PATH@REV` for the same path at a Git revision.

- `REV` is a branch, tag, commit hash, `HEAD~2` or `main@{1}`.
- `index` is the staged version. Use `refs/heads/index` for a branch named `index`.
- `PATH` can be in any repository. With `REV` it does not need to exist on disk.
- Text that names an existing path is always a disk path, also when it contains `@`.

### Comparison options

These apply to the window and to the printed result.

- `--trim-whitespace` ignores whitespace at the start and end of lines.
- `-w` or `--ignore-whitespace` ignores all whitespace inside lines.
- `--strict-eol` treats CRLF, CR and LF as different. By default they are equal, and a note on stderr says when they differ.
- `-i` or `--ignore-case` compares upper and lower case letters as equal.
- `-I RE` or `--ignore-matching-lines RE` leaves out the changes whose lines all match the regular expression `RE`, as `diff -I` does: a block of changed lines with one line that does not match stays whole. The syntax is that of the Rust `regex` crate. A merge does not use it, and a folder comparison still compares the bytes of files.
- `-U N` sets the number of unchanged lines around each change in a printed diff. The default is 3.
- `--color auto|always|never` controls colors. `auto` uses colors only in a terminal.

Text in different encodings is compared after decoding. A note on stderr says when the encodings differ.

### Files

`--print` prints a unified diff with changed words marked in color. `--json` prints `equal`, `binary`, the encoding and line endings of each side, and the unified diff.

### Folders

`--print` lists the files that differ. Counts per status go to stderr.

| Status | Meaning |
| --- | --- |
| `M` | Same path, different content |
| `R100` | Same content at a different path |
| `R` and a percent | Similar content at a different path |
| `D` | Only in the left folder |
| `A` | Only in the right folder |
| `=` | Equal, listed only with `--all` |

Files are paired by path first, then by identical content, then by similar content with the score Git uses for renames. Content that differs only in CRLF and LF is equal. Empty files are paired only by path.

- `--json` prints JSON with a summary and one object per file.
- `--threshold N` sets the minimum percent of shared content for a moved and modified file. The default is 50.
- `--no-moves` pairs files only by path.
- `--all` also lists equal files. Between two commits, or a commit and the index, a folder with the same tree id on both sides is one line, `=     path/ (N files)`.

#### Which files take part, and which pair

```
anydiff --exclude "Icons/**" --map "Plugins/Sim=Sim" --pair "Main.sln=Sim.sln" old@v1 new
```

- `--include GLOB` compares only the files that match one of the patterns. `--exclude GLOB` leaves out the files that match one. Both can be given more than once.
- A pattern is a path relative to the compared folders, with `/` between folders. `*` and `?` stay inside a folder, `**` crosses folders, and letter case does not count. A pattern without `/` matches a file or folder name at any depth, as `*.md`. A pattern that matches a folder takes the files in it.
- The patterns apply to both sides, before files are paired, so a left-out file is never paired as moved. Left-out files are not in the list or in the counts.
- `--map LEFT=RIGHT` pairs the files under the left folder `LEFT` by path with the files under the right folder `RIGHT`, as if they were in the same place. They are equal or modified, not moved.
- `--pair LEFT=RIGHT` pairs a left file with a right file, whatever their names and content. A file of a pair takes part even if a pattern leaves it out.
- Pairs come first, then the same path after the maps, then identical and similar content.
- A map or a pair that finds no file is a note on stderr, and is in `unused_rules` in JSON. The JSON also has `rules`, and each pair has `paired_by`: `path`, `map`, `pair`, `content` or `similarity`.
- Between commits these options list the folders in full: no folder is skipped by its tree id.
- In the window the rules stay with the folders: also after a refresh, a swap of the sides, which swaps the maps and pairs, and in the tabs of the next session. A label in the toolbar lists them.

Two folders in commits are compared tree by tree, like `git diff-tree`. Sub-folders with the same tree id are not opened. A folder in a commit and the same folder in the index are compared the same way, with the tree ids that the index keeps for the folders that did not change since Git last wrote a tree. Some commands clear them, such as `git add -A` in some versions of Git, and a commit writes them again.

A folder on disk inside a Git working tree takes the blob id of unchanged files from the Git index, as `git status` does. Other files on disk are read and hashed.

### History

`--history` lists the commits that changed a file or folder, newest first, with the changes of each commit. A path on disk starts at `HEAD`. A path at `index` starts with its staged changes, on the line `index  staged changes`, and goes on at `HEAD`, also when the file or folder was renamed in the index. In JSON the staged changes have `"commit": "index"`. Paths in the output are relative to the repository root, so each change gives the locator of both versions, for example `src/lexer.cpp@a1b2c3d4e5`.

- A file follows its renames, with the same rules as the folder comparison. The list of commits is the same as `git log --follow`.
- A folder lists the changed files of each commit. When the folder was renamed, it follows the old folder that most of its moved files come from.
- A commit with the same content as one of its parents is skipped, and only that parent is followed, as in `git log`.
- `-n N` stops after N commits. `--no-follow` stops at a rename. `--json` prints JSON with `root`, the working tree that all paths are relative to.

### Merge

`anydiff LEFT BASE RIGHT` merges the changes from `BASE` to `LEFT` and from `BASE` to `RIGHT` of three files, as `git merge-file` does. Changes of the two sides that overlap or touch are a conflict, unless they are the same.

- The window saves the result to `--output FILE`, or to `BASE` if it is a file on disk. Otherwise `--output` is needed.
- With `--wait` the exit code is 0 if the result was saved with every change applied or resolved and not edited after, and 1 if not.
- `--print` prints the result with each conflict between `<<<<<<<`, `=======` and `>>>>>>>` lines, as Git writes them, and exits with 1 if there are conflicts.
- The whitespace and line ending options decide which lines are equal.

As the merge tool of Git:

```
git config --global merge.tool anydiff
git config --global mergetool.anydiff.cmd 'anydiff --wait "$LOCAL" "$BASE" "$REMOTE" --output "$MERGED"'
git config --global mergetool.anydiff.trustExitCode true
```

## Window

The window shows two files side by side, or the tree of two folders. It uses the fonts of the system. A character that these fonts lack, as in Arabic, Chinese or Devanagari, takes a font of the system that has it, as the system itself chooses. The button at the top right switches between the system theme, light and dark.

Choosing what to compare:

- Without files the window starts with fields for the left and right side. Each field takes a path or `PATH@REV`, or a file or folder chosen with the buttons next to it. With "Three-way merge" a Base field appears, and the result is saved to the base file.
- The Git button next to a field opens a dialog that chooses a repository, a point in it and a path. The same button is next to the name of each side of an open comparison, and a click on the revision of a file side opens it too.
  - The repository comes from the list of recent repositories, or from any folder inside it.
  - The point is the working tree on disk, the staged files, a branch, a remote branch, a tag or a commit. The commits are those of the branch chosen last, newest first. The field above the list filters it, and a revision such as `HEAD~3` typed there is offered too. A double click uses a point at once.
  - The path is the whole repository unless a folder or file is chosen with Browse.
  - On an empty field the dialog starts from the other side, with its repository and path.
- "Open the tabs of the last session at start", at the bottom of the start screen or in the command palette, opens again the tabs of the window closed last when anydiff starts without files, with the file of the folders that was open. Tabs of pasted text and windows of a merge tool are not kept.
- The start screen lists the last 12 comparisons. Click one to open it again. The list is kept in `recent.txt` in the `anydiff` folder of the data folder of the user: `%APPDATA%` on Windows, `~/Library/Application Support` on macOS and `~/.local/share` on Linux.
- The last 12 repositories chosen in the Git dialog are kept in `repositories.txt` in the same folder.
- The `+` button of the title bar, or Ctrl+T, opens a new tab with the start screen, filled with the sides of the comparison shown.
- The button with two arrows, at the left of the toolbar, swaps the left and right sides.
- The title bar shows the tabs, also when there is only one. Click a tab, or press Ctrl+Tab and Ctrl+Shift+Tab, to show it. Ctrl+W, the cross inside a tab or a middle click closes it. Closing the last tab leaves an empty start screen. A dot marks a tab with unsaved edits, and closing it, or the window, asks about them first. Ctrl+Shift+T opens again the tabs closed last, the last one first, with the files of the folders that were open. A window that a merge tool waits for has only its merge.
- A folder comparison is a group of tabs in one box. Its first tab shows the folders, and each file opened from them has a smaller tab after it, in the same box. The cross of the first tab closes the whole group, and asks first if files are open in it. Swapping or changing a side of the folders opens the same files again in the new folders.
- The folder button in the header of a side replaces that side with another file or folder. A side that does not open leaves the comparison as it is and shows the error.
- In a file comparison the same dialog has a "Pasted text" tab: the text pasted or typed there replaces the side, read-only, with the syntax colors of the file on the other side. It is not added to the recent list.
- Files dropped on the start screen fill the fields. Two files or folders dropped on a comparison open a new comparison of them. One file asks which side it replaces.
- On Linux the buttons that choose a file use the file dialog of the desktop through `xdg-desktop-portal`. Without it they do nothing, and the path can be typed.
- The clock button at the right of the toolbar, there for files and folders in a Git repository, opens the history of the right file at the side of the window, with the same commits as `--history`. Click a commit to compare the file before and after it, following renames. The first commit of the file is compared with no file. The staged changes, for a file at `index`, compare `HEAD` with the index. The comparisons of the history are not added to the recent list. With only folders on the screen, the button lists the commits of the right folder instead, and a commit opens the comparison of the folder before and after it, following a renamed folder; the commit that added the folder compares it with an empty folder.

Preferences:

- Ctrl+Plus and Ctrl+Minus make the text larger and smaller, and Ctrl+0 sets the normal size.
- F1, or the question mark of the title bar, shows the keyboard shortcuts. Ctrl+Shift+P opens the command palette: type words of the name of a command, or its keys, choose it with the arrows and run it with Enter or a click. It lists only the commands that work on the screen, also those without keys, such as the view options. On macOS, Cmd takes the place of Ctrl.
- The window keeps its size, position, theme, text size, view mode, the hiding of unchanged lines and comparison options, including the pattern of ignored lines, for the next time, in `app.ron` in the same `anydiff` folder as the recent list. On Windows that file is in `anydiff\data`.
- `--trim-whitespace`, `-w`, `--strict-eol`, `-i` and `-I` on the command line replace the saved comparison options for that window.

Files:

- Changed blocks are colored and joined by bands. Changed words have a stronger color.
- Text has syntax colors for the languages that bat knows, such as Rust, C++, Python, TypeScript, TOML and Markdown. The extension of the file selects the language.
- The two sides scroll together and keep the middle line aligned. Each side has a scroll bar on its outer edge that marks every change, and the unified view has one at the right. Click or drag it to jump. A drag goes on until the button is released, also away from the bar. The mouse wheel scrolls 3 whole lines for each notch, and a touchpad one line at a time.
- The header of each side shows the file name, the folder, the revision, and a lock for a read-only side or a pencil for an editable one.
- The status bar shows the line and column of the cursor, the selection, the encoding and the line breaks.
- A file that is not text is shown as an image or as bytes. PNG, JPEG, GIF, BMP, ICO, WebP and TIFF images are shown side by side, with their format, size in pixels and size in bytes. Two images of the same size can also be shown as one image with the pixels that differ in red. Any other file, and any image with the Hex button, is shown in hexadecimal, 16 bytes a row, with the bytes that differ at the same offset marked. The bytes are compared offset by offset, so an inserted byte marks every byte after it.
- F7 and Shift+F7 go to the next and previous change. Page Up, Page Down, Ctrl+Home and Ctrl+End scroll.
- The toolbar sets whitespace comparison, letter case, and side by side or unified view. The whitespace menu also turns the comparison of line endings on and off. The `Aa` button ignores letter case, and the menu of the funnel button takes a regular expression of lines to ignore, as `-I` does.
- The unified view hides unchanged lines that are more than 3 lines away from a change, as one row that says how many they are. Click the row to show them. The button next to the view buttons turns this off and on.

Merge:

- The window shows the left side, the result and the right side. The left and right sides are read-only.
- The result starts as the base: no change is applied until you choose it. A conflict is red.
- Each change waits for a choice on each side that changed it. The `>>` and `<<` arrows take the lines of that side into the result, and the cross next to them leaves them out. Ctrl+click on an arrow adds the lines after those of the result.
- A conflict has a choice on both sides: take or leave out the left lines, then the right lines. When both are taken, the second ones go after the first.
- A change disappears once every side is chosen. A round arrow takes the place of its cross: hovering it outlines the lines of the change, and a click undoes its choices and puts the lines of the base back.
- The `Apply non-conflicting` button, with the lightning icon, takes at once every change that is not a conflict: the changes of one side only, and those that both sides made the same way.
- Ctrl+Z undoes one choice at a time, and `Apply non-conflicting` in one step.
- Editing inside a change counts as its choice. F7 and Shift+F7 go only through the changes that wait.
- The toolbar counts the changes to apply and the conflicts left. Closing the window with a result that is not saved asks first.

Editing:

- A side that is a file on disk can be edited. A side from Git is read-only. A file that exists only on the other side can be written, and saving creates it.
- Arrows, Home, End, Page Up and Page Down move the cursor. Ctrl moves by word or to the start and end of the file, and Shift selects.
- Ctrl+Z undoes, Ctrl+Y or Ctrl+Shift+Z redoes, and Ctrl+C, Ctrl+X, Ctrl+V and Ctrl+A work as usual. Double-click selects a word, triple-click a line.
- A right click on the text opens a menu that copies the selection, or the lines of the change under the click on each side: left, right, and in a merge the result.
- Enter inserts the line break that the file uses most.
- The `>>` and `<<` buttons between the sides replace a block of the side that can be edited with the block of the other side. Ctrl+click inserts the block after it instead.
- The comparison is updated while you type. Texts larger than 256 KB are compared on a background thread.
- Ctrl+F opens the find bar. Enter, Shift+Enter, F3 and Shift+F3 go to the next and previous match.
- The sliders button of the toolbar shows a dot for each space and an arrow for each tab, wraps long lines at the width of the panes, sets the width of a tab to 2, 4 or 8 columns, and lets each side scroll on its own. Lines wrap side by side, in a merge and in the unified view, at the same column on every side, so that equal lines stay the same height. Up, Down, Page Up and Page Down then move by rows of the screen. A comparison with a line longer than 1000 columns wraps by itself; turning wrap off in the menu keeps it off for that comparison. Turned back on, scrolling together aligns the sides again. F7 brings a change into view on every side also when they scroll apart. The choices are kept between runs.
- Ctrl+G opens a bar that moves the cursor of the active side to a line, or to `LINE:COLUMN`. A line past the end goes to the last line. The unified view switches to side by side, which shows the cursor.
- Ctrl+S saves with the encoding, BOM and line breaks of the file, also when the text does not have the focus. If the file changed on disk since it was loaded, or if its bytes could not be decoded exactly, a dialog asks first.
- A file that changes on disk is loaded again if it has no unsaved edits. Otherwise a bar asks which version to keep.
- Going back to the folder tree or closing the window with unsaved edits asks to save or discard them.

Folders:

- The left and right folders are two columns of one tree, with the status of each file between them. Folders come first, then files.
- File names have the color of their status. A moved file shows its old folder on the left.
- The buttons with counts filter by status. Equal files and folders are hidden by default.
- The filter field at the right of the toolbar, or Ctrl+F, shows only the files whose path contains its text, or whose name or path matches a pattern with `*` and `?`, such as `*.rs`. Patterns separated by spaces add up. Letter case does not count, and a moved file matches also by its old path. Esc clears the filter.
- A folder with the same Git tree id on both sides is one row with its number of files. Click it, or select it and press Right or Enter, to list its files.
- Double-click a file, or select it with the arrow keys and press Enter, to compare it in a new tab of the group. A file that a tab shows already is shown in its tab.
- Beside a file of the folders, the list of files stays at the left, with its own filter field. A click on a file opens it in the tab on the screen, and a double click opens it in a new tab. Its menu offers the same actions as the tree. Ctrl+B, or the panel button at the left of the toolbar, hides and shows the list. Its width, and whether it is shown, are kept between runs.
- Alt+Down and Alt+Up, or the arrows of the list, open the next and previous file of the folders. F7 at the last change opens the next file at its first change, and Shift+F7 at the first change opens the previous file at its last change.
- F5, or the button with a round arrow, compares the folders again, with the same filters, collapsed folders and selection.
- The menu of a row, with a right click, copies its file, or the changed files of its folder, to the other side, or moves them to the Trash (the Recycle Bin on Windows) on one side. It works on sides that are folders on disk. A copy replaces the file it is paired with, also when it was moved. Each action asks first, and the folders are compared again after it.
- The same menu opens the file of a side with the default app of the system, or shows the file or folder in the file manager. A right click on the file name above a file comparison does the same. Both work for files on disk.
- The menu of a row also copies its path relative to the compared folders, or its full path on a side on disk. The menu of the file name above a file comparison copies its path, also for a file from Git.

## Install

Each release has one archive per platform and a `SHA256SUMS` file:

| Archive | Platform |
| --- | --- |
| `anydiff-VERSION-windows-x64.zip` | Windows on x64 |
| `anydiff-VERSION-windows-arm64.zip` | Windows on ARM |
| `anydiff-VERSION-macos-universal.tar.gz` | macOS on Apple Silicon and Intel |
| `anydiff-VERSION-linux-x64.tar.gz` | Linux on x64, glibc 2.35 or later |
| `anydiff-VERSION-linux-arm64.tar.gz` | Linux on ARM64, glibc 2.35 or later |

Put the `anydiff` executable in a folder on the `PATH`.

- On Linux the window needs `libxkbcommon-x11` for X11, or `libwayland-client` for Wayland, and OpenGL. Desktop installations have them. On Debian and Ubuntu the packages are `libxkbcommon-x11-0` and `libgl1`.
- On macOS the executable is not signed. If it was downloaded with a browser, run `xattr -d com.apple.quarantine anydiff` once, or macOS refuses to start it.

To build from source instead, run `cargo install --path crates/anydiff`.

A tag such as `v0.1.0` that matches the version in `Cargo.toml` starts the release workflow. It builds every platform and creates a draft release on GitHub, which is published by hand.

## Build and test

```
cargo build --release
cargo test --workspace
```

Tests need `git` on the `PATH`. The window tests render with wgpu and need a GPU adapter. On Linux without a GPU, the software Vulkan driver works: on Debian and Ubuntu it is the `mesa-vulkan-drivers` package.

With `ANYDIFF_RENDER_DIR` set, they save the rendered images there.

CI runs the tests on Linux for every push, and also on Windows and macOS for `main`, pull requests, manual runs and commits with `[ci full]` in the first line of the message.

## Crates

| Crate | Content |
| --- | --- |
| `anydiff` | Command-line tool |
| `anydiff-app` | Window, with egui |
| `anydiff-core` | Sources, diff, folder matching and history |
| `anydiff-testutil` | Temporary Git repositories for tests |

## License

MIT. See [LICENSE](LICENSE).
