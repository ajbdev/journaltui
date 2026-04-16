//! Top-level UI composition.
//!
//! Responsible for splitting the frame into panes and dispatching each pane
//! to its widget. Holds no state — everything is derived from `&App` or
//! `&mut App` (editor needs mutable access to update per-buffer scroll).
//!
//! Layout (`SPEC.md §6`):
//!
//! ```text
//! ┌─ Calendar ─────┐ ┌─ Entry ───────┐
//! │                │ │                │
//! │                │ │                │
//! └────────────────┘ └────────────────┘
//!  <status line>
//! ```
//!
//! Calendar width is fixed at 32 cols (per `PLAN.md §5.5`). The editor takes
//! the rest. The status line is the bottom single row.

pub mod calendar;
pub mod editor;
pub mod markdown;
pub mod status;

use ratatui::layout::{Constraint, Layout};
use ratatui::Frame;

use crate::app::App;

/// Fixed calendar pane width in cells. See `PLAN.md §5.5`.
pub const CAL_WIDTH: u16 = 32;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();

    let [main, status_area] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);

    let [cal_area, edit_area] =
        Layout::horizontal([Constraint::Length(CAL_WIDTH), Constraint::Min(1)]).areas(main);

    // `frame.buffer_mut()` returns an exclusive borrow; release between
    // calls by scoping. Editor needs the whole frame because it also calls
    // `set_cursor_position`.
    calendar::render(cal_area, frame.buffer_mut(), app);
    editor::render(frame, edit_area, app);
    status::render(status_area, frame.buffer_mut(), app);
}
