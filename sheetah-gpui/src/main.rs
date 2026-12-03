#![cfg_attr(target_family = "wasm", no_main)]

mod fonts;

use gpui::{
    div, prelude::*, px, rgb, size, App, Bounds, ClickEvent, Context, Decorations, Div,
    FocusHandle, Focusable, FontWeight, HighlightStyle, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Render, Stateful, StyledText, TitlebarOptions, Window,
    WindowBounds, WindowButton, WindowButtonLayout, WindowControlArea, WindowControls,
    WindowDecorations, WindowOptions, MAX_BUTTONS_PER_SIDE,
};
use gpui_platform::application;
use sheetah_model::backend::BackendOptions;
use sheetah_model::backends::sqlite::SqliteBackend;
use sheetah_model::markdown::{render_markdown, InlineStyle};
use sheetah_model::schema::ColumnKind;
use sheetah_model::session::{
    next_view_name, ColumnEditor, InputMode, PathPrompt, SpreadsheetSession, SpreadsheetState,
};
use sheetah_model::table::TableId;
use sheetah_model::view::{ViewDefinition, ViewId};
use std::sync::Arc;
use tokio::sync::RwLock;

struct Spreadsheet {
    session: SpreadsheetSession<SqliteBackend>,
    titlebar_drag_armed: bool,
    column_dropdown_open: bool,
    focus_handle: FocusHandle,
}

/// A key press reduced to the session command it means. Keeping this decision pure lets the GPUI
/// event handler stay a thin dispatcher and makes every mode testable without a window.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyAction {
    /// No state change and no repaint.
    Ignore,
    /// A state change that still needs the generic repaint at the end of `handle_key`.
    Notify,
    ConfirmDelete,
    CancelDelete,
    ConfirmColumnDelete,
    CancelColumnDelete,
    RequestDeleteColumn,
    DeleteRow,
    InsertRowAt,
    InsertColumnAt,
    MoveColumn(i32),
    CommitColumnEditor,
    CancelColumnEditor,
    PopColumnEditorChar,
    CycleColumnEditor(i32),
    InsertColumnEditor(String),
    CommitRename,
    CancelRename,
    PopRenameChar,
    InsertRename(String),
    BeginImportCsv,
    BeginExportCsv,
    CommitPathPrompt,
    CancelPathPrompt,
    PopPathChar,
    InsertPath(String),
    CommitViewRename,
    CancelViewRename,
    PopViewRenameChar,
    InsertViewRename(String),
    CommitEdit,
    CancelEdit,
    PopEditChar,
    InsertEdit(String),
    StartEdit,
    BeginColumnEditor,
    CycleSort,
    BeginFilter,
    ApplyFilter,
    CancelFilter,
    PopFilterChar,
    InsertFilter(String),
    ApplyTagFilter,
    CancelTagFilter,
    PopTagFilterChar,
    InsertTagFilter(String),
    MoveSelection(i32, i32),
}

fn typed_text(key: &str, key_char: Option<&str>) -> String {
    key_char.unwrap_or(key).chars().collect()
}

fn key_action(
    state: &SpreadsheetState,
    blocked: bool,
    key: &str,
    key_char: Option<&str>,
) -> KeyAction {
    if blocked {
        return KeyAction::Ignore;
    }
    let typed = typed_text(key, key_char);
    match state.input_mode() {
        InputMode::ConfirmDelete => match key {
            "y" | "enter" => KeyAction::ConfirmDelete,
            "n" | "escape" => KeyAction::CancelDelete,
            _ => KeyAction::Ignore,
        },
        InputMode::ConfirmColumnDelete => match key {
            "y" | "enter" => KeyAction::ConfirmColumnDelete,
            "n" | "escape" => KeyAction::CancelColumnDelete,
            _ => KeyAction::Ignore,
        },
        InputMode::ColumnEditor => match key {
            "enter" => KeyAction::CommitColumnEditor,
            "escape" => KeyAction::CancelColumnEditor,
            "backspace" => KeyAction::PopColumnEditorChar,
            "up" => KeyAction::CycleColumnEditor(-1),
            "down" => KeyAction::CycleColumnEditor(1),
            _ => KeyAction::InsertColumnEditor(typed),
        },
        InputMode::Renaming => match key {
            "enter" => KeyAction::CommitRename,
            "escape" => KeyAction::CancelRename,
            "backspace" => KeyAction::PopRenameChar,
            _ => KeyAction::InsertRename(typed),
        },
        InputMode::PathPrompt => match key {
            "enter" => KeyAction::CommitPathPrompt,
            "escape" => KeyAction::CancelPathPrompt,
            "backspace" => KeyAction::PopPathChar,
            _ => KeyAction::InsertPath(typed),
        },
        InputMode::RenamingView => match key {
            "enter" => KeyAction::CommitViewRename,
            "escape" => KeyAction::CancelViewRename,
            "backspace" => KeyAction::PopViewRenameChar,
            _ => KeyAction::InsertViewRename(typed),
        },
        InputMode::Editing => match key {
            "enter" => KeyAction::CommitEdit,
            "escape" => KeyAction::CancelEdit,
            "backspace" => KeyAction::PopEditChar,
            "up" | "down" | "left" | "right" => KeyAction::Notify,
            _ => KeyAction::InsertEdit(typed),
        },
        InputMode::Grid => {
            if state.filter_draft.is_some() {
                return match key {
                    "enter" => KeyAction::ApplyFilter,
                    "escape" => KeyAction::CancelFilter,
                    "backspace" => KeyAction::PopFilterChar,
                    // Navigation keys are not text while a filter draft is open.
                    "up" | "down" | "left" | "right" => KeyAction::Ignore,
                    _ => KeyAction::InsertFilter(typed),
                };
            }
            if state.tag_filter_editing {
                return match key {
                    "enter" => KeyAction::ApplyTagFilter,
                    "escape" => KeyAction::CancelTagFilter,
                    "backspace" => KeyAction::PopTagFilterChar,
                    _ => KeyAction::InsertTagFilter(typed),
                };
            }
            if state.table_id.is_none() {
                return KeyAction::Ignore;
            }
            match key {
                "enter" => KeyAction::StartEdit,
                "e" => KeyAction::BeginColumnEditor,
                "o" => KeyAction::CycleSort,
                "/" => KeyAction::BeginFilter,
                "i" => KeyAction::BeginImportCsv,
                "w" => KeyAction::BeginExportCsv,
                "escape" => KeyAction::CancelEdit,
                // Shifted letters keep their lowercase `key`, so the shifted intent is read from
                // the typed character: x/X delete row/column, A/C insert at the selection.
                "x" => match key_char {
                    Some("X") => KeyAction::RequestDeleteColumn,
                    _ => KeyAction::DeleteRow,
                },
                "a" if key_char == Some("A") => KeyAction::InsertRowAt,
                "c" if key_char == Some("C") => KeyAction::InsertColumnAt,
                "<" => KeyAction::MoveColumn(-1),
                ">" => KeyAction::MoveColumn(1),
                "up" => KeyAction::MoveSelection(0, -1),
                "down" => KeyAction::MoveSelection(0, 1),
                "left" => KeyAction::MoveSelection(-1, 0),
                "right" => KeyAction::MoveSelection(1, 0),
                _ => KeyAction::Notify,
            }
        }
    }
}

impl Spreadsheet {
    fn new(cx: &mut Context<Self>) -> Self {
        let backend = Arc::new(RwLock::new(SqliteBackend::new(
            BackendOptions::local_sqlite(),
        )));
        let this = Self {
            session: SpreadsheetSession::new(backend),
            titlebar_drag_armed: false,
            column_dropdown_open: false,
            focus_handle: cx.focus_handle(),
        };
        let session = this.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.open().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        this
    }

    fn state(&self) -> SpreadsheetState {
        self.session.state()
    }

    fn select_table(&mut self, id: TableId, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.select_table(id).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn create_table(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.state().table_id.is_none() {
            return;
        }
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.create_table().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Create the next free `ViewN` on the active table and switch to it.
    fn create_view(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let state = self.state();
        if state.table_id.is_none() {
            return;
        }
        let name = next_view_name(&state.views);
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.create_view(&name).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn select_view(&mut self, id: ViewId, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            session.select_view(id).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn begin_view_rename(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.session.begin_view_rename();
        cx.notify();
    }

    fn commit_view_rename(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.commit_view_rename().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Delete the active view; the session refuses to delete a table's last remaining view.
    fn delete_view(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let state = self.state();
        if state.table_id.is_none() {
            return;
        }
        let id = state.active_view;
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.delete_view(id).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn begin_rename(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.session.begin_rename();
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.commit_rename().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn begin_import_csv(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.session.begin_import_csv();
        cx.notify();
    }

    fn begin_export_csv(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.session.begin_export_csv();
        cx.notify();
    }

    fn commit_path_prompt(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.commit_path_prompt().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn request_delete(&mut self, cx: &mut Context<Self>) {
        self.session.request_delete();
        cx.notify();
    }

    fn cancel_delete(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.session.cancel_delete();
        cx.notify();
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.confirm_delete().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn handle_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let blocked =
            modifiers.control || modifiers.alt || modifiers.platform || modifiers.function;
        let state = self.state();
        match key_action(
            &state,
            blocked,
            event.keystroke.key.as_str(),
            event.keystroke.key_char.as_deref(),
        ) {
            KeyAction::Ignore => return,
            KeyAction::Notify => {}
            KeyAction::ConfirmDelete => {
                self.confirm_delete(cx);
                return;
            }
            KeyAction::CancelDelete => self.session.cancel_delete(),
            KeyAction::ConfirmColumnDelete => {
                self.confirm_delete_column(cx);
                return;
            }
            KeyAction::CancelColumnDelete => self.session.cancel_delete_column(),
            KeyAction::RequestDeleteColumn => self.session.request_delete_column(),
            KeyAction::DeleteRow => {
                self.delete_row(cx);
                return;
            }
            KeyAction::InsertRowAt => {
                self.insert_row_at(cx);
                return;
            }
            KeyAction::InsertColumnAt => {
                self.insert_column_at(cx);
                return;
            }
            KeyAction::MoveColumn(delta) => {
                self.move_column_by(delta, cx);
                return;
            }
            KeyAction::CommitColumnEditor => {
                self.commit_column_editor(cx);
                return;
            }
            KeyAction::CancelColumnEditor => self.cancel_column_editor(cx),
            KeyAction::PopColumnEditorChar => self.session.pop_column_editor_char(),
            KeyAction::CycleColumnEditor(direction) => {
                self.session.cycle_column_editor_kind(direction)
            }
            KeyAction::InsertColumnEditor(text) => {
                for character in text.chars() {
                    self.session.push_column_editor_char(character);
                }
            }
            KeyAction::CommitRename => {
                self.commit_rename(cx);
                return;
            }
            KeyAction::CancelRename => self.session.cancel_rename(),
            KeyAction::PopRenameChar => self.session.pop_rename_char(),
            KeyAction::InsertRename(text) => {
                for character in text.chars() {
                    self.session.push_rename_char(character);
                }
            }
            KeyAction::BeginImportCsv => self.session.begin_import_csv(),
            KeyAction::BeginExportCsv => self.session.begin_export_csv(),
            KeyAction::CommitPathPrompt => {
                self.commit_path_prompt(cx);
                return;
            }
            KeyAction::CancelPathPrompt => self.session.cancel_path_prompt(),
            KeyAction::PopPathChar => self.session.pop_path_char(),
            KeyAction::InsertPath(text) => {
                for character in text.chars() {
                    self.session.push_path_char(character);
                }
            }
            KeyAction::CommitViewRename => {
                self.commit_view_rename(cx);
                return;
            }
            KeyAction::CancelViewRename => self.session.cancel_view_rename(),
            KeyAction::PopViewRenameChar => self.session.pop_view_rename_char(),
            KeyAction::InsertViewRename(text) => {
                for character in text.chars() {
                    self.session.push_view_rename_char(character);
                }
            }
            KeyAction::CommitEdit => {
                self.commit_edit(cx);
                return;
            }
            KeyAction::CancelEdit => self.session.cancel_edit(),
            KeyAction::PopEditChar => self.session.pop_edit_char(),
            KeyAction::InsertEdit(text) => {
                for character in text.chars() {
                    self.session.push_edit_char(character);
                }
            }
            KeyAction::StartEdit => self.session.start_edit(),
            KeyAction::BeginColumnEditor => self.begin_column_editor(state.selected_column(), cx),
            KeyAction::CycleSort => self.cycle_sort(state.selected_column(), cx),
            KeyAction::BeginFilter => self.begin_filter(state.selected_column(), cx),
            KeyAction::ApplyFilter => {
                self.apply_filter(cx);
                return;
            }
            KeyAction::CancelFilter => self.session.cancel_filter(),
            KeyAction::PopFilterChar => self.session.pop_filter_char(),
            KeyAction::InsertFilter(text) => {
                for character in text.chars() {
                    self.session.push_filter_char(character);
                }
            }
            KeyAction::ApplyTagFilter => {
                self.apply_tag_filter(cx);
                return;
            }
            KeyAction::CancelTagFilter => self.session.cancel_tag_filter(),
            KeyAction::PopTagFilterChar => self.session.pop_tag_filter_char(),
            KeyAction::InsertTagFilter(text) => {
                for character in text.chars() {
                    self.session.push_tag_filter_char(character);
                }
            }
            KeyAction::MoveSelection(columns, rows) => self.session.move_selection(columns, rows),
        }
        cx.notify();
    }

    fn commit_edit(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.commit_edit().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn begin_column_editor(&mut self, column: u32, cx: &mut Context<Self>) {
        self.column_dropdown_open = false;
        self.session.begin_column_editor(column);
        cx.notify();
    }

    fn cycle_sort(&mut self, column: u32, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            session.cycle_sort(column).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Open a filter draft for `column` (the `⊂` affordance on the heading and the `/` key).
    fn begin_filter(&mut self, column: u32, cx: &mut Context<Self>) {
        self.session.begin_filter(column);
        cx.notify();
    }

    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.apply_filter().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn cancel_column_editor(&mut self, cx: &mut Context<Self>) {
        self.column_dropdown_open = false;
        self.session.cancel_column_editor();
        cx.notify();
    }

    fn commit_column_editor(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.commit_column_editor().await;
            this.update(cx, |this, cx| {
                this.column_dropdown_open = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn add_row(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.add_row().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn add_column(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.add_column().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Delete the selected row. Rows are not destructive enough to need a confirmation.
    fn delete_row(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.delete_row().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn insert_row_at(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.insert_row_at().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn insert_column_at(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.insert_column_at().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn request_delete_column(&mut self, cx: &mut Context<Self>) {
        self.session.request_delete_column();
        cx.notify();
    }

    fn cancel_delete_column(&mut self, cx: &mut Context<Self>) {
        self.session.cancel_delete_column();
        cx.notify();
    }

    fn confirm_delete_column(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.confirm_delete_column().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Move the selected column one slot in `delta` direction; a move past the grid edge is
    /// ignored. The bounds come from the rendered state, the move itself is session domain logic.
    fn move_column_by(&mut self, delta: i32, cx: &mut Context<Self>) {
        let state = self.state();
        let columns = state.cells.first().map_or(0, Vec::len) as i32;
        let selected = state.selected_column() as i32;
        let target = selected + delta;
        if !(0..columns).contains(&target) {
            return;
        }
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.move_column(selected as u32, target as u32).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn save(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.save().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    fn apply_tag_filter(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.apply_tag_filter().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }
}

impl Focusable for Spreadsheet {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Spreadsheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state();
        let column_count = state.cells.first().map_or(0, Vec::len);
        let mut columns: Vec<Stateful<Div>> = Vec::new();
        for column in 0..column_count {
            let column = column as u32;
            let width = px(grid_column_width_px(&state, column));
            // The heading's name cycles the sort; the `⊂` chip beside it opens a filter draft
            // for the column. Sibling targets, so one click cannot trigger both.
            let mut header = div()
                .id(format!("column-{column}"))
                .w(width)
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(0x45475a))
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id(format!("column-name-{column}"))
                        .flex_1()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.cycle_sort(column, cx);
                        }))
                        .child(div().text_sm().child(state.column_heading(column))),
                )
                .child(
                    div()
                        .id(format!("column-filter-{column}"))
                        .text_xs()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.begin_filter(column, cx);
                        }))
                        .child("⊂"),
                );
            if state.selected_column() == column {
                header = header.bg(rgb(0x585b70));
            }

            let mut column_element = div()
                .id(format!("grid-column-{column}"))
                .w(width)
                .flex()
                .flex_col()
                .gap_1()
                .child(header);
            // `row_order` is the list of visible rows after sorts and filters; `displayed_cell`
            // maps each display row back to its stored row.
            for row in 0..state.row_order.len() {
                let row = row as u32;
                let selected = state.is_selected(column, row);
                let text = state.displayed_cell(column, row);
                let listener = cx.listener(move |this: &mut Self, _, _, cx| {
                    this.session.select_cell(column, row);
                    cx.notify();
                });

                let mut cell = div()
                    .id(format!("cell-{column}-{row}"))
                    .on_click(listener)
                    .w(width)
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x313244))
                    .child(markdown_cell_text(&state, column, &text));
                if selected {
                    cell = cell.bg(rgb(0x585b70));
                }
                column_element = column_element.child(cell);
            }
            columns.push(column_element);
        }

        let mut table_list = div()
            .id("tables")
            .w(px(220.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(0x11111b))
            .child(div().text_sm().child("Project"))
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x1e1e2e))
                    .child("Local"),
            )
            .children(state.backends.iter().map(|backend| {
                let selected = state.selected_backend.as_deref() == Some(backend.name.as_str());
                let mut item = div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .child(format!("{} ({})", backend.name, backend.kind));
                item = if selected {
                    item.bg(rgb(0x45475a))
                } else {
                    item.bg(rgb(0x313244))
                };
                item
            }))
            .child(div().text_sm().child("Tables"))
            .children({
                let mut rows: Vec<Stateful<Div>> = Vec::new();
                for table in &state.tables {
                    let id = table.id;
                    let selected = Some(id) == state.table_id;
                    let mut item = div()
                        .id(format!("table-{}", id.raw()))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_table(id, cx);
                        }))
                        .child(table.name.clone());
                    item = if selected {
                        item.bg(rgb(0x585b70))
                    } else {
                        item.bg(rgb(0x313244))
                            .hover(|style| style.bg(rgb(0x45475a)))
                    };
                    rows.push(item);
                    // The active table lists its views beneath it, in the same row style.
                    if selected {
                        for view in &state.views {
                            let view_id = view.id;
                            let (row_id, label, active) = view_row(&state, view);
                            let mut row = div()
                                .id(row_id)
                                .pl_4()
                                .pr_2()
                                .py_1()
                                .rounded_md()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_view(view_id, cx);
                                }))
                                .child(label);
                            row = if active {
                                row.bg(rgb(0x585b70))
                            } else {
                                row.bg(rgb(0x313244)).hover(|style| style.bg(rgb(0x45475a)))
                            };
                            rows.push(row);
                        }
                    }
                }
                rows
            })
            .child(
                div()
                    .id("tag-filter")
                    .on_click(cx.listener(move |this, _, _, _cx| this.session.begin_tag_filter()))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(if state.tag_filter_editing {
                        rgb(0x45475a)
                    } else {
                        rgb(0x313244)
                    })
                    .child(if state.tag_filter_draft.is_empty() {
                        "Search tags...".to_string()
                    } else {
                        state.tag_filter_draft.clone()
                    }),
            )
            .children(
                (!state.tag_results.is_empty() || state.tag_filter.is_some())
                    .then(|| div().text_sm().child("Tag results")),
            )
            .children(state.tag_results.iter().map(|table| {
                let id = table.id;
                div()
                    .id(format!("tag-result-{}", id.raw()))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x313244))
                    .hover(|style| style.bg(rgb(0x45475a)))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_table(id, cx)))
                    .child(format!("# {}", table.name))
            }))
            .child(button("New table", cx.listener(Self::create_table)))
            .child(button("New view", cx.listener(Self::create_view)));
        if state.table_id.is_some() {
            table_list = table_list
                .child(button("Rename", cx.listener(Self::begin_rename)))
                .child(button("Import CSV", cx.listener(Self::begin_import_csv)))
                .child(button("Export CSV", cx.listener(Self::begin_export_csv)))
                .child(button(
                    "Delete",
                    cx.listener(|this: &mut Self, _, _, cx| {
                        this.request_delete(cx);
                    }),
                ))
                .child(button("Rename view", cx.listener(Self::begin_view_rename)))
                .child(button("Delete view", cx.listener(Self::delete_view)));
        }
        if state.renaming {
            table_list = table_list.child(
                div()
                    .id("rename-draft")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x313244))
                    .child(state.rename_draft.clone()),
            );
        }
        if state.path_prompt.is_some() {
            table_list = table_list.child(
                div()
                    .id("path-draft")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x313244))
                    .child(path_prompt_label(&state)),
            );
        }
        if state.renaming_view {
            table_list = table_list.child(
                div()
                    .id("view-rename-draft")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x313244))
                    .child(state.view_rename_draft.clone()),
            );
        }

        let mut main = div()
            .flex_1()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .p_4()
                    .pb_0()
                    .child(button("Add row", cx.listener(Self::add_row)))
                    .child(button("Add column", cx.listener(Self::add_column)))
                    .child(button(
                        "Insert row",
                        cx.listener(|this: &mut Self, _, _, cx| this.insert_row_at(cx)),
                    ))
                    .child(button(
                        "Insert column",
                        cx.listener(|this: &mut Self, _, _, cx| this.insert_column_at(cx)),
                    ))
                    .child(button(
                        "Delete row",
                        cx.listener(|this: &mut Self, _, _, cx| this.delete_row(cx)),
                    ))
                    .child(button(
                        "Delete column",
                        cx.listener(|this: &mut Self, _, _, cx| this.request_delete_column(cx)),
                    ))
                    .child(button(
                        "Col ◀",
                        cx.listener(|this: &mut Self, _, _, cx| this.move_column_by(-1, cx)),
                    ))
                    .child(button(
                        "Col ▶",
                        cx.listener(|this: &mut Self, _, _, cx| this.move_column_by(1, cx)),
                    ))
                    .child(button("Save", cx.listener(Self::save))),
            )
            .child(div().px_4().py_1().text_sm().child(status_line(&state)))
            .children(
                filter_draft_line(&state).map(|line| div().px_4().py_1().text_sm().child(line)),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .gap_2()
                    .px_4()
                    .pb_4()
                    .children(columns),
            );
        if let Some(editor) = state.column_editor.clone() {
            let dropdown_label = column_type_dropdown_label(&editor, self.column_dropdown_open);
            let mut panel = div()
                .mx_4()
                .mb_2()
                .p_3()
                .w(px(360.))
                .relative()
                .flex()
                .flex_col()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(0x45475a))
                .bg(rgb(0x181825))
                .child(
                    div()
                        .text_sm()
                        .child(column_editor_heading(&state, &editor)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(field_label("Name"))
                        .child(
                            div()
                                .id("column-name-field")
                                .flex_1()
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(0x313244))
                                .border_1()
                                .border_color(rgb(0x585b70))
                                .child(editor.name.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(field_label("Type"))
                        .child(
                            div()
                                .id("column-type-dropdown")
                                .flex_1()
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(0x313244))
                                .border_1()
                                .border_color(rgb(0x585b70))
                                .cursor_pointer()
                                .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                                    this.column_dropdown_open = !this.column_dropdown_open;
                                    cx.notify();
                                }))
                                .child(dropdown_label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button(
                            "Save",
                            cx.listener(|this: &mut Self, _, _, cx| this.commit_column_editor(cx)),
                        ))
                        .child(button(
                            "Cancel",
                            cx.listener(|this: &mut Self, _, _, cx| {
                                this.cancel_column_editor(cx);
                            }),
                        )),
                );
            if self.column_dropdown_open {
                panel = panel.child(
                    div()
                        .absolute()
                        .left(px(76.))
                        .top(px(-230.))
                        .w(px(244.))
                        .flex()
                        .flex_col()
                        .p_1()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(0x585b70))
                        .bg(rgb(0x313244))
                        .children(ColumnKind::OPTIONS.iter().copied().enumerate().map(
                            |(index, kind)| {
                                let selected = index == editor.kind_index;
                                let mut option = div()
                                    .id(format!("column-type-option-{index}"))
                                    .h(px(22.))
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .rounded_sm()
                                    .text_xs()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                                        this.session.select_column_editor_kind(index);
                                        this.column_dropdown_open = false;
                                        cx.notify();
                                    }))
                                    .child(if selected {
                                        format!("✓ {}", kind.label())
                                    } else {
                                        kind.label()
                                    });
                                if selected {
                                    option = option.bg(rgb(0x585b70));
                                } else {
                                    option = option.hover(|style| style.bg(rgb(0x45475a)));
                                }
                                option
                            },
                        )),
                );
            }
            main = main.child(panel);
        }
        if state.pending_delete.is_some() {
            let name = pending_delete_name(&state);
            main = main.child(
                div()
                    .mx_4()
                    .mb_2()
                    .flex()
                    .gap_2()
                    .items_center()
                    .rounded_md()
                    .bg(rgb(0x6b1e2a))
                    .p_3()
                    .child(format!("Delete '{name}'?"))
                    .child(button(
                        "Confirm",
                        cx.listener(|this: &mut Self, _, _, cx| this.confirm_delete(cx)),
                    ))
                    .child(button("Cancel", cx.listener(Self::cancel_delete))),
            );
        }
        if state.pending_column_delete.is_some() {
            let name = pending_column_delete_name(&state);
            main = main.child(
                div()
                    .mx_4()
                    .mb_2()
                    .flex()
                    .gap_2()
                    .items_center()
                    .rounded_md()
                    .bg(rgb(0x6b1e2a))
                    .p_3()
                    .child(format!("Delete column '{name}'?"))
                    .child(button(
                        "Confirm",
                        cx.listener(|this: &mut Self, _, _, cx| this.confirm_delete_column(cx)),
                    ))
                    .child(button(
                        "Cancel",
                        cx.listener(|this: &mut Self, _, _, cx| this.cancel_delete_column(cx)),
                    )),
            );
        }

        let mut root = div()
            .id("spreadsheet")
            .key_context("Spreadsheet")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key))
            .flex()
            .flex_col()
            .size_full()
            .text_color(rgb(0xcdd6f4));
        if uses_custom_titlebar(window) {
            root = root.child(titlebar(window, cx));
        }
        root.bg(rgb(0x1e1e2e))
            .child(div().flex().flex_1().child(table_list).child(main))
    }
}

fn grid_column_width_px(state: &SpreadsheetState, column: u32) -> f32 {
    state.desired_column_width(column) as f32 * 8.0
}

fn status_line(state: &SpreadsheetState) -> String {
    let mut line = format!("{} — {}", state.active_table_name(), state.status);
    if let Some(tag) = &state.tag_filter {
        line.push_str(&format!(" — #{}", tag));
    }
    line
}

fn markdown_cell_text(state: &SpreadsheetState, column: u32, text: &str) -> impl IntoElement {
    let Some(schema) = state.column_schema(column) else {
        return div().child(text.to_string()).into_any_element();
    };
    if schema.kind != ColumnKind::Text || !sheetah_model::markdown::looks_like_markdown(text) {
        return div().child(text.to_string()).into_any_element();
    }
    let document = render_markdown(text);
    let mut lines = Vec::new();
    for line in document.lines {
        let mut highlights = Vec::new();
        let mut full = String::new();
        if !line.prefix.is_empty() {
            let start = full.len();
            full.push_str(&line.prefix);
            let end = full.len();
            highlights.push((
                start..end,
                HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..HighlightStyle::default()
                },
            ));
        }
        for span in line.spans {
            let start = full.len();
            full.push_str(&span.text);
            let end = full.len();
            let mut style = HighlightStyle::default();
            if span.style.contains(InlineStyle::BOLD) {
                style.font_weight = Some(FontWeight::BOLD);
            }
            if span.style.contains(InlineStyle::ITALIC) {
                style.font_style = Some(gpui::FontStyle::Italic);
            }
            if span.style.contains(InlineStyle::CODE) {
                style.background_color = Some(gpui::hsla(0.0, 0.0, 1.0, 0.08));
            }
            if span.style.contains(InlineStyle::LINK) {
                style.underline = Some(gpui::UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(gpui::hsla(210.0 / 360.0, 0.8, 0.6, 1.0)),
                    wavy: false,
                });
            }
            if style != HighlightStyle::default() {
                highlights.push((start..end, style));
            }
        }
        lines.push(div().child(StyledText::new(full).with_highlights(highlights)));
    }
    div().flex().flex_col().children(lines).into_any_element()
}

fn column_editor_heading(state: &SpreadsheetState, editor: &ColumnEditor) -> String {
    format!("Edit column {}", state.column_name(editor.column))
}

/// The one-line filter draft prompt, shown while a column filter is being typed. `None` when no
/// draft is open.
fn filter_draft_line(state: &SpreadsheetState) -> Option<String> {
    let draft = state.filter_draft.as_ref()?;
    Some(format!(
        "Filter {} — {} (Enter apply, Esc cancel, empty clears)",
        state.column_name(draft.column),
        draft.text
    ))
}

fn pending_delete_name(state: &SpreadsheetState) -> String {
    let Some(id) = state.pending_delete else {
        return String::new();
    };
    state
        .tables
        .iter()
        .find(|table| table.id == id)
        .map_or("this table", |table| table.name.as_str())
        .to_string()
}

/// The label shown while a CSV path prompt is open: the operation and the typed draft.
fn path_prompt_label(state: &SpreadsheetState) -> String {
    match state.path_prompt {
        Some(PathPrompt::ImportCsv) => format!("Import CSV from: {}", state.path_draft),
        Some(PathPrompt::ExportCsv) => format!("Export CSV to: {}", state.path_draft),
        None => String::new(),
    }
}

/// Sidebar row data for one view of the active table: the element id, the label, and whether it
/// is the active view.
fn view_row(state: &SpreadsheetState, view: &ViewDefinition) -> (String, String, bool) {
    (
        format!("view-{}", view.id.raw()),
        view.name.clone(),
        state.active_view == view.id,
    )
}

/// The pending column deletion's display name, resolved from its stored field id so the prompt
/// follows the column even if the selection moved since the request.
fn pending_column_delete_name(state: &SpreadsheetState) -> String {
    let Some(field_id) = state.pending_column_delete else {
        return String::new();
    };
    state
        .column_field_ids
        .iter()
        .position(|existing| *existing == field_id)
        .map(|column| state.column_name(column as u32))
        .unwrap_or_else(|| "this column".to_string())
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenshotState {
    Default,
    Editor,
    SortAscending,
    SortDescending,
}

#[cfg(test)]
fn screenshot_state(value: &str) -> ScreenshotState {
    match value {
        "editor" => ScreenshotState::Editor,
        "sort" => ScreenshotState::SortAscending,
        "sort-desc" => ScreenshotState::SortDescending,
        _ => ScreenshotState::Default,
    }
}

fn app_window_options(bounds: Bounds<gpui::Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Sheetah".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        app_owns_titlebar_drag: true,
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

fn button(
    label: impl Into<String>,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    div()
        .id(label.clone())
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(0x313244))
        .hover(|style| style.bg(rgb(0x45475a)))
        .cursor_pointer()
        .on_click(listener)
        .child(label)
}

fn field_label(label: &'static str) -> impl IntoElement {
    div()
        .w(px(48.))
        .text_sm()
        .text_color(rgb(0x9399b2))
        .child(label)
}

fn column_type_dropdown_label(editor: &ColumnEditor, open: bool) -> String {
    let caret = if open { "▴" } else { "▾" };
    format!("{}  {caret}", editor.kind().label())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitlebarDoubleClick {
    Native,
    PlatformTitlebar,
    Zoom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitlebarPlatform {
    Windows,
    Macos,
    Other,
}

fn current_titlebar_platform() -> TitlebarPlatform {
    if cfg!(target_os = "windows") {
        TitlebarPlatform::Windows
    } else if cfg!(target_os = "macos") {
        TitlebarPlatform::Macos
    } else {
        TitlebarPlatform::Other
    }
}

fn double_click_action_for(platform: TitlebarPlatform) -> TitlebarDoubleClick {
    match platform {
        TitlebarPlatform::Windows => TitlebarDoubleClick::Native,
        TitlebarPlatform::Macos => TitlebarDoubleClick::PlatformTitlebar,
        TitlebarPlatform::Other => TitlebarDoubleClick::Zoom,
    }
}

fn explicit_actions_for(platform: TitlebarPlatform) -> bool {
    double_click_action_for(platform) != TitlebarDoubleClick::Native
}

fn button_layout_for(platform: TitlebarPlatform) -> WindowButtonLayout {
    if platform == TitlebarPlatform::Macos {
        WindowButtonLayout {
            left: [
                Some(WindowButton::Close),
                Some(WindowButton::Minimize),
                Some(WindowButton::Maximize),
            ],
            right: [None; MAX_BUTTONS_PER_SIDE],
        }
    } else {
        WindowButtonLayout {
            left: [None; MAX_BUTTONS_PER_SIDE],
            right: [
                Some(WindowButton::Minimize),
                Some(WindowButton::Maximize),
                Some(WindowButton::Close),
            ],
        }
    }
}

fn titlebar_double_click_action() -> TitlebarDoubleClick {
    double_click_action_for(current_titlebar_platform())
}

fn uses_explicit_titlebar_actions() -> bool {
    explicit_actions_for(current_titlebar_platform())
}

fn custom_titlebar_for(decorations: Decorations, platform: TitlebarPlatform) -> bool {
    platform != TitlebarPlatform::Other || matches!(decorations, Decorations::Client { .. })
}

fn uses_custom_titlebar(window: &Window) -> bool {
    custom_titlebar_for(window.window_decorations(), current_titlebar_platform())
}

fn default_button_layout() -> WindowButtonLayout {
    button_layout_for(current_titlebar_platform())
}

fn expanded_from(maximized: bool, decorations: Decorations) -> bool {
    maximized || matches!(decorations, Decorations::Client { tiling } if tiling.is_tiled())
}

fn window_is_expanded(window: &Window) -> bool {
    expanded_from(window.is_maximized(), window.window_decorations())
}

fn titlebar(window: &mut Window, cx: &mut Context<Spreadsheet>) -> impl IntoElement {
    let controls = window.window_controls();
    let layout = cx.button_layout().unwrap_or_else(default_button_layout);
    let resizable = window.is_resizable();
    let minimizable = window.is_minimizable();
    let expanded = window_is_expanded(window);

    let mut drag_area = div()
        .id("titlebar-drag")
        .window_control_area(WindowControlArea::Drag)
        .flex_1()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .child("Sheetah");

    if uses_explicit_titlebar_actions() {
        drag_area = drag_area
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut Spreadsheet, _event: &MouseDownEvent, _, _| {
                    this.titlebar_drag_armed = true;
                }),
            )
            .on_mouse_move(cx.listener(
                |this: &mut Spreadsheet, _event: &MouseMoveEvent, window: &mut Window, _| {
                    if this.titlebar_drag_armed {
                        this.titlebar_drag_armed = false;
                        window.start_window_move();
                    }
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this: &mut Spreadsheet, _event: &MouseUpEvent, _, _| {
                    this.titlebar_drag_armed = false;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this: &mut Spreadsheet, _event: &MouseUpEvent, _, _| {
                    this.titlebar_drag_armed = false;
                }),
            )
            .on_click(cx.listener(
                |_: &mut Spreadsheet, event: &ClickEvent, window: &mut Window, _| {
                    if event.click_count() != 2 {
                        return;
                    }
                    match titlebar_double_click_action() {
                        TitlebarDoubleClick::PlatformTitlebar => window.titlebar_double_click(),
                        TitlebarDoubleClick::Zoom => window.zoom_window(),
                        TitlebarDoubleClick::Native => {}
                    }
                },
            ));
    }

    div()
        .id("titlebar")
        .h(px(36.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .bg(rgb(0x181825))
        .child(div().flex().h_full().children(titlebar_buttons(
            &layout.left,
            "left",
            controls,
            resizable,
            minimizable,
            expanded,
            cx,
        )))
        .child(drag_area)
        .child(div().flex().h_full().children(titlebar_buttons(
            &layout.right,
            "right",
            controls,
            resizable,
            minimizable,
            expanded,
            cx,
        )))
}

fn titlebar_buttons(
    buttons: &[Option<WindowButton>; MAX_BUTTONS_PER_SIDE],
    side: &str,
    controls: WindowControls,
    resizable: bool,
    minimizable: bool,
    expanded: bool,
    cx: &Context<Spreadsheet>,
) -> Vec<Stateful<Div>> {
    buttons
        .iter()
        .flatten()
        .copied()
        .filter(|button| button_supported(*button, controls, resizable, minimizable))
        .map(|button| {
            let hover_color = if button == WindowButton::Close {
                rgb(0xe81123)
            } else {
                rgb(0x313244)
            };
            let mut element = div()
                .id(format!("titlebar-{side}-{}", button.id()))
                .window_control_area(button_area(button))
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |style| style.bg(hover_color));
            if uses_explicit_titlebar_actions() {
                element =
                    element.on_click(cx.listener(
                        move |_, _, window: &mut Window, _| match button {
                            WindowButton::Minimize => window.minimize_window(),
                            WindowButton::Maximize => window.zoom_window(),
                            WindowButton::Close => window.remove_window(),
                        },
                    ));
            }
            element.child(button_glyph(button, expanded))
        })
        .collect()
}

fn button_supported(
    button: WindowButton,
    controls: WindowControls,
    resizable: bool,
    minimizable: bool,
) -> bool {
    match button {
        WindowButton::Minimize => controls.minimize && minimizable,
        WindowButton::Maximize => controls.maximize && resizable,
        WindowButton::Close => true,
    }
}

fn button_area(button: WindowButton) -> WindowControlArea {
    match button {
        WindowButton::Minimize => WindowControlArea::Min,
        WindowButton::Maximize => WindowControlArea::Max,
        WindowButton::Close => WindowControlArea::Close,
    }
}

fn button_glyph(button: WindowButton, expanded: bool) -> &'static str {
    match button {
        WindowButton::Minimize => "−",
        WindowButton::Maximize if expanded => "❐",
        WindowButton::Maximize => "□",
        WindowButton::Close => "×",
    }
}

fn run_app() {
    application().run(|cx| {
        if !fonts::load_fonts(&*cx) {
            return;
        }

        let bounds = Bounds::centered(None, size(px(720.), px(480.)), cx);
        cx.open_window(app_window_options(bounds), |window, cx| {
            let spreadsheet = cx.new(Spreadsheet::new);
            let entity_id = spreadsheet.entity_id();
            window
                .observe_button_layout_changed(move |_, cx| cx.notify(entity_id))
                .detach();
            spreadsheet.focus_handle(cx).focus(window, cx);
            spreadsheet
        })
        .unwrap();
    });
}

#[cfg(not(target_family = "wasm"))]
fn main() {
    run_app();
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    run_app();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Tiling;
    use sheetah_model::{
        backend::TableSummary,
        editor::{Index, Pos},
        schema::{ColumnKind, ColumnSchema},
        session::ColumnFilterDraft,
        view::ViewSpec,
    };

    #[test]
    fn grid_column_width_fits_heading_and_values() {
        let mut state = SpreadsheetState {
            cells: vec![vec!["0".to_string(), "hello".to_string()]],
            selected: Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            status: "ready".to_string(),
            next_field_id: 3,
            column_field_ids: vec![1, 2],
            column_names: vec!["Amount".to_string(), "Note".to_string()],
            column_schemas: vec![
                ColumnSchema::default(),
                ColumnSchema::manual(ColumnKind::Text),
            ],
            column_editor: None,
            ..SpreadsheetState::default()
        };

        assert_eq!(grid_column_width_px(&state, 0), 120.0);
        assert_eq!(grid_column_width_px(&state, 1), 176.0);

        state.cells[0][1] = "x".repeat(64);
        assert_eq!(grid_column_width_px(&state, 1), 256.0);
    }

    #[test]
    fn column_type_dropdown_label_shows_selected_kind_and_state() {
        let editor = ColumnEditor {
            column: 0,
            name: "Amount".to_string(),
            kind_index: 2,
        };
        assert_eq!(column_type_dropdown_label(&editor, false), "Number (I8)  ▾");
        assert_eq!(column_type_dropdown_label(&editor, true), "Number (I8)  ▴");

        for (kind_index, kind) in ColumnKind::OPTIONS.iter().enumerate() {
            let editor = ColumnEditor {
                kind_index,
                ..editor.clone()
            };
            assert!(column_type_dropdown_label(&editor, false).contains(&kind.label()));
            assert!(column_type_dropdown_label(&editor, true).contains(&kind.label()));
        }
    }

    #[test]
    fn titlebar_buttons_follow_platform_and_window_controls() {
        let all = WindowControls {
            fullscreen: true,
            maximize: true,
            minimize: true,
            window_menu: true,
        };
        assert!(button_supported(WindowButton::Minimize, all, true, true));
        assert!(button_supported(WindowButton::Maximize, all, true, true));
        assert!(button_supported(WindowButton::Close, all, true, true));
        assert!(!button_supported(WindowButton::Minimize, all, true, false));
        assert!(!button_supported(WindowButton::Maximize, all, false, true));

        let none = WindowControls {
            fullscreen: false,
            maximize: false,
            minimize: false,
            window_menu: false,
        };
        assert!(!button_supported(WindowButton::Minimize, none, true, true));
        assert!(!button_supported(WindowButton::Maximize, none, true, true));
        assert!(button_supported(WindowButton::Close, none, true, true));

        assert_eq!(button_area(WindowButton::Minimize), WindowControlArea::Min);
        assert_eq!(button_area(WindowButton::Maximize), WindowControlArea::Max);
        assert_eq!(button_area(WindowButton::Close), WindowControlArea::Close);
        assert_eq!(button_glyph(WindowButton::Minimize, false), "−");
        assert_eq!(button_glyph(WindowButton::Maximize, false), "□");
        assert_eq!(button_glyph(WindowButton::Maximize, true), "❐");
        assert_eq!(button_glyph(WindowButton::Close, true), "×");

        let fallback = default_button_layout();
        let expected = if cfg!(target_os = "macos") {
            WindowButtonLayout {
                left: [
                    Some(WindowButton::Close),
                    Some(WindowButton::Minimize),
                    Some(WindowButton::Maximize),
                ],
                right: [None; MAX_BUTTONS_PER_SIDE],
            }
        } else {
            WindowButtonLayout {
                left: [None; MAX_BUTTONS_PER_SIDE],
                right: [
                    Some(WindowButton::Minimize),
                    Some(WindowButton::Maximize),
                    Some(WindowButton::Close),
                ],
            }
        };
        assert_eq!(fallback, expected);

        let action = titlebar_double_click_action();
        if cfg!(target_os = "windows") {
            assert_eq!(action, TitlebarDoubleClick::Native);
            assert!(!uses_explicit_titlebar_actions());
        } else if cfg!(target_os = "macos") {
            assert_eq!(action, TitlebarDoubleClick::PlatformTitlebar);
            assert!(uses_explicit_titlebar_actions());
        } else {
            assert_eq!(action, TitlebarDoubleClick::Zoom);
            assert!(uses_explicit_titlebar_actions());
        }
    }

    fn state() -> SpreadsheetState {
        SpreadsheetState {
            tables: vec![TableSummary {
                id: TableId::new(1),
                name: "Sheet1".to_string(),
            }],
            table_id: Some(TableId::new(1)),
            cells: vec![vec!["0".to_string(), "hello".to_string()]],
            column_field_ids: vec![1, 2],
            column_names: vec!["Amount".to_string(), "Note".to_string()],
            status: "ready".to_string(),
            ..SpreadsheetState::default()
        }
    }

    #[test]
    fn typed_text_prefers_the_character_reported_by_the_platform() {
        assert_eq!(typed_text("key", Some("A")), "A");
        assert_eq!(typed_text("a", None), "a");
    }

    #[test]
    fn key_action_ignores_blocked_modifiers_and_missing_tables() {
        assert_eq!(key_action(&state(), true, "y", None), KeyAction::Ignore);

        let mut state = state();
        state.table_id = None;
        assert_eq!(key_action(&state, false, "up", None), KeyAction::Ignore);
    }

    #[test]
    fn key_action_maps_confirm_delete_keys() {
        let mut state = state();
        state.pending_delete = Some(TableId::new(1));

        assert_eq!(
            key_action(&state, false, "y", None),
            KeyAction::ConfirmDelete
        );
        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::ConfirmDelete
        );
        assert_eq!(
            key_action(&state, false, "n", None),
            KeyAction::CancelDelete
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelDelete
        );
        assert_eq!(key_action(&state, false, "x", None), KeyAction::Ignore);
    }

    #[test]
    fn key_action_maps_confirm_column_delete_keys() {
        let mut state = state();
        state.pending_column_delete = Some(1);

        assert_eq!(
            key_action(&state, false, "y", None),
            KeyAction::ConfirmColumnDelete
        );
        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::ConfirmColumnDelete
        );
        assert_eq!(
            key_action(&state, false, "n", None),
            KeyAction::CancelColumnDelete
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelColumnDelete
        );
        // The column confirmation outranks an open editor, like the table one.
        state.column_editor = Some(ColumnEditor {
            column: 0,
            name: "Amount".to_string(),
            kind_index: 0,
        });
        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::ConfirmColumnDelete
        );
        assert_eq!(key_action(&state, false, "x", None), KeyAction::Ignore);
    }

    #[test]
    fn key_action_maps_structural_grid_keys() {
        let state = state();

        assert_eq!(key_action(&state, false, "x", None), KeyAction::DeleteRow);
        assert_eq!(
            key_action(&state, false, "x", Some("x")),
            KeyAction::DeleteRow
        );
        // Shifted letters keep their lowercase key and carry the intent in the typed character.
        assert_eq!(
            key_action(&state, false, "x", Some("X")),
            KeyAction::RequestDeleteColumn
        );
        assert_eq!(
            key_action(&state, false, "a", Some("A")),
            KeyAction::InsertRowAt
        );
        assert_eq!(
            key_action(&state, false, "c", Some("C")),
            KeyAction::InsertColumnAt
        );
        // Unshifted a/c keep their button-only meaning in the GPUI shell.
        assert_eq!(key_action(&state, false, "a", None), KeyAction::Notify);
        assert_eq!(key_action(&state, false, "c", None), KeyAction::Notify);
        assert_eq!(
            key_action(&state, false, "<", None),
            KeyAction::MoveColumn(-1)
        );
        assert_eq!(
            key_action(&state, false, ">", None),
            KeyAction::MoveColumn(1)
        );
    }

    #[test]
    fn key_action_maps_column_editor_keys() {
        let mut state = state();
        let editor = ColumnEditor {
            column: 0,
            name: "Amount".to_string(),
            kind_index: 1,
        };
        state.column_editor = Some(editor.clone());

        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::CommitColumnEditor
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelColumnEditor
        );
        assert_eq!(
            key_action(&state, false, "backspace", None),
            KeyAction::PopColumnEditorChar
        );
        assert_eq!(
            key_action(&state, false, "up", None),
            KeyAction::CycleColumnEditor(-1)
        );
        assert_eq!(
            key_action(&state, false, "down", None),
            KeyAction::CycleColumnEditor(1)
        );
        assert_eq!(
            key_action(&state, false, "x", Some("ab")),
            KeyAction::InsertColumnEditor("ab".to_string())
        );
    }

    #[test]
    fn key_action_maps_rename_keys() {
        let mut state = state();
        state.renaming = true;

        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::CommitRename
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelRename
        );
        assert_eq!(
            key_action(&state, false, "backspace", None),
            KeyAction::PopRenameChar
        );
        assert_eq!(
            key_action(&state, false, "x", Some("Y")),
            KeyAction::InsertRename("Y".to_string())
        );
    }

    #[test]
    fn key_action_maps_path_prompt_keys() {
        let mut state = state();
        state.path_prompt = Some(PathPrompt::ImportCsv);

        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::CommitPathPrompt
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelPathPrompt
        );
        assert_eq!(
            key_action(&state, false, "backspace", None),
            KeyAction::PopPathChar
        );
        assert_eq!(
            key_action(&state, false, "x", Some("ab")),
            KeyAction::InsertPath("ab".to_string())
        );

        state.path_prompt = Some(PathPrompt::ExportCsv);
        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::CommitPathPrompt
        );
        // Blocked modifiers never reach the prompt.
        assert_eq!(key_action(&state, true, "enter", None), KeyAction::Ignore);
    }

    #[test]
    fn key_action_maps_view_rename_keys() {
        let mut state = state();
        state.renaming_view = true;

        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::CommitViewRename
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelViewRename
        );
        assert_eq!(
            key_action(&state, false, "backspace", None),
            KeyAction::PopViewRenameChar
        );
        assert_eq!(
            key_action(&state, false, "x", Some("Q")),
            KeyAction::InsertViewRename("Q".to_string())
        );
    }

    #[test]
    fn sidebar_lists_the_active_tables_views_with_the_active_one_marked() {
        let mut state = state();
        state.views = vec![
            ViewDefinition {
                id: ViewId::new(0),
                table_id: TableId::new(1),
                name: "default".to_string(),
                ordinal: 0,
                spec: ViewSpec::default(),
            },
            ViewDefinition {
                id: ViewId::new(1),
                table_id: TableId::new(1),
                name: "Q3 Summary".to_string(),
                ordinal: 1,
                spec: ViewSpec::default(),
            },
        ];
        state.active_view = ViewId::new(1);

        let rows: Vec<_> = state
            .views
            .iter()
            .map(|view| view_row(&state, view))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("view-0".to_string(), "default".to_string(), false),
                ("view-1".to_string(), "Q3 Summary".to_string(), true),
            ]
        );
    }

    #[test]
    fn key_action_maps_edit_keys() {
        let mut state = state();
        state.editing = true;

        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::CommitEdit
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelEdit
        );
        assert_eq!(
            key_action(&state, false, "backspace", None),
            KeyAction::PopEditChar
        );
        for key in ["up", "down", "left", "right"] {
            assert_eq!(key_action(&state, false, key, None), KeyAction::Notify);
        }
        assert_eq!(
            key_action(&state, false, "7", None),
            KeyAction::InsertEdit("7".to_string())
        );
    }

    #[test]
    fn key_action_maps_grid_keys() {
        let state = state();

        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::StartEdit
        );
        assert_eq!(
            key_action(&state, false, "e", None),
            KeyAction::BeginColumnEditor
        );
        assert_eq!(key_action(&state, false, "o", None), KeyAction::CycleSort);
        assert_eq!(key_action(&state, false, "/", None), KeyAction::BeginFilter);
        assert_eq!(
            key_action(&state, false, "i", None),
            KeyAction::BeginImportCsv
        );
        assert_eq!(
            key_action(&state, false, "w", None),
            KeyAction::BeginExportCsv
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelEdit
        );
        assert_eq!(
            key_action(&state, false, "up", None),
            KeyAction::MoveSelection(0, -1)
        );
        assert_eq!(
            key_action(&state, false, "down", None),
            KeyAction::MoveSelection(0, 1)
        );
        assert_eq!(
            key_action(&state, false, "left", None),
            KeyAction::MoveSelection(-1, 0)
        );
        assert_eq!(
            key_action(&state, false, "right", None),
            KeyAction::MoveSelection(1, 0)
        );
        assert_eq!(key_action(&state, false, "q", None), KeyAction::Notify);
    }

    #[test]
    fn key_action_maps_filter_draft_keys() {
        let mut state = state();
        state.filter_draft = Some(ColumnFilterDraft {
            column: 1,
            text: String::new(),
        });

        assert_eq!(
            key_action(&state, false, "enter", None),
            KeyAction::ApplyFilter
        );
        assert_eq!(
            key_action(&state, false, "escape", None),
            KeyAction::CancelFilter
        );
        assert_eq!(
            key_action(&state, false, "backspace", None),
            KeyAction::PopFilterChar
        );
        // Navigation keys are not text while a filter draft is open.
        assert_eq!(key_action(&state, false, "up", None), KeyAction::Ignore);
        assert_eq!(
            key_action(&state, false, "x", Some("ab")),
            KeyAction::InsertFilter("ab".to_string())
        );
    }

    #[test]
    fn presentation_helpers_render_the_shared_state() {
        let mut state = state();
        assert_eq!(status_line(&state), "Sheet1 — ready");

        let editor = ColumnEditor {
            column: 1,
            name: "Note".to_string(),
            kind_index: 0,
        };
        assert_eq!(column_editor_heading(&state, &editor), "Edit column Note");

        assert_eq!(filter_draft_line(&state), None);
        state.filter_draft = Some(ColumnFilterDraft {
            column: 1,
            text: "ell".to_string(),
        });
        assert_eq!(
            filter_draft_line(&state),
            Some("Filter Note — ell (Enter apply, Esc cancel, empty clears)".to_string())
        );
        state.filter_draft = None;

        assert_eq!(pending_delete_name(&state), "");
        assert_eq!(path_prompt_label(&state), "");
        state.path_prompt = Some(PathPrompt::ImportCsv);
        state.path_draft = "leads.csv".to_string();
        assert_eq!(path_prompt_label(&state), "Import CSV from: leads.csv");
        state.path_prompt = Some(PathPrompt::ExportCsv);
        assert_eq!(path_prompt_label(&state), "Export CSV to: leads.csv");
        state.path_prompt = None;
        state.pending_delete = Some(TableId::new(1));
        assert_eq!(pending_delete_name(&state), "Sheet1");
        state.pending_delete = Some(TableId::new(999));
        assert_eq!(pending_delete_name(&state), "this table");

        assert_eq!(pending_column_delete_name(&state), "");
        state.pending_delete = None;
        state.pending_column_delete = Some(2);
        assert_eq!(pending_column_delete_name(&state), "Note");
        state.column_field_ids = vec![2, 3];
        assert_eq!(pending_column_delete_name(&state), "Amount");
        state.pending_column_delete = Some(99);
        assert_eq!(pending_column_delete_name(&state), "this column");

        state.table_id = None;
        state.status = "error: boom".to_string();
        assert_eq!(status_line(&state), "Untitled — error: boom");
    }

    #[test]
    fn screenshot_state_maps_each_prepared_state() {
        assert_eq!(screenshot_state("editor"), ScreenshotState::Editor);
        assert_eq!(screenshot_state("sort"), ScreenshotState::SortAscending);
        assert_eq!(
            screenshot_state("sort-desc"),
            ScreenshotState::SortDescending
        );
        assert_eq!(screenshot_state("default"), ScreenshotState::Default);
        assert_eq!(screenshot_state(""), ScreenshotState::Default);
        assert_eq!(screenshot_state("bogus"), ScreenshotState::Default);
    }

    #[test]
    fn titlebar_decisions_are_testable_for_every_platform() {
        assert_eq!(
            double_click_action_for(TitlebarPlatform::Windows),
            TitlebarDoubleClick::Native
        );
        assert_eq!(
            double_click_action_for(TitlebarPlatform::Macos),
            TitlebarDoubleClick::PlatformTitlebar
        );
        assert_eq!(
            double_click_action_for(TitlebarPlatform::Other),
            TitlebarDoubleClick::Zoom
        );
        assert!(!explicit_actions_for(TitlebarPlatform::Windows));
        assert!(explicit_actions_for(TitlebarPlatform::Macos));
        assert!(explicit_actions_for(TitlebarPlatform::Other));

        assert_eq!(
            button_layout_for(TitlebarPlatform::Macos).left[0],
            Some(WindowButton::Close)
        );
        assert_eq!(
            button_layout_for(TitlebarPlatform::Other).right[2],
            Some(WindowButton::Close)
        );

        assert!(custom_titlebar_for(
            Decorations::Server,
            TitlebarPlatform::Windows
        ));
        assert!(!custom_titlebar_for(
            Decorations::Server,
            TitlebarPlatform::Other
        ));
        assert!(custom_titlebar_for(
            Decorations::Client {
                tiling: Tiling::default()
            },
            TitlebarPlatform::Other
        ));

        assert!(expanded_from(true, Decorations::Server));
        assert!(expanded_from(
            false,
            Decorations::Client {
                tiling: Tiling::tiled()
            }
        ));
        assert!(!expanded_from(
            false,
            Decorations::Client {
                tiling: Tiling::default()
            }
        ));
    }

    #[test]
    fn app_window_options_match_the_running_window() {
        let bounds = Bounds {
            origin: gpui::point(px(1.), px(2.)),
            size: size(px(900.), px(560.)),
        };
        let options = app_window_options(bounds);

        assert_eq!(options.window_bounds, Some(WindowBounds::Windowed(bounds)));
        assert!(options.app_owns_titlebar_drag);
        assert_eq!(options.window_decorations, Some(WindowDecorations::Client));
        let titlebar = options.titlebar.expect("titlebar options");
        assert_eq!(
            titlebar.title.map(|title| title.to_string()),
            Some("Sheetah".to_string())
        );
        assert!(titlebar.appears_transparent);
        assert_eq!(titlebar.traffic_light_position, None);
    }

    #[test]
    fn pure_element_builders_can_be_constructed_without_a_window() {
        let _ = button("Save", |_, _, _| {}).into_element();
        let _ = field_label("Name").into_element();
    }

    #[test]
    fn fonts_load_without_a_window() {
        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        assert!(cx.update(|app| fonts::load_fonts(app)));
    }

    /// Opt-in visual capture used to produce PR screenshots.
    #[test]
    fn capture_screenshot_when_requested() {
        let Ok(directory) = std::env::var("SHEETAH_SCREENSHOT_DIR") else {
            return;
        };
        let name =
            std::env::var("SHEETAH_SCREENSHOT_NAME").unwrap_or_else(|_| "sheetah.png".to_string());
        let state =
            std::env::var("SHEETAH_SCREENSHOT_STATE").unwrap_or_else(|_| "default".to_string());

        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        assert!(cx.update(|app| fonts::load_fonts(app)));

        let bounds = Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: size(px(900.), px(560.)),
        };
        let window = cx
            .update(|app| {
                app.open_window(app_window_options(bounds), |_, cx| cx.new(Spreadsheet::new))
            })
            .expect("open screenshot window");

        cx.run_until_parked();
        match screenshot_state(&state) {
            ScreenshotState::Editor => {
                let spreadsheet = window.entity(&cx).expect("screenshot entity");
                spreadsheet.update(&mut cx, |this, cx| {
                    this.begin_column_editor(0, cx);
                    this.session.set_column_editor_name("Amount");
                    this.session.select_column_editor_kind(0);
                    this.column_dropdown_open = true;
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::SortAscending | ScreenshotState::SortDescending => {
                let cycles = match screenshot_state(&state) {
                    ScreenshotState::SortDescending => 2,
                    _ => 1,
                };
                let spreadsheet = window.entity(&cx).expect("screenshot entity");
                let session = spreadsheet.update(&mut cx, |this, _| this.session.clone());
                let weak = spreadsheet.downgrade();
                cx.update(|app| {
                    app.spawn(async move |cx| {
                        // The seeded columns infer an integer schema from their "0" cells, so
                        // make column 0 a manual text column before entering mixed demo values.
                        session.begin_column_editor(0);
                        session.set_column_editor_name("Item");
                        session.select_column_editor_kind(0);
                        session
                            .commit_column_editor()
                            .await
                            .expect("set demo column schema for screenshot");
                        // Seed the demo column through the real command flow, then sort it.
                        for (row, text) in ["item10", "item2", "10", "2"].into_iter().enumerate() {
                            session.select_cell(0, row as u32);
                            session.start_edit();
                            // The draft starts from the stored "0", so clear it before typing.
                            session.pop_edit_char();
                            for character in text.chars() {
                                session.push_edit_char(character);
                            }
                            session
                                .commit_edit()
                                .await
                                .expect("commit demo cell for screenshot");
                        }
                        for _ in 0..cycles {
                            session.cycle_sort(0).await;
                        }
                        session.select_cell(0, 0);
                        // The session commands above mutate shared state without going through
                        // this entity, so mark it dirty like the app's own handlers do.
                        weak.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .detach();
                });
                cx.run_until_parked();
            }
            ScreenshotState::Default => {}
        }
        cx.update(|app| app.refresh_windows());
        cx.run_until_parked();

        let screenshot = cx
            .capture_screenshot(window.into())
            .expect("render screenshot");
        screenshot
            .save(std::path::Path::new(&directory).join(name))
            .expect("save screenshot");
    }
}
