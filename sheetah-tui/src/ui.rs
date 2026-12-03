//! Pure rendering and presentation helpers. These contain no persistence or domain mutations.

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{
        Block, Borders, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState,
    },
};
use sheetah_model::{
    markdown::{InlineStyle, MarkdownLineKind, render_markdown},
    schema::ColumnKind,
    session::{PathPrompt, SpreadsheetState},
};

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

    if let Some(prompt) = delete_prompt(state).or_else(|| column_delete_prompt(state)) {
        let area = Rect {
            x: body[1].x,
            y: body[1].bottom().saturating_sub(3),
            width: body[1].width,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(prompt).style(Style::default().fg(Color::Red)),
            area,
        );
    }
    if let Some(prompt) = path_prompt_line(state) {
        let area = Rect {
            x: body[1].x,
            y: body[1].bottom().saturating_sub(2),
            width: body[1].width,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(prompt).style(Style::default().fg(Color::Yellow)),
            area,
        );
    }
    draw_column_editor(frame, state, body[1]);

    frame.render_widget(Paragraph::new(help_line()), vertical[2]);
}

fn draw_tables(frame: &mut Frame, state: &SpreadsheetState, area: Rect) {
    let mut items = Vec::new();
    for backend in &state.backends {
        let selected = state.selected_backend.as_deref() == Some(backend.name.as_str());
        let marker = if selected { ">" } else { " " };
        items.push(
            ListItem::new(format!("{marker} {} ({})", backend.name, backend.kind)).style(
                if selected {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Cyan)
                },
            ),
        );
    }
    items.extend(state.tables.iter().map(|table| {
        let selected = Some(table.id) == state.table_id;
        let marker = if selected { "*" } else { " " };
        ListItem::new(format!("  {marker} {}", table.name)).style(if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::White)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        })
    }));

    if !state.tag_results.is_empty() || state.tag_filter.is_some() {
        items.push(ListItem::new("  # results").style(Style::default().fg(Color::DarkGray)));
        for table in &state.tag_results {
            items.push(ListItem::new(format!("    # {}", table.name)));
        }
    }

    let list = List::new(items).block(
        Block::default()
            .title(" Tables ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Blue)),
    );
    let mut list_state = ListState::default();
    let selected = state
        .tables
        .iter()
        .position(|table| Some(table.id) == state.table_id)
        .map(|index| index + state.backends.len());
    list_state.select(selected);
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
    // `row_order` is the list of visible rows after sorts and filters, so hidden rows are never
    // rendered; `displayed_cell` maps each display row back to its stored row.
    let rows = (0..state.row_order.len()).map(|row| {
        Row::new((0..columns).map(|column| {
            let text = state.displayed_cell(column as u32, row as u32);
            let selected = state.is_selected(column as u32, row as u32);
            let cell_style = if selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let content = markdown_cell_text(state, column as u32, &text, cell_style);
            Cell::from(content).style(cell_style)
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
        .map(|column| state.desired_column_width(column as u32) as u16)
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
    let mut line = format!(
        "Sheetah — {} — {} — {}",
        state.active_table_name(),
        state.active_view_name(),
        state.status
    );
    if let Some(tag) = &state.tag_filter {
        line.push_str(&format!(" — #{}", tag));
    }
    if let Some(draft) = &state.filter_draft {
        line.push_str(&format!(
            " — filter {}: {}",
            state.column_name(draft.column),
            draft.text
        ));
    }
    line
}

fn markdown_cell_text(
    state: &SpreadsheetState,
    column: u32,
    text: &str,
    base: Style,
) -> Text<'static> {
    let Some(schema) = state.column_schema(column) else {
        return Text::from(text.to_string());
    };
    if schema.kind != ColumnKind::Text {
        return Text::from(text.to_string());
    }
    let document = render_markdown(text);
    let lines = document
        .lines
        .into_iter()
        .map(|line| {
            let mut spans = Vec::new();
            if !line.prefix.is_empty() {
                spans.push(Span::styled(
                    line.prefix,
                    markdown_prefix_style(line.kind, base),
                ));
            }
            for span in line.spans {
                spans.push(Span::styled(
                    span.text,
                    markdown_span_style(span.style, base),
                ));
            }
            Line::from(spans)
        })
        .collect::<Vec<_>>();
    Text::from(lines)
}

fn markdown_prefix_style(kind: MarkdownLineKind, base: Style) -> Style {
    let style = base.add_modifier(Modifier::BOLD);
    match kind {
        MarkdownLineKind::Heading(_) => style.fg(Color::Cyan),
        MarkdownLineKind::ListItem => style.fg(Color::Yellow),
        MarkdownLineKind::BlockQuote => style.fg(Color::Green),
        MarkdownLineKind::CodeBlock => style.fg(Color::Magenta),
        MarkdownLineKind::Paragraph => style,
    }
}

fn markdown_span_style(style: InlineStyle, base: Style) -> Style {
    let mut out = base;
    if style.contains(InlineStyle::BOLD) {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.contains(InlineStyle::ITALIC) {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.contains(InlineStyle::CODE) {
        out = out.fg(Color::Magenta);
    }
    if style.contains(InlineStyle::LINK) {
        out = out.fg(Color::Blue).add_modifier(Modifier::UNDERLINED);
    }
    out
}

pub fn help_line() -> &'static str {
    "↑↓←→ move  Enter edit  e column  o sort  / filter  n new  r rename  i import  w export  \
     d delete table  a row A insert row  c col C insert col  x delete row X delete col  < > move col  \
     s save  [ ] switch  v view  q quit"
}

/// The line shown while a CSV path prompt is open: the operation, the typed draft, and how to
/// finish or abandon it.
pub fn path_prompt_line(state: &SpreadsheetState) -> Option<String> {
    let kind = state.path_prompt?;
    let verb = match kind {
        PathPrompt::ImportCsv => "Import CSV from",
        PathPrompt::ExportCsv => "Export CSV to",
    };
    Some(format!(
        "{verb}: {}  (Enter run, Esc cancel)",
        state.path_draft
    ))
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

pub fn delete_prompt(state: &SpreadsheetState) -> Option<String> {
    let id = state.pending_delete?;
    let name = state
        .tables
        .iter()
        .find(|table| table.id == id)
        .map_or("this table", |table| table.name.as_str());
    Some(format!("Delete '{name}'? y = confirm, n/Esc = cancel"))
}

/// The confirmation line for a pending column deletion. The column is identified by its stored
/// field id, so the prompt follows the column even if the selection moved since the request.
pub fn column_delete_prompt(state: &SpreadsheetState) -> Option<String> {
    let field_id = state.pending_column_delete?;
    let name = state
        .column_field_ids
        .iter()
        .position(|existing| *existing == field_id)
        .map(|column| state.column_name(column as u32))
        .unwrap_or_else(|| "this column".to_string());
    Some(format!(
        "Delete column '{name}'? y = confirm, n/Esc = cancel"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use sheetah_model::{
        backend::TableSummary,
        editor::{Index, Pos},
        schema::{ColumnKind, ColumnSchema},
        session::{ColumnEditor, ColumnFilter, ColumnFilterDraft},
        table::TableId,
        view::Predicate,
        view::{ViewDefinition, ViewId, ViewSpec},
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
            views: vec![ViewDefinition {
                id: ViewId::new(0),
                table_id: TableId::new(1),
                name: "Q3 Summary".to_string(),
                ordinal: 0,
                spec: ViewSpec::default(),
            }],
            active_view: ViewId::new(0),
            cells: vec![vec!["0".to_string(), "hello".to_string()]],
            selected: Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            status: "ready".to_string(),
            next_field_id: 5,
            column_field_ids: vec![1, 2],
            column_names: vec!["Amount".to_string(), "Note".to_string()],
            column_schemas: vec![
                ColumnSchema::default(),
                ColumnSchema::manual(ColumnKind::Text),
            ],
            column_editor: None,
            row_order: vec![0],
            ..SpreadsheetState::default()
        }
    }

    fn render_text(state: &SpreadsheetState, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        terminal.draw(|frame| draw(frame, state)).expect("draw");
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn status_line_shows_active_table_view_and_status() {
        assert_eq!(
            status_line(&state()),
            "Sheetah — Budget — Q3 Summary — ready"
        );

        let mut state = state();
        state.views.clear();
        assert_eq!(status_line(&state), "Sheetah — Budget — default — ready");
    }

    #[test]
    fn status_line_shows_the_filter_draft_while_typing() {
        let mut state = state();
        state.filter_draft = Some(ColumnFilterDraft {
            column: 1,
            text: "ell".to_string(),
        });
        assert_eq!(
            status_line(&state),
            "Sheetah — Budget — Q3 Summary — ready — filter Note: ell"
        );
    }

    #[test]
    fn draw_hides_rows_filtered_out_of_the_view() {
        let mut state = state();
        state.cells = vec![
            vec!["secret".to_string(), "hidden note".to_string()],
            vec!["ok".to_string(), "shown note".to_string()],
        ];
        state.row_order = vec![1];
        state.filters = vec![ColumnFilter {
            column: 0,
            field_id: 1,
            predicate: Predicate::Contains("ok".to_string()),
        }];
        let screen = render_text(&state, 80, 24);
        assert!(screen.contains("shown note"));
        assert!(!screen.contains("secret"));
        assert!(state.column_heading(0).contains("⊂"));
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
    fn column_editor_shows_the_name_and_type_options() {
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
            "move", "edit", "column", "sort", "new", "rename", "delete", "row", "col", "save",
            "quit", "move", "edit", "column", "sort", "filter", "new", "rename", "import",
            "export", "delete", "row", "col", "insert", "save", "switch", "view", "quit",
        ] {
            assert!(help.contains(key), "missing {key} in help line");
        }
    }

    #[test]
    fn path_prompt_line_names_the_operation_and_the_draft() {
        let mut state = state();
        assert_eq!(path_prompt_line(&state), None);

        state.path_prompt = Some(PathPrompt::ImportCsv);
        state.path_draft = "leads.csv".to_string();
        assert_eq!(
            path_prompt_line(&state),
            Some("Import CSV from: leads.csv  (Enter run, Esc cancel)".to_string())
        );

        state.path_prompt = Some(PathPrompt::ExportCsv);
        assert_eq!(
            path_prompt_line(&state),
            Some("Export CSV to: leads.csv  (Enter run, Esc cancel)".to_string())
        );
    }

    #[test]
    fn draw_renders_the_path_prompt_line() {
        let mut state = state();
        state.path_prompt = Some(PathPrompt::ExportCsv);
        state.path_draft = "out.csv".to_string();
        let screen = render_text(&state, 80, 24);
        assert!(screen.contains("Export CSV to: out.csv"));
        assert!(screen.contains("(Enter run, Esc cancel)"));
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
    fn delete_prompt_falls_back_for_an_unknown_table() {
        let mut state = state();
        state.pending_delete = Some(TableId::new(999));
        assert_eq!(
            delete_prompt(&state),
            Some("Delete 'this table'? y = confirm, n/Esc = cancel".to_string())
        );
    }

    #[test]
    fn column_delete_prompt_names_the_pending_column() {
        let mut state = state();
        assert_eq!(column_delete_prompt(&state), None);

        state.pending_column_delete = Some(2);
        assert_eq!(
            column_delete_prompt(&state),
            Some("Delete column 'Note'? y = confirm, n/Esc = cancel".to_string())
        );

        // A field the state no longer maps still renders a prompt.
        state.column_field_ids = vec![1];
        assert_eq!(
            column_delete_prompt(&state),
            Some("Delete column 'this column'? y = confirm, n/Esc = cancel".to_string())
        );
    }

    #[test]
    fn column_widths_handles_empty_and_minimum_only_grids() {
        let mut empty = state();
        empty.cells.clear();
        assert!(column_widths(&empty, 80).is_empty());

        let state = state();
        assert_eq!(column_widths(&state, 0), vec![1, 1]);
    }

    #[test]
    fn column_editor_lines_returns_none_without_an_editor() {
        assert_eq!(column_editor_lines(&state()), None);
    }

    #[test]
    fn draw_renders_status_tables_and_grid() {
        let screen = render_text(&state(), 80, 24);
        assert!(screen.contains("Budget"));
        assert!(screen.contains("Amount"));
        assert!(screen.contains("hello"));
        assert!(screen.contains("ready"));
        assert!(screen.contains("move"));
    }

    #[test]
    fn draw_renders_delete_prompt_and_column_editor_popup() {
        let mut state = state();
        state.pending_delete = Some(TableId::new(999));
        state.column_editor = Some(ColumnEditor {
            column: 0,
            name: "Total".to_string(),
            kind_index: 2,
        });
        let screen = render_text(&state, 80, 24);
        assert!(screen.contains("Delete 'this table'?"));
        assert!(screen.contains("Column"));
        assert!(screen.contains("Type options:"));
        assert!(screen.contains("Total"));
    }

    #[test]
    fn draw_renders_the_column_delete_prompt() {
        let mut state = state();
        state.pending_column_delete = Some(1);
        let screen = render_text(&state, 80, 24);
        assert!(screen.contains("Delete column 'Amount'?"));
    }

    #[test]
    fn draw_skips_a_column_editor_that_cannot_fit() {
        let mut state = state();
        state.column_editor = Some(ColumnEditor {
            column: 0,
            name: "Total".to_string(),
            kind_index: 2,
        });
        let screen = render_text(&state, 30, 6);
        assert!(!screen.contains("Type options:"));
    }
}
