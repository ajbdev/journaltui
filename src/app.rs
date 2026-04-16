//! Central application state and key dispatch.
//!
//! Phase 5 expands the dispatch in `on_key` to: (1) route keys to the command
//! bar when it's open, (2) handle the layered-dismiss `Esc` precedence from
//! `SPEC.md §7`, (3) catch `Ctrl-S` / `Ctrl-C` as the spec'd aliases for
//! `:w` / `:q`, (4) open the command bar on `:` from Calendar or Browse.
//!
//! State that showed up in this phase:
//!   - `cmdline`    — `Some(input)` when the command bar is open.
//!   - `modal`      — `:messages` or `:help` overlay.
//!   - `messages`   — rolling log displayed by `:messages`.
//!   - `sticky_error` — single-line error banner dismissed by `Esc`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Days, Local, NaiveDate};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::buffers::{BufferMap, CursorPos};
use crate::commands::{self, Cmd};
use crate::git::Git;
use crate::journal::Journal;

/// Cap on the `:messages` history. Old entries fall off the front.
const MESSAGES_CAP: usize = 100;

/// How long to wait after the last save before firing a push. Rapid saves
/// collapse into one push (`SPEC.md §5`).
pub const PUSH_DEBOUNCE: Duration = Duration::from_secs(3);

/// How long a transient status overlay stays on screen before fading back
/// to the persistent state (`SPEC.md §12`).
pub const TRANSIENT_LIFETIME: Duration = Duration::from_secs(3);

/// Severity of a transient status message. Drives color + glyph in the
/// status line and the `:messages` modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Success,
    Warn,
}

#[derive(Debug, Clone)]
pub struct StatusMsg {
    pub kind: StatusKind,
    pub text: String,
    pub at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Calendar,
    Browse,
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modal {
    Messages,
    Help,
}

/// Coarse-grained sync status surfaced on the status line. We're single-
/// threaded so the transient `Pushing` / `Pulling` states are never observed
/// mid-render; they're reserved for the Phase-?-future async split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncState {
    Idle,
    Offline,
    PushFailed,
}

pub struct App {
    pub journal: Journal,
    pub buffers: BufferMap,
    pub selected: NaiveDate,
    pub today: NaiveDate,
    pub focus: Focus,
    /// `Some(input)` when the command bar is open. Takes over the status
    /// line and captures all keys except `Esc` (cancel) and `Enter` (submit).
    pub cmdline: Option<String>,
    /// Modal overlay, if any. Dismissed with `Esc`.
    pub modal: Option<Modal>,
    /// Rolling message log, oldest first. Shown by `:messages`.
    pub messages: VecDeque<String>,
    /// Persistent error banner; occupies the status line until the user hits
    /// `Esc`. Errors stay sticky by spec — transient success/info overlays
    /// use the separate `transient` slot so the user never loses an error
    /// to a timer.
    pub sticky_error: Option<String>,
    /// Transient colored overlay — success (✓), warning (⚠), or info.
    /// Fades after `TRANSIENT_LIFETIME`; replaced by the next note_*.
    pub transient: Option<StatusMsg>,
    /// Some iff the journal lives inside a git repo. Absent ⇒ git features
    /// are disabled silently (`SPEC.md §5`).
    pub git: Option<Git>,
    /// Set by `:w` when there are git-tracked changes to push. The tick
    /// loop fires the push once this instant has passed.
    pub push_due: Option<Instant>,
    pub sync_state: SyncState,
    /// Wall-clock time of the last successful push. Displayed as
    /// `synced HH:MM` on the status line.
    pub last_synced: Option<DateTime<Local>>,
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
            cmdline: None,
            modal: None,
            messages: VecDeque::new(),
            sticky_error: None,
            transient: None,
            git: None,
            push_due: None,
            sync_state: SyncState::Idle,
            last_synced: None,
            should_quit: false,
        }
    }

    /// Attach a git handle. Builder-style so `main` can do the detection and
    /// optionally skip it (e.g., for future test harnesses).
    pub fn with_git(mut self, git: Option<Git>) -> Self {
        self.git = git;
        self
    }

    /// Schedule a push `PUSH_DEBOUNCE` from now. Successive saves reset the
    /// timer so a burst of edits collapses into one push.
    pub fn schedule_push(&mut self) {
        self.push_due = Some(Instant::now() + PUSH_DEBOUNCE);
    }

    /// Fire a push synchronously, regardless of the debounce timer. Used on
    /// `:wq` so the user doesn't hit "quit" and lose the pending push.
    pub fn flush_push_now(&mut self) {
        self.push_due = None;
        self.try_push();
    }

    fn try_push(&mut self) {
        let Some(git) = self.git.clone() else {
            return;
        };
        match git.push_force_with_lease() {
            Ok(()) => {
                self.sync_state = SyncState::Idle;
                self.last_synced = Some(Local::now());
                self.note_success("pushed");
            }
            Err(e) => {
                let msg = format!("{e}");
                // A very light heuristic — the real world has dozens of
                // ways `git push` can fail. "offline"-ish is a nicer
                // default than "push failed" for the common case.
                self.sync_state = if looks_offline(&msg) {
                    SyncState::Offline
                } else {
                    SyncState::PushFailed
                };
                self.set_error(format!("push failed: {msg}"));
            }
        }
    }

    // --- Notifications ----------------------------------------------------

    /// Push a neutral informational message. Shows in the status line for
    /// `TRANSIENT_LIFETIME` and in `:messages` forever (until the cap).
    pub fn note_info(&mut self, text: impl Into<String>) {
        self.emit_transient(StatusKind::Info, text.into());
    }

    /// Success feedback (`✓ …`, green). Same lifecycle as `note_info`.
    pub fn note_success(&mut self, text: impl Into<String>) {
        let s = format!("✓ {}", text.into());
        self.emit_transient(StatusKind::Success, s);
    }

    /// Non-fatal warning (`⚠ …`, yellow). Same lifecycle as `note_info`.
    pub fn note_warn(&mut self, text: impl Into<String>) {
        let s = format!("⚠ {}", text.into());
        self.emit_transient(StatusKind::Warn, s);
    }

    /// Record an error on the sticky banner and in the rolling log. Errors
    /// stay until the user hits `Esc` — they don't fade on a timer.
    pub fn set_error(&mut self, text: impl Into<String>) {
        let s: String = text.into();
        self.push_message(format!("[!] {s}"));
        self.sticky_error = Some(s);
        // A new error supersedes any ambient success/info overlay.
        self.transient = None;
    }

    fn emit_transient(&mut self, kind: StatusKind, text: String) {
        self.push_message(text.clone());
        self.sticky_error = None;
        self.transient = Some(StatusMsg {
            kind,
            text,
            at: Instant::now(),
        });
    }

    fn push_message(&mut self, s: String) {
        if self.messages.len() >= MESSAGES_CAP {
            self.messages.pop_front();
        }
        self.messages.push_back(s);
    }

    pub fn open_messages(&mut self) {
        self.modal = Some(Modal::Messages);
    }
    pub fn open_help(&mut self) {
        self.modal = Some(Modal::Help);
    }

    // --- Key dispatch -----------------------------------------------------

    pub fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // Ctrl-C is the universal `:q` alias (`SPEC.md §9`). Goes through
        // the dirty-check path so the user isn't surprised by data loss.
        if ctrl && key.code == KeyCode::Char('c') {
            self.run_command(Cmd::Quit { bang: false });
            return;
        }
        // Ctrl-S is the `:w` alias.
        if ctrl && key.code == KeyCode::Char('s') {
            self.run_command(Cmd::Write { bang: false });
            return;
        }

        // Command bar has full priority when open.
        if self.cmdline.is_some() {
            self.on_key_cmdline(key);
            return;
        }

        // Modal (`:messages` / `:help`) swallows all input except Esc.
        if self.modal.is_some() {
            if key.code == KeyCode::Esc {
                self.modal = None;
            }
            return;
        }

        // Layered-dismiss Esc (`SPEC.md §7`):
        //   1. cmdline (handled above)
        //   2. sticky error banner
        //   3. Browse/Edit → Calendar
        //   4. otherwise no-op
        if key.code == KeyCode::Esc {
            if self.sticky_error.take().is_some() {
                return;
            }
            if matches!(self.focus, Focus::Browse | Focus::Edit) {
                self.focus = Focus::Calendar;
            }
            return;
        }

        // `:` opens the command bar from Calendar or Browse. In Edit it's a
        // literal colon (spec'd: "does not open command bar").
        if key.code == KeyCode::Char(':')
            && !ctrl
            && matches!(self.focus, Focus::Calendar | Focus::Browse)
        {
            self.cmdline = Some(String::new());
            return;
        }

        match self.focus {
            Focus::Calendar => self.on_key_calendar(key),
            Focus::Browse => self.on_key_browse(key),
            Focus::Edit => self.on_key_edit(key),
        }
    }

    fn on_key_cmdline(&mut self, key: KeyEvent) {
        let input = self
            .cmdline
            .as_mut()
            .expect("cmdline is Some in this branch");
        match key.code {
            KeyCode::Esc => {
                self.cmdline = None;
            }
            KeyCode::Enter => {
                let text = self.cmdline.take().expect("cmdline is Some");
                self.submit_cmdline(&text);
            }
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Char(c) => {
                // Ctrl-modifier chars (e.g. Ctrl-U) are caught above for
                // Ctrl-S / Ctrl-C; any remaining Ctrl-letter falls through
                // here and we ignore to avoid surprising inserts.
                if !key.modifiers.contains(KeyModifiers::CONTROL) {
                    input.push(c);
                }
            }
            _ => {}
        }
    }

    fn submit_cmdline(&mut self, text: &str) {
        match commands::parse(text) {
            Ok(cmd) => self.run_command(cmd),
            Err(e) => self.set_error(format!("{e}")),
        }
    }

    /// Execute a command, trapping errors into the sticky banner.
    pub fn run_command(&mut self, cmd: Cmd) {
        if let Err(e) = commands::execute(cmd, self) {
            self.set_error(format!("{e}"));
        }
    }

    // --- Calendar focus ---------------------------------------------------

    fn on_key_calendar(&mut self, key: KeyEvent) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Enter => self.enter_browse(),
            KeyCode::Char('i') => self.enter_edit_from_calendar(),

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
        {
            let buf = self.buffers.ensure(self.selected, &self.journal);
            if has_entry {
                buf.move_to_end();
            } else {
                buf.cursor = CursorPos::default();
            }
        }
        // Freshly empty buffers get a new prompt on each Edit entry — per
        // `SPEC.md §11` a repeat visit to an untouched empty date may show
        // a different prompt, a small bit of variety.
        if !has_entry {
            self.buffers.refresh_prompt_if_empty(self.selected);
        }
        self.focus = Focus::Edit;
    }

    // --- Browse focus -----------------------------------------------------

    fn on_key_browse(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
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

    // --- Edit focus -------------------------------------------------------

    fn on_key_edit(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Left => self.with_buffer(|b| b.move_left()),
            KeyCode::Right => self.with_buffer(|b| b.move_right()),
            KeyCode::Up => self.with_buffer(|b| b.move_up()),
            KeyCode::Down => self.with_buffer(|b| b.move_down()),
            KeyCode::Home if ctrl => self.with_buffer(|b| b.move_buffer_start()),
            KeyCode::End if ctrl => self.with_buffer(|b| b.move_buffer_end()),
            KeyCode::Home => self.with_buffer(|b| b.move_line_start()),
            KeyCode::End => self.with_buffer(|b| b.move_line_end()),

            KeyCode::Enter => self.with_buffer(|b| b.insert_newline()),
            KeyCode::Backspace => self.with_buffer(|b| b.backspace()),
            KeyCode::Delete => self.with_buffer(|b| b.delete_forward()),
            KeyCode::Tab => self.with_buffer(|b| b.insert_char('\t')),
            KeyCode::Char(c) if !ctrl => self.with_buffer(move |b| b.insert_char(c)),

            _ => {}
        }
    }

    fn with_buffer<F: FnOnce(&mut crate::buffers::Buffer)>(&mut self, f: F) {
        let buf = self.buffers.ensure(self.selected, &self.journal);
        f(buf);
    }

    pub fn tick(&mut self) {
        if let Some(due) = self.push_due {
            if Instant::now() >= due {
                self.push_due = None;
                self.try_push();
            }
        }
        if let Some(msg) = &self.transient {
            if msg.at.elapsed() >= TRANSIENT_LIFETIME {
                self.transient = None;
            }
        }
    }
}

/// Heuristic: does this git error message look like a network/auth failure
/// the user should simply retry later? Keeps the status line's "offline"
/// signal from being misleading.
fn looks_offline(msg: &str) -> bool {
    let m = msg.to_lowercase();
    ["could not resolve host", "network is unreachable", "connection refused", "timed out", "no route to host"]
        .iter()
        .any(|needle| m.contains(needle))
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
