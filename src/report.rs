//! Diagnostics: errors and warnings with source spans, plus a renderer that
//! prints them the way a good compiler should.

use std::fmt::Write as _;

pub type Span = (usize, usize);

#[derive(Debug, Clone)]
pub struct Diag {
    pub message: String,
    pub span: Span,
    /// Extra lines printed under the caret, in order.
    pub notes: Vec<String>,
}

impl Diag {
    pub fn new(message: impl Into<String>, span: Span) -> Self {
        Diag { message: message.into(), span, notes: Vec::new() }
    }
    /// Append a note. Notes are printed in the order they were added.
    pub fn note(mut self, n: impl Into<String>) -> Self {
        self.notes.push(n.into());
        self
    }
}

/// Render a diagnostic against the source text: file:line:col, the offending
/// line, a caret, the message and an optional note.
pub fn render(src: &str, file: &str, d: &Diag) -> String {
    let (lo, hi) = d.span;
    let lo = lo.min(src.len());
    let hi = hi.min(src.len()).max(lo);

    // Line index and column (in chars) for the start of the span.
    let mut line_no = 1usize;
    let mut line_start = 0usize;
    for (i, b) in src.bytes().enumerate() {
        if i >= lo {
            break;
        }
        if b == b'\n' {
            line_no += 1;
            line_start = i + 1;
        }
    }
    let line_end = src[line_start..]
        .find('\n')
        .map(|p| line_start + p)
        .unwrap_or(src.len());
    let line = &src[line_start..line_end];
    let col: usize = src[line_start..lo].chars().count();
    let caret_len: usize = {
        let end_char = src[line_start..hi].chars().count();
        (end_char.saturating_sub(col)).max(1).min(40)
    };

    let mut out = String::new();
    let _ = writeln!(out, "{}:{}:{}: error: {}", file, line_no, col + 1, d.message);
    let _ = writeln!(out, "  | {}", line);
    let _ = writeln!(
        out,
        "  | {}{}",
        " ".repeat(col),
        "^".repeat(caret_len)
    );
    for n in &d.notes {
        let _ = writeln!(out, "  | {}", n);
    }
    out
}

pub fn render_all(src: &str, file: &str, diags: &[Diag]) -> String {
    let mut out = String::new();
    for d in diags {
        out.push_str(&render(src, file, d));
        out.push('\n');
    }
    out
}
