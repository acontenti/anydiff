use std::io::{self, Write};

use anydiff_core::HistoryEntry;
use serde_json::{Value, json};

use crate::color::Paint;
use crate::print_compare::{pair_json, pair_line};

const RESET: &str = "\x1b[0m";
const YELLOW: &str = "\x1b[33m";
const DIM: &str = "\x1b[2m";

/// One line per commit with short hash, date, author and summary, then one indented line per change.
/// The staged changes have the line `index  staged changes`.
pub fn print_text(out: &mut impl Write, paint: Paint, entries: &[HistoryEntry]) -> io::Result<()> {
    let [yellow, dim, reset] = [YELLOW, DIM, RESET].map(|code| paint.code(code));
    for entry in entries {
        match &entry.commit {
            Some(commit) => {
                let hash = commit.id.to_string();
                writeln!(
                    out,
                    "{yellow}{}{reset}  {}  {dim}{}{reset}  {}",
                    &hash[..10.min(hash.len())],
                    &commit.date_time()[..10],
                    commit.author_name,
                    commit.summary
                )?;
            }
            None => writeln!(out, "{yellow}index{reset}       {dim}staged changes{reset}")?,
        }
        for change in &entry.changes {
            writeln!(out, "    {}", pair_line(change, paint))?;
        }
        if let Some(commit) = entry.commit.as_ref().filter(|_| entry.missing_content) {
            eprintln!(
                "note: this partial clone does not have all the files. If the path was renamed in {}, its history before is missing. `git fetch --refetch --no-filter` gets the files.",
                &commit.id.to_string()[..10]
            );
        }
    }
    Ok(())
}

/// `root` is the working tree that all paths are relative to.
pub fn print_json(
    entries: &[HistoryEntry],
    locator: &str,
    root: Option<&std::path::Path>,
) -> io::Result<()> {
    let commits: Vec<Value> = entries
        .iter()
        .map(|entry| match &entry.commit {
            Some(commit) => json!({
                "commit": commit.id.to_string(),
                "parents": commit.parents.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
                "author": commit.author_name,
                "email": commit.author_email,
                "date": commit.date_time(),
                "summary": commit.summary,
                "path": entry.path,
                "changes": entry.changes.iter().map(pair_json).collect::<Vec<_>>(),
                "missing_content": entry.missing_content,
            }),
            // The staged changes: "index" is the revision of their locators, as in `path@index`.
            None => json!({
                "commit": "index",
                "parents": [],
                "author": null,
                "email": null,
                "date": null,
                "summary": null,
                "path": entry.path,
                "changes": entry.changes.iter().map(pair_json).collect::<Vec<_>>(),
            }),
        })
        .collect();
    let value = json!({
        "locator": locator,
        "root": root.map(|r| r.display().to_string()),
        "commits": commits,
    });
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &value)?;
    writeln!(out)
}
