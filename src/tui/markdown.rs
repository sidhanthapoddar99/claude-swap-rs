//! A small Markdown view: enough to read an instruction file in colour.
//!
//! Headings, bold, italics, inline code, fenced code blocks, lists, quotes,
//! rules and tables. Anything else is shown as plain text, so nothing is ever
//! hidden. It reads; it never edits.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::tui::theme::Theme;
use crate::tui::widgets::{width, wrap_spans};

/// Render `text` as styled lines. Tables are laid out to their widest cell;
/// everything else is left for the caller to wrap.
pub fn render(text: &str, t: &Theme) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut fence: Option<String> = None;
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        // ---- fenced code
        if let Some(marker) = &fence {
            if trimmed.starts_with(marker.as_str()) {
                fence = None;
            } else {
                out.push(Line::from(Span::styled(format!("  {line}"), t.s(t.info()))));
            }
            i += 1;
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(trimmed[..3].to_string());
            let lang = trimmed[3..].trim();
            out.push(Line::from(Span::styled(
                if lang.is_empty() {
                    "  ┄┄┄".to_string()
                } else {
                    format!("  ┄┄┄ {lang}")
                },
                t.s_faint(),
            )));
            i += 1;
            continue;
        }
        // ---- tables: a run of lines that start with `|`
        if trimmed.starts_with('|') {
            let start = i;
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                i += 1;
            }
            out.extend(table(&lines[start..i], t));
            continue;
        }
        out.push(block_line(line, t));
        i += 1;
    }
    out
}

/// Wrap rendered lines to `w` cells. A list item or a quote wraps under its
/// own text, not under its bullet, so the reader can count rows exactly.
pub fn wrap(lines: Vec<Line<'static>>, w: usize) -> Vec<Line<'static>> {
    let w = w.max(12);
    let mut out = Vec::new();
    for line in lines {
        if line.width() <= w {
            out.push(line);
            continue;
        }
        let mut spans = line.spans;
        let prefix = if spans.first().is_some_and(|s| is_prefix(&s.content)) {
            Some(spans.remove(0))
        } else {
            None
        };
        let hang = prefix
            .as_ref()
            .map(|p| width(&p.content))
            .unwrap_or(0)
            .min(w / 2);
        for (i, row) in wrap_spans(spans, w - hang).into_iter().enumerate() {
            let lead = match (&prefix, i) {
                (Some(p), 0) => p.clone(),
                _ => Span::raw(" ".repeat(hang)),
            };
            out.push(Line::from(
                std::iter::once(lead).chain(row).collect::<Vec<_>>(),
            ));
        }
    }
    out
}

/// The indent, bullet or quote bar in front of a line's text.
fn is_prefix(text: &str) -> bool {
    let mark = text.trim();
    mark.is_empty()
        || mark == "•"
        || mark == "▌"
        || mark
            .strip_suffix('.')
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn block_line(line: &str, t: &Theme) -> Line<'static> {
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    // Headings.
    let level = trimmed.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&level) && trimmed[level..].starts_with(' ') {
        let title = trimmed[level..].trim();
        let style = match level {
            1 => t
                .s(t.accent())
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            2 => t.s(t.accent()).add_modifier(Modifier::BOLD),
            _ => t.s_text().add_modifier(Modifier::BOLD),
        };
        return Line::from(inline(title, style, t));
    }
    // A rule.
    if trimmed.len() >= 3
        && (trimmed.chars().all(|c| c == '-')
            || trimmed.chars().all(|c| c == '*')
            || trimmed.chars().all(|c| c == '_'))
    {
        return Line::from(Span::styled("─".repeat(40), t.s_faint()));
    }
    // A quote.
    if let Some(rest) = trimmed.strip_prefix('>') {
        let mut spans = vec![Span::styled(format!("{indent}▌ "), t.s_faint())];
        spans.extend(inline(rest.trim_start(), t.s_dim(), t));
        return Line::from(spans);
    }
    // A list item: `- `, `* `, `+ ` or `1. `.
    let bullet = ["- ", "* ", "+ "]
        .into_iter()
        .find(|b| trimmed.starts_with(b))
        .map(|b| ("•".to_string(), &trimmed[b.len()..]))
        .or_else(|| {
            let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
            (digits > 0 && trimmed[digits..].starts_with(". "))
                .then(|| (trimmed[..digits + 1].to_string(), &trimmed[digits + 2..]))
        });
    if let Some((mark, rest)) = bullet {
        let mut spans = vec![Span::styled(format!("{indent}{mark} "), t.s(t.accent()))];
        spans.extend(inline(rest, t.s_text(), t));
        return Line::from(spans);
    }
    let mut spans = vec![Span::raw(indent.to_string())];
    spans.extend(inline(trimmed, t.s_text(), t));
    Line::from(spans)
}

/// Bold, italics, inline code and links inside one line.
fn inline(text: &str, base: Style, t: &Theme) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let flush = |plain: &mut String, out: &mut Vec<Span<'static>>| {
        if !plain.is_empty() {
            out.push(Span::styled(std::mem::take(plain), base));
        }
    };
    let find = |from: usize, pat: &[char]| -> Option<usize> {
        (from..chars.len().saturating_sub(pat.len() - 1)).find(|&j| chars[j..].starts_with(pat))
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            if let Some(end) = find(i + 1, &['`']) {
                flush(&mut plain, &mut out);
                let code: String = chars[i + 1..end].iter().collect();
                out.push(Span::styled(code, t.s(t.info())));
                i = end + 1;
                continue;
            }
        }
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            if let Some(end) = find(i + 2, &['*', '*']) {
                flush(&mut plain, &mut out);
                let inner: String = chars[i + 2..end].iter().collect();
                out.extend(inline(&inner, base.add_modifier(Modifier::BOLD), t));
                i = end + 2;
                continue;
            }
        }
        if c == '*' && chars.get(i + 1).is_some_and(|n| !n.is_whitespace()) {
            if let Some(end) = find(i + 1, &['*']) {
                flush(&mut plain, &mut out);
                let inner: String = chars[i + 1..end].iter().collect();
                out.extend(inline(&inner, base.add_modifier(Modifier::ITALIC), t));
                i = end + 1;
                continue;
            }
        }
        if c == '[' {
            // [text](url): show the text, underlined.
            if let Some(close) = find(i + 1, &[']']) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = find(close + 2, &[')']) {
                        flush(&mut plain, &mut out);
                        let label: String = chars[i + 1..close].iter().collect();
                        out.push(Span::styled(
                            label,
                            t.s(t.accent()).add_modifier(Modifier::UNDERLINED),
                        ));
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        plain.push(c);
        i += 1;
    }
    flush(&mut plain, &mut out);
    out
}

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    line.split('|').map(|c| c.trim().to_string()).collect()
}

fn is_rule_row(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells
            .iter()
            .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
}

/// Width of a cell as it is shown: without the Markdown marks.
fn shown_width(cell: &str, t: &Theme) -> usize {
    inline(cell, Style::default(), t)
        .iter()
        .map(|s| width(&s.content))
        .sum()
}

fn table(rows: &[&str], t: &Theme) -> Vec<Line<'static>> {
    let rows: Vec<Vec<String>> = rows.iter().map(|r| cells(r)).collect();
    let n = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0; n];
    for row in rows.iter().filter(|r| !is_rule_row(r)) {
        for (k, cell) in row.iter().enumerate() {
            widths[k] = widths[k].max(shown_width(cell, t));
        }
    }
    let header = rows.len() > 1 && is_rule_row(&rows[1]);
    let mut out = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        if is_rule_row(row) {
            let line: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
            out.push(Line::from(Span::styled(
                format!("  {}", line.join("─┼─")),
                t.s_faint(),
            )));
            continue;
        }
        let base = if header && r == 0 {
            t.s_text().add_modifier(Modifier::BOLD)
        } else {
            t.s_text()
        };
        let mut spans = vec![Span::raw("  ")];
        for (k, w) in widths.iter().enumerate() {
            if k > 0 {
                spans.push(Span::styled(" │ ", t.s_faint()));
            }
            let cell = row.get(k).map(String::as_str).unwrap_or("");
            spans.extend(inline(cell, base, t));
            spans.push(Span::raw(
                " ".repeat(w.saturating_sub(shown_width(cell, t))),
            ));
        }
        out.push(Line::from(spans));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn a_long_list_item_wraps_under_its_text() {
        let t = Theme::detect(true, "violet");
        let lines = wrap(render("- one two three four five six", &t), 16);
        assert_eq!(text(&lines), ["• one two three", "  four five six"]);
    }

    #[test]
    fn marks_are_drawn_as_style_not_shown_as_text() {
        let t = Theme::detect(true, "violet");
        let md = "# Title\n\nUse **plain** words and `hc wait`.\n- one\n1. first\n> quoted\n---\n```sh\nls *.rs\n```\n| A | B |\n|---|---|\n| `x` | long cell |\n";
        let out = text(&render(md, &t));
        assert_eq!(out[0], "Title");
        assert_eq!(out[2], "Use plain words and hc wait.");
        assert_eq!(out[3], "• one");
        assert_eq!(out[4], "1. first");
        assert_eq!(out[5], "▌ quoted");
        assert!(out[6].starts_with("───"));
        assert_eq!(out[7], "  ┄┄┄ sh");
        // Code keeps its stars.
        assert_eq!(out[8], "  ls *.rs");
        // The table is laid out to its widest cell, without the backticks.
        assert_eq!(out[9], "  A │ B        ");
        assert_eq!(out[10], "  ──┼──────────");
        assert_eq!(out[11], "  x │ long cell");
    }
}
