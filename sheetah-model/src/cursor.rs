//! Plain-text cursor math shared by every notes frontend.
//!
//! Positions are `(line, column)` pairs counted in characters, never bytes, so multi-byte text
//! behaves. Frontends map input to [`CursorMovement`] commands and render from the same values;
//! the session owns the cursor and selection, keeping every frontend in sync.

use std::ops::Range;

/// One position in a note draft: the line index and the character column within it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cursor {
    pub line: usize,
    pub column: usize,
}

/// One cursor movement command. Frontends send these; the session applies them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CursorMovement {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    DocumentStart,
    DocumentEnd,
}

/// Lines of `draft`, split on `\n` so a trailing newline yields a final empty line.
fn lines(draft: &str) -> Vec<&str> {
    draft.split('\n').collect()
}

#[cfg(test)]
pub fn line_count(draft: &str) -> usize {
    lines(draft).len()
}

#[cfg(test)]
pub fn line_length(draft: &str, line: usize) -> usize {
    lines(draft)
        .get(line)
        .map_or(0, |text| text.chars().count())
}

/// Clamp a position to the lines and columns that exist in `draft`.
pub fn clamp_cursor(draft: &str, cursor: Cursor) -> Cursor {
    let lines = lines(draft);
    let line = cursor.line.min(lines.len().saturating_sub(1));
    let column = cursor.column.min(lines[line].chars().count());
    Cursor { line, column }
}

/// Apply one movement to `cursor`; the result is always clamped to `draft`.
pub fn move_cursor(draft: &str, cursor: Cursor, movement: CursorMovement) -> Cursor {
    let current = clamp_cursor(draft, cursor);
    let lines = lines(draft);
    let line_length = |line: usize| lines.get(line).map_or(0, |text| text.chars().count());

    match movement {
        CursorMovement::Left => {
            if current.column > 0 {
                Cursor {
                    line: current.line,
                    column: current.column - 1,
                }
            } else if current.line > 0 {
                Cursor {
                    line: current.line - 1,
                    column: line_length(current.line - 1),
                }
            } else {
                current
            }
        }
        CursorMovement::Right => {
            if current.column < line_length(current.line) {
                Cursor {
                    line: current.line,
                    column: current.column + 1,
                }
            } else if current.line + 1 < lines.len() {
                Cursor {
                    line: current.line + 1,
                    column: 0,
                }
            } else {
                current
            }
        }
        CursorMovement::Up => clamp_cursor(
            draft,
            Cursor {
                line: current.line.saturating_sub(1),
                column: current.column,
            },
        ),
        CursorMovement::Down => clamp_cursor(
            draft,
            Cursor {
                line: current.line + 1,
                column: current.column,
            },
        ),
        CursorMovement::LineStart => Cursor {
            line: current.line,
            column: 0,
        },
        CursorMovement::LineEnd => Cursor {
            line: current.line,
            column: line_length(current.line),
        },
        CursorMovement::DocumentStart => Cursor::default(),
        CursorMovement::DocumentEnd => clamp_cursor(
            draft,
            Cursor {
                line: usize::MAX,
                column: usize::MAX,
            },
        ),
    }
}

/// Byte offset for a character offset. Offsets past the end map to the end of `text`.
pub fn byte_offset(text: &str, char_index: usize) -> usize {
    if char_index == 0 {
        return 0;
    }
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// The character offset of `cursor` within `draft`. Newlines count as one character each.
pub fn char_offset(draft: &str, cursor: Cursor) -> usize {
    let cursor = clamp_cursor(draft, cursor);
    let mut offset = 0;
    for (index, line) in lines(draft).iter().enumerate() {
        if index == cursor.line {
            return offset + cursor.column;
        }
        offset += line.chars().count() + 1;
    }
    offset
}

/// The cursor for a character offset; offsets past the end clamp to the document end.
pub fn cursor_for_char_offset(draft: &str, offset: usize) -> Cursor {
    let mut remaining = offset.min(draft.chars().count());
    for (index, line) in lines(draft).iter().enumerate() {
        let length = line.chars().count();
        if remaining <= length {
            return Cursor {
                line: index,
                column: remaining,
            };
        }
        remaining -= length + 1;
    }
    Cursor::default()
}

/// The ordered character range between two cursors, regardless of direction.
pub fn selection_range(draft: &str, anchor: Cursor, head: Cursor) -> Range<usize> {
    let start = char_offset(draft, anchor);
    let end = char_offset(draft, head);
    if start <= end { start..end } else { end..start }
}
