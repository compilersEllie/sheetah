//! Pure rendering and presentation helpers. These contain no persistence or domain mutations.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Cell, List, ListItem, ListState, Paragraph, Row, Table, TableState},
};
use sheetah_model::{session::SpreadsheetState, table::TableId};

pub fn draw(frame: &mut Frame, state: &SpreadsheetState) {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(frame.area());

    frame.render_widget(
        Paragraph::new(status_line(state)).style(Style::default().fg(Color::Yellow)),
        vertical[0],
    );
    frame.render_widget(
        Paragraph::new(schema_line(state)).style(Style::default().fg(Color::Blue)),
        vertical[1],
    );

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(24), Constraint::Min(0)])
        .split(vertical[2]);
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

    frame.render_widget(Paragraph::new(help_line()), vertical[3]);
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
    let header = Row::new((0..columns).map(|column| Cell::from(column.to_string())))
        .style(Style::default().fg(Color::Cyan));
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
    let widths = (0..columns).map(|_| Constraint::Length(16));
    let table = Table::new(rows, widths)
        .header(header)
        .block(Block::default().title(" Grid ").borders(Borders::ALL));
    let mut table_state = TableState::default();
    table_state.select(Some(state.selected_row() as usize));
    frame.render_stateful_widget(table, area, &mut table_state);
}

pub fn status_line(state: &SpreadsheetState) -> String {
    format!("Sheetah — {} — {}", state.active_table_name(), state.status)
}

pub fn schema_line(state: &SpreadsheetState) -> String {
    format!("Schema: {}", state.schema_line())
}

pub fn help_line() -> &'static str {
    "↑↓←→ move  Enter edit  n new  r rename  d delete  a row  c col  s save  [ ] switch  q quit"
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
            column_schemas: vec![
                sheetah_model::schema::ColumnSchema::default(),
                sheetah_model::schema::ColumnSchema::default(),
            ],
        }
    }

    #[test]
    fn status_line_shows_active_table_and_status() {
        assert_eq!(status_line(&state()), "Sheetah — Budget — ready");
    }

    #[test]
    fn schema_line_shows_each_column_schema() {
        assert_eq!(
            schema_line(&state()),
            "Schema: 0: text (inferred)  1: text (inferred)"
        );
    }

    #[test]
    fn help_line_documents_every_command() {
        let help = help_line();
        for key in [
            "move", "edit", "new", "rename", "delete", "row", "col", "save", "quit",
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
