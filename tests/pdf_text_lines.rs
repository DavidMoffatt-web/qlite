//! How a PDF page's text lines are joined back into paragraphs for copying
//! (`page_stack::line_joins`), on line boxes laid out like a typical page.

use qlite::documents::{page_stack::{line_joins, TextLine}, Wrapped};

/// A 10 pt line whose top is `top` points up the page, running from `left` to `right`.
fn line(left: f32, top: f32, right: f32) -> TextLine {
    TextLine { left, top, right, bottom: top - 10.0, hyphen: false }
}

fn hyphen(l: TextLine) -> TextLine {
    TextLine { hyphen: true, ..l }
}

#[test]
fn wrapped_lines_join_and_a_short_last_line_ends_the_paragraph() {
    let lines = [
        line(72.0, 700.0, 520.0),
        line(72.0, 687.0, 518.0),
        line(72.0, 674.0, 300.0), // short: last line of the paragraph
        line(72.0, 661.0, 521.0), // next paragraph, no gap between them
        line(72.0, 648.0, 400.0),
    ];
    assert_eq!(line_joins(&lines), [Wrapped::No, Wrapped::Space, Wrapped::Space, Wrapped::No, Wrapped::Space]);
}

#[test]
fn a_paragraph_gap_or_an_indent_starts_a_new_paragraph() {
    let lines = [
        line(72.0, 700.0, 520.0),
        line(72.0, 687.0, 520.0),
        line(72.0, 660.0, 520.0), // 17 pt gap above: new paragraph
        line(72.0, 647.0, 520.0),
        line(100.0, 634.0, 520.0), // indented: new paragraph
        line(72.0, 621.0, 520.0),  // continues the indented one
    ];
    assert_eq!(line_joins(&lines), [Wrapped::No, Wrapped::Space, Wrapped::No, Wrapped::Space, Wrapped::No, Wrapped::Space]);
}

#[test]
fn a_heading_stays_on_its_own_line() {
    let heading = TextLine { left: 72.0, top: 740.0, right: 520.0, bottom: 722.0, hyphen: false };
    let lines = [heading, line(72.0, 718.0, 520.0), line(72.0, 705.0, 520.0)];
    assert_eq!(line_joins(&lines), [Wrapped::No, Wrapped::No, Wrapped::Space]);
}

#[test]
fn a_word_split_by_a_hyphen_joins_without_it() {
    let lines = [hyphen(line(72.0, 700.0, 520.0)), line(72.0, 687.0, 400.0)];
    assert_eq!(line_joins(&lines), [Wrapped::No, Wrapped::Hyphen]);
}

#[test]
fn a_second_column_is_not_joined_to_the_first() {
    // The first column's last line, then the top of the second column.
    let lines = [line(72.0, 120.0, 290.0), line(320.0, 700.0, 540.0), line(320.0, 687.0, 540.0)];
    assert_eq!(line_joins(&lines), [Wrapped::No, Wrapped::No, Wrapped::Space]);
}
