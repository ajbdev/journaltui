//! Top-level UI composition.
//!
//! Responsible for splitting the frame into panes and dispatching each pane
//! to its widget. Holds no state — everything is derived from `&App` or
//! `&mut App`. Render order matters: the modal overlay (if any) draws
//! _last_ over everything else. The command bar also supersedes the status
//! line when open — we do that by suppressing the status draw and rendering
//! the cmdline widget in its row instead.
//!
//! Layout (`SPEC.md §6`):
//!
//! ```text
//! ┌─ Calendar ─────┐ ┌─ Entry ───────┐
//! │                │ │                │
//! │                │ │                │
//! └────────────────┘ └────────────────┘
//!  <status line OR :command>
//! ```

pub mod calendar;
pub mod cmdline;
pub mod editor;
pub mod markdown;
pub mod modal;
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

    calendar::render(cal_area, frame.buffer_mut(), app);
    editor::render(frame, edit_area, app);

    // Status row OR cmdline. Cmdline wins when open (cursor lives there too).
    if let Some(input) = app.cmdline.as_deref() {
        cmdline::render(frame, status_area, input);
    } else {
        status::render(status_area, frame.buffer_mut(), app);
    }

    // Modals paint last — they overlay the rest of the frame.
    modal::render(frame, app);
}
