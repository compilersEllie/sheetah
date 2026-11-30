#![cfg_attr(target_family = "wasm", no_main)]

mod fonts;

use gpui::{
    div, prelude::*, px, rgb, size, App, Bounds, ClickEvent, Context, Decorations, Div,
    FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Render, Stateful, TitlebarOptions, Window, WindowBounds, WindowButton,
    WindowButtonLayout, WindowControlArea, WindowControls, WindowDecorations, WindowOptions,
    MAX_BUTTONS_PER_SIDE,
};
use gpui_platform::application;
use sheetah_model::backend::BackendOptions;
use sheetah_model::backends::sqlite::SqliteBackend;
use sheetah_model::schema::ColumnKind;
use sheetah_model::session::{ColumnEditor, InputMode, SpreadsheetSession, SpreadsheetState};
use sheetah_model::table::TableId;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

struct Spreadsheet {
    session: SpreadsheetSession<SqliteBackend>,
    titlebar_drag_armed: bool,
    column_dropdown_open: bool,
    focus_handle: FocusHandle,
}

impl Spreadsheet {
    fn new(cx: &mut Context<Self>) -> Self {
        let backend = Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
            name: "local".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from("sheetah.sqlite"),
        })));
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
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        let state = self.state();
        if state.input_mode() == InputMode::ColumnEditor {
            match event.keystroke.key.as_str() {
                "enter" => {
                    self.commit_column_editor(cx);
                    return;
                }
                "escape" => self.cancel_column_editor(cx),
                "backspace" => self.session.pop_column_editor_char(),
                "up" => self.session.cycle_column_editor_kind(-1),
                "down" => self.session.cycle_column_editor_kind(1),
                key => {
                    let character = event.keystroke.key_char.as_deref().unwrap_or(key);
                    for character in character.chars() {
                        self.session.push_column_editor_char(character);
                    }
                }
            }
            cx.notify();
            return;
        }
        if state.renaming {
            match event.keystroke.key.as_str() {
                "enter" => {
                    self.commit_rename(cx);
                    return;
                }
                "escape" => self.session.cancel_rename(),
                "backspace" => self.session.pop_rename_char(),
                key => {
                    let character = event.keystroke.key_char.as_deref().unwrap_or(key);
                    for character in character.chars() {
                        self.session.push_rename_char(character);
                    }
                }
            }
            cx.notify();
            return;
        }
        if state.table_id.is_none() {
            return;
        }
        match event.keystroke.key.as_str() {
            "enter" => {
                if state.editing {
                    self.commit_edit(cx);
                    return;
                }
                self.session.start_edit();
            }
            "e" => self.begin_column_editor(state.selected_column(), cx),
            "escape" => self.session.cancel_edit(),
            "backspace" if state.editing => self.session.pop_edit_char(),
            "up" => self.session.move_selection(0, -1),
            "down" => self.session.move_selection(0, 1),
            "left" => self.session.move_selection(-1, 0),
            "right" => self.session.move_selection(1, 0),
            key if state.editing => {
                let character = event.keystroke.key_char.as_deref().unwrap_or(key);
                for character in character.chars() {
                    self.session.push_edit_char(character);
                }
            }
            _ => {}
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

    fn save(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.save().await;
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
            let mut header = div()
                .id(format!("column-{column}"))
                .w(width)
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(0x45475a))
                .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                    this.begin_column_editor(column, cx);
                }))
                .child(div().text_sm().child(state.column_heading(column)));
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
            for row in 0..state.cells.len() {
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
                    .child(text);
                if selected {
                    cell = cell.bg(rgb(0x585b70));
                }
                column_element = column_element.child(cell);
            }
            columns.push(column_element);
        }

        let mut table_list = div()
            .id("tables")
            .w(px(180.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(0x11111b))
            .child(div().text_sm().child("Tables"))
            .children(state.tables.iter().map(|table| {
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
                item
            }))
            .child(button("New table", cx.listener(Self::create_table)));
        if state.table_id.is_some() {
            table_list = table_list
                .child(button("Rename", cx.listener(Self::begin_rename)))
                .child(button(
                    "Delete",
                    cx.listener(|this: &mut Self, _, _, cx| {
                        this.request_delete(cx);
                    }),
                ));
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

        let mut main = div()
            .flex_1()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .p_4()
                    .pb_0()
                    .child(button("Add row", cx.listener(Self::add_row)))
                    .child(button("Add column", cx.listener(Self::add_column)))
                    .child(button("Save", cx.listener(Self::save))),
            )
            .child(div().px_4().py_1().text_sm().child(format!(
                "{} — {}",
                state.active_table_name(),
                state.status
            )))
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
            let column_name = state.column_name(editor.column);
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
                .child(div().text_sm().child(format!("Edit column {column_name}")))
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
        if let Some(id) = state.pending_delete {
            let name = state
                .tables
                .iter()
                .find(|table| table.id == id)
                .map_or("this table", |table| table.name.as_str())
                .to_string();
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
    let heading = state
        .column_heading(column)
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);
    let value = state
        .cells
        .iter()
        .enumerate()
        .map(|(row, _)| state.displayed_cell(column, row as u32).chars().count())
        .max()
        .unwrap_or(0);
    (heading.max(value) + 2).clamp(10, 32) as f32 * 8.0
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

fn titlebar_double_click_action() -> TitlebarDoubleClick {
    if cfg!(target_os = "windows") {
        TitlebarDoubleClick::Native
    } else if cfg!(target_os = "macos") {
        TitlebarDoubleClick::PlatformTitlebar
    } else {
        TitlebarDoubleClick::Zoom
    }
}

fn uses_explicit_titlebar_actions() -> bool {
    titlebar_double_click_action() != TitlebarDoubleClick::Native
}

fn uses_custom_titlebar(window: &Window) -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
        || matches!(window.window_decorations(), Decorations::Client { .. })
}

fn default_button_layout() -> WindowButtonLayout {
    if cfg!(target_os = "macos") {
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

fn window_is_expanded(window: &Window) -> bool {
    window.is_maximized()
        || matches!(
            window.window_decorations(),
            Decorations::Client { tiling } if tiling.is_tiled()
        )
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
        cx.open_window(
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
            },
            |window, cx| {
                let spreadsheet = cx.new(Spreadsheet::new);
                let entity_id = spreadsheet.entity_id();
                window
                    .observe_button_layout_changed(move |_, cx| cx.notify(entity_id))
                    .detach();
                spreadsheet.focus_handle(cx).focus(window, cx);
                spreadsheet
            },
        )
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
    use sheetah_model::{
        editor::{Index, Pos},
        schema::{ColumnKind, ColumnSchema},
    };

    #[test]
    fn grid_column_width_fits_heading_and_values() {
        let mut state = SpreadsheetState {
            tables: Vec::new(),
            table_id: None,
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
            next_field_id: 3,
            column_field_ids: vec![1, 2],
            column_names: vec!["Amount".to_string(), "Note".to_string()],
            column_schemas: vec![
                ColumnSchema::default(),
                ColumnSchema::manual(ColumnKind::Text),
            ],
            column_editor: None,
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

        let window = cx
            .update(|app| {
                app.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds {
                            origin: gpui::point(px(0.), px(0.)),
                            size: size(px(900.), px(560.)),
                        })),
                        titlebar: Some(TitlebarOptions {
                            title: Some("Sheetah".into()),
                            appears_transparent: true,
                            traffic_light_position: None,
                        }),
                        app_owns_titlebar_drag: true,
                        window_decorations: Some(WindowDecorations::Client),
                        ..Default::default()
                    },
                    |_, cx| cx.new(Spreadsheet::new),
                )
            })
            .expect("open screenshot window");

        cx.run_until_parked();
        if state == "editor" {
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
