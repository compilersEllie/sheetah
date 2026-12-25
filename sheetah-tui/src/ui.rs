//! Pure rendering and presentation helpers. These contain no persistence or domain mutations.

use crate::theme::Palette;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{
        Block, Borders, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState,
        Wrap,
    },
};
use sheetah_model::frontend::i18n;
#[cfg(test)]
use sheetah_model::frontend::{NotesSearchMode, PathPrompt};
use sheetah_model::{
    frontend::ColumnKind,
    frontend::FrontmatterKey,
    frontend::SpreadsheetState,
    frontend::selection_range,
    frontend::{
        ColumnAlignment, InlineStyle, MarkdownLine, MarkdownLineKind, MarkdownTableRow,
        looks_like_markdown, render_markdown_cached,
    },
    frontend::{FileKind, NodeId, NodeKind, ThemePalette, TreeView, WorkspaceTree},
    frontend::{NotesInputMode, NotesState},
    frontend::{
        frontmatter_panel_value, search_empty_message, search_hit_detail, search_placeholder,
        task_indent,
    },
};

#[allow(clippy::too_many_arguments)]
pub fn draw(
    frame: &mut Frame,
    state: &SpreadsheetState,
    tree: &WorkspaceTree,
    tree_view: &TreeView,
    tree_focused: bool,
    tree_prompt: Option<&str>,
    palette: Palette,
    locale: &str,
) {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(frame.area());

    let status = match tree_prompt {
        Some(prompt) => prompt.to_string(),
        None => status_line(state, locale),
    };
    frame.render_widget(
        Paragraph::new(status).style(Style::default().fg(palette.muted_foreground)),
        vertical[0],
    );

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(24), Constraint::Min(0)])
        .split(vertical[1]);
    draw_tree(
        frame,
        state,
        tree,
        tree_view,
        tree_focused,
        body[0],
        palette,
        locale,
    );
    draw_grid(frame, state, body[1], palette, locale);

    if let Some(prompt) = path_prompt_line_localized(state, locale) {
        let area = Rect {
            x: body[1].x,
            y: body[1].bottom().saturating_sub(2),
            width: body[1].width,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(prompt).style(Style::default().fg(palette.foreground)),
            area,
        );
    }
    draw_column_editor(frame, state, body[1], palette, locale);
    draw_command_palette(frame, state, body[1], palette, locale);
    draw_command_step(frame, state, body[1], palette, locale);
    draw_replace(frame, state, body[1], palette, locale);

    frame.render_widget(
        Paragraph::new(help_line_localized(locale))
            .style(Style::default().fg(palette.muted_foreground)),
        vertical[2],
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_tree(
    frame: &mut Frame,
    state: &SpreadsheetState,
    tree: &WorkspaceTree,
    tree_view: &TreeView,
    focused: bool,
    area: Rect,
    palette: Palette,
    locale: &str,
) {
    let mut items = Vec::new();
    let workspace_label = state
        .workspace_dir
        .as_ref()
        .and_then(|dir| dir.file_name().and_then(|name| name.to_str()))
        .unwrap_or("workspace");
    items.push(ListItem::new(Line::from(vec![
        Span::styled("⌂ ", Style::default().fg(palette.accent)),
        Span::styled(
            workspace_label.to_string(),
            Style::default()
                .fg(palette.foreground)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" ⇄", Style::default().fg(palette.muted_foreground)),
    ])));
    items.push(ListItem::new(Line::from(vec![Span::styled(
        "  [w] switch  [W] new",
        Style::default().fg(palette.muted_foreground),
    )])));
    for row in tree_view.rows() {
        let Some(node) = tree.node(&row.id) else {
            continue;
        };
        let indent = "  ".repeat(row.depth);
        let glyph = match node.kind {
            NodeKind::Backend => "◈",
            NodeKind::Vault => "⌂",
            NodeKind::Directory => {
                if tree_view.is_expanded(&row.id) {
                    "▾"
                } else {
                    "▸"
                }
            }
            NodeKind::Table => "▦",
            // ≡ is the terminal proxy for the lined-document SVG the GPUI and
            // Parallax shells use; `▤` was too close to the table's `▦`.
            NodeKind::Note => "≡",
            NodeKind::File(FileKind::Image) => "▧",
            NodeKind::File(FileKind::Pdf) => "▤",
            NodeKind::File(_) => "▢",
        };
        let active = matches!(row.id, NodeId::Table(id) if Some(id) == state.table_id);
        let selected = focused && tree_view.selected() == Some(&row.id);
        let mut style = Style::default();
        if active {
            style = style.fg(palette.foreground).add_modifier(Modifier::BOLD);
        }
        if selected {
            style = style
                .fg(palette.background)
                .bg(palette.foreground)
                .add_modifier(Modifier::BOLD);
        }
        items.push(ListItem::new(format!("{indent}{glyph} {}", node.name)).style(style));
    }

    if !state.tag_results.is_empty() || state.tag_filter.is_some() {
        items.push(ListItem::new("# results").style(Style::default().fg(palette.muted_foreground)));
        for table in &state.tag_results {
            items.push(ListItem::new(format!("  # {}", table.name)));
        }
    }

    let border = if focused {
        Style::default().fg(palette.foreground)
    } else {
        Style::default().fg(palette.border)
    };
    let title = state
        .workspace_dir
        .as_ref()
        .and_then(|dir| dir.file_name())
        .map(|name| format!(" Workspace: {} ", name.to_string_lossy()))
        .unwrap_or_else(|| i18n::t(locale, i18n::keys::TUI_LABEL_WORKSPACE_DEFAULT).to_string());
    let list = List::new(items).block(
        Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(border),
    );
    frame.render_widget(list, area);
}

/// The `[start, end)` window of `total` rows to build for a `visible`-row
/// viewport keeping `selected` in view. Mirrors ratatui's offset-0
/// `TableState`/`ListState` behavior (fresh state each frame scrolls the
/// selection to the last visible row once past the first page), so
/// slicing construction to this window is visually identical while
/// making row building O(visible) instead of O(total).
fn visible_range(selected: usize, total: usize, visible: usize) -> (usize, usize) {
    if total == 0 || visible == 0 {
        return (0, 0);
    }
    let selected = selected.min(total - 1);
    let start = selected.saturating_sub(visible - 1);
    (start, (start + visible).min(total))
}

/// The `[start, end)` window of columns to build for an `available`-width
/// viewport keeping `selected` in view. Walks left from the selected column
/// (mirroring row windowing) then extends right to fill remaining space, so
/// building is O(visible columns) for wide tables.
fn visible_column_range(selected: usize, widths: &[u16], available: u16) -> (usize, usize) {
    let total = widths.len();
    if total == 0 || available == 0 {
        return (0, 0);
    }
    let selected = selected.min(total - 1);
    let mut start = selected;
    let mut used = widths[selected];
    while start > 0 {
        let next = widths[start - 1];
        if used.saturating_add(next) > available && start <= selected {
            // Always keep the selected column; stop once we'd overflow.
            if used >= available {
                break;
            }
            // Allow adding if it still fits.
        }
        if used.saturating_add(next) > available {
            break;
        }
        start -= 1;
        used = used.saturating_add(next);
    }
    let mut end = selected + 1;
    while end < total {
        let next = widths[end];
        if used.saturating_add(next) > available {
            break;
        }
        end += 1;
        used = used.saturating_add(next);
    }
    // Ensure the selected column is always included even if wider than available.
    if end <= start {
        return (selected, selected + 1);
    }
    (start, end)
}

fn draw_grid(
    frame: &mut Frame,
    state: &SpreadsheetState,
    area: Rect,
    palette: Palette,
    locale: &str,
) {
    let columns = state.cells.first().map_or(0, Vec::len);
    let available_width = area.width.saturating_sub(2);
    let all_widths = state
        .desired_column_widths()
        .into_iter()
        .map(|width| width as u16)
        .collect::<Vec<_>>();
    let (start_col, end_col) = visible_column_range(
        state.selected_column() as usize,
        &all_widths,
        available_width,
    );
    let header = Row::new((start_col..end_col).map(|column| {
        let cell = Cell::from(state.column_heading(column as u32));
        if state.selected_column() == column as u32 {
            cell.style(
                Style::default()
                    .fg(palette.foreground)
                    .bg(palette.selected)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            cell.style(Style::default().fg(palette.foreground))
        }
    }));
    // `row_order` is the list of visible rows after sorts and filters, so hidden rows are never
    // rendered; `displayed_cell` maps each display row back to its stored row. Only the
    // viewport window around the selection is built (borders + header take 3 rows).
    let total_rows = state.row_order.len();
    let selected_row = state.selected_row() as usize;
    let (start_row, end_row) = visible_range(
        selected_row,
        total_rows,
        area.height.saturating_sub(3) as usize,
    );
    let rows = (start_row..end_row).map(|row| {
        Row::new((start_col..end_col).map(|column| {
            let text = state.displayed_cell(column as u32, row as u32);
            let selected = state.is_selected(column as u32, row as u32);
            let cell_style = if selected {
                Style::default()
                    .fg(palette.accent_foreground)
                    .bg(palette.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let content = markdown_cell_text(state, column as u32, text, cell_style, palette);
            Cell::from(content).style(cell_style)
        }))
    });
    let visible_widths = if start_col < end_col {
        all_widths[start_col..end_col].to_vec()
    } else {
        Vec::new()
    };
    let excess = visible_widths
        .iter()
        .sum::<u16>()
        .saturating_sub(available_width);
    let widths = shrink_column_widths(visible_widths, 1, excess)
        .into_iter()
        .map(Constraint::Length);
    let title = if columns == 0 {
        i18n::t(locale, i18n::keys::TUI_LABEL_GRID).to_string()
    } else {
        format!(
            " Grid  rows {}-{}/{}  cols {}-{}/{} ",
            if total_rows == 0 { 0 } else { start_row + 1 },
            end_row,
            total_rows,
            start_col + 1,
            end_col,
            columns
        )
    };
    let table = Table::new(rows, widths).header(header).block(
        Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(palette.border)),
    );
    let mut table_state = TableState::default();
    table_state.select(Some(state.selected_row() as usize));
    frame.render_stateful_widget(table, area, &mut table_state);
}

/// Desired column widths: wide enough for the heading or the largest cell, capped so one long value
/// cannot hide every other column. If the total exceeds the available width, shrink the widest
/// columns first down to a one-character minimum (scrollbars will be added separately).
#[cfg_attr(not(test), allow(dead_code))]
pub fn column_widths(state: &SpreadsheetState, available: u16) -> Vec<u16> {
    let columns = state.cells.first().map_or(0, Vec::len);
    if columns == 0 {
        return Vec::new();
    }
    let widths: Vec<u16> = state
        .desired_column_widths()
        .into_iter()
        .map(|width| width as u16)
        .collect();
    let minimum = (available / columns as u16).max(1);
    let excess = widths.iter().sum::<u16>().saturating_sub(available);
    shrink_column_widths(widths, minimum, excess)
}

fn shrink_column_widths(mut widths: Vec<u16>, minimum: u16, mut excess: u16) -> Vec<u16> {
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

pub fn status_line(state: &SpreadsheetState, _locale: &str) -> String {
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
    palette: Palette,
) -> Text<'static> {
    let Some(schema) = state.column_schema(column) else {
        return Text::from(text.to_string());
    };
    // Plain text renders identically without the parser, and skipping the
    // cache (hash + deep clone) for it is the common case per cell.
    if schema.kind != ColumnKind::Text || !looks_like_markdown(text) {
        return Text::from(text.to_string());
    }
    let document = render_markdown_cached(text);
    let lines = document
        .lines
        .iter()
        .cloned()
        .map(|line| {
            let line_style = markdown_line_style(line.kind, base, palette);
            let mut spans = Vec::new();
            if !line.prefix.is_empty() {
                spans.push(Span::styled(
                    line.prefix,
                    markdown_prefix_style(line.kind, base, palette),
                ));
            }
            for span in line.spans {
                spans.push(Span::styled(
                    span.text,
                    markdown_span_style(span.style, line_style, palette),
                ));
            }
            Line::from(spans)
        })
        .collect::<Vec<_>>();
    Text::from(lines)
}

fn markdown_prefix_style(kind: MarkdownLineKind, base: Style, palette: Palette) -> Style {
    let style = base.add_modifier(Modifier::BOLD);
    match kind {
        MarkdownLineKind::Heading(_) => style.fg(palette.foreground),
        // Prefix markers are chrome, not content: muted for every other kind,
        // matching the GPUI markdown renderer.
        MarkdownLineKind::ListItem
        | MarkdownLineKind::BlockQuote
        | MarkdownLineKind::CodeBlock
        | MarkdownLineKind::TableRow
        | MarkdownLineKind::TableEmbed => style.fg(palette.muted_foreground),
        MarkdownLineKind::Paragraph => style,
    }
}

/// The style of a line's content. Headings and tables carry their visual weight here because
/// they no longer emit source prefixes.
fn markdown_line_style(kind: MarkdownLineKind, base: Style, palette: Palette) -> Style {
    match kind {
        MarkdownLineKind::Heading(1) => base
            .fg(palette.foreground)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        MarkdownLineKind::Heading(_) => base.fg(palette.foreground).add_modifier(Modifier::BOLD),
        MarkdownLineKind::BlockQuote => base.fg(palette.muted_foreground),
        MarkdownLineKind::CodeBlock => base.fg(palette.foreground).bg(palette.code_background),
        MarkdownLineKind::TableRow => base.fg(palette.foreground),
        MarkdownLineKind::TableEmbed => base.fg(palette.foreground).add_modifier(Modifier::BOLD),
        MarkdownLineKind::ListItem | MarkdownLineKind::Paragraph => base,
    }
}

fn markdown_span_style(style: InlineStyle, base: Style, palette: Palette) -> Style {
    let mut out = base;
    if style.contains(InlineStyle::BOLD) {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.contains(InlineStyle::ITALIC) {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.contains(InlineStyle::CODE) {
        out = out.bg(palette.code_background);
    }
    if style.contains(InlineStyle::LINK) {
        out = out.fg(palette.link).add_modifier(Modifier::UNDERLINED);
    }
    if style.contains(InlineStyle::TABLE_REF) {
        out = out.fg(palette.link).add_modifier(Modifier::BOLD);
    }
    if style.contains(InlineStyle::IMAGE) {
        out = out
            .fg(palette.link)
            .add_modifier(Modifier::ITALIC | Modifier::UNDERLINED);
    }
    out
}

pub fn help_line_localized(locale: &str) -> &str {
    i18n::t(locale, i18n::keys::TUI_HELP_LINE)
}

/// The line shown while a CSV path prompt is open: the operation, the typed draft, and how to
/// finish or abandon it.
pub fn path_prompt_line_localized(state: &SpreadsheetState, locale: &str) -> Option<String> {
    state.path_prompt_label().map(|label| {
        format!(
            "{label}{}",
            i18n::t(locale, i18n::keys::TUI_PROMPT_PATH_HINT)
        )
    })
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

fn draw_column_editor(
    frame: &mut Frame,
    state: &SpreadsheetState,
    area: Rect,
    palette: Palette,
    locale: &str,
) {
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
        Paragraph::new(lines.join("\n"))
            .style(
                Style::default()
                    .fg(palette.foreground)
                    .bg(palette.editor_background),
            )
            .block(
                Block::default()
                    .title(i18n::t(locale, i18n::keys::TUI_LABEL_COLUMN))
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(palette.foreground)),
            ),
        popup,
    );
}

/// Lines for the command palette popup: the query, the ranked entries, and the keys that drive it.
pub fn command_palette_lines(state: &SpreadsheetState, locale: &str) -> Option<Vec<String>> {
    let palette = state.command_palette.as_ref()?;
    let mut lines = vec![format!("> {}", palette.query), String::new()];
    match palette.view {
        sheetah_model::PaletteView::Commands => {
            if palette.entries.is_empty() {
                lines.push(i18n::t(locale, i18n::keys::TUI_LABEL_NO_MATCHING_COMMANDS).to_string());
            } else {
                lines.extend(palette.entries.iter().enumerate().map(|(index, entry)| {
                    let marker = if index == palette.selected { ">" } else { " " };
                    let key = format!("cmd.{}.label", entry.id);
                    format!("{marker} {}", i18n::t(locale, &key))
                }));
            }
            lines.push(i18n::t(locale, i18n::keys::TUI_LABEL_TYPE_TO_FILTER).to_string());
        }
        sheetah_model::PaletteView::Shortcuts => {
            if palette.shortcuts.is_empty() {
                lines.push("No matching shortcuts".to_string());
            } else {
                lines.extend(palette.shortcuts.iter().enumerate().map(|(index, row)| {
                    let marker = if index == palette.selected { ">" } else { " " };
                    format!(
                        "{marker} [{:<5}] {:<24} {}",
                        row.scope, row.action, row.chord
                    )
                }));
            }
            lines.push("Type to filter  ↑↓ scroll  Esc close".to_string());
        }
    }
    Some(lines)
}

fn draw_command_palette(
    frame: &mut Frame,
    state: &SpreadsheetState,
    area: Rect,
    palette: Palette,
    locale: &str,
) {
    let Some(lines) = command_palette_lines(state, locale) else {
        return;
    };
    let title = match state.command_palette.as_ref().map(|p| p.view) {
        Some(sheetah_model::PaletteView::Shortcuts) => " Keyboard shortcuts ".to_string(),
        _ => i18n::t(locale, i18n::keys::TUI_LABEL_COMMANDS).to_string(),
    };
    draw_popup(frame, &lines, &title, area, palette);
}

/// Lines for the multi-step command popup: the flow title is the block title,
/// then the prompt, the typed draft (or the filtered choices), and the keys.
pub fn replace_lines(state: &SpreadsheetState, _locale: &str) -> Option<Vec<String>> {
    let replace = state.replace.as_ref()?;
    let scope = match replace.scope {
        sheetah_model::frontend::ReplaceScope::Next => "Next",
        sheetah_model::frontend::ReplaceScope::View => "View",
        sheetah_model::frontend::ReplaceScope::Table => "Table",
        sheetah_model::frontend::ReplaceScope::Workspace => "Workspace",
    };
    let mode = match replace.mode {
        sheetah_model::frontend::ReplaceMode::Values => "Values",
        sheetah_model::frontend::ReplaceMode::Formulas => "Formulas",
        sheetah_model::frontend::ReplaceMode::Both => "Both",
    };
    Some(vec![
        format!("Find: {}", replace.query),
        format!("Replace: {}", replace.replacement),
        format!("Scope: {scope}  Mode: {mode}  Matches: {}", replace.match_count),
        "Tab field · Enter find next · Ctrl+r replace · Ctrl+a all · Ctrl+s scope · Ctrl+m mode · Esc close".to_string(),
        replace.status.clone(),
    ])
}

pub fn command_step_lines(state: &SpreadsheetState, locale: &str) -> Option<Vec<String>> {
    let step = state.command_step.as_ref()?;
    let mut lines = vec![
        step.prompt.clone(),
        format!("> {}", step.draft),
        String::new(),
    ];
    if !step.free_text {
        let options = step.filtered_options();
        if options.is_empty() {
            lines.push(i18n::t(locale, i18n::keys::TUI_LABEL_NO_MATCHING_CHOICES).to_string());
        } else {
            lines.extend(options.iter().enumerate().map(|(index, option)| {
                let marker = if index == step.selected { ">" } else { " " };
                format!("{marker} {}", option.label)
            }));
        }
    }
    lines.push(i18n::t(locale, i18n::keys::TUI_LABEL_TYPE_TO_ANSWER).to_string());
    Some(lines)
}

/// Styled lines for the theme-picker dropdown: the plain step lines, but
/// each theme option carries a preview — an `Aa` chip in the candidate's
/// own background/foreground plus an accent dot in its signature color.
fn theme_step_lines(state: &SpreadsheetState, locale: &str) -> Vec<Line<'static>> {
    let Some(step) = state.command_step.as_ref() else {
        return Vec::new();
    };
    let mut lines: Vec<Line<'static>> = vec![
        Line::from(step.prompt.clone()),
        Line::from(format!("> {}", step.draft)),
        Line::from(""),
    ];
    let options = step.filtered_options();
    if options.is_empty() {
        lines.push(Line::from(i18n::t(
            locale,
            i18n::keys::TUI_LABEL_NO_MATCHING_CHOICES,
        )));
    } else {
        for (index, option) in options.iter().enumerate() {
            let marker = if index == step.selected { ">" } else { " " };
            let mut spans = vec![Span::raw(format!("{marker} "))];
            if let Some(candidate) = ThemePalette::embedded_for_name(&option.value) {
                let (background, foreground, accent) = Palette::swatch(&candidate);
                spans.push(Span::styled(
                    " Aa ",
                    Style::default().fg(foreground).bg(background),
                ));
                spans.push(Span::raw(" "));
                spans.push(Span::styled("●", Style::default().fg(accent)));
                spans.push(Span::raw(" "));
            }
            spans.push(Span::raw(option.label.clone()));
            lines.push(Line::from(spans));
        }
    }
    lines.push(Line::from(
        "Type to answer/filter  ↑↓ choose  Enter next  Esc cancel".to_string(),
    ));
    lines
}

fn draw_replace(
    frame: &mut Frame,
    state: &SpreadsheetState,
    area: Rect,
    palette: Palette,
    locale: &str,
) {
    let Some(lines) = replace_lines(state, locale) else {
        return;
    };
    let width = (area.width.saturating_sub(4)).clamp(30, 80);
    let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + 2,
        y: area.y + 1,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines.join("\n"))
            .block(Block::bordered().title("Find and replace"))
            .style(
                Style::default()
                    .fg(palette.foreground)
                    .bg(palette.background),
            ),
        popup,
    );
}

fn draw_command_step(
    frame: &mut Frame,
    state: &SpreadsheetState,
    area: Rect,
    palette: Palette,
    locale: &str,
) {
    let Some(step) = state.command_step.as_ref() else {
        return;
    };
    let title = format!(" {} ", step.title);
    if step.flow_id == "appearance.theme" && !step.free_text {
        draw_styled_popup(
            frame,
            theme_step_lines(state, locale),
            &title,
            area,
            palette,
        );
        return;
    }
    let Some(lines) = command_step_lines(state, locale) else {
        return;
    };
    draw_popup(frame, &lines, &title, area, palette);
}

fn draw_popup(frame: &mut Frame, lines: &[String], title: &str, area: Rect, palette: Palette) {
    let styled: Vec<Line<'static>> = lines.iter().map(|line| Line::from(line.clone())).collect();
    draw_styled_popup(frame, styled, title, area, palette);
}

fn draw_styled_popup(
    frame: &mut Frame,
    lines: Vec<Line<'static>>,
    title: &str,
    area: Rect,
    palette: Palette,
) {
    let width = area.width.saturating_sub(4).min(52);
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
        Paragraph::new(Text::from(lines))
            .style(
                Style::default()
                    .fg(palette.foreground)
                    .bg(palette.editor_background),
            )
            .block(
                Block::default()
                    .title(title.to_string())
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(palette.foreground)),
            ),
        popup,
    );
}

/// Draw the notes tab: the note list with links/backlinks, the rendered note, and chrome.
pub fn draw_notes(
    frame: &mut Frame,
    state: &NotesState,
    scroll: u16,
    palette: Palette,
    _locale: &str,
) {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(frame.area());

    frame.render_widget(
        Paragraph::new(notes_status_line(state))
            .style(Style::default().fg(palette.muted_foreground)),
        vertical[0],
    );

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(28), Constraint::Min(0)])
        .split(vertical[1]);
    draw_notes_sidebar(frame, state, body[0], palette);
    let visible = body[1].height as usize;
    let scroll = if state.search_mode.is_some() {
        0
    } else if state.editing {
        state.cursor.line.saturating_sub(visible / 2) as u16
    } else {
        scroll
    };
    let lines = if state.search_mode.is_some() {
        note_search_lines(state, palette)
    } else {
        note_live_lines(state, palette)
    };
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        body[1],
    );

    frame.render_widget(
        Paragraph::new(notes_help_line(state)).style(Style::default().fg(palette.muted_foreground)),
        vertical[2],
    );
}

pub fn notes_status_line(state: &NotesState) -> String {
    let mut line = format!("Notes — {} — {}", state.title(), state.status);
    if let Some(tag) = &state.tag_filter {
        line.push_str(&format!(" — #{tag}"));
    }
    if let Some(query) = &state.wikilink_query {
        let names: Vec<String> = state
            .wikilink_suggestions
            .iter()
            .take(5)
            .enumerate()
            .map(|(i, n)| {
                if i == state.wikilink_selected {
                    format!("[{}]", n.title)
                } else {
                    n.title.clone()
                }
            })
            .collect();
        if names.is_empty() {
            line.push_str(&format!(" — [[{}]] (no matches)", query));
        } else {
            line.push_str(&format!(" — [[{}]] {}", query, names.join(" ")));
        }
    }
    line
}

pub fn notes_help_line(state: &NotesState) -> &'static str {
    match state.input_mode() {
        NotesInputMode::Editing => {
            "type to edit  ←↑↓→ move  Shift select  Ctrl+S save  Ctrl+Z/Y undo/redo  Esc cancel"
        }
        NotesInputMode::TagFilter => "type #tag  Enter apply  Esc cancel",
        NotesInputMode::Search => "type to search  ↑↓ move  Enter open  Esc close",
        _ => {
            "↑↓ note  Enter edit  PgUp/PgDn scroll  t tag  n new  D daily  b bookmark  p pin  r random  f follow  o outline  m mention  d delete  Ctrl+Z undo  Tab tables  q quit"
        }
    }
}

fn draw_notes_sidebar(frame: &mut Frame, state: &NotesState, area: Rect, palette: Palette) {
    if state.show_trash {
        let items: Vec<ListItem> = if state.trash.is_empty() {
            vec![ListItem::new("(trash is empty)")]
        } else {
            state
                .trash
                .iter()
                .enumerate()
                .map(|(i, entry)| {
                    let name = entry.note_name.as_deref().unwrap_or("?");
                    let title = entry.title.as_deref().unwrap_or("");
                    let marker = if i == state.trash_selected { ">" } else { " " };
                    ListItem::new(format!("{marker} {name}  {title}"))
                })
                .collect()
        };
        let mut list_state = ListState::default();
        if !state.trash.is_empty() {
            list_state.select(Some(state.trash_selected.min(state.trash.len() - 1)));
        }
        let title = match state.trash_confirm {
            1 => " Trash — Purge selected? (y/n) ",
            2 => " Trash — Purge ALL? (y/n) ",
            _ => " Trash (r restore, x purge, X purge all, Esc close) ",
        };
        frame.render_stateful_widget(
            List::new(items).block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(palette.border)),
            ),
            area,
            &mut list_state,
        );
        return;
    }
    let links_height = (state.links.len() as u16 + 2).min(area.height / 3);
    let backlinks_height =
        ((state.backlinks.len() + state.unlinked_mentions.len()) as u16 + 2).min(area.height / 3);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(3),
            Constraint::Length(links_height),
            Constraint::Length(backlinks_height),
        ])
        .split(area);

    let visible = state.visible_notes();
    let items: Vec<ListItem> = visible
        .iter()
        .map(|note| {
            let selected = state.selected.as_ref() == Some(&note.id);
            let bookmarked = state.is_bookmarked(&note.id.uid);
            let pinned = state.is_pinned(&note.id.uid);
            let marker = match (bookmarked, pinned) {
                (true, true) => "★ ",
                (true, false) => "☆ ",
                (false, true) => "↑ ",
                (false, false) => "  ",
            };
            ListItem::new(format!("{marker}{}", note.title)).style(if selected {
                Style::default()
                    .fg(palette.background)
                    .bg(palette.foreground)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            })
        })
        .collect();
    let selected_index = state
        .selected
        .as_ref()
        .and_then(|id| visible.iter().position(|note| &note.id == id));
    let mut list_state = ListState::default();
    list_state.select(selected_index);
    frame.render_stateful_widget(
        List::new(items).block(
            Block::default()
                .title(" Notes ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.border)),
        ),
        chunks[0],
        &mut list_state,
    );

    let mut links: Vec<ListItem> = state
        .links
        .iter()
        .map(|link| {
            let label = link.display_text();
            let marker = if link.embed { "!" } else { "→" };
            ListItem::new(format!("{marker} {label}"))
        })
        .collect();
    if !state.headings.is_empty() {
        if !links.is_empty() {
            links.push(ListItem::new("— Outline —"));
        }
        for heading in &state.headings {
            let indent = "  ".repeat(heading.level.saturating_sub(1) as usize);
            links.push(ListItem::new(format!("{indent}# {}", heading.text)));
        }
    }
    frame.render_widget(
        List::new(links).block(
            Block::default()
                .title(" Links / Outline ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.border)),
        ),
        chunks[1],
    );

    let mut backlinks: Vec<ListItem> = state
        .backlinks
        .iter()
        .map(|note| ListItem::new(format!("← {}", note.title)))
        .collect();
    backlinks.extend(
        state
            .unlinked_mentions
            .iter()
            .map(|note| ListItem::new(format!("~ {}", note.title))),
    );
    frame.render_widget(
        List::new(backlinks).block(
            Block::default()
                .title(" Backlinks / Mentions ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.border)),
        ),
        chunks[2],
    );
}

/// The selected note as one live surface: frontmatter properties (raw draft
/// lines while editing with the cursor in the frontmatter), then the body
/// pretty-rendered except the cursor/selection lines, which show raw source
/// with the block cursor. There is no separate display/edit rendering.
pub fn note_live_lines(state: &NotesState, palette: Palette) -> Vec<Line<'static>> {
    let offset = state.body_line_offset();
    let active = state.active_line_range();
    let mut lines = Vec::new();
    if state.editing && active.start < offset {
        for (line_index, line) in state.draft.split('\n').take(offset).enumerate() {
            lines.push(editor_line_for(state, line_index, line, palette));
        }
    } else {
        for key in FrontmatterKey::ALL {
            let saved_empty = key.display_value(&state.frontmatter).is_empty();
            let value = frontmatter_panel_value(key, &state.frontmatter);
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{}: ", key.label()),
                    Style::default()
                        .fg(palette.muted_foreground)
                        .add_modifier(Modifier::BOLD),
                ),
                if saved_empty {
                    Span::styled(value, Style::default().fg(palette.muted_foreground))
                } else {
                    Span::raw(value)
                },
            ]));
        }
        lines.push(Line::default());
    }

    let draft_lines: Vec<&str> = state.draft.split('\n').collect();
    let document = render_markdown_cached(state.draft_body());
    for line in document.lines.iter().cloned() {
        let draft_line = offset + line.source_line;
        if active.contains(&draft_line) {
            let raw = draft_lines.get(draft_line).copied().unwrap_or("");
            lines.push(editor_line_for(state, draft_line, raw, palette));
            continue;
        }
        if line.prefix.is_empty()
            && line.spans.len() == 1
            && let Some(target) = line.spans[0].image.as_deref()
            && let Some(embedded) = state.transclusion_for_name(target)
        {
            lines.push(Line::from(Span::styled(
                format!("↳ {}", embedded.title),
                Style::default()
                    .fg(palette.foreground)
                    .add_modifier(Modifier::BOLD),
            )));
            for mut embedded_line in note_markdown_lines(&embedded.body, state, false, palette) {
                embedded_line.spans.insert(
                    0,
                    Span::styled("│ ", Style::default().fg(palette.muted_foreground)),
                );
                lines.push(embedded_line);
            }
            continue;
        }
        match &line.table {
            Some(table) => lines.push(note_table_line(table, palette)),
            None => lines.push(note_line(&line, palette)),
        }
    }
    lines
}

/// One raw draft line with the selection highlighted and a block cursor.
fn editor_line_for(
    state: &NotesState,
    line_index: usize,
    line: &str,
    palette: Palette,
) -> Line<'static> {
    let selection = state
        .selection_anchor
        .map(|anchor| selection_range(&state.draft, anchor, state.cursor));
    let line_start: usize = state
        .draft
        .split('\n')
        .take(line_index)
        .map(|previous| previous.chars().count() + 1)
        .sum();
    let length = line.chars().count();
    let selected = selection.and_then(|range| {
        let start = range.start.max(line_start);
        let end = range.end.min(line_start + length);
        (start < end).then_some(start - line_start..end - line_start)
    });
    let cursor = (state.cursor.line == line_index).then_some(state.cursor.column.min(length));
    editor_line(line, selected, cursor, palette)
}

fn editor_line(
    line: &str,
    selected: Option<std::ops::Range<usize>>,
    cursor: Option<usize>,
    palette: Palette,
) -> Line<'static> {
    let mut spans: Vec<(String, Style)> = Vec::new();
    for (index, character) in line.chars().enumerate() {
        let is_cursor = cursor == Some(index);
        let in_selection = selected
            .as_ref()
            .is_some_and(|range| range.contains(&index));
        let style = if is_cursor {
            Style::default()
                .bg(palette.foreground)
                .fg(palette.background)
        } else if in_selection {
            Style::default().fg(palette.foreground).bg(palette.selected)
        } else {
            Style::default()
        };
        push_styled(&mut spans, character.to_string(), style);
    }
    if let Some(cursor) = cursor
        && cursor == line.chars().count()
    {
        push_styled(
            &mut spans,
            " ".to_owned(),
            Style::default()
                .bg(palette.foreground)
                .fg(palette.background),
        );
    }
    Line::from(
        spans
            .into_iter()
            .map(|(text, style)| Span::styled(text, style))
            .collect::<Vec<_>>(),
    )
}

fn push_styled(spans: &mut Vec<(String, Style)>, text: String, style: Style) {
    if let Some((last_text, last_style)) = spans.last_mut()
        && *last_style == style
    {
        last_text.push_str(&text);
    } else {
        spans.push((text, style));
    }
}

/// The unified search panel: query, ranked hits, and footer hints.
pub fn note_search_lines(state: &NotesState, palette: Palette) -> Vec<Line<'static>> {
    let placeholder = search_placeholder(state);
    let query = if state.search_query.is_empty() {
        placeholder.to_owned()
    } else {
        state.search_query.clone()
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                "Search: ",
                Style::default()
                    .fg(palette.muted_foreground)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(query, Style::default().fg(palette.foreground)),
        ]),
        Line::default(),
    ];
    if state.search_results.is_empty() {
        lines.push(Line::from(Span::styled(
            search_empty_message(state),
            Style::default().fg(palette.muted_foreground),
        )));
    } else {
        for (index, hit) in state.search_results.iter().enumerate() {
            let selected = index == state.search_selected;
            let detail = search_hit_detail(hit);
            lines.push(Line::from(vec![
                Span::styled(
                    if selected { "> " } else { "  " },
                    if selected {
                        Style::default()
                            .fg(palette.background)
                            .bg(palette.foreground)
                    } else {
                        Style::default().fg(palette.muted_foreground)
                    },
                ),
                Span::styled(
                    hit.title.clone(),
                    if selected {
                        Style::default()
                            .fg(palette.background)
                            .bg(palette.foreground)
                    } else {
                        Style::default()
                    },
                ),
                Span::styled(
                    format!("  {detail}"),
                    Style::default().fg(palette.muted_foreground),
                ),
            ]));
        }
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "Enter open · ↑↓ move · Esc close",
        Style::default().fg(palette.muted_foreground),
    )));
    lines
}

/// Render a Markdown body for the terminal, expanding note transclusions one level deep.
fn note_markdown_lines(
    text: &str,
    state: &NotesState,
    expand_notes: bool,
    palette: Palette,
) -> Vec<Line<'static>> {
    let document = render_markdown_cached(text);
    let mut lines = Vec::new();
    for line in document.lines.iter().cloned() {
        if expand_notes
            && line.prefix.is_empty()
            && line.spans.len() == 1
            && let Some(target) = line.spans[0].image.as_deref()
            && let Some(embedded) = state.transclusion_for_name(target)
        {
            lines.push(Line::from(Span::styled(
                format!("↳ {}", embedded.title),
                Style::default()
                    .fg(palette.foreground)
                    .add_modifier(Modifier::BOLD),
            )));
            for mut embedded_line in note_markdown_lines(&embedded.body, state, false, palette) {
                embedded_line.spans.insert(
                    0,
                    Span::styled("│ ", Style::default().fg(palette.muted_foreground)),
                );
                lines.push(embedded_line);
            }
            continue;
        }
        match &line.table {
            Some(table) => lines.push(note_table_line(table, palette)),
            None => lines.push(note_line(&line, palette)),
        }
    }
    lines
}

/// One non-table Markdown line: prefix chrome, inline styles, and a drawn task checkbox.
fn note_line(line: &MarkdownLine, palette: Palette) -> Line<'static> {
    let line_style = markdown_line_style(line.kind, Style::default(), palette);
    let mut spans = Vec::new();
    let mut prefix = line.prefix.clone();
    if line.task.is_some() {
        prefix = task_indent(&prefix);
    }
    if !prefix.is_empty() {
        spans.push(Span::styled(
            prefix,
            markdown_prefix_style(line.kind, Style::default(), palette),
        ));
    }
    for (index, span) in line.spans.iter().enumerate() {
        if index == 0
            && let Some(task) = line.task
        {
            let (marker, rest) = split_task_text(&span.text);
            spans.push(Span::styled(
                if rest.is_empty() {
                    marker.to_owned()
                } else {
                    format!("{marker} ")
                },
                if task.checked {
                    Style::default().fg(palette.link)
                } else {
                    Style::default().fg(palette.muted_foreground)
                },
            ));
            if !rest.is_empty() {
                let mut style = markdown_span_style(span.style, line_style, palette);
                if task.checked {
                    style = style.add_modifier(Modifier::CROSSED_OUT);
                }
                spans.push(Span::styled(rest.to_owned(), style));
            }
        } else {
            spans.push(Span::styled(
                span.text.clone(),
                markdown_span_style(span.style, line_style, palette),
            ));
        }
    }
    Line::from(spans)
}

/// A structured table row laid out as terminal columns. The divider becomes a rule.
fn note_table_line(table: &MarkdownTableRow, palette: Palette) -> Line<'static> {
    let separator_style = Style::default().fg(palette.muted_foreground);
    if table.divider {
        let mut text = String::new();
        for (column, width) in table.widths.iter().enumerate() {
            if column > 0 {
                text.push('┼');
            }
            text.push_str(&"─".repeat(*width));
        }
        return Line::from(Span::styled(text, separator_style));
    }
    let mut spans = Vec::new();
    for (column, width) in table.widths.iter().enumerate() {
        if column > 0 {
            spans.push(Span::styled(" │ ", separator_style));
        }
        let text: String = table
            .cells
            .get(column)
            .map(|cell| cell.iter().map(|span| span.text.as_str()).collect())
            .unwrap_or_default();
        let padded = pad_cell(
            &text,
            *width,
            table.alignment.get(column).copied().unwrap_or_default(),
        );
        let style = if table.header {
            Style::default()
                .fg(palette.foreground)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        spans.push(Span::styled(padded, style));
    }
    Line::from(spans)
}

fn pad_cell(text: &str, width: usize, alignment: ColumnAlignment) -> String {
    let length = text.chars().count();
    let pad = width.saturating_sub(length);
    match alignment {
        ColumnAlignment::Right => format!("{}{text}", " ".repeat(pad)),
        ColumnAlignment::Center => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
        ColumnAlignment::Left | ColumnAlignment::None => {
            format!("{text}{}", " ".repeat(pad))
        }
    }
}

/// Split a rendered task span into its `[x]` marker and the remaining text.
fn split_task_text(text: &str) -> (&str, &str) {
    if text.len() >= 3 && text.starts_with('[') && text.as_bytes()[2] == b']' {
        let rest = &text[3..];
        (&text[..3], rest.strip_prefix(' ').unwrap_or(rest))
    } else {
        (text, "")
    }
}

pub fn draw_table_trash(
    frame: &mut Frame,
    trash: &[sheetah_model::frontend::TrashedTable],
    selected: usize,
    confirm: u8,
    palette: crate::theme::Palette,
) {
    let area = frame.area();
    let width = area.width.saturating_sub(8).min(80);
    let height = (trash.len() as u16 + 4).clamp(6, area.height.saturating_sub(4));
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let popup = Rect::new(x, y, width, height);
    frame.render_widget(ratatui::widgets::Clear, popup);
    let items: Vec<ListItem> = if trash.is_empty() {
        vec![ListItem::new("(table trash is empty)")]
    } else {
        trash
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let marker = if i == selected { ">" } else { " " };
                ListItem::new(format!(
                    "{marker} {}  {}",
                    entry.table_name, entry.trash_name
                ))
            })
            .collect()
    };
    let mut list_state = ListState::default();
    if !trash.is_empty() {
        list_state.select(Some(selected.min(trash.len() - 1)));
    }
    let title = match confirm {
        1 => " Table Trash — Purge selected? (y/n) ",
        2 => " Table Trash — Purge ALL? (y/n) ",
        _ => " Table Trash (r restore, x purge, X purge all, Esc close) ",
    };
    frame.render_stateful_widget(
        List::new(items).block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(palette.border)),
        ),
        popup,
        &mut list_state,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use sheetah_model::{
        frontend::CommandPalette,
        frontend::Cursor,
        frontend::NoteTransclusion,
        frontend::Predicate,
        frontend::SearchHit,
        frontend::TableId,
        frontend::TableSummary,
        frontend::{ColumnEditor, ColumnFilter, ColumnFilterDraft},
        frontend::{ColumnKind, ColumnSchema},
        frontend::{Frontmatter, NoteId, NoteSummary, NoteUid},
        frontend::{Index, Pos},
        frontend::{ViewDefinition, ViewId, ViewSpec},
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
        render_lines(state, width, height).join("")
    }

    /// Render the grid view to line-based text (trailing spaces trimmed per line).
    /// Used by golden snapshot tests.
    fn render_lines(state: &SpreadsheetState, width: u16, height: u16) -> Vec<String> {
        let mut tree = WorkspaceTree::new();
        tree.sync_tables("local", &state.tables).expect("sync tree");
        let mut view = TreeView::new(&tree);
        if let Some(id) = state.table_id {
            view.select(&NodeId::Table(id));
        }
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        terminal
            .draw(|frame| {
                draw(
                    frame,
                    state,
                    &tree,
                    &view,
                    false,
                    None,
                    Palette::default(),
                    "en",
                )
            })
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let mut lines = Vec::new();
        for y in 0..height {
            let mut line = String::new();
            for x in 0..width {
                line.push_str(buffer[(x, y)].symbol());
            }
            lines.push(line.trim_end().to_string());
        }
        lines
    }

    fn assert_golden(name: &str, actual: &str) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(name);
        if std::env::var_os("SHEETAH_UPDATE_GOLDENS").is_some() {
            std::fs::create_dir_all(path.parent().expect("golden parent")).expect("mkdir");
            std::fs::write(&path, actual).expect("write golden");
            return;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "missing golden {} ({error}); run with SHEETAH_UPDATE_GOLDENS=1 to create it",
                path.display()
            )
        });
        assert_eq!(
            actual,
            expected,
            "golden snapshot mismatch: {} (run with SHEETAH_UPDATE_GOLDENS=1 to accept)",
            path.display()
        );
    }

    /// Deterministic identity for fixtures: the same name always yields the same uid, so seeded
    /// notes and assertions about them construct equal ids.
    fn note_id(name: &str) -> NoteId {
        let mut hash: u128 = 0xcbf2_9ce4_8422_2325;
        let slug = name.trim().to_lowercase();

        let slug = slug.strip_suffix(".md").unwrap_or(&slug).replace(' ', "-");

        for byte in slug.bytes() {
            hash ^= u128::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        NoteId::new(NoteUid::from_u128(hash | 1), name).expect("test note name should be valid")
    }

    #[test]
    fn status_line_shows_active_table_view_and_status() {
        assert_eq!(
            status_line(&state(), "en"),
            "Sheetah — Budget — Q3 Summary — ready"
        );

        let mut state = state();
        state.views.clear();
        assert_eq!(
            status_line(&state, "en"),
            "Sheetah — Budget — default — ready"
        );
    }

    #[test]
    fn status_line_shows_the_filter_draft_while_typing() {
        let mut state = state();
        state.filter_draft = Some(ColumnFilterDraft {
            column: 1,
            text: "ell".to_string(),
        });
        assert_eq!(
            status_line(&state, "en"),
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
    fn column_widths_shrinking_matches_one_character_at_a_time() {
        fn baseline(mut widths: Vec<u16>, minimum: u16, mut excess: u16) -> Vec<u16> {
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

        let cases = [
            vec![32, 32, 32, 32],
            vec![32, 10, 32, 11, 32],
            vec![15, 32, 10, 32],
            vec![10, 10, 10, 32, 32, 32],
            vec![32, 31, 30, 29, 28, 27],
        ];
        for original in cases {
            for minimum in [1, 3, 5, 8, 10] {
                for excess in [0, 1, 2, 5, 10, 20, 50, 100] {
                    assert_eq!(
                        shrink_column_widths(original.clone(), minimum, excess),
                        baseline(original.clone(), minimum, excess)
                    );
                }
            }
        }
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
        let help = help_line_localized("en");
        for key in [
            "move", "edit", "column", "sort", "filter", "commands", "new", "rename", "import",
            "export", "delete", "row", "col", "insert", "save", "switch", "view", "quit",
        ] {
            assert!(help.contains(key), "missing {key} in help line");
        }
    }

    #[test]
    fn path_prompt_line_names_the_operation_and_the_draft() {
        let mut state = state();
        assert_eq!(path_prompt_line_localized(&state, "en"), None);

        state.path_prompt = Some(PathPrompt::ImportCsv);
        state.path_draft = "leads.csv".to_string();
        assert_eq!(
            path_prompt_line_localized(&state, "en"),
            Some("Import CSV from: leads.csv  (Enter run, Esc cancel)".to_string())
        );

        state.path_prompt = Some(PathPrompt::ExportCsv);
        assert_eq!(
            path_prompt_line_localized(&state, "en"),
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
    fn command_palette_lines_show_query_entries_and_selection() {
        assert_eq!(command_palette_lines(&state(), "en"), None);

        let mut state = state();
        state.command_palette = Some(sheetah_model::frontend::CommandPalette::open(&state));
        let lines = command_palette_lines(&state, "en").expect("palette lines");
        assert_eq!(lines[0], "> ");
        assert!(lines.iter().any(|line| line == "> New table"));
        assert!(lines.last().expect("hint").contains("Enter run"));

        let mut palette = sheetah_model::frontend::CommandPalette::open(&state);
        palette.set_query("csv".to_string(), &state);
        palette.move_selection(1);
        state.command_palette = Some(palette);
        let lines = command_palette_lines(&state, "en").expect("palette lines");
        assert!(lines.iter().any(|line| line == "> Export CSV"));
        assert!(lines.iter().any(|line| line == "  Import CSV"));
    }

    #[test]
    fn draw_renders_the_command_palette() {
        let mut state = state();
        state.command_palette = Some(sheetah_model::frontend::CommandPalette::open(&state));
        let screen = render_text(&state, 80, 50);
        assert!(screen.contains("Commands"));
        assert!(screen.contains("New table"));
        assert!(screen.contains("Type to filter"));
    }

    #[test]
    fn command_palette_lines_mark_the_selection_and_empty_results() {
        let mut state = state();
        let mut palette = CommandPalette::open(&state);
        palette.set_query("zzz".to_string(), &state);
        state.command_palette = Some(palette);
        let lines = command_palette_lines(&state, "en").expect("palette lines");
        assert!(lines.iter().any(|line| line == "No matching commands"));

        let mut palette = CommandPalette::open(&state);
        palette.move_selection(1);
        state.command_palette = Some(palette);
        let lines = command_palette_lines(&state, "en").expect("palette lines");
        assert_eq!(
            lines.iter().filter(|line| line.starts_with("> ")).count(),
            2
        );
        assert_eq!(
            lines[1..]
                .iter()
                .filter(|line| line.starts_with('>'))
                .count(),
            1
        );
        assert!(lines.iter().any(|line| line == "> New named table…"));
    }

    #[test]
    fn command_step_lines_show_prompt_choices_and_selection() {
        assert_eq!(command_step_lines(&state(), "en"), None);

        let mut choice = state();
        choice.command_step = sheetah_model::frontend::multi_step_flow("table.switch", &choice);
        let lines = command_step_lines(&choice, "en").expect("step lines");
        assert_eq!(lines[0], "Choose a table");
        assert!(lines.iter().any(|line| line == "> Budget"));
        assert!(lines.iter().any(|line| line == "  Notes"));
        assert!(lines.last().expect("hint").contains("Enter next"));

        let mut named = state();
        named.command_step = sheetah_model::frontend::multi_step_flow("table.new-named", &named);
        let lines = command_step_lines(&named, "en").expect("free-text step lines");
        assert_eq!(lines[0], "Table name");
        assert!(!lines.iter().any(|line| line.contains("Budget")));
    }

    #[test]
    fn theme_step_lines_carry_preview_swatches() {
        let mut themed = state();
        themed.command_step = sheetah_model::frontend::multi_step_flow("appearance.theme", &themed);
        let lines = theme_step_lines(&themed, "en");
        let rip_line = lines
            .iter()
            .find(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.contains("Rip and Tear"))
            })
            .expect("rip and tear option line");
        // The Aa chip paints Rip and Tear's own bg/fg; the dot its accent.
        let chip = rip_line
            .spans
            .iter()
            .find(|span| span.content.contains("Aa"))
            .expect("preview chip span");
        assert_eq!(
            chip.style.bg,
            Some(ratatui::style::Color::Rgb(0x2d, 0x2b, 0x55))
        );
        assert_eq!(
            chip.style.fg,
            Some(ratatui::style::Color::Rgb(0xb8, 0xb2, 0xf2))
        );
        let dot = rip_line
            .spans
            .iter()
            .find(|span| span.content.contains('●'))
            .expect("accent dot span");
        assert_eq!(
            dot.style.fg,
            Some(ratatui::style::Color::Rgb(0xfa, 0xd0, 0x00))
        );
    }

    #[test]
    fn draw_skips_a_command_palette_that_cannot_fit() {
        let mut state = state();
        state.command_palette = Some(CommandPalette::open(&state));
        let screen = render_text(&state, 30, 6);
        assert!(!screen.contains("Commands"));
    }

    #[test]
    fn visible_range_windows_around_the_selection() {
        // Everything fits.
        assert_eq!(visible_range(0, 5, 10), (0, 5));
        assert_eq!(visible_range(4, 5, 10), (0, 5));
        // Past the first page the selection lands on the last visible row
        // (ratatui offset-0 behavior).
        assert_eq!(visible_range(9, 100, 10), (0, 10));
        assert_eq!(visible_range(10, 100, 10), (1, 11));
        assert_eq!(visible_range(50, 100, 10), (41, 51));
        assert_eq!(visible_range(99, 100, 10), (90, 100));
        // Out-of-range selection clamps to the last row.
        assert_eq!(visible_range(500, 100, 10), (90, 100));
        // Degenerate viewports build nothing.
        assert_eq!(visible_range(0, 0, 10), (0, 0));
        assert_eq!(visible_range(3, 100, 0), (0, 0));
        assert_eq!(visible_range(0, 100, 1), (0, 1));
    }

    #[test]
    fn visible_column_range_keeps_selection_visible() {
        let widths = vec![10, 10, 10, 10, 10];
        // Everything fits.
        assert_eq!(visible_column_range(0, &widths, 100), (0, 5));
        // Window around selection, preferring leftward context.
        assert_eq!(visible_column_range(4, &widths, 20), (3, 5));
        assert_eq!(visible_column_range(2, &widths, 20), (1, 3));
        // Selection wider than available still shows it.
        assert_eq!(visible_column_range(1, &[10, 50, 10], 20), (1, 2));
        // Degenerate.
        assert_eq!(visible_column_range(0, &[], 20), (0, 0));
        assert_eq!(visible_column_range(0, &widths, 0), (0, 0));
    }

    #[test]
    fn draw_keeps_far_selection_visible_in_large_grid() {
        let columns = 40usize;
        let rows = 200usize;
        let mut cells = Vec::new();
        let mut row_order = Vec::new();
        for r in 0..rows {
            row_order.push(r as u32);
            let mut row = Vec::new();
            for c in 0..columns {
                row.push(format!("r{r}c{c}"));
            }
            cells.push(row);
        }
        let mut state = state();
        state.cells = cells;
        state.row_order = row_order;
        state.column_names = (0..columns).map(|c| format!("C{c}")).collect();
        state.column_schemas = vec![ColumnSchema::default(); columns];
        state.column_field_ids = (1..=columns as u32).collect();
        state.next_field_id = columns as u32 + 1;
        state.selected = Pos {
            column: Index::new(35),
            row: Index::new(150),
        };
        let screen = render_text(&state, 80, 24);
        assert!(
            screen.contains("r150c35"),
            "selected far cell should be rendered:\n{screen}"
        );
        assert!(
            screen.contains("C35"),
            "selected far column header should be rendered:\n{screen}"
        );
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
    fn draw_renders_column_editor_popup() {
        let mut state = state();
        state.column_editor = Some(ColumnEditor {
            column: 0,
            name: "Total".to_string(),
            kind_index: 2,
        });
        let screen = render_text(&state, 80, 24);
        assert!(screen.contains("Column"));
        assert!(screen.contains("Type options:"));
        assert!(screen.contains("Total"));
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

    fn markdown_line_texts(text: &str) -> Vec<String> {
        markdown_cell_text(&state(), 1, text, Style::default(), Palette::default())
            .lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn markdown_headings_render_without_their_source_prefix() {
        let text = markdown_cell_text(
            &state(),
            1,
            "# Title\n",
            Style::default(),
            Palette::default(),
        );
        let line = &text.lines[0];
        let content: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(content, "Title");
        assert!(
            line.spans
                .iter()
                .all(|span| span.style.fg == Some(Palette::default().foreground)
                    && span.style.add_modifier.contains(Modifier::BOLD))
        );
    }

    #[test]
    fn markdown_lists_render_with_bullets() {
        let text = markdown_cell_text(
            &state(),
            1,
            "- item\n",
            Style::default(),
            Palette::default(),
        );
        let line = &text.lines[0];
        assert_eq!(line.spans[0].content.as_ref(), "• ");
        assert_eq!(
            line.spans[0].style.fg,
            Some(Palette::default().muted_foreground)
        );
    }

    #[test]
    fn markdown_tables_render_their_text_rows_with_table_style() {
        let text = markdown_cell_text(
            &state(),
            1,
            "| a | b |\n| --- | --- |\n| 1 | 2 |\n",
            Style::default(),
            Palette::default(),
        );
        let rows: Vec<_> = text
            .lines
            .iter()
            .filter(|line| {
                line.spans
                    .iter()
                    .any(|span| span.content.trim_start().starts_with('|'))
            })
            .collect();
        assert_eq!(rows.len(), 3);
        let header: String = rows[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(header, "| a | b |");
        assert!(
            rows[0]
                .spans
                .iter()
                .all(|span| span.style.fg == Some(Palette::default().foreground))
        );
    }

    #[test]
    fn markdown_task_markers_render_with_their_state() {
        assert_eq!(
            markdown_line_texts("- [x] done\n- [ ] todo\n"),
            vec!["• [x] done", "• [ ] todo"]
        );
    }

    fn notes_state(body: &str) -> NotesState {
        NotesState {
            notes: vec![NoteSummary {
                id: note_id("Trip"),
                title: "Trip".to_owned(),
                tags: vec!["travel".to_owned()],
                aliases: Vec::new(),
            }],
            selected: Some(note_id("Trip")),
            source: format!("---\ntitle: Trip\ntags: [travel]\n---\n\n{body}"),
            draft: format!("---\ntitle: Trip\ntags: [travel]\n---\n\n{body}"),
            body: body.to_owned(),
            frontmatter: Frontmatter {
                uid: Some(note_id("Trip").uid),
                title: Some("Trip".to_owned()),
                tags: vec!["travel".to_owned()],
                aliases: Vec::new(),
            },
            status: "ready".to_owned(),
            ..NotesState::default()
        }
    }

    #[test]
    fn notes_view_renders_properties_headings_bullets_tables_tasks_and_transclusions() {
        let mut state = notes_state(
            "# Title\n\n- bullet\n\n| Item | Qty |\n| :-- | --: |\n| Tent | 2 |\n\n- [x] done\n\n![[Packing]]\n",
        );
        state.transclusions.insert(
            note_id("Packing").uid,
            NoteTransclusion {
                id: note_id("Packing"),
                title: "Packing".to_owned(),
                body: "Socks.\n".to_owned(),
            },
        );

        let lines = note_live_lines(&state, Palette::default());
        let text: Vec<String> = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        assert!(text.iter().any(|line| line == "Title: Trip"));
        assert!(text.iter().any(|line| line == "Title"));
        assert!(text.iter().any(|line| line.contains("• bullet")));
        assert!(
            text.iter()
                .any(|line| line.contains("Tent") && line.contains("│"))
        );
        assert!(
            text.iter()
                .any(|line| line.contains("[x]") && line.contains("done"))
        );
        assert!(text.iter().any(|line| line.contains("↳ Packing")));
        assert!(text.iter().any(|line| line.contains("Socks.")));
    }

    #[test]
    fn draw_notes_renders_the_list_properties_and_body() {
        let state = notes_state("# Heading\n\n- bullet\n");
        let mut terminal = Terminal::new(TestBackend::new(90, 20)).expect("test terminal");
        terminal
            .draw(|frame| draw_notes(frame, &state, 0, Palette::default(), "en"))
            .expect("draw");
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();

        assert!(screen.contains("Notes"));
        assert!(screen.contains("Trip"));
        assert!(screen.contains("Heading"));
        assert!(screen.contains("• bullet"));
    }

    #[test]
    fn note_live_lines_show_source_only_on_cursor_and_selection_lines() {
        let mut state = notes_state("");
        state.editing = true;
        state.source = "hello\nworld".to_owned();
        state.draft = "hello\nworld".to_owned();
        state.cursor = Cursor { line: 1, column: 2 };
        state.selection_anchor = Some(Cursor { line: 0, column: 0 });

        let lines = note_live_lines(&state, Palette::default());
        let text_of = |line: &Line<'static>| -> String {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        };
        let hello = lines
            .iter()
            .find(|line| text_of(line) == "hello")
            .expect("raw hello line");
        assert!(
            hello
                .spans
                .iter()
                .all(|span| span.style.bg == Some(Palette::default().selected))
        );
        let world = lines
            .iter()
            .find(|line| text_of(line).starts_with("world"))
            .expect("raw world line");
        assert!(world.spans.iter().any(|span| {
            span.content == "r" && span.style.bg == Some(Palette::default().foreground)
        }));
    }

    #[test]
    fn draw_notes_renders_the_editor_when_editing() {
        let mut state = notes_state("");
        state.editing = true;
        state.draft = "draft text".to_owned();
        state.cursor = Cursor { line: 0, column: 0 };

        let mut terminal = Terminal::new(TestBackend::new(80, 20)).expect("test terminal");
        terminal
            .draw(|frame| draw_notes(frame, &state, 0, Palette::default(), "en"))
            .expect("draw");
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();

        assert!(screen.contains("draft text"));
        assert!(screen.contains("Ctrl+S save"));
    }

    #[test]
    fn note_search_lines_render_the_query_and_ranked_hits() {
        let mut state = notes_state("");
        state.search_mode = Some(NotesSearchMode::Search);
        state.search_query = "tent".to_owned();
        state.search_results = vec![SearchHit {
            id: note_id("Trip"),
            title: "Trip".to_owned(),
            line: 4,
            detail: "tent and stove".to_owned(),
        }];

        let lines = note_search_lines(&state, Palette::default());
        let text: Vec<String> = lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect()
            })
            .collect();

        assert!(text.iter().any(|line| line.contains("Search: tent")));
        assert!(
            text.iter()
                .any(|line| line.contains("Trip") && line.contains("L4"))
        );
        assert!(text.iter().any(|line| line.contains("Enter open")));
    }

    #[test]
    fn golden_grid_default() {
        let actual = render_lines(&state(), 80, 12).join("\n") + "\n";
        assert_golden("tui_grid_default.txt", &actual);
    }

    #[test]
    fn golden_grid_editing() {
        let mut state = state();
        state.editing = true;
        state.draft = "hello".to_string();
        let actual = render_lines(&state, 80, 12).join("\n") + "\n";
        assert_golden("tui_grid_editing.txt", &actual);
    }

    #[test]
    fn golden_grid_command_palette() {
        let mut state = state();
        state.command_palette = Some(CommandPalette::open(&state));
        let actual = render_lines(&state, 80, 16).join("\n") + "\n";
        assert_golden("tui_grid_command_palette.txt", &actual);
    }

    #[test]
    fn golden_grid_path_prompt() {
        let mut state = state();
        state.path_prompt = Some(PathPrompt::ImportCsv);
        state.path_draft = "/tmp/budget.csv".to_string();
        let actual = render_lines(&state, 80, 12).join("\n") + "\n";
        assert_golden("tui_grid_path_prompt.txt", &actual);
    }

    #[test]
    fn golden_grid_rename_prompt() {
        let mut state = state();
        state.renaming = true;
        state.rename_draft = "Budget2".to_string();
        let actual = render_lines(&state, 80, 12).join("\n") + "\n";
        assert_golden("tui_grid_rename_prompt.txt", &actual);
    }

    #[test]
    fn golden_grid_column_editor() {
        let mut state = state();
        state.column_editor = Some(ColumnEditor {
            column: 0,
            name: "Amount".to_string(),
            kind_index: 0,
        });
        let actual = render_lines(&state, 80, 14).join("\n") + "\n";
        assert_golden("tui_grid_column_editor.txt", &actual);
    }

    #[test]
    fn golden_grid_filter_draft() {
        let mut state = state();
        state.filter_draft = Some(ColumnFilterDraft {
            column: 1,
            text: "ell".to_string(),
        });
        let actual = render_lines(&state, 80, 12).join("\n") + "\n";
        assert_golden("tui_grid_filter_draft.txt", &actual);
    }

    #[test]
    fn golden_notes_default() {
        let state = notes_state("# Hello\n\nBody text.");
        let mut terminal = Terminal::new(TestBackend::new(80, 14)).expect("test terminal");
        terminal
            .draw(|frame| draw_notes(frame, &state, 0, Palette::default(), "en"))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let mut lines = Vec::new();
        for y in 0..14 {
            let mut line = String::new();
            for x in 0..80 {
                line.push_str(buffer[(x, y)].symbol());
            }
            lines.push(line.trim_end().to_string());
        }
        let actual = lines.join("\n") + "\n";
        assert_golden("tui_notes_default.txt", &actual);
    }
}
