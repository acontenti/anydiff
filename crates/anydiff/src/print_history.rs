use std::io::{self, Write};

use anydiff_core::{CommitInfo, HistoryEntry};
use serde_json::{Value, json};

use crate::print_compare::{pair_json, pair_line};

const RESET: &str = "\x1b[0m";
const YELLOW: &str = "\x1b[33m";
const DIM: &str = "\x1b[2m";

/// One line per commit with short hash, date, author and summary, then one indented line per change.
/// The staged changes have the line `index  staged changes`.
pub fn print_text(out: &mut impl Write, entries: &[HistoryEntry]) -> io::Result<()> {
    for entry in entries {
        match &entry.commit {
            Some(commit) => {
                let hash = commit.id.to_string();
                writeln!(
                    out,
                    "{YELLOW}{}{RESET}  {}  {DIM}{}{RESET}  {}",
                    &hash[..10.min(hash.len())],
                    &date_time(commit)[..10],
                    commit.author_name,
                    commit.summary
                )?;
            }
            None => writeln!(out, "{YELLOW}index{RESET}       {DIM}staged changes{RESET}")?,
        }
        for change in &entry.changes {
            writeln!(out, "    {}", pair_line(change))?;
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
                "date": date_time(commit),
                "summary": commit.summary,
                "path": entry.path,
                "changes": entry.changes.iter().map(pair_json).collect::<Vec<_>>(),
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

/// The author time in the author's time zone, as `2026-01-31T14:05:09+01:00`.
fn date_time(commit: &CommitInfo) -> String {
    let local = commit.time + i64::from(commit.offset);
    let (days, secs) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    let sign = if commit.offset < 0 { '-' } else { '+' };
    let offset = commit.offset.unsigned_abs();
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60,
        offset / 3600,
        offset % 3600 / 60
    )
}

/// Converts days since 1970-01-01 to a Gregorian date, with the algorithm of Howard Hinnant.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(time: i64, offset: i32) -> CommitInfo {
        CommitInfo {
            id: anydiff_core::ObjectId::from_hex(&[b'0'; 40]).unwrap(),
            parents: Vec::new(),
            author_name: String::new(),
            author_email: String::new(),
            time,
            offset,
            summary: String::new(),
        }
    }

    #[test]
    fn formats_dates() {
        assert_eq!(date_time(&commit(0, 0)), "1970-01-01T00:00:00+00:00");
        assert_eq!(
            date_time(&commit(1_767_225_600, 0)),
            "2026-01-01T00:00:00+00:00"
        );
        assert_eq!(
            date_time(&commit(1_709_164_800, 3600)),
            "2024-02-29T01:00:00+01:00"
        );
        assert_eq!(date_time(&commit(0, -16_200)), "1969-12-31T19:30:00-04:30");
    }
}
