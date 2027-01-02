mod color;
mod print_compare;
mod print_diff;
mod print_history;
mod setup_git;

use std::io::{self, Write};
use std::process::ExitCode;

use anydiff_app::Open;
use anydiff_core::{
    CompareOptions, Content, DiffOptions, HistoryOptions, LineEnding, LinePattern, Locator,
    NodeKind, PathRules, Source, Whitespace,
};
use anyhow::{Result, bail};
use clap::{Parser, ValueEnum};
use serde_json::json;

const USAGE: &str = "\
anydiff [OPTIONS]
       anydiff [OPTIONS] PATH
       anydiff [OPTIONS] LEFT RIGHT
       anydiff [OPTIONS] LEFT BASE RIGHT [--output FILE]
       anydiff --history [OPTIONS] PATH
       anydiff --conflicts [PATH]";

const AFTER_HELP: &str = "\
Without --print, --json or --history, anydiff opens the comparison in a new tab of the anydiff
window that had the focus last, or in a new window if there is none, and returns at once.
Without files the tab shows a screen that chooses them.

With one PATH, anydiff compares HEAD with the working tree: `anydiff .` shows the uncommitted
changes. PATH@REV compares a revision with the working tree. A...B, or PATH@A...B, shows the
changes of B since its merge base with A.

With three files, anydiff merges the changes from BASE to LEFT and from BASE to RIGHT.
The window saves the result to --output, or to BASE if it is a file on disk. With --wait the
exit code is 0 if the result was saved without unresolved conflicts, and 1 if not.
--print prints the result with conflict markers, and exits with 1 if there are conflicts.

--include and --exclude take glob patterns of paths relative to the compared folders, with /
between folders. * and ? stay inside a folder, ** crosses folders, and letter case does not
count. A pattern without / matches a file or folder name at any depth. A pattern that matches
a folder takes the files in it. The patterns apply to both sides, before files are paired,
so a left-out file is never paired as moved. --map and --pair take LEFT=RIGHT, two paths
relative to the left and the right folder. A file named by --pair takes part even if a pattern
leaves it out.

A LOCATOR is PATH for a file or folder on disk, or PATH@REV for the same path at a Git revision.
REV is a branch, tag, commit hash, HEAD~2 or main@{1}. The word index is the staged version.
PATH can be in any repository. It does not need to exist on disk when REV is given.

Exit codes with --print and --json: 0 if equal, 1 if different, 2 on error.";

#[derive(Parser)]
#[command(name = "anydiff", version, about, override_usage = USAGE, after_help = AFTER_HELP)]
struct Cli {
    /// Left file or folder, or the only path to compare or to show the history of
    #[arg(value_name = "LEFT")]
    left: Option<String>,
    /// Right file or folder, or the base of a merge when a third file follows
    #[arg(value_name = "RIGHT")]
    second: Option<String>,
    /// Right file of a merge
    #[arg(value_name = "MERGE_RIGHT")]
    third: Option<String>,

    /// Print the result instead of opening a window: a unified diff for files, a list for folders
    #[arg(short, long)]
    print: bool,
    /// Print the result as JSON instead of opening a window
    #[arg(long)]
    json: bool,
    /// Open a new window and wait until it is closed
    #[arg(long, conflicts_with_all = ["print", "json", "history"])]
    wait: bool,
    /// Open a new window instead of a tab in the window that had the focus last
    #[arg(long, conflicts_with_all = ["print", "json", "history"])]
    new_window: bool,
    /// Run the window in this process. open_window starts the window process with it.
    #[arg(long, hide = true)]
    window_process: bool,
    /// The file or folder of the menu of Explorer. The window waits for the other side.
    #[cfg(windows)]
    #[arg(long, hide = true, value_name = "PATH", conflicts_with = "left")]
    from_explorer: Option<std::path::PathBuf>,
    /// Add or remove "Compare with anydiff" in the Explorer context menu
    #[cfg(windows)]
    #[arg(long, value_enum, value_name = "ACTION", exclusive = true)]
    explorer_menu: Option<MenuAction>,
    /// Set anydiff as the git difftool and mergetool in the global Git configuration
    #[arg(long, exclusive = true)]
    setup_git: bool,
    /// Print the commits that changed LEFT, newest first, following renames
    #[arg(long)]
    history: bool,
    /// List the files with merge conflicts of the repository of LEFT, or of the current folder
    #[arg(long, conflicts_with_all = ["history", "second", "output", "wait"])]
    conflicts: bool,

    /// Ignore leading and trailing whitespace
    #[arg(
        long,
        conflicts_with = "ignore_whitespace",
        help_heading = "Comparison"
    )]
    trim_whitespace: bool,
    /// Ignore all whitespace
    #[arg(short = 'w', long, help_heading = "Comparison")]
    ignore_whitespace: bool,
    /// Treat CRLF, CR and LF as different
    #[arg(long, help_heading = "Comparison")]
    strict_eol: bool,
    /// Ignore case
    #[arg(short = 'i', long, help_heading = "Comparison")]
    ignore_case: bool,
    /// Ignore changes where all lines match the regular expression RE
    #[arg(short = 'I', long, value_name = "RE", value_parser = line_pattern, help_heading = "Comparison")]
    ignore_matching_lines: Option<LinePattern>,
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
    /// Compare only the files that match GLOB. Can be given more than once
    #[arg(long, value_name = "GLOB", help_heading = "Folders")]
    include: Vec<String>,
    /// Exclude the files that match GLOB. Can be given more than once
    #[arg(long, value_name = "GLOB", help_heading = "Folders")]
    exclude: Vec<String>,
    /// Pair the files under the left folder LEFT by path with those under the right folder RIGHT.
    /// Can be given more than once
    #[arg(long, value_name = "LEFT=RIGHT", value_parser = two_paths, help_heading = "Folders")]
    map: Vec<(String, String)>,
    /// Pair the left file LEFT with the right file RIGHT, whatever their names and content.
    /// Can be given more than once
    #[arg(long, value_name = "LEFT=RIGHT", value_parser = two_paths, help_heading = "Folders")]
    pair: Vec<(String, String)>,

    /// Stop after this many commits
    #[arg(short = 'n', long, help_heading = "History")]
    max_count: Option<usize>,
    /// Stop at a rename
    #[arg(long, help_heading = "History")]
    no_follow: bool,

    /// File to save the merge result to. The default is BASE, if it is a file on disk
    #[arg(short, long, value_name = "FILE", help_heading = "Merge")]
    output: Option<std::path::PathBuf>,

    #[arg(long, value_enum, default_value_t = ColorWhen::Auto)]
    color: ColorWhen,
}

#[cfg(windows)]
#[derive(Clone, Copy, ValueEnum)]
enum MenuAction {
    Add,
    Remove,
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
    /// The comparison options of the command line, or none if no option was given,
    /// so that the window uses the options it saved.
    fn window_options(&self) -> Option<DiffOptions> {
        (self.trim_whitespace
            || self.ignore_whitespace
            || self.strict_eol
            || self.ignore_case
            || self.ignore_matching_lines.is_some())
        .then(|| self.diff_options())
    }

    /// The options of a folder comparison.
    fn compare_options(&self) -> CompareOptions {
        CompareOptions {
            detect_moves: !self.no_moves,
            threshold: self.threshold,
            rules: PathRules {
                include: self.include.clone(),
                exclude: self.exclude.clone(),
                maps: self.map.clone(),
                pairs: self.pair.clone(),
            },
            ..CompareOptions::default()
        }
    }

    /// The options of a folder comparison of the command line, or none if they are the
    /// defaults.
    fn window_compare_options(&self) -> Option<CompareOptions> {
        let options = self.compare_options();
        (options != CompareOptions::default()).then_some(options)
    }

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
            ignore_case: self.ignore_case,
            ignore_lines: self.ignore_matching_lines,
        }
    }
}

/// Reads `LEFT=RIGHT` of `--map` and `--pair`.
fn two_paths(text: &str) -> Result<(String, String), String> {
    match text.split_once('=') {
        Some((left, right)) if !left.is_empty() && !right.is_empty() => {
            Ok((left.to_string(), right.to_string()))
        }
        _ => Err("give two paths as LEFT=RIGHT".to_string()),
    }
}

/// Reads the regular expression of `--ignore-matching-lines`.
fn line_pattern(text: &str) -> Result<LinePattern, String> {
    LinePattern::new(text).map_err(|e| e.to_string())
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
    #[cfg(windows)]
    {
        use anydiff_app::explorer;
        if let Some(action) = cli.explorer_menu {
            match action {
                MenuAction::Add => explorer::add(),
                MenuAction::Remove => explorer::remove(),
            }
            .map_err(anyhow::Error::msg)?;
            return Ok(ExitCode::SUCCESS);
        }
        if let Some(path) = &cli.from_explorer {
            let open = Open {
                sides: vec![Locator::disk(path)],
                started: Some(std::time::SystemTime::now()),
                ..Open::default()
            };
            show(&cli, open)?;
            return Ok(ExitCode::SUCCESS);
        }
    }
    if cli.setup_git {
        setup_git::run()?;
        return Ok(ExitCode::SUCCESS);
    }
    if cli.conflicts {
        return conflicts(&cli);
    }
    cli.compare_options().rules.check()?;
    let Some(left) = cli.left.as_deref() else {
        if cli.history {
            bail!("--history takes one file or folder");
        }
        if cli.print || cli.json || cli.output.is_some() {
            bail!("give two files or folders to compare");
        }
        show(
            &cli,
            Open {
                options: cli.window_options(),
                compare: cli.window_compare_options(),
                ..Open::default()
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    };
    if cli.history {
        if cli.second.is_some() {
            bail!("--history takes one file or folder");
        }
        history(&cli, left)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let (Some(base), Some(right)) = (cli.second.as_deref(), cli.third.as_deref()) {
        return merge(&cli, left, base, right);
    }
    if cli.output.is_some() {
        bail!("--output is for a merge of three files");
    }
    let [left, right] = match cli.second.as_deref() {
        Some(right) => {
            let (left, right) = (Locator::parse(left), Locator::parse(right));
            Source::open_pair(&left, &right, false)?
        }
        None => Source::open_one(left).map_err(|error| match error {
            anydiff_core::Error::NoRepository(path) => anyhow::anyhow!(
                "give two files or folders to compare: {} is not inside a Git repository",
                path.display()
            ),
            error => error.into(),
        })?,
    };
    let is_dir = |s: &Source| s.kind() == NodeKind::Dir;
    if is_dir(&left) != is_dir(&right) {
        bail!(
            "{} and {} are a folder and a file",
            left.locator(),
            right.locator()
        );
    }
    if !is_dir(&left) && !cli.compare_options().rules.is_empty() {
        bail!("--include, --exclude, --map and --pair are for folders");
    }

    if !cli.print && !cli.json {
        show(
            &cli,
            Open {
                sides: vec![left.locator().clone(), right.locator().clone()],
                options: cli.window_options(),
                compare: cli.window_compare_options(),
                missing_ok: cli.second.is_none(),
                ..Open::default()
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    let differ = if is_dir(&left) {
        compare(&cli, &left, &right)?
    } else {
        diff(&cli, &left, &right)?
    };
    Ok(ExitCode::from(u8::from(differ)))
}

/// Merges the changes from `base` to the left file and to `right`.
fn merge(cli: &Cli, left: &str, base: &str, right: &str) -> Result<ExitCode> {
    if cli.json {
        bail!("--json is not available for a merge");
    }
    let sources = [open(left)?, open(base)?, open(right)?];
    if let Some(folder) = sources.iter().find(|s| s.kind() == NodeKind::Dir) {
        bail!(
            "{} is a folder: a merge needs three files",
            folder.locator()
        );
    }
    let options = cli.diff_options();
    if cli.print {
        let mut texts = Vec::with_capacity(3);
        for source in &sources {
            match source.read_content()? {
                Content::Text { text, .. } => texts.push(text),
                Content::Binary(_) => bail!("{} is not a text file", source.locator()),
            }
        }
        let merge = anydiff_core::merge::merge(&texts[0], &texts[1], &texts[2], &options);
        let labels = [
            sources[0].locator().to_string(),
            sources[2].locator().to_string(),
        ];
        let text =
            merge.text_with_markers(&texts[0], &texts[1], &texts[2], [&labels[0], &labels[1]]);
        io::stdout().lock().write_all(text.as_bytes())?;
        let conflicts = merge.conflicts();
        if conflicts > 0 {
            eprintln!(
                "{conflicts} {}",
                if conflicts == 1 {
                    "conflict"
                } else {
                    "conflicts"
                }
            );
        }
        return Ok(ExitCode::from(u8::from(conflicts > 0)));
    }
    let output = match &cli.output {
        Some(path) => std::path::absolute(path)?,
        None => match sources[1].disk_path().filter(|_| sources[1].is_writable()) {
            Some(path) => path.to_path_buf(),
            None => bail!(
                "{} is not a file on disk that can be written: give the result file with --output",
                sources[1].locator()
            ),
        },
    };
    let [left, base, right] = sources.map(|s| s.locator().clone());
    if !cli.wait {
        show(
            cli,
            Open {
                sides: vec![left, base, right],
                output: Some(output),
                options: cli.window_options(),
                ..Open::default()
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let succeeded = anydiff_app::run_merge([left, base, right], output, cli.window_options())
        .map_err(anyhow::Error::msg)?;
    Ok(ExitCode::from(u8::from(!succeeded)))
}

fn open(text: &str) -> Result<Source> {
    Ok(Source::open(&Locator::parse(text))?)
}

/// Prints the history of a locator.
fn history(cli: &Cli, path: &str) -> Result<()> {
    let locator = Locator::parse(path);
    let label = locator.to_string();
    // The history of a path on disk is that at HEAD. A link is a file of another repository on
    // disk, or of none if what it points to does not exist.
    let source = match &locator.rev {
        None if locator.path.symlink_metadata().is_ok() => {
            Source::open(&Locator::at_rev(&locator.path, "HEAD"))?
        }
        _ => Source::open(&locator)?,
    };
    let options = HistoryOptions {
        max_entries: cli.max_count,
        follow: !cli.no_follow,
        ..HistoryOptions::default()
    };
    let entries = anydiff_core::history::history(&source, &options)?;
    if cli.json {
        print_history::print_json(&entries, &label, source.repository_root().as_deref())?;
    } else {
        let (mut out, paint) = color::output(cli.color.choice());
        print_history::print_text(&mut out, paint, &entries)?;
    }
    Ok(())
}

/// Prints the comparison of two folders. Returns true if they differ.
fn compare(cli: &Cli, left: &Source, right: &Source) -> Result<bool> {
    let options = cli.compare_options();
    let comparison = anydiff_core::compare::compare(left, right, &options)?;
    let labels = (left.locator().to_string(), right.locator().to_string());
    if cli.json {
        print_compare::print_json(&comparison, &labels.0, &labels.1, cli.all, &options.rules)?;
    } else {
        let (mut out, paint) = color::output(cli.color.choice());
        print_compare::print_text(&mut out, paint, &comparison, cli.all)?;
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
                lossless: left_lossless,
            },
            Content::Text {
                text: rt,
                format: rf,
                lossless: right_lossless,
            },
        ) => {
            // Bytes that do not decode become the same character, and hide a difference.
            if !(left_lossless && right_lossless) {
                if anydiff_core::diff::diff(&lt, &rt, &options).is_empty() {
                    // A character for each byte
                    let bytes = |source: &Source| -> Result<String> {
                        Ok(source.read()?.into_iter().map(char::from).collect())
                    };
                    let (l, r) = (bytes(left)?, bytes(right)?);
                    if !anydiff_core::diff::diff(&l, &r, &options).is_empty() {
                        return undecoded_bytes_differ(cli, &left_label, &right_label);
                    }
                }
                for (label, lossless) in
                    [(&left_label, left_lossless), (&right_label, right_lossless)]
                {
                    if !lossless {
                        eprintln!(
                            "note: {label} has bytes that are not valid text. They are U+FFFD in the diff."
                        );
                    }
                }
            }
            (lt, lf, rt, rf)
        }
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
    let line_endings_ignored = result.line_endings_ignored();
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
    if !options.ignore_line_endings && left_format.line_ending != right_format.line_ending {
        eprintln!(
            "note: line endings differ ({} and {})",
            eol_name(left_format.line_ending),
            eol_name(right_format.line_ending)
        );
    }
    let (mut out, paint) = color::output(cli.color.choice());
    print_diff::print(
        &mut out,
        paint,
        [&left_text, &right_text],
        &result,
        cli.context,
        [&left_label, &right_label],
    )?;
    Ok(!result.is_empty())
}

/// Reports two files with the same text and other bytes, which their encoding does not explain.
fn undecoded_bytes_differ(cli: &Cli, left: &str, right: &str) -> Result<bool> {
    if cli.json {
        print_json(&json!({
            "left": left,
            "right": right,
            "binary": false,
            "equal": false,
            "undecoded_bytes_differ": true,
            "diff": "",
        }))?;
    } else {
        println!("Files {left} and {right} differ in bytes that are not valid text");
    }
    Ok(true)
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

/// Opens the list of the files with conflicts, or prints it. The exit code is 1 if there are any.
fn conflicts(cli: &Cli) -> Result<ExitCode> {
    let path = std::path::absolute(cli.left.as_deref().unwrap_or("."))?;
    let (repo, _) = anydiff_core::Repository::discover(&path)?;
    if !cli.print && !cli.json {
        let open = Open {
            conflicts: Some(path),
            ..Open::default()
        };
        show(cli, open)?;
        return Ok(ExitCode::SUCCESS);
    }
    let conflicts = repo.conflicts()?;
    if cli.json {
        let list: Vec<_> = conflicts
            .iter()
            .map(|conflict| json!({ "path": conflict.path, "state": conflict.state() }))
            .collect();
        print_json(&json!({ "root": repo.root(), "conflicts": list }))?;
    } else {
        let mut out = io::stdout().lock();
        for conflict in &conflicts {
            writeln!(out, "{:<16} {}", conflict.state(), conflict.path)?;
        }
    }
    Ok(ExitCode::from(u8::from(!conflicts.is_empty())))
}

/// Opens a comparison in a new tab of the anydiff window that had the focus last.
/// With `--wait` or `--new-window`, or without such a window, it opens a new window.
/// Only a window opened without `--wait` takes the comparisons of later commands.
fn show(cli: &Cli, open: Open) -> Result<()> {
    if cli.wait {
        return anydiff_app::run(open, false, None).map_err(anyhow::Error::msg);
    }
    if cli.window_process {
        return run_window(cli, open);
    }
    if !cli.new_window && anydiff_app::instance::send(&open) {
        return Ok(());
    }
    // There is no terminal to return to, so the window opens in this process
    if started_from_desktop() {
        return run_window(cli, open);
    }
    open_window()
}

/// Runs the window in this process. A window that another process just opened takes the
/// comparison instead, except with `--new-window`.
fn run_window(cli: &Cli, open: Open) -> Result<()> {
    let starting = if cli.new_window {
        None
    } else {
        anydiff_app::instance::starting()
    };
    if starting.is_some() && anydiff_app::instance::send(&open) {
        return Ok(());
    }
    anydiff_app::run(open, true, starting).map_err(anyhow::Error::msg)
}

/// Starts this command again as the window process, which outlives this one and its terminal.
fn open_window() -> Result<()> {
    use std::process::{Command, Stdio};
    let program = std::env::current_exe()?;
    // macOS finds the bundle of a program by its path, and a link to it is outside the bundle.
    #[cfg(target_os = "macos")]
    let program = program.canonicalize()?;
    let mut command = Command::new(program);
    command
        // After `--` it would be a path.
        .arg("--window-process")
        .args(std::env::args_os().skip(1))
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

/// True if Windows started this process without a console and without standard output,
/// as it does from Explorer or a shortcut with the manifest of anydiff.
#[cfg(windows)]
fn started_from_desktop() -> bool {
    use std::ffi::c_void;
    unsafe extern "system" {
        fn GetConsoleProcessList(process_ids: *mut u32, count: u32) -> u32;
        fn GetStdHandle(std_handle: u32) -> *mut c_void;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const INVALID_HANDLE_VALUE: isize = -1;
    let mut process_ids = [0u32; 1];
    // SAFETY: the buffer has room for the count that is passed. GetStdHandle has no preconditions.
    let (processes, output) = unsafe {
        (
            GetConsoleProcessList(process_ids.as_mut_ptr(), 1),
            GetStdHandle(STD_OUTPUT_HANDLE),
        )
    };
    // GetConsoleProcessList returns 0 when the process has no console
    processes == 0 && (output.is_null() || output as isize == INVALID_HANDLE_VALUE)
}

/// True if macOS started this process from the Finder or the Dock. Its parent is launchd then.
#[cfg(target_os = "macos")]
fn started_from_desktop() -> bool {
    std::os::unix::process::parent_id() == 1
}

#[cfg(not(any(windows, target_os = "macos")))]
fn started_from_desktop() -> bool {
    false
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
