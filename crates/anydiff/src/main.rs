mod print_compare;
mod print_diff;
mod print_history;

use std::io::{self, Write};
use std::process::ExitCode;

use anydiff_core::{
    CompareOptions, Content, DiffOptions, HistoryOptions, LineEnding, Locator, NodeKind, Source,
    Whitespace,
};
use anyhow::{Result, bail};
use clap::{Parser, ValueEnum};
use serde_json::json;

const AFTER_HELP: &str = "\
Without --print, --json or --history, anydiff opens a window and returns at once.

A LOCATOR is PATH for a file or folder on disk, or PATH@REV for the same path at a Git revision.
REV is a branch, tag, commit hash, HEAD~2 or main@{1}. The word index is the staged version.
PATH can be in any repository. It does not need to exist on disk when REV is given.

Exit codes with --print and --json: 0 if equal, 1 if different, 2 on error.";

#[derive(Parser)]
#[command(name = "anydiff", version, about, after_help = AFTER_HELP)]
struct Cli {
    /// Left file or folder, or the file or folder for --history
    #[arg(value_name = "LEFT")]
    left: String,
    /// Right file or folder
    #[arg(value_name = "RIGHT")]
    right: Option<String>,
    /// Common base for a three-way comparison
    #[arg(value_name = "BASE")]
    base: Option<String>,

    /// Print the result instead of opening a window: a unified diff for files, a list for folders
    #[arg(short, long)]
    print: bool,
    /// Print the result as JSON instead of opening a window
    #[arg(long)]
    json: bool,
    /// Wait until the window is closed
    #[arg(long, conflicts_with_all = ["print", "json", "history"])]
    wait: bool,
    /// Print the commits that changed LEFT, newest first, following renames
    #[arg(long)]
    history: bool,

    /// Ignore whitespace at the start and end of lines
    #[arg(
        long,
        conflicts_with = "ignore_whitespace",
        help_heading = "Comparison"
    )]
    trim_whitespace: bool,
    /// Ignore all whitespace inside lines
    #[arg(short = 'w', long, help_heading = "Comparison")]
    ignore_whitespace: bool,
    /// Treat CRLF, CR and LF as different
    #[arg(long, help_heading = "Comparison")]
    strict_eol: bool,
    /// Number of unchanged lines around each change in a printed diff
    #[arg(short = 'U', long, default_value_t = 3, help_heading = "Comparison")]
    context: u32,

    /// Also list equal files of folders
    #[arg(long, help_heading = "Folders")]
    all: bool,
    /// Minimum percent of shared content for a moved and modified file
    #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u8).range(1..=100), help_heading = "Folders")]
    threshold: u8,
    /// Pair files only by path
    #[arg(long, help_heading = "Folders")]
    no_moves: bool,

    /// Stop after this many commits
    #[arg(short = 'n', long, help_heading = "History")]
    max_count: Option<usize>,
    /// Stop at a rename
    #[arg(long, help_heading = "History")]
    no_follow: bool,

    #[arg(long, value_enum, default_value_t = ColorWhen::Auto)]
    color: ColorWhen,
}

#[derive(Clone, Copy, ValueEnum)]
enum ColorWhen {
    Auto,
    Always,
    Never,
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

impl Cli {
    fn diff_options(&self) -> DiffOptions {
        let whitespace = if self.ignore_whitespace {
            Whitespace::Ignore
        } else if self.trim_whitespace {
            Whitespace::Trim
        } else {
            Whitespace::Exact
        };
        DiffOptions {
            whitespace,
            ignore_line_endings: !self.strict_eol,
        }
    }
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
    if cli.base.is_some() {
        bail!("three-way comparison is not available yet");
    }
    if cli.history {
        if cli.right.is_some() {
            bail!("--history takes one file or folder");
        }
        history(&cli)?;
        return Ok(ExitCode::SUCCESS);
    }
    let Some(right) = cli.right.as_deref() else {
        bail!("give two files or folders to compare, or one with --history");
    };
    let (left, right) = (open(&cli.left)?, open(right)?);
    let is_dir = |s: &Source| s.kind() == NodeKind::Dir;
    if is_dir(&left) != is_dir(&right) {
        bail!(
            "{} and {} are a folder and a file",
            left.locator(),
            right.locator()
        );
    }

    if !cli.print && !cli.json {
        if cli.wait {
            anydiff_app::run(
                left.locator().clone(),
                right.locator().clone(),
                cli.diff_options(),
            )
            .map_err(anyhow::Error::msg)?;
        } else {
            open_window()?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    let differ = if is_dir(&left) {
        compare(&cli, &left, &right)?
    } else {
        diff(&cli, &left, &right)?
    };
    Ok(ExitCode::from(u8::from(differ)))
}

fn open(text: &str) -> Result<Source> {
    Ok(Source::open(&Locator::parse(text))?)
}

/// Prints the history of the left locator.
fn history(cli: &Cli) -> Result<()> {
    let source = open(&cli.left)?;
    let options = HistoryOptions {
        max_entries: cli.max_count,
        follow: !cli.no_follow,
        ..HistoryOptions::default()
    };
    let entries = anydiff_core::history::history(&source, &options)?;
    if cli.json {
        print_history::print_json(
            &entries,
            &source.locator().to_string(),
            source.repository_root().as_deref(),
        )?;
    } else {
        let mut out = anstream::AutoStream::new(io::stdout().lock(), cli.color.choice());
        print_history::print_text(&mut out, &entries)?;
    }
    Ok(())
}

/// Prints the comparison of two folders. Returns true if they differ.
fn compare(cli: &Cli, left: &Source, right: &Source) -> Result<bool> {
    let options = CompareOptions {
        detect_moves: !cli.no_moves,
        threshold: cli.threshold,
        ..CompareOptions::default()
    };
    let comparison = anydiff_core::compare::compare(left, right, &options)?;
    let labels = (left.locator().to_string(), right.locator().to_string());
    if cli.json {
        print_compare::print_json(&comparison, &labels.0, &labels.1, cli.all)?;
    } else {
        let mut out = anstream::AutoStream::new(io::stdout().lock(), cli.color.choice());
        print_compare::print_text(&mut out, &comparison, cli.all)?;
        print_compare::print_summary(&comparison);
    }
    Ok(!comparison.is_equal())
}

/// Prints the diff of two files. Returns true if they differ.
fn diff(cli: &Cli, left: &Source, right: &Source) -> Result<bool> {
    let options = cli.diff_options();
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
            if cli.json {
                print_json(&json!({
                    "left": left_label,
                    "right": right_label,
                    "binary": true,
                    "equal": !differ,
                }))?;
            } else if differ {
                println!("Binary files {left_label} and {right_label} differ");
            }
            return Ok(differ);
        }
    };

    let encodings_differ =
        (left_format.encoding, left_format.bom) != (right_format.encoding, right_format.bom);
    let result = anydiff_core::diff::diff(&left_text, &right_text, &options);
    let line_endings_ignored = result.line_endings_differ && options.ignore_line_endings;
    if cli.json {
        let unified = anydiff_core::unified::unified(
            &left_text,
            &right_text,
            &result,
            cli.context,
            &left_label,
            &right_label,
        );
        print_json(&json!({
            "left": left_label,
            "right": right_label,
            "binary": false,
            "equal": result.is_empty(),
            "left_encoding": describe_encoding(left_format.encoding.name(), left_format.bom),
            "right_encoding": describe_encoding(right_format.encoding.name(), right_format.bom),
            "left_line_endings": eol_name(left_format.line_ending),
            "right_line_endings": eol_name(right_format.line_ending),
            "line_endings_ignored": line_endings_ignored,
            "diff": unified,
        }))?;
        return Ok(!result.is_empty());
    }

    if encodings_differ {
        eprintln!(
            "note: encodings differ: {} and {}",
            describe_encoding(left_format.encoding.name(), left_format.bom),
            describe_encoding(right_format.encoding.name(), right_format.bom)
        );
    }
    if line_endings_ignored {
        eprintln!(
            "note: line endings differ ({} and {}) and are ignored. Use --strict-eol to compare them.",
            eol_name(left_format.line_ending),
            eol_name(right_format.line_ending)
        );
    }
    let mut out = anstream::AutoStream::new(io::stdout().lock(), cli.color.choice());
    print_diff::print(
        &mut out,
        &left_text,
        &right_text,
        &result,
        cli.context,
        &left_label,
        &right_label,
    )?;
    Ok(!result.is_empty())
}

fn print_json(value: &serde_json::Value) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, value)?;
    writeln!(out)?;
    Ok(())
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

/// Starts this command again with `--wait` as a process that outlives this one and its terminal.
fn open_window() -> Result<()> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(std::env::args_os().skip(1))
        .arg("--wait")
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
    command.spawn()?;
    Ok(())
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
