use std::io::{self, Write};

use anydiff_core::{Content, LineEnding, Locator, NodeKind, Source};
use anyhow::Result;
use clap::{Parser, Subcommand};

const LOCATOR_HELP: &str = "\
A LOCATOR is PATH for a file or folder on disk, or PATH@REV for the same path at a Git revision.
REV is a branch, tag, commit hash, HEAD~2 or main@{1}. The word index is the staged version.
PATH can be in any repository. It does not need to exist on disk when REV is given.";

#[derive(Parser)]
#[command(name = "anydiff", version, about, after_help = LOCATOR_HELP)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the kind, revision, encoding and line endings of a locator
    Info { locator: String },
    /// Print the bytes of a file
    Cat { locator: String },
    /// List the files under a folder
    Ls { locator: String },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Info { locator } => info(&open(&locator)?),
        Command::Cat { locator } => {
            let bytes = open(&locator)?.read()?;
            io::stdout().write_all(&bytes)?;
            Ok(())
        }
        Command::Ls { locator } => {
            let mut out = io::stdout().lock();
            for entry in open(&locator)?.list()? {
                match entry.kind {
                    NodeKind::File | NodeKind::Dir => writeln!(out, "{}", entry.path)?,
                    NodeKind::Symlink => writeln!(out, "{}  (symlink)", entry.path)?,
                    NodeKind::Submodule => writeln!(out, "{}  (submodule)", entry.path)?,
                }
            }
            Ok(())
        }
    }
}

fn open(text: &str) -> Result<Source> {
    Ok(Source::open(&Locator::parse(text))?)
}

fn info(source: &Source) -> Result<()> {
    let yes_no = |value: bool| if value { "yes" } else { "no" };
    println!("locator   {}", source.locator());
    if let Some(path) = source.disk_path() {
        println!("path      {}", path.display());
    }
    if let Some(commit) = source.commit_id() {
        println!("commit    {commit}");
    }
    let kind = match source.kind() {
        NodeKind::File => "file",
        NodeKind::Dir => "folder",
        NodeKind::Symlink => "symlink",
        NodeKind::Submodule => "submodule",
    };
    println!("kind      {kind}");
    println!("writable  {}", yes_no(source.is_writable()));
    match source.kind() {
        NodeKind::Dir => println!("files     {}", source.list()?.len()),
        _ => match source.read_content()? {
            Content::Binary(bytes) => println!("content   binary, {} bytes", bytes.len()),
            Content::Text {
                text,
                format,
                lossless,
            } => {
                let line_ending = match format.line_ending {
                    LineEnding::None => "none",
                    LineEnding::Lf => "LF",
                    LineEnding::CrLf => "CRLF",
                    LineEnding::Cr => "CR",
                    LineEnding::Mixed => "mixed",
                };
                println!("encoding  {}", format.encoding.name());
                println!("bom       {}", yes_no(format.bom));
                println!("eol       {line_ending}");
                println!("lines     {}", text.lines().count());
                if !lossless {
                    println!("warning   saving this text again would change its bytes");
                }
            }
        },
    }
    Ok(())
}
