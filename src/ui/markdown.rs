//! Per-line markdown tokenizer.
//!
//! Produces `Vec<Span<'static>>` for a single logical line. No multi-line
//! state: fenced code blocks and tables are explicitly out of scope for v1
//! (`SPEC.md §15`). Rules follow `PLAN.md §5.4`:
//!
//!   - Line-prefix rules (first match wins): heading / blockquote / bullet /
//!     numbered-list / horizontal-rule. The prefix is styled on its own; the
//!     remainder is handed to the inline tokenizer (except HR and heading,
//!     which style the whole line).
//!   - Inline rules, scanned left-to-right, each attempt anchored at the
//!     current position: code → bold → strike → italic → link. Italic has a
//!     space-boundary heuristic so `f*oo*bar` is **not** emphasized.
//!
//! Unclosed markers render as literal text — that's a natural consequence of
//! requiring a closer in every rule's regex.

use std::sync::LazyLock;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use regex::Regex;

/// Tokenize one line of markdown into styled spans.
///
/// Input must be a single logical line (no embedded `\n`). The resulting
/// spans, concatenated, reproduce the original text byte-for-byte — we style,
/// we never rewrite.
pub fn tokenize_line(line: &str) -> Vec<Span<'static>> {
    if line.is_empty() {
        return Vec::new();
    }

    // Horizontal rule: the entire line is the token.
    if HR_RE.is_match(line) {
        return vec![Span::styled(line.to_string(), dim_style())];
    }

    // Heading (H1/H2/H3): style the `#` sigils with accent, rest of the line
    // in the heading style. Entire line is bold via the heading style.
    if let Some(caps) = HEADING_RE.captures(line) {
        let hashes = caps.get(1).expect("capture 1").as_str();
        let level = hashes.len();
        let after = &line[hashes.len()..]; // includes the leading space
        return vec![
            Span::styled(hashes.to_string(), accent_style()),
            Span::styled(after.to_string(), heading_style(level)),
        ];
    }

    // Blockquote: `> ` marker styled accent, rest styled muted (still
    // inline-parsed so links/code inside a quote keep their shape).
    if let Some(rest) = line.strip_prefix("> ") {
        let mut spans = vec![Span::styled("> ".to_string(), accent_style())];
        for span in inline(rest) {
            spans.push(recolor(span, dim_style()));
        }
        return spans;
    }

    // Bullet list: optional indent, `-` or `*`, one space, then content.
    if let Some(caps) = BULLET_RE.captures(line) {
        let indent = caps.get(1).expect("indent").as_str();
        let marker = caps.get(2).expect("marker").as_str();
        let consumed = indent.len() + marker.len() + 1; // +1 for the trailing space
        let rest = &line[consumed..];
        let mut spans = Vec::new();
        if !indent.is_empty() {
            spans.push(Span::raw(indent.to_string()));
        }
        spans.push(Span::styled(format!("{marker} "), accent_style()));
        spans.extend(inline(rest));
        return spans;
    }

    // Numbered list: optional indent, digits+`.`, one space, then content.
    if let Some(caps) = NUM_RE.captures(line) {
        let indent = caps.get(1).expect("indent").as_str();
        let marker = caps.get(2).expect("marker").as_str();
        let consumed = indent.len() + marker.len() + 1;
        let rest = &line[consumed..];
        let mut spans = Vec::new();
        if !indent.is_empty() {
            spans.push(Span::raw(indent.to_string()));
        }
        spans.push(Span::styled(format!("{marker} "), accent_style()));
        spans.extend(inline(rest));
        return spans;
    }

    // Paragraph / fallback — pure inline parsing.
    inline(line)
}

// --- Inline scanner ---------------------------------------------------------

/// Scan the given line for inline markers, emitting a stream of spans that
/// reproduces the input text byte-for-byte when concatenated.
fn inline(s: &str) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut plain_start = 0usize;
    let mut i = 0usize;
    while i < s.len() {
        if !s.is_char_boundary(i) {
            i += 1;
            continue;
        }
        if let Some((consumed, span)) = try_inline_at(s, i) {
            if plain_start < i {
                spans.push(Span::raw(s[plain_start..i].to_string()));
            }
            spans.push(span);
            i += consumed;
            plain_start = i;
        } else {
            let ch_len = s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            i += ch_len;
        }
    }
    if plain_start < s.len() {
        spans.push(Span::raw(s[plain_start..].to_string()));
    }
    spans
}

/// Try to match an inline marker anchored at byte position `i` in `s`.
/// Order matters — `**bold**` must be tested before `*italic*` to avoid the
/// latter eating the opening `*`.
fn try_inline_at(s: &str, i: usize) -> Option<(usize, Span<'static>)> {
    let rest = &s[i..];

    if let Some(m) = CODE_RE.find(rest) {
        return Some((m.end(), Span::styled(m.as_str().to_string(), code_style())));
    }
    if let Some(m) = BOLD_RE.find(rest) {
        return Some((m.end(), Span::styled(m.as_str().to_string(), bold_style())));
    }
    if let Some(m) = STRIKE_RE.find(rest) {
        return Some((m.end(), Span::styled(m.as_str().to_string(), strike_style())));
    }
    if let Some(hit) = match_italic(s, i) {
        return Some(hit);
    }
    if let Some(m) = LINK_RE.find(rest) {
        return Some((m.end(), Span::styled(m.as_str().to_string(), link_style())));
    }
    None
}

/// Italic uses `*…*` or `_…_`. Spec §5.4 heuristic: the opening marker must
/// be preceded by whitespace or start-of-line, and the closer followed by
/// whitespace or end-of-line — so `f*oo*bar` is not emphasized.
fn match_italic(s: &str, i: usize) -> Option<(usize, Span<'static>)> {
    let rest = &s[i..];
    let open = *rest.as_bytes().first()?;
    if open != b'*' && open != b'_' {
        return None;
    }
    // Exclude `**` (handled by bold) and `__` (not part of our scope; left as
    // plain text). Without this, italic would otherwise eat the first `*` of
    // a bold run that the earlier BOLD_RE failed to match due to no closer.
    if rest.as_bytes().get(1) == Some(&open) {
        return None;
    }
    if !prev_is_space_or_start(s, i) {
        return None;
    }
    let re: &Regex = if open == b'*' { &ITALIC_STAR_RE } else { &ITALIC_UNDER_RE };
    let m = re.find(rest)?;
    let after = i + m.end();
    if !next_is_space_or_end(s, after) {
        return None;
    }
    Some((m.end(), Span::styled(m.as_str().to_string(), italic_style())))
}

fn prev_is_space_or_start(s: &str, i: usize) -> bool {
    if i == 0 {
        return true;
    }
    // ASCII-only whitespace test is sufficient — all our delimiter-adjacent
    // checks care about space/tab/start-or-end, not combining marks.
    s.as_bytes()
        .get(i - 1)
        .map(|b| b.is_ascii_whitespace())
        .unwrap_or(false)
}
fn next_is_space_or_end(s: &str, i: usize) -> bool {
    if i >= s.len() {
        return true;
    }
    s.as_bytes()
        .get(i)
        .map(|b| b.is_ascii_whitespace())
        .unwrap_or(false)
}

/// Apply a style on top of an existing span's text, preserving the text but
/// replacing the style. Used for blockquote content, which tints the whole
/// remainder without disturbing inline tokenization structure.
fn recolor(span: Span<'static>, style: Style) -> Span<'static> {
    Span::styled(span.content.into_owned(), style)
}

// --- Regex table ------------------------------------------------------------

static HEADING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(#{1,3}) ").expect("heading regex"));
static BULLET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*)([\-\*]) ").expect("bullet regex"));
static NUM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*)(\d+\.) ").expect("numbered regex"));
static HR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:---+|===+)$").expect("hr regex"));

// Inline — each must match only at the start of the remainder slice, so every
// pattern is `^`-anchored. `find` returns the longest leftmost match, which
// with `^` is effectively anchored-match semantics.
static CODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^`([^`]+)`").expect("code regex"));
static BOLD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\*\*(.+?)\*\*").expect("bold regex"));
static STRIKE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^~~(.+?)~~").expect("strike regex"));
// Italic inner: either a single non-space-non-marker char, or non-space-non-
// marker surrounding an arbitrary (non-marker) middle. Non-greedy to prefer
// the shortest match — avoids `*a*b*` being read as italic of `a*b`.
static ITALIC_STAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\*([^\s*](?:[^*]*?[^\s*])?|[^\s*])\*").expect("italic-star regex"));
static ITALIC_UNDER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^_([^\s_](?:[^_]*?[^\s_])?|[^\s_])_").expect("italic-underscore regex"));
static LINK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[([^\]]+)\]\(([^)]+)\)").expect("link regex"));

// --- Styles (SPEC §14) ------------------------------------------------------

fn heading_style(level: usize) -> Style {
    let fg = match level {
        1 => Color::Magenta,
        2 => Color::LightMagenta,
        _ => Color::Magenta,
    };
    Style::default().fg(fg).add_modifier(Modifier::BOLD)
}
fn accent_style() -> Style {
    Style::default().fg(Color::Cyan)
}
fn dim_style() -> Style {
    Style::default().fg(Color::DarkGray)
}
fn code_style() -> Style {
    Style::default().fg(Color::Yellow)
}
fn bold_style() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}
fn italic_style() -> Style {
    Style::default().add_modifier(Modifier::ITALIC)
}
fn strike_style() -> Style {
    Style::default().add_modifier(Modifier::CROSSED_OUT)
}
fn link_style() -> Style {
    Style::default()
        .fg(Color::Blue)
        .add_modifier(Modifier::UNDERLINED)
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// Concatenate the text content of a span stream — the invariant that
    /// `tokenize_line(s).concat_text() == s` must hold for every input.
    fn concat(spans: &[Span<'static>]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn empty_line_has_no_spans() {
        assert!(tokenize_line("").is_empty());
    }

    #[test]
    fn plain_text_is_one_raw_span() {
        let spans = tokenize_line("hello world");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), "hello world");
        assert_eq!(spans[0].style, Style::default());
    }

    #[test]
    fn heading_h1_sigil_and_body_are_styled_separately() {
        let spans = tokenize_line("# Title");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content.as_ref(), "#");
        assert_eq!(spans[0].style, accent_style());
        assert_eq!(spans[1].content.as_ref(), " Title");
        assert_eq!(spans[1].style, heading_style(1));
    }

    #[test]
    fn heading_h2_uses_light_magenta() {
        let spans = tokenize_line("## Sub");
        assert_eq!(spans[1].style, heading_style(2));
    }

    #[test]
    fn heading_h4_and_beyond_are_plain_text() {
        // Out of scope; `####` renders as paragraph text.
        let spans = tokenize_line("#### too deep");
        // Not matched as heading. The inline scanner sees no markers.
        assert_eq!(concat(&spans), "#### too deep");
        assert!(spans.iter().all(|s| s.style == Style::default()));
    }

    #[test]
    fn blockquote_marker_and_body() {
        let spans = tokenize_line("> quoted text");
        assert_eq!(spans[0].content.as_ref(), "> ");
        assert_eq!(spans[0].style, accent_style());
        // The rest is styled muted.
        let rest: String = spans[1..].iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(rest, "quoted text");
        assert!(spans[1..].iter().all(|s| s.style == dim_style()));
    }

    #[test]
    fn bullet_dash() {
        let spans = tokenize_line("- item");
        assert_eq!(spans[0].content.as_ref(), "- ");
        assert_eq!(spans[0].style, accent_style());
        assert_eq!(concat(&spans), "- item");
    }

    #[test]
    fn bullet_star_with_indent() {
        let spans = tokenize_line("  * nested");
        assert_eq!(spans[0].content.as_ref(), "  ");
        assert_eq!(spans[1].content.as_ref(), "* ");
        assert_eq!(spans[1].style, accent_style());
        assert_eq!(concat(&spans), "  * nested");
    }

    #[test]
    fn numbered_list() {
        let spans = tokenize_line("1. first");
        assert_eq!(spans[0].content.as_ref(), "1. ");
        assert_eq!(spans[0].style, accent_style());
        assert_eq!(concat(&spans), "1. first");
    }

    #[test]
    fn hr_dashes() {
        let spans = tokenize_line("---");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), "---");
        assert_eq!(spans[0].style, dim_style());
    }

    #[test]
    fn hr_long() {
        let spans = tokenize_line("--------");
        assert_eq!(spans[0].style, dim_style());
    }

    #[test]
    fn inline_bold_within_paragraph() {
        let spans = tokenize_line("x **bold** y");
        // Expect: "x ", "**bold**", " y"
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].content.as_ref(), "x ");
        assert_eq!(spans[1].content.as_ref(), "**bold**");
        assert_eq!(spans[1].style, bold_style());
        assert_eq!(spans[2].content.as_ref(), " y");
        assert_eq!(concat(&spans), "x **bold** y");
    }

    #[test]
    fn inline_italic_star() {
        let spans = tokenize_line("soft *music* plays");
        let italic = spans.iter().find(|s| s.content.as_ref() == "*music*").expect("italic span");
        assert_eq!(italic.style, italic_style());
    }

    #[test]
    fn inline_italic_underscore() {
        let spans = tokenize_line("_emph_ beats");
        let italic = spans.iter().find(|s| s.content.as_ref() == "_emph_").expect("italic span");
        assert_eq!(italic.style, italic_style());
    }

    #[test]
    fn italic_does_not_match_mid_word() {
        // `f*oo*bar`: opening `*` is preceded by `f`, not space → no italic.
        let spans = tokenize_line("f*oo*bar");
        assert_eq!(concat(&spans), "f*oo*bar");
        assert!(spans.iter().all(|s| s.style == Style::default()));
    }

    #[test]
    fn italic_requires_close_at_word_boundary() {
        // `*oo*bar`: close `*` is followed by `b`, not space → no italic.
        let spans = tokenize_line("*oo*bar");
        assert_eq!(concat(&spans), "*oo*bar");
        assert!(spans.iter().all(|s| s.style == Style::default()));
    }

    #[test]
    fn code_span() {
        let spans = tokenize_line("run `cargo test` now");
        let code = spans.iter().find(|s| s.content.as_ref() == "`cargo test`").expect("code span");
        assert_eq!(code.style, code_style());
    }

    #[test]
    fn strikethrough() {
        let spans = tokenize_line("~~nope~~");
        assert_eq!(spans[0].content.as_ref(), "~~nope~~");
        assert_eq!(spans[0].style, strike_style());
    }

    #[test]
    fn link() {
        let spans = tokenize_line("see [docs](http://x)");
        let link = spans.iter().find(|s| s.content.as_ref() == "[docs](http://x)").expect("link");
        assert_eq!(link.style, link_style());
    }

    #[test]
    fn unclosed_bold_is_literal() {
        // No closing `**` on the line → bold doesn't match, asterisks remain.
        let spans = tokenize_line("**unclosed");
        assert_eq!(concat(&spans), "**unclosed");
        assert!(spans.iter().all(|s| s.style == Style::default()));
    }

    #[test]
    fn concat_invariant_preserves_utf8_input() {
        // Covers CJK + emoji + combining marks through the scanner.
        let input = "café 日本語 👩‍🚀 plain";
        let spans = tokenize_line(input);
        assert_eq!(concat(&spans), input);
    }

    #[test]
    fn bold_takes_precedence_over_italic_at_same_position() {
        // Bold regex is tried first; `**x**` must not become `*` + italic `*x*` + `*`.
        let spans = tokenize_line("**x**");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), "**x**");
        assert_eq!(spans[0].style, bold_style());
    }

    #[test]
    fn line_starting_with_italic_parses() {
        let spans = tokenize_line("*hi*");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].content.as_ref(), "*hi*");
        assert_eq!(spans[0].style, italic_style());
    }
}
