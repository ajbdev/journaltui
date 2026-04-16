//! journaltui — personal journal TUI with auto-managed git history.
//!
//! See `SPEC.md` for the agreed behavior and `PLAN.md` for the implementation
//! roadmap.
//!
//! `src/main.rs` is a thin wrapper around this library; integration tests in
//! `tests/` consume it as an external crate.

pub mod app;
pub mod buffers;
pub mod cli;
pub mod commands;
pub mod config;
pub mod git;
pub mod journal;
pub mod prompts;
pub mod ui;
