//! Parse/render roundtrip against the canonical fixture.
//!
//! The fixture at `tests/fixtures/journal_typical.md` is written in canonical
//! form, so `render(parse(fixture)) == fixture` byte-for-byte. We also verify
//! `parse(render(parse(fixture))) == parse(fixture)` for full idempotence.

use std::fs;

use journaltui::journal::{parse_text, render};
use pretty_assertions::assert_eq;

const FIXTURE: &str = "tests/fixtures/journal_typical.md";

#[test]
fn fixture_roundtrips_byte_for_byte() {
    let text = fs::read_to_string(FIXTURE).expect("read fixture");
    let entries = parse_text(&text).expect("parse fixture");
    let rendered = render(&entries);
    assert_eq!(
        rendered, text,
        "render(parse(fixture)) must equal fixture byte-for-byte"
    );
}

#[test]
fn fixture_parse_is_idempotent_after_render() {
    let text = fs::read_to_string(FIXTURE).expect("read fixture");
    let entries1 = parse_text(&text).expect("parse fixture");
    let rendered = render(&entries1);
    let entries2 = parse_text(&rendered).expect("re-parse");
    assert_eq!(entries1, entries2);
}
