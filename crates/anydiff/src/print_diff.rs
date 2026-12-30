use std::collections::HashMap;
use std::io::{self, Write};
use std::ops::Range;

use anydiff_core::TextDiff;
use anydiff_core::diff::{Span, split_line_break, split_lines};
use anydiff_core::unified::{UnifiedLine, group_lines, header, line_end, printed_groups};

use crate::color::Paint;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";
const REVERSE: &str = "\x1b[7m";
const NO_REVERSE: &str = "\x1b[27m";

/// Writes a unified diff. With colors, changed words are in reverse video.
pub fn print(
    out: &mut impl Write,
    paint: Paint,
    texts: [&str; 2],
    diff: &TextDiff,
    context: u32,
    labels: [&str; 2],
) -> io::Result<()> {
    if diff.is_empty() {
        return Ok(());
    }
    let [left_lines, right_lines] = texts.map(split_lines);
    let (groups, hunks) = printed_groups(
        diff,
        left_lines.len() as u32,
        right_lines.len() as u32,
        context,
    );
    let left_spans = spans_by_line(hunks.iter().flat_map(|h| &h.left_spans));
    let right_spans = spans_by_line(hunks.iter().flat_map(|h| &h.right_spans));

    let [bold, cyan, reset] = [BOLD, CYAN, RESET].map(|code| paint.code(code));
    writeln!(out, "{bold}--- {}{reset}", labels[0])?;
    writeln!(out, "{bold}+++ {}{reset}", labels[1])?;
    for group in groups {
        for line in group_lines(&group, &hunks) {
            let (prefix, color, text, spans) = match line {
                UnifiedLine::Header(l, r) => {
                    writeln!(out, "{cyan}{}{reset}", header(&l, &r))?;
                    continue;
                }
                UnifiedLine::Context { left } => (' ', "", left_lines[left as usize], None),
                UnifiedLine::Removed { left } => {
                    ('-', RED, left_lines[left as usize], left_spans.get(&left))
                }
                UnifiedLine::Added { right } => (
                    '+',
                    GREEN,
                    right_lines[right as usize],
                    right_spans.get(&right),
                ),
            };
            let (body, line_break) = split_line_break(text);
            let spans = spans.map_or(&[][..], Vec::as_slice);
            write_line(out, paint, prefix, color, body, spans)?;
            out.write_all(line_end(line_break, prefix == '+', diff).as_bytes())?;
            if line_break.is_empty() {
                writeln!(out, "\\ No newline at end of file")?;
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

/// Writes a line without its line break.
fn write_line(
    out: &mut impl Write,
    paint: Paint,
    prefix: char,
    color: &'static str,
    body: &str,
    spans: &[Range<u32>],
) -> io::Result<()> {
    let [color, reverse, no_reverse] = [color, REVERSE, NO_REVERSE].map(|code| paint.code(code));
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
            "{}{reverse}{}{no_reverse}",
            &body[pos..start],
            &body[start..end]
        )?;
        pos = end;
    }
    let reset = if color.is_empty() { "" } else { RESET };
    write!(out, "{}{reset}", &body[pos..])
}
