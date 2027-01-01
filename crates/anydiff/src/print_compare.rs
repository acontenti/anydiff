use std::io::{self, Write};

use anydiff_core::{Comparison, Pair, PairedBy, PathRules, Status};
use serde_json::{Value, json};

use crate::color::Paint;

const RESET: &str = "\x1b[0m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";

const STATUSES: [(Status, &str); 6] = [
    (Status::Modified, "modified"),
    (Status::Moved, "moved"),
    (Status::MovedModified, "moved_modified"),
    (Status::OnlyLeft, "only_left"),
    (Status::OnlyRight, "only_right"),
    (Status::Equal, "equal"),
];

fn status_name(status: Status) -> &'static str {
    STATUSES.iter().find(|(s, _)| *s == status).unwrap().1
}

fn path(entry: &Option<anydiff_core::Entry>) -> Option<&str> {
    entry.as_ref().map(|e| e.path.as_str())
}

/// One line per pair: a status letter, then the path, or `left -> right` for a moved file.
/// With `all`, equal folders are listed as `=     path/ (N files)`.
pub fn print_text(
    out: &mut impl Write,
    paint: Paint,
    comparison: &Comparison,
    all: bool,
) -> io::Result<()> {
    let mut lines: Vec<(&str, String)> = Vec::new();
    if all {
        for folder in &comparison.equal_folders {
            let shown = if folder.path.is_empty() {
                "."
            } else {
                &folder.path
            };
            lines.push((
                &folder.path,
                format!("=     {shown}/ ({} files)", folder.files),
            ));
        }
    }
    for pair in shown(comparison, all) {
        lines.push((pair.path(), pair_line(pair, paint)));
    }
    lines.sort_by(|a, b| a.0.cmp(b.0));
    for (_, line) in lines {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// A status letter and the path, or `left -> right` for a moved file.
pub fn pair_line(pair: &Pair, paint: Paint) -> String {
    let (code, color) = match pair.status {
        Status::Equal => ("=".to_string(), ""),
        Status::Modified => ("M".to_string(), YELLOW),
        Status::Moved => ("R100".to_string(), CYAN),
        Status::MovedModified => (format!("R{:03}", pair.similarity.unwrap_or(0)), CYAN),
        Status::OnlyLeft => ("D".to_string(), RED),
        Status::OnlyRight => ("A".to_string(), GREEN),
    };
    let color = paint.code(color);
    let reset = if color.is_empty() { "" } else { RESET };
    match (path(&pair.left), path(&pair.right)) {
        (Some(l), Some(r)) if l != r => format!("{color}{code:<6}{l} -> {r}{reset}"),
        _ => format!("{color}{code:<6}{}{reset}", pair.path()),
    }
}

pub fn pair_json(pair: &Pair) -> Value {
    let paired_by = pair.paired_by.map(|by| match by {
        PairedBy::Path => "path",
        PairedBy::Map => "map",
        PairedBy::Rule => "pair",
        PairedBy::Content => "content",
        PairedBy::Similarity => "similarity",
    });
    json!({
        "status": status_name(pair.status),
        "left": path(&pair.left),
        "right": path(&pair.right),
        "similarity": pair.similarity,
        "paired_by": paired_by,
    })
}

/// Counts per status on stderr, and a note if similar content was not searched.
pub fn print_summary(comparison: &Comparison) {
    let counts: Vec<String> = STATUSES
        .iter()
        .map(|&(status, name)| (comparison.count(status), name))
        .filter(|&(count, _)| count > 0)
        .map(|(count, name)| format!("{count} {}", name.replace('_', " ")))
        .collect();
    if counts.is_empty() {
        eprintln!("both folders are empty");
    } else {
        eprintln!("{}", counts.join(", "));
    }
    if comparison.similarity_skipped {
        eprintln!(
            "note: too many unpaired files to search for similar content. Moved files with changes are listed as D and A."
        );
    }
    if comparison.missing_content {
        eprintln!(
            "note: this partial clone does not have all the files. Some moved files with changes can be listed as D and A."
        );
    }
    for rule in &comparison.unused_rules {
        eprintln!("note: --{rule}");
    }
}

/// The rules of the comparison, in the JSON output.
fn rules_json(rules: &PathRules) -> Value {
    let two = |list: &[(String, String)]| -> Vec<Value> {
        list.iter()
            .map(|(left, right)| json!({ "left": left, "right": right }))
            .collect()
    };
    json!({
        "include": rules.include,
        "exclude": rules.exclude,
        "map": two(&rules.maps),
        "pair": two(&rules.pairs),
    })
}

pub fn print_json(
    comparison: &Comparison,
    left: &str,
    right: &str,
    all: bool,
    rules: &PathRules,
) -> io::Result<()> {
    let summary: serde_json::Map<String, Value> = STATUSES
        .iter()
        .map(|&(status, name)| (name.to_string(), json!(comparison.count(status))))
        .collect();
    let pairs: Vec<Value> = shown(comparison, all).map(pair_json).collect();
    let mut value = json!({
        "left": left,
        "right": right,
        "summary": summary,
        "similarity_skipped": comparison.similarity_skipped,
        "missing_content": comparison.missing_content,
        "rules": rules_json(rules),
        "unused_rules": comparison.unused_rules,
        "pairs": pairs,
    });
    if all {
        value["equal_folders"] = comparison
            .equal_folders
            .iter()
            .map(|folder| json!({ "path": folder.path, "files": folder.files }))
            .collect();
    }
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, &value)?;
    writeln!(out)
}

fn shown(comparison: &Comparison, all: bool) -> impl Iterator<Item = &Pair> {
    comparison
        .pairs
        .iter()
        .filter(move |pair| all || pair.status != Status::Equal)
}
