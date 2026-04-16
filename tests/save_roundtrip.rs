//! End-to-end save flow: load an existing journal, apply edits via the
//! buffer map, save through the real atomic-write pipeline, then reopen and
//! compare against an expected canonical form.
//!
//! Covers the Phase 6 contract from `PLAN.md §9`:
//!   - `:w` flushes dirty buffers into `Journal.entries` and persists.
//!   - Empty-body buffers delete the entry.
//!   - A save updates `mtime` so an immediate follow-up save succeeds.
//!   - `:w!` bypasses the mtime guard.

use std::fs;

use chrono::NaiveDate;
use journaltui::buffers::BufferMap;
use journaltui::journal::{parse_text, render, Journal};
use pretty_assertions::assert_eq;
use tempfile::tempdir;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

#[test]
fn save_writes_new_entry_atomically_and_reloads_clean() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("journal.md");
    fs::write(
        &path,
        "## Tuesday March 31st, 2026\n\nfirst body\n",
    )
    .unwrap();

    let mut journal = Journal::load(&path).expect("load initial");
    let mut buffers = BufferMap::new();

    // Edit the existing entry.
    let buf = buffers.ensure(d(2026, 3, 31), &journal);
    buf.move_to_end();
    buf.insert_str(" + revision");
    assert!(buf.dirty());

    // Create a brand-new entry on a different date.
    let new_date = d(2026, 3, 15);
    let new_buf = buffers.ensure(new_date, &journal);
    new_buf.insert_str("new entry body");

    // Apply to journal, save, re-baseline (mirroring `commands::save_all`).
    for date in [d(2026, 3, 31), new_date] {
        let body = buffers.ensure(date, &journal).to_body();
        journal.apply_entry(date, body);
    }
    journal.save().expect("save");
    buffers.mark_all_saved();

    // Buffers are no longer dirty.
    assert_eq!(buffers.dirty_count(), 0);

    // Reload from disk: both entries present with expected bodies, newest
    // first.
    let reread = fs::read_to_string(&path).unwrap();
    let entries = parse_text(&reread).expect("reparse");
    assert_eq!(
        entries.get(&d(2026, 3, 31)).unwrap().body,
        "first body + revision"
    );
    assert_eq!(entries.get(&new_date).unwrap().body, "new entry body");
    // Roundtrip invariant survives the save.
    assert_eq!(render(&entries), reread);
}

#[test]
fn saving_an_emptied_buffer_deletes_the_entry() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("journal.md");
    fs::write(
        &path,
        "## Tuesday March 31st, 2026\n\nkeep me\n",
    )
    .unwrap();

    let mut journal = Journal::load(&path).unwrap();
    let mut buffers = BufferMap::new();

    // Erase the entry's body via the buffer.
    let buf = buffers.ensure(d(2026, 3, 31), &journal);
    buf.move_to_end();
    while buf.dirty() || !buf.lines.iter().all(String::is_empty) {
        buf.backspace();
        if buf.lines.len() == 1 && buf.lines[0].is_empty() {
            break;
        }
    }
    assert!(buf.dirty());

    let body = buffers.ensure(d(2026, 3, 31), &journal).to_body();
    journal.apply_entry(d(2026, 3, 31), body);
    journal.save().unwrap();
    buffers.mark_all_saved();

    let reread = fs::read_to_string(&path).unwrap();
    let entries = parse_text(&reread).unwrap();
    assert!(entries.is_empty(), "expected empty journal, got {entries:?}");
}

#[test]
fn mtime_mismatch_blocks_save_unless_bang() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("journal.md");
    fs::write(
        &path,
        "## Tuesday March 31st, 2026\n\nbody\n",
    )
    .unwrap();

    let mut journal = Journal::load(&path).unwrap();

    // External edit: rewrite the file with different content and a newer
    // mtime.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(
        &path,
        "## Tuesday March 31st, 2026\n\nbody\n\n## Wednesday April 1st, 2026\n\nfoot\n",
    )
    .unwrap();

    assert!(journal.check_mtime_unchanged().is_err());

    // `:w!` path — skip the guard and overwrite. Our in-memory journal only
    // has the original entry, so the external addition is lost (documented
    // behavior; the user chose to overwrite).
    journal.save().expect("save with no guard should succeed");
    let reread = fs::read_to_string(&path).unwrap();
    let entries = parse_text(&reread).unwrap();
    assert_eq!(entries.len(), 1);
}

#[test]
fn reload_replaces_in_memory_state() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("journal.md");
    fs::write(&path, "## Tuesday March 31st, 2026\n\none\n").unwrap();

    let mut journal = Journal::load(&path).unwrap();

    fs::write(
        &path,
        "## Tuesday March 31st, 2026\n\none\n\n## Wednesday April 1st, 2026\n\ntwo\n",
    )
    .unwrap();

    journal.reload().unwrap();
    assert_eq!(journal.entries.len(), 2);
}
