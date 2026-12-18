mod print_compare;
mod print_diff;
mod print_history;

use std::io::{self, Write};
use std::process::ExitCode;

use anydiff_core::{
    CompareOptions, Content, DiffOptions, HistoryOptions, LineEnding, Locator, NodeKind, Source,
    Whitespace,
};
use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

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
    /// Compare two files and print a unified diff. Exit code 0 if equal, 1 if different, 2 on error.
    Diff {
        left: String,
        right: String,
        /// Number of unchanged lines around each change
        #[arg(short = 'U', long, default_value_t = 3)]
        context: u32,
        /// Ignore whitespace at the start and end of lines
        #[arg(long, conflicts_with = "ignore_whitespace")]
        trim_whitespace: bool,
        /// Ignore all whitespace inside lines
        #[arg(short = 'w', long)]
        ignore_whitespace: bool,
        /// Treat CRLF, CR and LF as different
        #[arg(long)]
        strict_eol: bool,
        #[arg(long, value_enum, default_value_t = ColorWhen::Auto)]
        color: ColorWhen,
    },
    /// Compare two folders and list the files that differ. Exit code 0 if equal, 1 if different, 2 on error.
    ///
    /// Status letters: M modified, Rnnn moved with nnn percent of shared content,
    /// D only in the left folder, A only in the right folder, = equal.
    Compare {
        left: String,
        right: String,
        /// Also list equal files
        #[arg(long)]
        all: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
        /// Minimum percent of shared content for a moved and modified file
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u8).range(1..=100))]
        threshold: u8,
        /// Pair files only by path
        #[arg(long)]
        no_moves: bool,
        #[arg(long, value_enum, default_value_t = ColorWhen::Auto)]
        color: ColorWhen,
    },
    /// Open a window that compares two files or two folders. Returns when the window is closed.
    Open {
        left: String,
        right: String,
        /// Start the window as a separate process and return at once
        #[arg(long)]
        detach: bool,
    },
    /// List the commits that changed a file or folder, newest first, and follow renames.
    ///
    /// A path on disk starts at HEAD. Paths in the output are relative to the repository root.
    History {
        locator: String,
        /// Stop after this many commits
        #[arg(short = 'n', long)]
        max_count: Option<usize>,
        /// Do not follow renames
        #[arg(long)]
        no_follow: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
        #[arg(long, value_enum, default_value_t = ColorWhen::Auto)]
        color: ColorWhen,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ColorWhen {
    Auto,
    Always,
    Never,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Command::Info { locator } => info(&open(&locator)?)?,
        Command::Cat { locator } => {
            let bytes = open(&locator)?.read()?;
            io::stdout().write_all(&bytes)?;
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
        }
        Command::Diff {
            left,
            right,
            context,
            trim_whitespace,
            ignore_whitespace,
            strict_eol,
            color,
        } => {
            let whitespace = if ignore_whitespace {
                Whitespace::Ignore
            } else if trim_whitespace {
                Whitespace::Trim
            } else {
                Whitespace::Exact
            };
            let options = DiffOptions {
                whitespace,
                ignore_line_endings: !strict_eol,
            };
            let differ = diff(
                &open(&left)?,
                &open(&right)?,
                &options,
                context,
                color.choice(),
            )?;
            return Ok(ExitCode::from(u8::from(differ)));
        }
        Command::Compare {
            left,
            right,
            all,
            json,
            threshold,
            no_moves,
            color,
        } => {
            let (left, right) = (open(&left)?, open(&right)?);
            let options = CompareOptions {
                detect_moves: !no_moves,
                threshold,
                ..CompareOptions::default()
            };
            let comparison = anydiff_core::compare::compare(&left, &right, &options)?;
            let labels = (left.locator().to_string(), right.locator().to_string());
            if json {
                print_compare::print_json(&comparison, &labels.0, &labels.1, all)?;
            } else {
                let mut out = anstream::AutoStream::new(io::stdout().lock(), color.choice());
                print_compare::print_text(&mut out, &comparison, all)?;
                print_compare::print_summary(&comparison);
            }
            return Ok(ExitCode::from(u8::from(!comparison.is_equal())));
        }
        Command::Open {
            left,
            right,
            detach,
        } => {
            if detach {
                // Open both sides here, so that errors reach the caller.
                open(&left)?;
                open(&right)?;
                let child = detached_open(&left, &right)?;
                println!("Opened the window in process {}", child.id());
            } else {
                anydiff_app::run(Locator::parse(&left), Locator::parse(&right))
                    .map_err(anyhow::Error::msg)?;
            }
        }
        Command::History {
            locator,
            max_count,
            no_follow,
            json,
            color,
        } => {
            let source = open(&locator)?;
            let options = HistoryOptions {
                max_entries: max_count,
                follow: !no_follow,
                ..HistoryOptions::default()
            };
            let entries = anydiff_core::history::history(&source, &options)?;
            if json {
                print_history::print_json(
                    &entries,
                    &source.locator().to_string(),
                    source.repository_root().as_deref(),
                )?;
            } else {
                let mut out = anstream::AutoStream::new(io::stdout().lock(), color.choice());
                print_history::print_text(&mut out, &entries)?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

impl ColorWhen {
    fn choice(self) -> anstream::ColorChoice {
        match self {
            ColorWhen::Auto => anstream::ColorChoice::Auto,
            ColorWhen::Always => anstream::ColorChoice::Always,
            ColorWhen::Never => anstream::ColorChoice::Never,
        }
    }
}

/// Starts `anydiff open LEFT RIGHT` as a process that outlives this one and its terminal.
fn detached_open(left: &str, right: &str) -> Result<std::process::Child> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["open", left, right])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        stop_standard_handle_inheritance();
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    Ok(command.spawn()?)
}

/// Marks the standard handles of this process as not inheritable.
/// Without this the window process inherits the stdout pipe of a caller that captures the output,
/// and the caller waits until the window closes.
#[cfg(windows)]
fn stop_standard_handle_inheritance() {
    use std::ffi::c_void;
    unsafe extern "system" {
        fn GetStdHandle(std_handle: u32) -> *mut c_void;
        fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    const HANDLE_FLAG_INHERIT: u32 = 1;
    const INVALID_HANDLE_VALUE: isize = -1;
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle has no preconditions. SetHandleInformation gets a handle that
        // GetStdHandle returned and that is neither null nor INVALID_HANDLE_VALUE.
        unsafe {
            let handle = GetStdHandle(which);
            if !handle.is_null() && handle as isize != INVALID_HANDLE_VALUE {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

fn open(text: &str) -> Result<Source> {
    Ok(Source::open(&Locator::parse(text))?)
}

/// Prints the diff of two files. Returns true if they differ.
fn diff(
    left: &Source,
    right: &Source,
    options: &DiffOptions,
    context: u32,
    color: anstream::ColorChoice,
) -> Result<bool> {
    let left_label = left.locator().to_string();
    let right_label = right.locator().to_string();
    let (left_content, right_content) = (left.read_content()?, right.read_content()?);
    let (left_text, left_format, right_text, right_format) = match (left_content, right_content) {
        (
            Content::Text {
                text: lt,
                format: lf,
                ..
            },
            Content::Text {
                text: rt,
                format: rf,
                ..
            },
        ) => (lt, lf, rt, rf),
        (l, r) => {
            let differ = l != r;
            if differ {
                println!("Binary files {left_label} and {right_label} differ");
            }
            return Ok(differ);
        }
    };

    if (left_format.encoding, left_format.bom) != (right_format.encoding, right_format.bom) {
        eprintln!(
            "note: encodings differ: {} and {}",
            describe_encoding(left_format.encoding.name(), left_format.bom),
            describe_encoding(right_format.encoding.name(), right_format.bom)
        );
    }
    let result = anydiff_core::diff::diff(&left_text, &right_text, options);
    if result.line_endings_differ && options.ignore_line_endings {
        eprintln!(
            "note: line endings differ ({} and {}) and are ignored. Use --strict-eol to compare them.",
            eol_name(left_format.line_ending),
            eol_name(right_format.line_ending)
        );
    }
    let mut out = anstream::AutoStream::new(io::stdout().lock(), color);
    print_diff::print(
        &mut out,
        &left_text,
        &right_text,
        &result,
        context,
        &left_label,
        &right_label,
    )?;
    Ok(!result.is_empty())
}

fn describe_encoding(name: &str, bom: bool) -> String {
    if bom {
        format!("{name} with BOM")
    } else {
        name.to_string()
    }
}

fn eol_name(line_ending: LineEnding) -> &'static str {
    match line_ending {
        LineEnding::None => "none",
        LineEnding::Lf => "LF",
        LineEnding::CrLf => "CRLF",
        LineEnding::Cr => "CR",
        LineEnding::Mixed => "mixed",
    }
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
                println!("encoding  {}", format.encoding.name());
                println!("bom       {}", yes_no(format.bom));
                println!("eol       {}", eol_name(format.line_ending));
                println!("lines     {}", text.lines().count());
                if !lossless {
                    println!("warning   saving this text again would change its bytes");
                }
            }
        },
    }
    Ok(())
}
