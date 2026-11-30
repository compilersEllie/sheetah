//! Pure rendering and presentation helpers. These contain no persistence or domain mutations.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::{
        Block, Borders, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState,
    },
};
use sheetah_model::{schema::ColumnKind, session::SpreadsheetState, table::TableId};

pub fn draw(frame: &mut Frame, state: &SpreadsheetState) {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(frame.area());

    frame.render_widget(
        Paragraph::new(status_line(state)).style(Style::default().fg(Color::Yellow)),
        vertical[0],
    );

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(24), Constraint::Min(0)])
        .split(vertical[1]);
    draw_tables(frame, state, body[0]);
    draw_grid(frame, state, body[1]);

    if let Some(prompt) = delete_prompt(state) {
        let area = Rect {
            x: body[1].x,
            y: body[1].bottom().saturating_sub(2),
            width: body[1].width,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(prompt).style(Style::default().fg(Color::Red)),
            area,
        );
    }
    draw_column_editor(frame, state, body[1]);

    frame.render_widget(Paragraph::new(help_line()), vertical[2]);
}

fn draw_tables(frame: &mut Frame, state: &SpreadsheetState, area: Rect) {
    let items = state.tables.iter().map(|table| {
        ListItem::new(table.name.clone()).style(if Some(table.id) == state.table_id {
            Style::default()
                .fg(Color::Black)
                .bg(Color::White)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        })
    });
    let list = List::new(items).block(
        Block::default()
            .title(" Tables ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Blue)),
    );
    let mut list_state = ListState::default();
    list_state.select(
        state
            .tables
            .iter()
            .position(|table| Some(table.id) == state.table_id),
    );
    frame.render_stateful_widget(list, area, &mut list_state);
}

fn draw_grid(frame: &mut Frame, state: &SpreadsheetState, area: Rect) {
    let columns = state.cells.first().map_or(0, Vec::len);
    let header = Row::new((0..columns).map(|column| {
        let cell = Cell::from(state.column_heading(column as u32));
        if state.selected_column() == column as u32 {
            cell.style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            cell.style(Style::default().fg(Color::Cyan))
        }
    }));
    let rows = state.cells.iter().enumerate().map(|(row, values)| {
        Row::new(values.iter().enumerate().map(|(column, _)| {
            let text = cell_text(state, column as u32, row as u32);
            if state.is_selected(column as u32, row as u32) {
                Cell::from(text).style(
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::White)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Cell::from(text)
            }
        }))
    });
    let widths = column_widths(state, area.width.saturating_sub(2))
        .into_iter()
        .map(Constraint::Length);
    let table = Table::new(rows, widths)
        .header(header)
        .block(Block::default().title(" Grid ").borders(Borders::ALL));
    let mut table_state = TableState::default();
    table_state.select(Some(state.selected_row() as usize));
    frame.render_stateful_widget(table, area, &mut table_state);
}

/// Desired column widths: wide enough for the heading or the largest cell, capped so one long value
/// cannot hide every other column. If the total exceeds the available width, shrink the widest
/// columns first down to a one-character minimum (scrollbars will be added separately).
pub fn column_widths(state: &SpreadsheetState, available: u16) -> Vec<u16> {
    let columns = state.cells.first().map_or(0, Vec::len);
    if columns == 0 {
        return Vec::new();
    }
    let mut widths: Vec<u16> = (0..columns)
        .map(|column| {
            let heading = state
                .column_heading(column as u32)
                .lines()
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0);
            let value = state
                .cells
                .iter()
                .enumerate()
                .map(|(row, _)| {
                    state
                        .displayed_cell(column as u32, row as u32)
                        .chars()
                        .count()
                })
                .max()
                .unwrap_or(0);
            (heading.max(value) + 2).clamp(10, 32) as u16
        })
        .collect();
    let minimum = (available / columns as u16).max(1);
    let mut excess = widths.iter().sum::<u16>().saturating_sub(available);
    while excess > 0 {
        let Some(widest) = widths
            .iter()
            .enumerate()
            .filter(|(_, width)| **width > minimum)
            .max_by_key(|(_, width)| **width)
            .map(|(index, _)| index)
        else {
            break;
        };
        widths[widest] -= 1;
        excess -= 1;
    }
    widths
}

pub fn status_line(state: &SpreadsheetState) -> String {
    format!("Sheetah — {} — {}", state.active_table_name(), state.status)
}

pub fn help_line() -> &'static str {
    "↑↓←→ move  Enter edit  e column  n new  r rename  d delete  a row  c col  s save  [ ] switch  q quit"
}

/// The column-heading editor is a name text field plus a keyboard-driven type dropdown.
pub fn column_editor_lines(state: &SpreadsheetState) -> Option<Vec<String>> {
    let editor = state.column_editor.as_ref()?;
    let mut lines = vec![
        format!(
            "Column {} — name: {}",
            state.column_name(editor.column),
            editor.name
        ),
        format!("Type: ‹ {} ›", editor.kind().label()),
        "Type options:".to_string(),
    ];
    lines.extend(ColumnKind::OPTIONS.iter().enumerate().map(|(index, kind)| {
        let marker = if index == editor.kind_index { ">" } else { " " };
        format!("{marker} {}", kind.label())
    }));
    lines.push("↑↓ choose type  Enter save  Esc cancel".to_string());
    Some(lines)
}

fn draw_column_editor(frame: &mut Frame, state: &SpreadsheetState, area: Rect) {
    let Some(lines) = column_editor_lines(state) else {
        return;
    };
    let width = area.width.saturating_sub(4).min(48);
    let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    if width < 20 || height == 0 {
        return;
    }
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines.join("\n")).block(
            Block::default()
                .title(" Column ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow)),
        ),
        popup,
    );
}

/// Presentation helper delegating to the shared draft/display rule.
pub fn cell_text(state: &SpreadsheetState, column: u32, row: u32) -> String {
    state.displayed_cell(column, row)
}

pub fn delete_prompt(state: &SpreadsheetState) -> Option<String> {
    let id = state.pending_delete?;
    let name = state
        .tables
        .iter()
        .find(|table| table.id == id)
        .map_or("this table", |table| table.name.as_str());
    Some(format!("Delete '{name}'? y = confirm, n/Esc = cancel"))
}

/// Wrap around the table list in the requested direction.
pub fn adjacent_table(state: &SpreadsheetState, direction: i32) -> Option<TableId> {
    if state.tables.is_empty() {
        return None;
    }
    let current = state
        .tables
        .iter()
        .position(|table| Some(table.id) == state.table_id)?;
    let length = state.tables.len() as i32;
    let next = (current as i32 + direction).rem_euclid(length) as usize;
    state.tables.get(next).map(|table| table.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheetah_model::{
        backend::TableSummary,
        editor::{Index, Pos},
        schema::{ColumnKind, ColumnSchema},
        session::ColumnEditor,
        table::TableId,
    };

    fn state() -> SpreadsheetState {
        SpreadsheetState {
            tables: vec![
                TableSummary {
                    id: TableId::new(1),
                    name: "Budget".to_string(),
                },
                TableSummary {
                    id: TableId::new(2),
                    name: "Notes".to_string(),
                },
            ],
            table_id: Some(TableId::new(1)),
            cells: vec![vec!["0".to_string(), "hello".to_string()]],
            selected: Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            draft: String::new(),
            editing: false,
            rename_draft: String::new(),
            renaming: false,
            pending_delete: None,
            status: "ready".to_string(),
            next_field_id: 5,
            column_field_ids: vec![1, 2],
            column_names: vec!["Amount".to_string(), "Note".to_string()],
            column_schemas: vec![
                ColumnSchema::default(),
                ColumnSchema::manual(ColumnKind::Text),
            ],
            column_editor: None,
        }
    }

    #[test]
    fn status_line_shows_active_table_and_status() {
        assert_eq!(status_line(&state()), "Sheetah — Budget — ready");
    }

    #[test]
    fn headings_include_each_column_name_and_schema() {
        let state = state();
        assert_eq!(state.column_heading(0), "Amount · text");
        assert_eq!(state.column_heading(1), "Note · text (manual)");
    }

    #[test]
    fn column_widths_fit_the_available_space_and_keep_a_minimum() {
        let mut state = state();
        state.cells[0][1] = "x".repeat(60);
        assert_eq!(column_widths(&state, 100), vec![15, 32]);
        assert_eq!(column_widths(&state, 15), vec![8, 7]);
    }

    #[test]
    fn column_editor_shows_the_name_and_type_dropdown() {
        let mut state = state();
        state.column_editor = Some(ColumnEditor {
            column: 0,
            name: "Total".to_string(),
            kind_index: 2,
        });
        let lines = column_editor_lines(&state).expect("editor lines");
        assert!(lines[0].contains("Total"));
        assert!(lines[1].contains("Number (I8)"));
        assert_eq!(lines.iter().filter(|line| line.starts_with('>')).count(), 1);
    }

    #[test]
    fn help_line_documents_every_command() {
        let help = help_line();
        for key in [
            "move", "edit", "column", "new", "rename", "delete", "row", "col", "save", "quit",
        ] {
            assert!(help.contains(key), "missing {key} in help line");
        }
    }

    #[test]
    fn cell_text_prefers_the_draft_only_while_editing() {
        let mut state = state();
        assert_eq!(cell_text(&state, 0, 0), "0");
        state.editing = true;
        state.draft = "42".to_string();
        assert_eq!(cell_text(&state, 0, 0), "42");
        assert_eq!(cell_text(&state, 1, 0), "hello");
    }

    #[test]
    fn delete_prompt_uses_the_pending_table_name() {
        let mut state = state();
        assert_eq!(delete_prompt(&state), None);
        state.pending_delete = Some(TableId::new(2));
        assert_eq!(
            delete_prompt(&state),
            Some("Delete 'Notes'? y = confirm, n/Esc = cancel".to_string())
        );
    }

    #[test]
    fn adjacent_table_wraps_in_both_directions() {
        let state = state();
        assert_eq!(adjacent_table(&state, 1), Some(TableId::new(2)));
        assert_eq!(adjacent_table(&state, -1), Some(TableId::new(2)));

        let mut last = state;
        last.table_id = Some(TableId::new(2));
        assert_eq!(adjacent_table(&last, 1), Some(TableId::new(1)));
        assert_eq!(adjacent_table(&last, -1), Some(TableId::new(1)));
    }
}
