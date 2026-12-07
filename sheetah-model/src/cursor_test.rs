use crate::cursor::{
    Cursor, CursorMovement, byte_offset, char_offset, clamp_cursor, cursor_for_char_offset,
    line_count, line_length, move_cursor, selection_range,
};

/// Cursor positions are (line, column) pairs counted in characters, so multi-byte text and
/// drafts with trailing newlines behave. Line 2 below is the empty line after a trailing `\n`.
const DRAFT: &str = "ab\ncdé\n";

#[test]
fn clamps_positions_to_existing_lines_and_columns() {
    assert_eq!(
        clamp_cursor(
            DRAFT,
            Cursor {
                line: 99,
                column: 99
            }
        ),
        Cursor { line: 2, column: 0 }
    );
    assert_eq!(
        clamp_cursor(
            DRAFT,
            Cursor {
                line: 1,
                column: 99
            }
        ),
        Cursor { line: 1, column: 3 }
    );
    assert_eq!(
        clamp_cursor("", Cursor { line: 1, column: 4 }),
        Cursor { line: 0, column: 0 }
    );
}

#[test]
fn line_helpers_count_characters_and_trailing_newlines() {
    assert_eq!(line_count(DRAFT), 3);
    assert_eq!(line_length(DRAFT, 0), 2);
    assert_eq!(line_length(DRAFT, 1), 3);
    assert_eq!(line_length(DRAFT, 2), 0);
    assert_eq!(line_length(DRAFT, 99), 0);
}

#[test]
fn horizontal_movement_wraps_across_lines() {
    let start = Cursor { line: 1, column: 0 };
    assert_eq!(
        move_cursor(DRAFT, start, CursorMovement::Left),
        Cursor { line: 0, column: 2 }
    );
    assert_eq!(
        move_cursor(DRAFT, Cursor { line: 0, column: 2 }, CursorMovement::Right),
        Cursor { line: 1, column: 0 }
    );
    // The document edges are sticky.
    assert_eq!(
        move_cursor(DRAFT, Cursor { line: 0, column: 0 }, CursorMovement::Left),
        Cursor { line: 0, column: 0 }
    );
    assert_eq!(
        move_cursor(DRAFT, Cursor { line: 2, column: 0 }, CursorMovement::Right),
        Cursor { line: 2, column: 0 }
    );
}

#[test]
fn vertical_movement_and_jumps_clamp_to_their_line() {
    assert_eq!(
        move_cursor(DRAFT, Cursor { line: 2, column: 0 }, CursorMovement::Up),
        Cursor { line: 1, column: 0 }
    );
    // A column past the target line's length clamps to its end.
    assert_eq!(
        move_cursor(DRAFT, Cursor { line: 1, column: 3 }, CursorMovement::Down),
        Cursor { line: 2, column: 0 }
    );
    assert_eq!(
        move_cursor(
            DRAFT,
            Cursor { line: 0, column: 1 },
            CursorMovement::LineEnd
        ),
        Cursor { line: 0, column: 2 }
    );
    assert_eq!(
        move_cursor(
            DRAFT,
            Cursor { line: 1, column: 2 },
            CursorMovement::LineStart
        ),
        Cursor { line: 1, column: 0 }
    );
    assert_eq!(
        move_cursor(
            DRAFT,
            Cursor { line: 1, column: 2 },
            CursorMovement::DocumentStart
        ),
        Cursor { line: 0, column: 0 }
    );
    assert_eq!(
        move_cursor(
            DRAFT,
            Cursor { line: 0, column: 1 },
            CursorMovement::DocumentEnd
        ),
        Cursor { line: 2, column: 0 }
    );
}

#[test]
fn char_offsets_round_trip_through_cursors() {
    for offset in 0..=DRAFT.chars().count() {
        assert_eq!(
            char_offset(DRAFT, cursor_for_char_offset(DRAFT, offset)),
            offset
        );
    }
    // Offsets past the end clamp to the document end.
    assert_eq!(
        cursor_for_char_offset(DRAFT, 999),
        Cursor { line: 2, column: 0 }
    );
    // A newline sits between its lines: offset 2 is the end of line 0, offset 3 the start of line 1.
    assert_eq!(char_offset(DRAFT, Cursor { line: 0, column: 2 }), 2);
    assert_eq!(char_offset(DRAFT, Cursor { line: 1, column: 0 }), 3);
}

#[test]
fn byte_offsets_split_only_at_utf8_boundaries() {
    let text = "aéx";
    assert_eq!(byte_offset(text, 0), 0);
    assert_eq!(byte_offset(text, 1), 1);
    assert_eq!(byte_offset(text, 2), 3);
    assert_eq!(byte_offset(text, 3), 4);
    assert_eq!(byte_offset(text, 99), text.len());
}

#[test]
fn selection_ranges_are_ordered_char_offsets() {
    assert_eq!(
        selection_range(
            DRAFT,
            Cursor { line: 1, column: 1 },
            Cursor { line: 0, column: 1 }
        ),
        1..4
    );
    assert_eq!(
        selection_range(
            DRAFT,
            Cursor { line: 0, column: 1 },
            Cursor { line: 1, column: 1 }
        ),
        1..4
    );
    // An anchor on the cursor is an empty selection.
    assert_eq!(
        selection_range(
            DRAFT,
            Cursor { line: 1, column: 0 },
            Cursor { line: 1, column: 0 }
        ),
        3..3
    );
}
