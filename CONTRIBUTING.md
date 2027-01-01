# Contributing

## Build and test

```
cargo build --release
cargo test --workspace
```

To install the executable from a clone, run `cargo install --path crates/anydiff`.

Tests need `git` on the `PATH`. The window tests render with wgpu and need a GPU adapter. On Linux without a GPU, the software Vulkan driver works: on Debian and Ubuntu it is the `mesa-vulkan-drivers` package.

With `ANYDIFF_RENDER_DIR` set, they save the rendered images there.

CI runs the tests on Linux for every push, and also on Windows and macOS for `main`, pull requests, manual runs and commits with `[ci full]` in the first line of the message.

## Images of the README

The images in `docs/images` come from a window test. It is ignored in normal runs. To write the images again:

```
cargo test -p anydiff-app --test render -- --ignored readme_images
```

`assets/make_icons.py` writes the icons. On macOS, `bash assets/macos/make_app.sh target/release/anydiff target` makes `target/anydiff.app`.

## Licenses of the dependencies

`assets/third-party-licenses.txt` has the licenses of the crates in the executable. The About window of the app shows it, and each release archive has it as `THIRD-PARTY-LICENSES.txt`. CI checks that it matches `Cargo.lock`. After a change of dependencies, write it again with [cargo-about](https://github.com/EmbarkStudios/cargo-about):

```
cargo install cargo-about --locked --features cli
cargo about generate --locked -o assets/third-party-licenses.txt about.hbs
```

`about.toml` lists the accepted licenses and the targets of the releases.

## Releases

A tag such as `v0.1.0` that matches the version in `Cargo.toml` starts the release workflow. It builds every platform and creates a draft release on GitHub, which is published by hand.

## How windows receive comparisons

Each window takes comparisons on a named pipe on Windows, and on a socket in the runtime folder on Linux or the temporary folder on macOS. `windows.txt` in the `anydiff` folder of the data folder of the user, next to `recent.txt`, lists the windows, the one that had the focus last first.

## Crates

| Crate | Content |
| --- | --- |
| `anydiff` | Command-line tool |
| `anydiff-app` | Window, with egui |
| `anydiff-core` | Sources, diff, folder matching and history |
| `anydiff-testutil` | Temporary Git repositories for tests |
