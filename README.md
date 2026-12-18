# anydiff

Compare files and folders on disk and in Git revisions, across branches, commits and repositories.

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
