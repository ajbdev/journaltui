//! Central application state. Phase 0: the barest minimum.
//!
//! Later phases populate this with the Journal, BufferMap, focus state, and the
//! rest of what `PLAN.md §3` lays out. For now we only need a quit flag so the
//! main loop has something to read.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub struct App {
    pub should_quit: bool,
}

impl App {
    pub fn new() -> Self {
        Self { should_quit: false }
    }

    /// Phase 0 key handling: `q`, `Esc`, and `Ctrl-C` quit. Everything else
    /// is a no-op. This is deliberately minimal — richer dispatch arrives
    /// with `Focus` in Phase 3.
    pub fn on_key(&mut self, key: KeyEvent) {
        match (key.modifiers, key.code) {
            (_, KeyCode::Char('q')) => self.should_quit = true,
            (_, KeyCode::Esc) => self.should_quit = true,
            (m, KeyCode::Char('c')) if m.contains(KeyModifiers::CONTROL) => {
                self.should_quit = true;
            }
            _ => {}
        }
    }

    /// Called every main-loop tick (~100ms). Phase 0 has nothing to do here;
    /// later phases run the push debouncer and fade transient status messages.
    pub fn tick(&mut self) {}
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}
