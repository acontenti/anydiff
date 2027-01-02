# Window

This page describes the window. The [command line](command-line.md) page lists the commands and options.

The window shows two files side by side, or the tree of two folders. It uses the fonts of the system. A character that these fonts lack, as in Arabic, Chinese or Devanagari, takes a font of the system that has it, as the system itself chooses. It follows the light or dark theme of the system. The settings can choose one of them.

The About window shows the version, the copyright, the link to the repository and the licenses of anydiff and of the crates it uses. The logo at the left of the title bar opens it, and so do "About anydiff" in the command palette and the link at the bottom of the start screen and of the keyboard shortcuts.

## Choosing what to compare

- Without files the window starts with fields for the left and right side. Each field takes a path or `PATH@REV`, or a file or folder chosen with the buttons next to it. With an empty right side, anydiff shows the uncommitted changes of the left path. With "Three-way merge" a Base field appears, and the result is saved to the base file.
- The Git button next to a field opens a dialog that chooses a repository, a point in it and a path. The same button is next to the name of each side of an open comparison, and a click on the revision of a file side opens it too.
  - The repository comes from the list of recent repositories, or from any folder inside it.
  - The revision is the working tree, the index, a branch, a tag or a commit. The list of commits starts at the branch chosen last, newest first. The field above the list filters it and accepts a revision such as `HEAD~3`. A double click uses a revision at once.
  - "Merge base with" selects the common ancestor of the revision and a branch. To see only the changes of a branch, enter `src@main...feature` on the left side and leave the right side empty.
  - The path is the repository root by default. Browse lists the files of the revision.
  - On an empty field the dialog starts from the other side, with its repository and path.
- The start screen lists the last 12 comparisons. Click one to open it again. A merge is saved to the same file as before, and asks first if that file exists and is not the base. A merge listed by version 0.1 has no such file, so a click only fills the fields. The list is kept in `recent.txt` in the `anydiff` folder of the data folder of the user: `%APPDATA%` on Windows, `~/Library/Application Support` on macOS and `~/.local/share` on Linux.
- "Uncommitted changes" lists the recent repositories. Click one to compare `HEAD` with the working tree. The last 12 repositories are kept in `repositories.txt` in the same folder.
- The `+` button of the title bar, or Ctrl+T, opens a new tab with the start screen, filled with the sides of the comparison shown.
- The button with two arrows, at the left of the toolbar, swaps the left and right sides.
- The title bar shows the tabs, also when there is only one. Click a tab, or press Ctrl+Tab and Ctrl+Shift+Tab, to show it. Ctrl+W, the cross inside a tab or a middle click closes it. Closing the last tab leaves an empty start screen, and closing that one closes the window. A dot marks a tab with unsaved edits, and closing it, or the window, asks about them first. Ctrl+Shift+T opens again the tabs closed last, the last one first, with the files of the folders that were open. A window that a merge tool waits for has only its merge.
- A folder comparison is a group of tabs in one box. Its first tab shows the folders, and each file opened from them has a smaller tab after it, in the same box. The cross of the first tab closes the whole group, and asks first if files are open in it. The files of a list of conflicts are a group too. Swapping or changing a side of the folders opens the same files again in the new folders.
- The folder button in the header of a side replaces that side with another file or folder. A side that does not open leaves the comparison as it is and shows the error.
- In a file comparison the same dialog has a "Pasted text" tab: the text pasted or typed there replaces the side, read-only, with the syntax colors of the file on the other side. It is not added to the recent list.
- Files dropped on the start screen fill the fields. Two files or folders dropped on a comparison open a new comparison of them. One file asks which side it replaces.
- On Linux the buttons that choose a file use the file dialog of the desktop through `xdg-desktop-portal`. Without it they do nothing, and the path can be typed.
- The clock button at the right of the toolbar, there for files and folders in a Git repository, opens the history of the right file at the side of the window. With only folders on the screen it is that of the right folder.
  - The list starts with the changes that are not committed, if the right side is on disk or at `index`: those not staged, which compare the index with the disk, and the staged ones, which compare `HEAD` with the index. Then come the same commits as in `--history`. The marks show `HEAD`, the branches and the tags.
  - Click a commit to compare the file or folder before and after it, following renames. The first commit is compared with no file, or with an empty folder. These comparisons are not added to the recent list.
  - The lower part has the details of the selected commit: the whole message, the id, the author, the committer if it is someone else or another time, the parents and all the files that it changed. Click a file to compare it, or a parent in the list to go to it. The `Details` header closes and opens this part.
  - The round arrow reads the history again. A short history is also read again when the window gets the focus.

## Preferences

- The gear of the title bar, or Ctrl+Comma, opens the settings. They apply to every tab at once and are kept for the next time.
  - The theme and the size of the text.
  - The font of the text of the files, from the fonts of the system whose characters have one width. The default is Cascadia Mono or Consolas on Windows, SF Mono or Menlo on macOS, and DejaVu Sans Mono or Ubuntu Mono on Linux.
  - Visible whitespace, line wrap, synchronized scrolling, moved lines and tab width. The view options of the toolbar change them for one comparison.
  - "Reopen tabs on startup" restores the tabs of the last session when anydiff starts without arguments. Tabs with pasted text and merge tool windows are not restored.
  - On Windows, "Add "Compare with anydiff" to the Explorer context menu" works for files and folders. On Windows 11 the item is under "Show more options". Select two files or folders to compare them. With one selected, it becomes the left side, and the next one becomes the right side. The menu starts the executable that added it. If you move the executable, turn the option off and on again.
- Ctrl+Plus and Ctrl+Minus make the text larger and smaller, and Ctrl+0 sets the normal size.
- F1, or the question mark of the title bar, shows the keyboard shortcuts. Ctrl+Shift+P opens the command palette: type words of the name of a command, or its keys, choose it with the arrows and run it with Enter or a click. It lists only the commands that work on the screen, also those without keys, such as the view options. On macOS, Cmd takes the place of Ctrl, except for the keys below.
- The window keeps its size, position, theme, text size, view mode, collapsed unchanged lines and comparison options, including the pattern of ignored lines, for the next time, in `app.ron` in the same `anydiff` folder as the recent list. On Windows that file is in `anydiff\data`.
- `--trim-whitespace`, `-w`, `--strict-eol`, `-i` and `-I` on the command line replace the saved comparison options for that window. Only the options that you change in the window are saved.

## macOS

The menu bar has the commands of the window with their keys. These are different from those of the other systems:

| Keys | Action |
| --- | --- |
| Ctrl+Tab, Ctrl+Shift+Tab | Next and previous tab |
| Option+Cmd+Down, Option+Cmd+Up | Next and previous change, also with F7 |
| Control+Cmd+Right, Control+Cmd+Left | Accept the left or right change. With Shift, append it |
| Control+Cmd+Delete | Ignore the change (merge) |
| Option+Cmd+F | Replace |
| Cmd+G, Shift+Cmd+G | Next and previous match, also with F3 |
| Cmd+L | Go to a line |
| Cmd+R | Compare the folders again, also with F5 |
| Cmd+/ | Keyboard shortcuts, also with F1 |
| Cmd+Left, Cmd+Right | Start and end of the line |
| Cmd+Up, Cmd+Down | Start and end of the text |
| Option+Left, Option+Right | A word left and right |
| Option+Backspace | Delete the word before the cursor |

## Files

- Changed blocks are colored and joined by bands. Changed words have a stronger color.
- Lines that are removed at one place and added at another are purple, with the line that they moved to or from. A moved block has at least 20 letters and digits, as in `git diff --color-moved`. Right-click it and choose "Go to line" to see its other place. "Detect moved lines" in the view options turns this off.
- Text has syntax colors for the languages that bat knows, such as Rust, C++, Python, TypeScript, TOML and Markdown. The extension of the file selects the language.
- A bar above the two sides says that their contents are identical. Without a visible change it says what differs: the line endings, the encoding, what the comparison options ignore, the mode that Git has for an executable file, or a symbolic link on one side. Windows has no such mode for a file on disk. Two folders have a bar if all their files are equal.
- The two sides scroll together and keep the middle line aligned. Each side has a scroll bar on its outer edge that marks every change, and the unified view has one at the right. A click on it goes to that place when the button is released. A drag moves the text as far as the pointer, and goes on until the button is released, also away from the bar. The bars under the text, for long lines, work the same way. The mouse wheel scrolls 3 whole lines for each notch, and a touchpad one line at a time.
- The header of each side shows the file name, the folder, the revision, and a lock for a read-only side or a pencil for an editable one. It has two rows in a narrow window.
- The status bar shows the line and column of the cursor, the selection, the encoding and the line breaks.
- A file that is not text is shown as an image or as bytes. PNG, JPEG, GIF, BMP, ICO, WebP and TIFF images are shown side by side, with their format, size in pixels and size in bytes. Swipe shows one image over the other, with a line to drag between the left and the right one. Two images of the same size can also be shown as one image with the pixels that differ in red. The mouse wheel zooms at the pointer, a drag moves the images, and a double click fits them in the window again. Both images show the same part, and zoomed images have pixels of the same size. The buttons of the toolbar zoom too, and 1:1 shows one pixel of the image for each pixel of the screen. Any other file, and any image with the Hex button, is shown in hexadecimal, 16 bytes a row, with the bytes that differ at the same offset marked. The bytes are compared offset by offset, so an inserted byte marks every byte after it.
- If the comparison pairs the wrong lines, right-click a line, choose "Align line with" and click the line of the other side that goes with it. The lines above and below the pair are then compared apart. Esc cancels. The menu of an aligned line removes its alignment. The alignments follow your edits and are not saved.
- "Show blame" in the view options, or "Toggle blame" in the command palette, shows next to the line numbers who wrote each line and when, for files in a Git repository. The pointer on a line shows its commit, and a click opens the commit in a new tab. Lines are followed through renames and merges. Lines that are in no commit are "Uncommitted". The unified view and merges have no blame.
- F7 and Shift+F7 go to the next and previous change. Page Up, Page Down, Ctrl+Home and Ctrl+End scroll.
- The toolbar sets whitespace comparison, letter case, and side by side or unified view. The whitespace menu also turns the comparison of line endings on and off. The `Aa` button ignores letter case, and the menu of the funnel button takes a regular expression of lines to ignore, as `-I` does.
- The button next to the view buttons collapses the unchanged lines that are more than 3 lines away from a change into one row, which says how many they are. Click the row to show them. The side by side view and the unified view have each its own setting, and only the unified view collapses lines at first. Up and Down go past a collapsed row. A search or a jump to a collapsed line shows the lines around it.

## Merge

- The window shows the left side, the result and the right side. The left and right sides are read-only.
- The result starts as the base: no change is applied until you choose it. A conflict is red.
- Each change waits for a choice on each side that changed it. The `>>` and `<<` arrows take the lines of that side into the result, and the cross next to them leaves them out. Ctrl+click on an arrow adds the lines after those of the result.
- Alt+Right accepts the left change, Alt+Left accepts the right change and Alt+Delete ignores the change. Each goes to the next unresolved change. A conflict needs a choice for both sides.
- A conflict has a choice on both sides: take or leave out the left lines, then the right lines. When both are taken, the second ones go after the first.
- A change disappears once every side is chosen. A round arrow takes the place of its cross: hovering it outlines the lines of the change, and a click undoes its choices and puts the lines of the base back.
- The `Apply non-conflicting` button, with the lightning icon, takes at once every change that is not a conflict: the changes of one side only, and those that both sides made the same way.
- Ctrl+Z undoes one choice at a time, and `Apply non-conflicting` in one step.
- Editing inside a change counts as its choice. F7 and Shift+F7 go only through the changes that wait.
- A result that is saved with changes left is as Git writes it: a conflict that waits for a choice is in the file between conflict markers, also if one side was taken, and the other changes are applied. The window keeps the choices, and the next save replaces the markers. If another program changes the file, its changes go into the result, and a conflict that it changed is resolved as it is in the file.
- The toolbar counts the changes to apply and the conflicts left. Closing the window with a result that is not saved asks first.

## Conflicts of a repository

- `anydiff --conflicts` opens the list of the files that a merge, a rebase or a cherry-pick left with conflicts. The folder comparison of a working tree has a button with their number that opens the same list.
- Each file has what ours and theirs did to it, and its status. The headers of the two columns have the names of the branches.
- `Merged` is a file without conflict markers that was written after the merge. The index does not have it yet. `Resolved` is a file that was added to the index during this merge or rebase, and that did not change since. Every other file is `Unresolved`, also a binary file and a file that one side deleted.
- Double-click a file, or press Enter, to open it in a file tab of the group. The list stays at the left of the file, as with folders: a click there opens another file, and Alt+Down and Alt+Up go to the next and the previous one.
- A file opens as a merge of ours, the base and theirs. The result is saved to the file on disk, with its line breaks. If that file was changed after the merge, the first save asks before it replaces the file. An image or another binary file opens as a comparison of ours and theirs, and an image also has the base between them.
- `Accept ours` and `Accept theirs` take the whole file of a side, also its changes that are no conflict, and mark it as resolved. They are in the toolbar of the list and in the menu of a file, and beside an image or a binary file. A question comes first if the file on disk or an open merge has other changes.
- A file that one side deleted opens as the comparison of the base with the other side. `Accept deletion` deletes the file on disk and adds its deletion to the index. `Mark as resolved` keeps the file.
- `Mark as resolved` runs `git add` for the file. An open merge with edits is saved first. If the conflict does not look resolved, a question comes first. These buttons of the conflicts are the only ones in anydiff that change the index of a repository.
- The list is read again when its tab or the window comes back to the front, and with F5.

## Editing

- A side that is a file on disk can be edited. A side from Git is read-only. A file that exists only on the other side can be written, and saving creates it.
- Arrows, Home, End, Page Up and Page Down move the cursor. Ctrl moves by word or to the start and end of the file, and Shift selects.
- Ctrl+Z undoes, Ctrl+Y or Ctrl+Shift+Z redoes, and Ctrl+C, Ctrl+X, Ctrl+V and Ctrl+A work as usual. Double-click selects a word, triple-click a line.
- A right click on the text opens a menu that copies the selection, or the lines of the change under the click on each side: left, right, and in a merge the result.
- The same menu copies the differences as a patch, or saves them to a file. Both are in the command palette too. The patch is the unified diff of `--print`, with the comparison options of the view and the edits that are not saved. It is for the left file: its name is the path of that file in the repository, or of the right one if the left is in none, so `git apply` at the top of the repository makes the change. A saved patch has the encoding of the file.
- Enter inserts the line break that the file uses most, and the indentation of the line.
- Tab indents with a tab or with spaces, as most lines of the file do. Without indented lines it uses spaces, up to the next tab stop. With more than one line selected it indents all of them, and Shift+Tab takes one step of indentation back.
- On Windows, Alt and a number typed on the numeric keypad insert the character with that code, such as Alt+96 for a backtick.
- The `>>` and `<<` buttons between the sides replace a block of the side that can be edited with the block of the other side. Ctrl+click inserts the block after it instead. Alt+Right and Alt+Left do the same for the current change and go to the next one. With Shift they append the block.
- The comparison is updated while you type. Texts larger than 256 KB are compared on a background thread.
- Ctrl+F opens the find bar and Ctrl+H the same bar with Replace. The options are Match case, Match whole word and Use regular expression. With a regular expression, `$1` in the replacement is a group, `$&` the match and `$$` a dollar sign, and `\n` and `\t` are a line break and a tab. Replace replaces the selected match and goes to the next one. Replace all works on the active side, and Ctrl+Z undoes it in one step. In a merge it leaves the changes unresolved. An empty match, as of `^`, is not a result. In the unified view a match is inside one line. Enter, Shift+Enter, F3 and Shift+F3 go to the next and previous match, and Esc closes the bar. The unified view searches the lines that it shows, also the removed ones, and opens the hidden lines that have a match.
- The sliders button of the toolbar shows a dot for each space and an arrow for each tab, wraps long lines at the width of the panes, sets the width of a tab to 2, 4 or 8 columns, and lets each side scroll on its own. Lines wrap side by side, in a merge and in the unified view, at the same column on every side, so that equal lines stay the same height. Up, Down, Page Up and Page Down then move by rows of the screen. A comparison with a line longer than 1000 columns wraps by itself; turning wrap off in the menu keeps it off for that comparison. Turned back on, scrolling together aligns the sides again. F7 brings a change into view on every side also when they scroll apart. The choices are kept between runs.
- Ctrl+G opens a bar that moves the cursor of the active side to a line, or to `LINE:COLUMN`. A line past the end goes to the last line. The unified view switches to side by side, which shows the cursor.
- Ctrl+S saves with the encoding, BOM and line breaks of the file, also when the text does not have the focus. If the file changed on disk since it was loaded, or if its bytes could not be decoded exactly, a dialog asks first. If the text has a character that the encoding of the file does not have, the dialog offers to save the file as UTF-8.
- A file that changes on disk is loaded again if it has no unsaved edits. Otherwise a bar asks which version to keep.
- Opening another file in the same tab, or closing the window, with unsaved edits asks to save or discard them.

## Folders

- The left and right folders are two columns of one tree, with the status of each file between them. Folders come first, then files.
- Each changed file shows how many lines are added and removed, as `+12 -3`, with the comparison options of the window. They are counted in the background. A file larger than 32 MB or that is not text has no counts.
- A file that was opened has a check mark, and the toolbar and the file list count the viewed files. "Mark as viewed" and "Mark as not viewed" in the menu of a file or folder set the mark by hand. When the folders are compared again, a file that another program changed loses its mark. The marks last until the tab is closed.
- File names have the color of their status. A moved file shows its old folder on the left.
- The buttons with counts filter by status. Equal files and folders are hidden by default.
- The filter field at the right of the toolbar, or Ctrl+F, shows only the files whose path contains its text, or whose name or path matches a pattern with `*` and `?`, such as `*.rs`. Patterns separated by spaces add up. Letter case does not count, and a moved file matches also by its old path. Esc clears the filter.
- A folder with the same Git tree id on both sides is one row with its number of files. Click it, or select it and press Right or Enter, to list its files.
- Double-click a file, or select it with the arrow keys and press Enter, to compare it in a new tab of the group. A file that a tab shows already is shown in its tab.
- Beside a file of the folders, the list of files stays at the left, with its own filter field. A click on a file opens it in the tab on the screen, and a double click opens it in a new tab. Its menu offers the same actions as the tree. Ctrl+B, or the panel button at the left of the toolbar, hides and shows the list. Its width, and whether it is shown, are kept between runs. In a narrow window it takes at most 30% of the width.
- Alt+Down and Alt+Up, or the arrows of the list, open the next and previous file of the folders. F7 at the last change opens the next file at its first change, and Shift+F7 at the first change opens the previous file at its last change.
- Ctrl+Shift+F, or the magnifying glass, finds a text in the files that the filters show. The options are those of the find bar, and a match is inside one line. Lines that are equal on both sides count once, and the number of a removed line has a minus. Click a line to open its file there, with the same text in its find bar. The files of an equal folder are searched once the folder is expanded, and files larger than 32 MB are left out. The search stops after 10000 lines.
- F5, or the button with a round arrow, compares the folders again, with the same filters, collapsed folders and selection.
- The menu of a row, with a right click, copies its file, or the changed files of its folder, to the other side, or deletes them on one side. It works on sides that are folders on disk. A copy replaces the file it is paired with, also when it was moved. A symbolic link is copied as a link, and a submodule is not copied. Each action asks first, and the folders are compared again after it. The question before a deletion offers the Trash (the Recycle Bin on Windows) and a permanent deletion.
- The same menu opens the file of a side with the default app of the system, or shows the file or folder in the file manager. A right click on the file name above a file comparison does the same. Both work for files on disk.
- The menu of a row also copies its path relative to the compared folders, or its full path on a side on disk. The menu of the file name above a file comparison copies its path, also for a file from Git.
