//! Command-bar widget.
//!
//! Replaces the status line while `App::cmdline` is `Some`. Renders as
//! `:<input>` at col 0 of the status row; the terminal cursor is placed
//! after the last character so the user sees exactly where they're typing.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use ratatui::Frame;

/// Render `:<input>` in `area` and place the terminal cursor just past the
/// last character.
pub fn render(frame: &mut Frame, area: Rect, input: &str) {
    let line = Line::from(vec![
        Span::styled(":", Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(input.to_string()),
    ]);
    Paragraph::new(line).render(area, frame.buffer_mut());

    // Cursor sits after the `:` and the typed text. Clamp to the visible
    // row so an overlong command doesn't drag the cursor off-screen.
    let cursor_x = area
        .x
        .saturating_add(1) // past the `:`
        .saturating_add(input.len() as u16)
        .min(area.x + area.width.saturating_sub(1));
    frame.set_cursor_position((cursor_x, area.y));
}
