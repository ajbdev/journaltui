//! Central application state and key dispatch.
//!
//! Phase 3 expands `App` with a `Focus` enum (`SPEC.md §7`) and a `BufferMap`
//! keyed by date. Key handling splits into three focus-specific branches;
//! transitions (Calendar ↔ Browse ↔ Edit) preserve buffer state per the spec.
//!
//! The command bar, save pipeline, and git integration (`PLAN.md §3`) land in
//! Phases 5–7.

use chrono::{Datelike, Days, NaiveDate};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::buffers::{BufferMap, CursorPos};
use crate::journal::Journal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Left-pane calendar selection. Default on launch. No cursor in the
    /// right pane.
    Calendar,
    /// Right-pane read-only cursor. Typing keys are inert; arrows move the
    /// cursor inside the entry.
    Browse,
    /// Right-pane editing. Printable keys insert; Enter/Backspace/Delete/Tab
    /// behave as expected.
    Edit,
}

pub struct App {
    pub journal: Journal,
    pub buffers: BufferMap,
    pub selected: NaiveDate,
    /// Today's date at startup. Does not update mid-session; opening a fresh
    /// instance is how you get "today" if it's rolled over past midnight.
    pub today: NaiveDate,
    pub focus: Focus,
    pub should_quit: bool,
}

impl App {
    pub fn new(journal: Journal, today: NaiveDate) -> Self {
        Self {
            journal,
            buffers: BufferMap::new(),
            selected: today,
            today,
            focus: Focus::Calendar,
            should_quit: false,
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        // Global: Ctrl-C always quits. In Phase 5 this becomes `:q`; for now
        // it's a universal escape hatch so the user is never trapped.
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }
        match self.focus {
            Focus::Calendar => self.on_key_calendar(key),
            Focus::Browse => self.on_key_browse(key),
            Focus::Edit => self.on_key_edit(key),
        }
    }

    // --- Calendar focus ----------------------------------------------------

    fn on_key_calendar(&mut self, key: KeyEvent) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            // Phase 3 keeps `q` as a quit shortcut from Calendar so the user
            // isn't stranded before Phase 5 introduces `:q`. Esc on Calendar
            // is a no-op per `SPEC.md §7` (layered dismiss has nothing to
            // dismiss yet).
            KeyCode::Char('q') => self.should_quit = true,

            KeyCode::Enter => self.enter_browse(),
            KeyCode::Char('i') => self.enter_edit_from_calendar(),

            // Day / week navigation.
            KeyCode::Left => {
                if let Some(d) = self.selected.pred_opt() {
                    self.selected = d;
                }
            }
            KeyCode::Right => {
                if let Some(d) = self.selected.succ_opt() {
                    self.selected = d;
                }
            }
            KeyCode::Up => {
                if let Some(d) = self.selected.checked_sub_days(Days::new(7)) {
                    self.selected = d;
                }
            }
            KeyCode::Down => {
                if let Some(d) = self.selected.checked_add_days(Days::new(7)) {
                    self.selected = d;
                }
            }
            KeyCode::PageUp if shift => self.selected = shift_years(self.selected, -1),
            KeyCode::PageDown if shift => self.selected = shift_years(self.selected, 1),
            KeyCode::PageUp => self.selected = shift_months(self.selected, -1),
            KeyCode::PageDown => self.selected = shift_months(self.selected, 1),
            KeyCode::Home => self.selected = first_of_month(self.selected),
            KeyCode::End => self.selected = last_of_month(self.selected),

            _ => {}
        }
    }

    fn enter_browse(&mut self) {
        // Empty date: Enter is a no-op. Only a saved entry is browseable;
        // Edit is how you create new content (`SPEC.md §7`).
        let has_journal_entry = self.journal.has_entry(self.selected);
        let has_buffer_with_text = self
            .buffers
            .get(self.selected)
            .map(|b| !b.is_empty())
            .unwrap_or(false);
        if !has_journal_entry && !has_buffer_with_text {
            return;
        }
        let buf = self.buffers.ensure(self.selected, &self.journal);
        buf.move_to_start();
        self.focus = Focus::Browse;
    }

    fn enter_edit_from_calendar(&mut self) {
        let has_entry = self.journal.has_entry(self.selected);
        let buf = self.buffers.ensure(self.selected, &self.journal);
        // Per `SPEC.md §7`: "Entering Edit from Calendar positions the cursor
        // at the end of the entry" (or 0 for an empty entry).
        if has_entry {
            buf.move_to_end();
        } else {
            buf.cursor = CursorPos::default();
        }
        self.focus = Focus::Edit;
    }

    // --- Browse focus ------------------------------------------------------

    fn on_key_browse(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.focus = Focus::Calendar,
            // `i` enters Edit preserving cursor position (`SPEC.md §7`).
            KeyCode::Char('i') => self.focus = Focus::Edit,
            KeyCode::Left => self.with_buffer(|b| b.move_left()),
            KeyCode::Right => self.with_buffer(|b| b.move_right()),
            KeyCode::Up => self.with_buffer(|b| b.move_up()),
            KeyCode::Down => self.with_buffer(|b| b.move_down()),
            KeyCode::Home if ctrl => self.with_buffer(|b| b.move_buffer_start()),
            KeyCode::End if ctrl => self.with_buffer(|b| b.move_buffer_end()),
            KeyCode::Home => self.with_buffer(|b| b.move_line_start()),
            KeyCode::End => self.with_buffer(|b| b.move_line_end()),
            _ => {}
        }
    }

    // --- Edit focus --------------------------------------------------------

    fn on_key_edit(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.focus = Focus::Calendar,

            // Navigation — same as Browse.
            KeyCode::Left => self.with_buffer(|b| b.move_left()),
            KeyCode::Right => self.with_buffer(|b| b.move_right()),
            KeyCode::Up => self.with_buffer(|b| b.move_up()),
            KeyCode::Down => self.with_buffer(|b| b.move_down()),
            KeyCode::Home if ctrl => self.with_buffer(|b| b.move_buffer_start()),
            KeyCode::End if ctrl => self.with_buffer(|b| b.move_buffer_end()),
            KeyCode::Home => self.with_buffer(|b| b.move_line_start()),
            KeyCode::End => self.with_buffer(|b| b.move_line_end()),

            // Editing.
            KeyCode::Enter => self.with_buffer(|b| b.insert_newline()),
            KeyCode::Backspace => self.with_buffer(|b| b.backspace()),
            KeyCode::Delete => self.with_buffer(|b| b.delete_forward()),
            // Spec defaults Tab to a literal `\t` (`SPEC.md §8` Edit table).
            KeyCode::Tab => self.with_buffer(|b| b.insert_char('\t')),
            // Printable characters. Modifier=NONE or SHIFT only — avoid
            // inserting on Ctrl-<letter>, which is reserved for shortcuts.
            KeyCode::Char(c) if !ctrl => self.with_buffer(move |b| b.insert_char(c)),

            _ => {}
        }
    }

    /// Run `f` on the buffer for the currently-selected date, creating it on
    /// demand. Avoids borrow-checker gymnastics from `ensure`-then-operate.
    fn with_buffer<F: FnOnce(&mut crate::buffers::Buffer)>(&mut self, f: F) {
        let buf = self.buffers.ensure(self.selected, &self.journal);
        f(buf);
    }

    /// Called every main-loop tick (~100ms). Phase 3 has nothing to do here;
    /// the push debouncer (Phase 7) and transient-message fade (Phase 11)
    /// will hook in.
    pub fn tick(&mut self) {}
}

// --- Calendar-math helpers ------------------------------------------------

fn shift_months(d: NaiveDate, delta: i32) -> NaiveDate {
    let total = d.year() as i64 * 12 + (d.month() as i64 - 1) + delta as i64;
    let new_year = total.div_euclid(12) as i32;
    let new_month = (total.rem_euclid(12) + 1) as u32;
    let last = last_day_of_month(new_year, new_month);
    let day = d.day().min(last);
    NaiveDate::from_ymd_opt(new_year, new_month, day).expect("clamped day is valid")
}

fn shift_years(d: NaiveDate, delta: i32) -> NaiveDate {
    let new_year = d.year() + delta;
    let last = last_day_of_month(new_year, d.month());
    let day = d.day().min(last);
    NaiveDate::from_ymd_opt(new_year, d.month(), day).expect("clamped day is valid")
}

fn first_of_month(d: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(d.year(), d.month(), 1).expect("day 1 always valid")
}

fn last_of_month(d: NaiveDate) -> NaiveDate {
    let last = last_day_of_month(d.year(), d.month());
    NaiveDate::from_ymd_opt(d.year(), d.month(), last).expect("last day valid")
}

fn last_day_of_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(ny, nm, 1)
        .expect("valid ymd")
        .pred_opt()
        .expect("previous day exists")
        .day()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn shift_months_clamps_to_shorter_target() {
        assert_eq!(shift_months(d(2025, 3, 31), -1), d(2025, 2, 28));
        assert_eq!(shift_months(d(2024, 3, 31), -1), d(2024, 2, 29));
    }

    #[test]
    fn shift_months_wraps_year_boundary() {
        assert_eq!(shift_months(d(2026, 1, 15), -1), d(2025, 12, 15));
        assert_eq!(shift_months(d(2025, 12, 20), 1), d(2026, 1, 20));
    }

    #[test]
    fn shift_years_clamps_feb_29() {
        assert_eq!(shift_years(d(2024, 2, 29), 1), d(2025, 2, 28));
        assert_eq!(shift_years(d(2024, 2, 29), 4), d(2028, 2, 29));
    }

    #[test]
    fn first_and_last_of_month() {
        assert_eq!(first_of_month(d(2026, 3, 17)), d(2026, 3, 1));
        assert_eq!(last_of_month(d(2026, 3, 17)), d(2026, 3, 31));
        assert_eq!(last_of_month(d(2025, 2, 5)), d(2025, 2, 28));
        assert_eq!(last_of_month(d(2024, 2, 5)), d(2024, 2, 29));
    }
}
