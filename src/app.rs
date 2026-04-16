//! Central application state.
//!
//! Phase 1 expands this beyond the Phase 0 stub to hold the loaded `Journal`,
//! the selected date, today's date, and handle calendar navigation keys
//! (`SPEC.md §8` Calendar-focus table, `PLAN.md §9` Phase 1 deliverables).
//!
//! Focus states, buffers, command bar, and the rest of the App struct
//! (`PLAN.md §3`) arrive in later phases.

use chrono::{Datelike, Days, NaiveDate};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::journal::Journal;

pub struct App {
    pub journal: Journal,
    /// Currently-selected date in the calendar. Drives both the calendar
    /// highlight and what the editor pane displays.
    pub selected: NaiveDate,
    /// Today's date at startup. Does not update mid-session (opening a fresh
    /// instance is how you get "today" if it's rolled over).
    pub today: NaiveDate,
    pub should_quit: bool,
}

impl App {
    pub fn new(journal: Journal, today: NaiveDate) -> Self {
        Self {
            journal,
            selected: today,
            today,
            should_quit: false,
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        match key.code {
            // Quit. Phase 1 has no modes, so q/Esc/Ctrl-C all exit directly.
            // Phase 3 will move Esc behind the layered dismiss and Phase 5
            // will gate `q` behind command parsing.
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('c') if ctrl => self.should_quit = true,

            // --- Calendar navigation (`SPEC.md §8`) ----------------------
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

    /// Called every main-loop tick (~100ms). Phase 1 has nothing to do here;
    /// the push debouncer (Phase 7) and transient-message fade (Phase 11)
    /// will hook in.
    pub fn tick(&mut self) {}
}

/// Shift by `delta` calendar months, clamping the day if the target month is
/// shorter (e.g. Mar 31 → Feb 28/29).
fn shift_months(d: NaiveDate, delta: i32) -> NaiveDate {
    let total = d.year() as i64 * 12 + (d.month() as i64 - 1) + delta as i64;
    let new_year = total.div_euclid(12) as i32;
    let new_month = (total.rem_euclid(12) + 1) as u32;
    let last = last_day_of_month(new_year, new_month);
    let day = d.day().min(last);
    NaiveDate::from_ymd_opt(new_year, new_month, day).expect("clamped day is valid")
}

/// Shift by `delta` calendar years, clamping Feb 29 in a non-leap target.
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
        // Mar 31 → Feb 28 (2025 non-leap)
        assert_eq!(shift_months(d(2025, 3, 31), -1), d(2025, 2, 28));
        // Mar 31 → Feb 29 (2024 leap)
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
