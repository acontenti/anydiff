# anydiff

Compare files and folders on disk and in Git revisions, across branches, commits and repositories.

## Usage

```
anydiff info src/main.rs@HEAD~2
anydiff cat C:\work\other-repo\lib\a.cpp@feature/x
anydiff ls src@index
```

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
