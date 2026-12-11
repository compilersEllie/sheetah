//! Reusable Markdown editor pieces: pure scanning + rendering helpers.
//! Kept out of `sheetah-parallax` so shells stay slim and these can be
//! tested extensively on the host.

pub use sheetah_model::frontend::MarkdownSpan;

/// A GFM table `|`-row line that is just dashes/colons/space: the divider.
pub fn is_table_divider(line: &str) -> bool {
    let mut saw_dash = false;
    let body = line.trim().trim_start_matches('|').trim_end_matches('|');
    for ch in body.chars() {
        match ch {
            '-' => saw_dash = true,
            '|' | ' ' | ':' => {}
            _ => return false,
        }
    }
    saw_dash
}

/// Cells' inline spans as plain text (inline styling inside cells is a
/// known follow-up).
pub fn cell_plain(cell: &[MarkdownSpan]) -> String {
    cell.iter().map(|span| span.text.as_str()).collect()
}

/// Cells in `column` that are non-blank and can't parse as `kind`,
/// returning `(row, current_text)` per invalid cell. Blank cells are
/// allowed. (Conversion in-flight error scanning.)
pub fn invalid_cells_for_kind(
    cells: &[Vec<String>],
    column: usize,
    kind: sheetah_model::frontend::ColumnKind,
) -> Vec<(usize, String)> {
    let mut invalid = Vec::new();
    for (row_ix, row) in cells.iter().enumerate() {
        let Some(cell) = row.get(column) else {
            continue;
        };
        if cell.trim().is_empty() {
            continue;
        }
        let parsed = sheetah_model::frontend::parse_for(kind, cell.trim())
            .or_else(|_| sheetah_model::frontend::parse_for(kind, cell));
        if parsed.is_err() {
            invalid.push((row_ix, cell.clone()));
        }
    }
    invalid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_divider_lines_are_recognised() {
        assert!(is_table_divider("|---|---|"));
        assert!(is_table_divider("| --- | :---: | ---: |"));
        assert!(is_table_divider("---|---"));
        assert!(!is_table_divider("| a | b |"));
        assert!(!is_table_divider("| --- | b |"));
        assert!(!is_table_divider(""));
    }

    #[test]
    fn invalid_cells_for_kind_flags_non_blank_unparseable_cells() {
        let cells = vec![
            vec!["1".to_string(), "a".to_string()],
            vec!["x".to_string(), "1".to_string()],
            vec!["  ".to_string(), "b".to_string()],
            vec!["2.5".to_string(), "c".to_string()],
        ];
        let integer =
            sheetah_model::frontend::ColumnKind::Number(sheetah_model::frontend::NumberKind::I32);
        let invalid = invalid_cells_for_kind(&cells, 0, integer);
        let rows: Vec<usize> = invalid.iter().map(|(r, _)| *r).collect();
        assert!(rows.contains(&1));
        assert!(!rows.contains(&2));
        assert!(rows.contains(&3));
        assert!(invalid_cells_for_kind(&cells, 99, integer).is_empty());
    }
}
