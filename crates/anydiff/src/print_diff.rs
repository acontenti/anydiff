use std::collections::HashMap;
use std::io::{self, Write};
use std::ops::Range;

use anydiff_core::TextDiff;
use anydiff_core::diff::{Span, split_line_break, split_lines};
use anydiff_core::unified::{UnifiedLine, group_lines, groups, header};

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";
const REVERSE: &str = "\x1b[7m";
const NO_REVERSE: &str = "\x1b[27m";

/// Writes a unified diff with ANSI colors. Changed words are in reverse video.
/// The stream removes the colors when the output is not a terminal.
pub fn print(
    out: &mut impl Write,
    left: &str,
    right: &str,
    diff: &TextDiff,
    context: u32,
    left_label: &str,
    right_label: &str,
) -> io::Result<()> {
    if diff.is_empty() {
        return Ok(());
    }
    let left_lines = split_lines(left);
    let right_lines = split_lines(right);
    let left_spans = spans_by_line(diff.hunks.iter().flat_map(|h| &h.left_spans));
    let right_spans = spans_by_line(diff.hunks.iter().flat_map(|h| &h.right_spans));

    writeln!(out, "{BOLD}--- {left_label}{RESET}")?;
    writeln!(out, "{BOLD}+++ {right_label}{RESET}")?;
    for group in groups(
        &diff.hunks,
        left_lines.len() as u32,
        right_lines.len() as u32,
        context,
    ) {
        for line in group_lines(&group, &diff.hunks) {
            match line {
                UnifiedLine::Header(l, r) => writeln!(out, "{CYAN}{}{RESET}", header(&l, &r))?,
                UnifiedLine::Context { left } => {
                    write_line(out, ' ', "", left_lines[left as usize], &[])?
                }
                UnifiedLine::Removed { left } => write_line(
                    out,
                    '-',
                    RED,
                    left_lines[left as usize],
                    left_spans.get(&left).map_or(&[], Vec::as_slice),
                )?,
                UnifiedLine::Added { right } => write_line(
                    out,
                    '+',
                    GREEN,
                    right_lines[right as usize],
                    right_spans.get(&right).map_or(&[], Vec::as_slice),
                )?,
            }
        }
    }
    Ok(())
}

fn spans_by_line<'a>(spans: impl Iterator<Item = &'a Span>) -> HashMap<u32, Vec<Range<u32>>> {
    let mut map: HashMap<u32, Vec<Range<u32>>> = HashMap::new();
    for span in spans {
        map.entry(span.line).or_default().push(span.bytes.clone());
    }
    map
}

fn write_line(
    out: &mut impl Write,
    prefix: char,
    color: &str,
    line: &str,
    spans: &[Range<u32>],
) -> io::Result<()> {
    let (body, line_break) = split_line_break(line);
    write!(out, "{color}{prefix}")?;
    let mut pos = 0;
    for span in spans {
        let start = (span.start as usize).min(body.len());
        let end = (span.end as usize).min(body.len());
        if start >= end {
            continue;
        }
        write!(
            out,
            "{}{REVERSE}{}{NO_REVERSE}",
            &body[pos..start],
            &body[start..end]
        )?;
        pos = end;
    }
    let reset = if color.is_empty() { "" } else { RESET };
    writeln!(out, "{}{reset}", &body[pos..])?;
    if line_break.is_empty() {
        writeln!(out, "\\ No newline at end of file")?;
    }
    Ok(())
}
