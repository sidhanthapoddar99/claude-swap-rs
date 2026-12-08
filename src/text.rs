//! Text for a terminal: fitting to a width, and colour for the plain commands.

use std::{borrow::Cow, io::IsTerminal};

use ratatui::buffer::CellWidth;
use unicode_segmentation::UnicodeSegmentation;

fn grapheme_width(grapheme: &str) -> usize {
    if grapheme.contains(char::is_control) {
        0
    } else {
        usize::from(grapheme.cell_width())
    }
}

pub fn width(s: &str) -> usize {
    if s.is_ascii() {
        return s.bytes().filter(|b| !b.is_ascii_control()).count();
    }
    s.graphemes(true).map(grapheme_width).sum()
}

/// Replace controls in text that will be displayed on a single line.
pub fn replace_controls(s: &str) -> Cow<'_, str> {
    if s.contains(char::is_control) {
        Cow::Owned(
            s.chars()
                .map(|ch| if ch.is_control() { '�' } else { ch })
                .collect(),
        )
    } else {
        Cow::Borrowed(s)
    }
}

/// Split before the first grapheme that would exceed the available cells.
pub fn split_at_width(s: &str, w: usize) -> (&str, &str) {
    let mut used = 0;
    for (i, grapheme) in s.grapheme_indices(true) {
        used += grapheme_width(grapheme);
        if used > w {
            return s.split_at(i);
        }
    }
    (s, "")
}

/// Cut `s` to at most `w` cells, ending in `…` when something was cut.
pub fn truncate(s: &str, w: usize) -> String {
    let s = replace_controls(s);
    if width(&s) <= w {
        return s.into_owned();
    }
    let Some(room) = w.checked_sub(1) else {
        return String::new();
    };
    let (head, _) = split_at_width(&s, room);
    format!("{head}…")
}

/// Keep the end when a name exceeds the available cells: `…` and as much of
/// the end as fits, counted in cells.
pub fn truncate_start(s: &str, w: usize) -> String {
    let s = replace_controls(s);
    if width(&s) <= w {
        return s.into_owned();
    }
    let Some(room) = w.checked_sub(1) else {
        return String::new();
    };
    let mut used = 0;
    let mut tail = s.len();
    for (i, grapheme) in s.grapheme_indices(true).rev() {
        used += grapheme_width(grapheme);
        if used > room {
            break;
        }
        tail = i;
    }
    format!("…{}", &s[tail..])
}

/// Preserve both ends when a name exceeds the available cells.
pub fn truncate_middle(s: &str, w: usize) -> String {
    let s = replace_controls(s);
    if width(&s) <= w {
        return s.into_owned();
    }
    let Some(room) = w.checked_sub(1) else {
        return String::new();
    };
    let (head, _) = split_at_width(&s, room / 2);
    let tail_room = room - width(head);
    let mut used = 0;
    let mut tail = s.len();
    for (i, grapheme) in s.grapheme_indices(true).rev() {
        used += grapheme_width(grapheme);
        if used > tail_room {
            break;
        }
        tail = i;
    }
    format!("{head}…{}", &s[tail..])
}

/// Exactly `w` cells: cut or padded on the right.
pub fn fit(s: &str, w: usize) -> String {
    let t = truncate(s, w);
    let pad = w.saturating_sub(width(&t));
    format!("{t}{}", " ".repeat(pad))
}

/// Exactly `w` cells: cut or padded on the left.
pub fn fit_right(s: &str, w: usize) -> String {
    let t = truncate(s, w);
    let pad = w.saturating_sub(width(&t));
    format!("{}{t}", " ".repeat(pad))
}

/// Colour for line-by-line output. Off when the stream is not a terminal or
/// `NO_COLOR` is set, so piped output stays plain.
#[derive(Debug, Clone, Copy)]
pub struct Paint {
    on: bool,
}

impl Paint {
    pub fn stdout() -> Paint {
        Paint::new(std::io::stdout().is_terminal())
    }

    pub fn stderr() -> Paint {
        Paint::new(std::io::stderr().is_terminal())
    }

    pub fn new(terminal: bool) -> Paint {
        Paint {
            on: terminal && std::env::var_os("NO_COLOR").is_none(),
        }
    }

    fn wrap(&self, code: &str, s: &str) -> String {
        if self.on && !s.is_empty() {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    pub fn bold(&self, s: &str) -> String {
        self.wrap("1", s)
    }
    pub fn dim(&self, s: &str) -> String {
        self.wrap("2", s)
    }
    pub fn ok(&self, s: &str) -> String {
        self.wrap("32", s)
    }
    pub fn warn(&self, s: &str) -> String {
        self.wrap("33", s)
    }
    pub fn bad(&self, s: &str) -> String {
        self.wrap("31", s)
    }
    pub fn info(&self, s: &str) -> String {
        self.wrap("36", s)
    }
    pub fn accent(&self, s: &str) -> String {
        self.wrap("1;35", s)
    }

    /// Green, yellow or red by how full something is.
    pub fn severity(&self, pct: f64, s: &str) -> String {
        if pct >= 90.0 {
            self.bad(s)
        } else if pct >= 70.0 {
            self.warn(s)
        } else {
            self.ok(s)
        }
    }

    /// A usage bar of `cells` cells.
    pub fn bar(&self, pct: f64, cells: usize) -> String {
        let pct = pct.clamp(0.0, 100.0);
        let mut filled = (pct / 100.0 * cells as f64).round() as usize;
        if pct > 0.0 && filled == 0 {
            filled = 1;
        }
        let filled = filled.min(cells);
        format!(
            "{}{}",
            self.severity(pct, &"━".repeat(filled)),
            self.dim(&"─".repeat(cells - filled))
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_cut_and_pad_by_display_width() {
        assert_eq!(fit("abc", 5), "abc  ");
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit_right("7", 3), "  7");
        assert_eq!(truncate("日本語テキスト", 5), "日本…");
        assert_eq!(truncate("x", 0), "");
        assert_eq!(truncate_middle("customer-audit", 7), "cus…dit");
        assert_eq!(truncate_middle("日本語テキスト", 5), "日…ト");
    }

    #[test]
    fn paint_is_plain_when_off() {
        let p = Paint::new(false);
        assert_eq!(p.bold("x"), "x");
        assert_eq!(width(&p.bar(50.0, 10)), 10);
        let on = Paint { on: true };
        assert!(on.bad("x").starts_with("\x1b[31m"));
        assert_eq!(on.dim(""), "");
    }
}
