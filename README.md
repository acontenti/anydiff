# anydiff

Compare files and folders on disk and in Git revisions, across branches, commits and repositories.

## Usage

```
anydiff info src/main.rs@HEAD~2
anydiff cat C:\work\other-repo\lib\a.cpp@feature/x
anydiff ls src@index
anydiff diff src/main.rs@main src/main.rs
anydiff diff -w -U 1 lib/a.cpp@v1.0 C:\work\other-repo\src\a.cpp@feature/x
```

`diff` prints a unified diff with changed words marked. The exit code is 0 if the files are equal, 1 if they differ and 2 on error.

- `-U N` sets the number of unchanged lines around each change. The default is 3.
- `--trim-whitespace` ignores whitespace at the start and end of lines.
- `-w` or `--ignore-whitespace` ignores all whitespace inside lines.
- `--strict-eol` treats CRLF, CR and LF as different. By default they are equal, and a note on stderr says when they differ.
- `--color auto|always|never` controls colors. `auto` uses colors only in a terminal.

Text in different encodings is compared after decoding. A note on stderr says when the encodings differ.

A locator is `PATH` for a file or folder on disk, or `PATH@REV` for the same path at a Git revision.

- `REV` is a branch, tag, commit hash, `HEAD~2` or `main@{1}`.
- `index` is the staged version. Use `refs/heads/index` for a branch named `index`.
- `PATH` can be in any repository. With `REV` it does not need to exist on disk.
- Text that names an existing path is always a disk path, also when it contains `@`.

## Build and test

```
cargo build --release
cargo test --workspace
```

Tests need `git` on the `PATH`.

## Crates

| Crate | Content |
| --- | --- |
| `anydiff` | Command-line tool |
| `anydiff-core` | Sources, diff, folder matching and history |
| `anydiff-testutil` | Temporary Git repositories for tests |
