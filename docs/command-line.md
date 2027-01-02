# Command line

This page lists the commands, locators and options of `anydiff`. The [window](window.md) page describes the window.

## Usage

```
anydiff
anydiff [OPTIONS] PATH
anydiff [OPTIONS] LEFT RIGHT
anydiff [OPTIONS] LEFT BASE RIGHT [--output FILE]
anydiff --history [OPTIONS] PATH
anydiff --conflicts [PATH]
```

| Command | Result |
| --- | --- |
| `anydiff` | Opens a tab that chooses what to compare |
| `anydiff A` | Opens a tab that compares a file or folder with its last commit |
| `anydiff A B` | Opens a tab that compares two files or two folders, and returns at once |
| `anydiff --new-window A B` | Opens the comparison in a new window |
| `anydiff --wait A B` | Opens a new window and returns when it is closed |
| `anydiff --print A B` | Prints a unified diff of two files, or the list of files that differ between two folders |
| `anydiff --json A B` | Prints the same result as JSON |
| `anydiff --history L` | Prints the commits that changed a file or folder, following renames |
| `anydiff L BASE R` | Opens a tab that merges the changes from `BASE` to `L` and to `R` |
| `anydiff --print L BASE R` | Prints the merge, with conflict markers |
| `anydiff --conflicts` | Opens a tab that lists the files with merge conflicts of the repository. With `--print` or `--json` it prints them, and exits with 1 if there are any |
| `anydiff --setup-git` | Makes anydiff the tool of `git difftool` and `git mergetool` |

On Windows, `anydiff --explorer-menu add` adds "Compare with anydiff" to the menu that Explorer shows for files and folders, and `--explorer-menu remove` takes it away.

```
anydiff src/main.rs@HEAD~3 src/main.rs
anydiff --print src@main C:\work\other-repo\src@feature/x
anydiff --history -n 20 lib/parser/lexer.cpp
```

With one path, anydiff compares `HEAD` with the working tree: `anydiff .` shows the uncommitted changes, staged and unstaged. `anydiff src@main` compares `src` at `main` with the working tree. `anydiff src@index` shows the unstaged changes. `--print` and `--json` also accept one path. A file that is missing on one side is empty there.

`anydiff main...feature` shows the changes of the branch `feature` since its merge base with `main`, the same as `git diff main...feature`. It compares the current folder, so run it at the top of the repository to see all the changes. `anydiff src@main...feature` does it for a file or folder. `anydiff main..feature` compares the two branches directly. A missing end is `HEAD`, as in `main...`.

With `--print` and `--json` the exit code is 0 if the sides are equal, 1 if they differ and 2 on error.

`anydiff A B` checks both locators before it opens the tab or starts the window process, so errors reach the caller.

## Tabs and windows

- The comparison opens in a new tab of the anydiff window that had the focus last, and that window comes to the front. A folder comparison is a new group of tabs. An empty start screen gives its place to the new tab.
- Without an anydiff window, or with `--new-window`, the comparison opens in a new window.
- `--wait` always opens a new window, which takes no comparisons of later commands. A merge with `--wait`, as Git starts it, is the same.
- The comparison options of the command line apply to the new tab. Without them the tab takes the options of the tab shown.

## Locators

A locator is `PATH` for a file or folder on disk, or `PATH@REV` for the same path at a Git revision.

- `REV` is a branch, tag, commit hash, `HEAD~2` or `main@{1}`.
- `index` is the staged version. During a merge, a file with a conflict is there as the current branch has it, and not at all if that branch deleted it. Use `refs/heads/index` for a branch named `index`.
- `A...B` as `REV` is the merge base of `A` and `B`.
- During a merge, `:1`, `:2` and `:3` are the base, ours and theirs of a file with a conflict, as in `git show :2:PATH`.
- `PATH` can be in any repository. With `REV` it does not need to exist on disk.
- `PATH@@REV` is for a revision with `@` in its name, such as the tag `pkg@1.0`: `src@@pkg@1.0`. The name can have an `@@` too.
- Text that names an existing path is always a disk path, also when it contains `@`.
- Git filters, such as those of Git LFS, are not applied: a file of them on disk is different from the same file in a commit.
- `/dev/null`, and `nul` on Windows, is an empty read-only file. Git passes it for the missing side of an added or deleted file.

## Comparison options

These apply to the window and to the printed result.

- `--trim-whitespace` ignores whitespace at the start and end of lines.
- `-w` or `--ignore-whitespace` ignores all whitespace inside lines.
- `--strict-eol` treats CRLF, CR and LF as different. By default they are equal. A note on stderr says when they differ.
- `-i` or `--ignore-case` compares upper and lower case letters as equal.
- `-I RE` or `--ignore-matching-lines RE` leaves out the changes whose lines all match the regular expression `RE`, as `diff -I` does: a block of changed lines with one line that does not match stays whole. The syntax is that of the Rust `regex` crate. A merge does not use it, and a folder comparison still compares the bytes of files.
- `-U N` sets the number of unchanged lines around each change in a printed diff. The default is 3.
- `--color auto|always|never` controls colors. `auto` uses colors only in a terminal.

Text in different encodings is compared after decoding. A note on stderr says when the encodings differ.

## Files

`--print` prints a unified diff with changed words marked in color. Without colors, `patch FILE` applies it to the left file. `git apply` does too, with the path of the file in the two header lines, which here have the locators. Where line breaks differ and do not count, the added lines have those of the left file. A CR alone ends a line here, and not in Git. `--json` prints `equal`, `binary`, the encoding and line endings of each side, and the unified diff.

Bytes that do not decode in the encoding of a file are the character U+FFFD in the diff, and a note on stderr says so. Two files that differ only in such bytes are different: `--print` says it in one line, and the JSON has `undecoded_bytes_differ` and an empty `diff`, without the encodings and line endings.

## Folders

`--print` lists the files that differ. Counts per status go to stderr.

A folder on disk is listed without `.git` and without the files that `.gitignore` excludes, unless Git tracks them. If all the files of the folder are excluded, as in a folder with build results, they are all listed.

Inside a submodule, `HEAD` is that of the submodule. A submodule is one entry against a commit or the index: modified if another commit is checked out, or if its files changed. Two folders on disk compare the files in it.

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

### Which files take part, and which pair

```
anydiff --exclude "Icons/**" --map "Plugins/Sim=Sim" --pair "Main.sln=Sim.sln" old@v1 new
```

- `--include GLOB` compares only the files that match one of the patterns. `--exclude GLOB` leaves out the files that match one. Both can be given more than once.
- A pattern is a path relative to the compared folders, with `/` between folders. `*` and `?` stay inside a folder, `**` crosses folders, and letter case does not count. A pattern without `/` matches a file or folder name at any depth, as `*.md`. A pattern that matches a folder takes the files in it.
- The patterns apply to both sides, before files are paired, so a left-out file is never paired as moved. Left-out files are not in the list or in the counts.
- `--map LEFT=RIGHT` pairs the files under the left folder `LEFT` by path with the files under the right folder `RIGHT`, as if they were in the same place. They are equal or modified, not moved. `.` is the compared folder itself.
- `--pair LEFT=RIGHT` pairs a left file with a right file, whatever their names and content. A file of a pair takes part even if a pattern leaves it out.
- Pairs come first, then the same path after the maps, then identical and similar content.
- A map or a pair that finds no file is a note on stderr, and is in `unused_rules` in JSON. The JSON also has `rules`, and each pair has `paired_by`: `path`, `map`, `pair`, `content` or `similarity`.
- Between commits these options list the folders in full: no folder is skipped by its tree id.
- In the window the rules stay with the folders: also after a refresh, a swap of the sides, which swaps the maps and pairs, and in the tabs of the next session. A label in the toolbar lists them.

Two folders in commits are compared tree by tree, like `git diff-tree`. Sub-folders with the same tree id are not opened. A folder in a commit and the same folder in the index are compared the same way, with the tree ids that the index keeps for the folders that did not change since Git last wrote a tree. Some commands clear them, such as `git add -A` in some versions of Git, and a commit writes them again.

A folder on disk inside a Git working tree takes the blob id of unchanged files from the Git index, as `git status` does. Other files on disk are read and hashed.

## History

`--history` lists the commits that changed a file or folder, newest first, with the changes of each commit. A path on disk starts at `HEAD`. A path at `index` starts with its staged changes, on the line `index  staged changes`, and goes on at `HEAD`, also when the file or folder was renamed in the index. In JSON the staged changes have `"commit": "index"`. Paths in the output are relative to the repository root, so each change gives the locator of both versions, for example `src/lexer.cpp@a1b2c3d4e5`.

- A file follows its renames, with the same rules as the folder comparison. The list of commits is close to that of `git log --follow`. These are the differences:
  - A merge that changed the file is in the list.
  - The history of a file that began as a copy of another starts at the copy.
  - The history of a file that was deleted and added again starts at the last time it was added.
  - A renamed empty file is not followed.
  - After a merge of a branch that renamed the file, the changes to the old path on the other branch are in the list.
- A folder lists the changed files of each commit. When the folder was renamed, it follows the old folder that most of its moved files come from.
- A commit with the same content as one of its parents is skipped, and only that parent is followed, as in `git log`. In a shallow clone the history ends at the oldest commit of the clone.
- A clone made with `--filter` does not have all the files. A renamed and changed file is not followed there when its old content is missing, and a note says so. `git fetch --refetch --no-filter` gets everything.
- `-n N` stops after N commits. `--no-follow` stops at a rename. `--json` prints JSON with `root`, the working tree that all paths are relative to.

## Merge

`anydiff LEFT BASE RIGHT` merges the changes from `BASE` to `LEFT` and from `BASE` to `RIGHT` of three files, as `git merge-file` does. Changes of the two sides that overlap or touch are a conflict, unless they are the same.

- The window saves the result to `--output FILE`, or to `BASE` if it is a file on disk. Otherwise `--output` is needed.
- With `--wait` the exit code is 0 if the result was saved without unresolved conflicts and not edited after, and 1 if not. After 1, `git mergetool` puts back the file as it was.
- `--print` prints the result with each conflict between `<<<<<<<`, `=======` and `>>>>>>>` lines, and exits with 1 if there are conflicts. Lines that both sides have at the start or the end of a conflict are outside the markers, as in Git. Git can also split a conflict in two around such lines in its middle, and it joins two conflicts with up to three lines between them.
- If line breaks do not count and a side has other line breaks than `BASE`, the whole result gets those of that side. If a text has mixed line breaks, each line gets those of the side that changed them.
- The whitespace and line ending options decide which lines are equal.

## Setup of Git

`anydiff --setup-git` sets `diff.tool` and `merge.tool` to `anydiff` in the global configuration of Git, with these settings:

| Setting | Value |
| --- | --- |
| `difftool.anydiff.cmd` | `anydiff --wait "$LOCAL" "$REMOTE"` |
| `difftool.prompt` | `false` |
| `mergetool.anydiff.cmd` | `anydiff --wait "$LOCAL" "$BASE" "$REMOTE" --output "$MERGED"` |
| `mergetool.anydiff.trustExitCode` | `true` |

The commands have the full path of the executable if `anydiff` is not on the `PATH`, or is another copy of it. Run it again after you move the executable.
