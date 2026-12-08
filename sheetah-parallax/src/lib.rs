//! Sheetah's Parallax shell: notes, a spreadsheet grid and a vault tree backed
//! by the shared [`sheetah_model`] sessions.
//!
//! The spreadsheet grid renders `SpreadsheetSession` state and drives cell
//! selection, editing, movement and table rename through the session, so the
//! same domain model powers this shell and the GPUI desktop shell. Notes run on
//! `NotesSession`; the vault tree is synthetic until storage is wired.

use std::sync::Arc;

use parallax::gpui::{FontWeight, Subscription};
use parallax::prelude::*;
use parallax::widgets::text_field::{TextField, TextFieldEvent};
use parallax::widgets::{AppBar, ScrollView, SegmentItem, SegmentedControl, TabBar, TabBarItem};
use sheetah_model::backend::{Backend, BackendOptions};
use sheetah_model::backends::in_memory::InMemoryBackend;
use sheetah_model::markdown::{InlineStyle, MarkdownLineKind, render_markdown_cached};
use sheetah_model::note::NoteId;
use sheetah_model::note_store::InMemoryNoteStore;
use sheetah_model::notes_session::NotesSession;
use sheetah_model::session::{SpreadsheetSession, spreadsheet_column_name};

/// Replace the session's edit draft with `text`, using the session's char-level
/// edit API (there is no whole-text setter).
fn replace_draft<B: Backend>(session: &SpreadsheetSession<B>, text: &str) {
    session.start_edit();
    let draft = session.state().draft;
    for _ in draft.chars() {
        session.pop_edit_char();
    }
    for ch in text.chars() {
        session.push_edit_char(ch);
    }
}

/// Replace the session's rename draft with `text`, using the session's
/// char-level rename API (call `begin_rename` first).
fn replace_rename_draft<B: Backend>(session: &SpreadsheetSession<B>, text: &str) {
    let draft = session.state().rename_draft;
    for _ in draft.chars() {
        session.pop_rename_char();
    }
    for ch in text.chars() {
        session.push_rename_char(ch);
    }
}

/// Character and line counts for the notes footer (not bytes).
fn note_counts(text: &str) -> (usize, usize) {
    (text.chars().count(), text.lines().count())
}

/// One node of the synthetic vault tree. `content` is `Some` for files.
struct FileNode {
    name: &'static str,
    expanded: bool,
    content: Option<&'static str>,
    children: Vec<FileNode>,
}

impl FileNode {
    fn dir(name: &'static str, children: Vec<FileNode>) -> Self {
        Self {
            name,
            expanded: true,
            content: None,
            children,
        }
    }

    fn file(name: &'static str, content: &'static str) -> Self {
        Self {
            name,
            expanded: false,
            content: Some(content),
            children: Vec::new(),
        }
    }
}

/// A synthetic local vault, until Sheetah's storage runs on Android.
fn synthetic_tree() -> Vec<FileNode> {
    vec![FileNode::dir(
        "vault",
        vec![
            FileNode::dir(
                "notes",
                vec![
                    FileNode::file(
                        "inbox.md",
                        "# Inbox\n\nBuy milk\nFix the build\nReply to Ellie",
                    ),
                    FileNode::file(
                        "ideas.md",
                        "# Ideas\n\n- a grid that edits cells inline\n- drag to scroll",
                    ),
                    FileNode::file(
                        "guide.md",
                        "# Guide\n\nEverything is **local-first**.\n\n> No server needed.",
                    ),
                ],
            ),
            FileNode::dir(
                "sheets",
                vec![
                    FileNode::file("budget.csv", "item,amount\nrent,1200\nfood,400"),
                    FileNode::file("inventory.csv", "sku,count\nA-1,4\nB-2,7"),
                ],
            ),
            FileNode::dir(
                "archive",
                vec![FileNode::dir(
                    "2025",
                    vec![FileNode::file("q4.md", "# Q4\n\nClosed the year.")],
                )],
            ),
            FileNode::file(
                "README.md",
                "# Vault\n\nA synthetic tree for the Parallax shell.",
            ),
        ],
    )]
}

/// One visible line of the tree: index path, depth, label, and whether it is an
/// expanded folder.
struct TreeRow {
    path: Vec<usize>,
    depth: usize,
    name: &'static str,
    is_dir: bool,
    expanded: bool,
}

fn flatten_tree(nodes: &[FileNode], depth: usize, prefix: &mut Vec<usize>, out: &mut Vec<TreeRow>) {
    for (index, node) in nodes.iter().enumerate() {
        prefix.push(index);
        let is_dir = node.content.is_none();
        out.push(TreeRow {
            path: prefix.clone(),
            depth,
            name: node.name,
            is_dir,
            expanded: node.expanded,
        });
        if is_dir && node.expanded {
            flatten_tree(&node.children, depth + 1, prefix, out);
        }
        prefix.pop();
    }
}

fn node_mut<'a>(nodes: &'a mut [FileNode], path: &[usize]) -> &'a mut FileNode {
    let (first, rest) = path.split_first().expect("a non-empty path");
    if rest.is_empty() {
        &mut nodes[*first]
    } else {
        node_mut(&mut nodes[*first].children, rest)
    }
}

/// A file opened from the tree.
struct SelectedFile {
    path: Vec<usize>,
    content: &'static str,
}

fn path_label(nodes: &[FileNode], path: &[usize]) -> String {
    let mut label = Vec::new();
    let mut level = nodes;
    for index in path {
        let node = &level[*index];
        label.push(node.name);
        level = &node.children;
    }
    label.join(" / ")
}

/// Toggle a folder, or return a file's content.
fn activate_node(node: &mut FileNode) -> Option<(&'static str, &'static str)> {
    match node.content {
        Some(content) => Some((node.name, content)),
        None => {
            node.expanded = !node.expanded;
            None
        }
    }
}

/// A small text-glyph icon. Parallax exposes no general icon element yet, and
/// `parallax::run` has no GPUI `AssetSource` hook for Sheetah's SVG icon pack, so
/// this PR uses themed glyphs. Swap this helper when an asset hook lands.
fn glyph(icon: &'static str) -> impl IntoElement {
    div().text_sm().child(icon)
}

struct Demo {
    tab: usize,
    /// Show the selected note rendered as Markdown instead of in the editor.
    preview: bool,
    note_field: Entity<TextField>,
    cell_field: Entity<TextField>,
    rename_field: Entity<TextField>,
    notes: NotesSession<InMemoryNoteStore>,
    /// The synthetic vault tree and the file opened from it.
    tree: Vec<FileNode>,
    selected: Option<SelectedFile>,
    session: SpreadsheetSession<InMemoryBackend>,
    behaviour: Option<parallax::platform::behaviour::Behaviour>,
    /// Follows the OS light/dark setting until a manual toggle drops it.
    _appearance: Option<Subscription>,
    _subs: Vec<Subscription>,
}

impl Demo {
    fn new(cx: &mut Context<Self>) -> Self {
        let note_field = cx.new(|cx| TextField::new("note", cx).multi_line(6, Some(12), None));
        let cell_field = cx.new(|cx| TextField::new("cell", cx));
        let rename_field = cx.new(|cx| TextField::new("rename", cx));
        let notes_store = Arc::new(tokio::sync::RwLock::new(InMemoryNoteStore::new()));
        let notes = NotesSession::new(notes_store);
        pollster::block_on(notes.open()).expect("open the notes session");
        for (id, source) in [
            (
                "inbox",
                "# Inbox\n\nBuy milk\nFix the build\nReply to Ellie",
            ),
            ("ideas", "# Ideas\n\nA grid that edits cells inline"),
            (
                "guide",
                "# Sheetah guide

A local-first **notes and spreadsheet** app.

## Moving around

- `Enter` edits the selected cell
- `Esc` cancels an edit
- the arrow pad moves the selection
- tap a column header to edit its schema

## Storage

| Layer | Crate |
|---|---|
| model | sheetah-model |
| shell | sheetah-parallax |

> Everything is stored locally.

```rust
let session = SpreadsheetSession::new(backend);
```

## Notes

Notes are Markdown, so headings, **bold**, *italic*, `code`,
[links](https://example.com) and lists all render.

1. open the notes tab
2. pick a note
3. press Preview

Drag the preview up and down to scroll it.
",
            ),
        ] {
            let id = NoteId::new(id).expect("a valid note id");
            pollster::block_on(notes.create_note(id, source)).expect("seed a note");
        }
        let first = NoteId::new("inbox").expect("a valid note id");
        pollster::block_on(notes.select_note(first)).expect("select the first note");
        let backend = Arc::new(tokio::sync::RwLock::new(InMemoryBackend::new(
            BackendOptions {
                name: "demo".to_string(),
                version: "0".to_string(),
                relative_path: "demo".into(),
            },
        )));
        let session = SpreadsheetSession::new(backend);
        pollster::block_on(session.open()).expect("open the in-memory session");

        let mut demo = Self {
            tab: 0,
            preview: false,
            note_field,
            cell_field,
            rename_field,
            notes,
            tree: synthetic_tree(),
            selected: None,
            session,
            behaviour: None,
            _appearance: None,
            _subs: Vec::new(),
        };

        let note_sub = cx.subscribe(
            &demo.note_field,
            |this, field, event: &TextFieldEvent, cx| {
                match event {
                    TextFieldEvent::Change => {
                        let text = field.read(cx).text().to_string();
                        let state = this.notes.state();
                        // Skip the echo from programmatic set_text.
                        if text != state.displayed_source() {
                            if !state.editing {
                                this.notes.start_edit();
                            }
                            this.notes.set_draft(text);
                        }
                    }
                    TextFieldEvent::Submit => match pollster::block_on(this.notes.commit_edit()) {
                        Ok(()) => log::info!("note committed"),
                        Err(error) => log::error!("note commit failed: {error}"),
                    },
                    _ => {}
                }
            },
        );
        let cell_sub = cx.subscribe(&demo.cell_field, |this, _, event: &TextFieldEvent, cx| {
            if matches!(event, TextFieldEvent::Submit) {
                this.commit_cell_edit(cx);
            }
        });
        let rename_sub = cx.subscribe(&demo.rename_field, |this, _, event: &TextFieldEvent, cx| {
            if matches!(event, TextFieldEvent::Submit) {
                this.commit_table_rename(cx);
            }
        });
        demo._subs = vec![note_sub, cell_sub, rename_sub];
        demo
    }

    /// Seed the text fields; needs a window, so it runs after the view exists.
    fn init(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let note = self.notes.state().displayed_source().to_string();
        self.note_field
            .update(cx, |field, cx| field.set_text(&note, window, cx));
        self.sync_cell_field(window, cx);
        match parallax::platform::behaviour::current_behaviour() {
            Ok(row) => {
                self.behaviour = Some(row);
                self._appearance = Some(Theme::sync_system_appearance(
                    window,
                    cx,
                    move |appearance| Theme::neutral(appearance, &row),
                ));
            }
            Err(error) => log::error!("no behaviour row: {error}"),
        }
    }

    /// Stop following the OS appearance and switch to the other one.
    fn toggle_appearance(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.behaviour else {
            return;
        };
        self._appearance = None;
        let next = match cx.theme().appearance {
            Appearance::Dark => Appearance::Light,
            Appearance::Light => Appearance::Dark,
        };
        Theme::neutral(next, &row).set(cx);
        cx.notify();
    }

    /// Show the selected cell's value in the editing field.
    fn sync_cell_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.session.state();
        let text = state.displayed_cell(state.selected_column(), state.selected_row());
        self.cell_field
            .update(cx, |field, cx| field.set_text(text, window, cx));
    }

    /// Push the field's text into the session draft, then commit it through the backend.
    fn commit_cell_edit(&mut self, cx: &mut Context<Self>) {
        let text = self.cell_field.read(cx).text().to_string();
        replace_draft(&self.session, &text);
        match pollster::block_on(self.session.commit_edit()) {
            Ok(()) => log::info!("cell committed"),
            Err(error) => log::error!("cell commit failed: {error}"),
        }
        cx.notify();
    }

    /// Start renaming the active table and show its name in the rename field.
    fn begin_table_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session.begin_rename();
        let draft = self.session.state().rename_draft;
        self.rename_field
            .update(cx, |field, cx| field.set_text(&draft, window, cx));
        cx.notify();
    }

    /// Push the field's text into the rename draft, then commit it.
    fn commit_table_rename(&mut self, cx: &mut Context<Self>) {
        let text = self.rename_field.read(cx).text().to_string();
        replace_rename_draft(&self.session, &text);
        match pollster::block_on(self.session.commit_rename()) {
            Ok(()) => log::info!("table renamed"),
            Err(error) => log::error!("table rename failed: {error}"),
        }
        cx.notify();
    }

    fn cancel_table_rename(&mut self, cx: &mut Context<Self>) {
        self.session.cancel_rename();
        cx.notify();
    }

    fn request_table_delete(&mut self, cx: &mut Context<Self>) {
        self.session.request_delete();
        cx.notify();
    }

    fn cancel_table_delete(&mut self, cx: &mut Context<Self>) {
        self.session.cancel_delete();
        cx.notify();
    }

    /// Delete the pending table, then resync the grid and edit field.
    fn confirm_table_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match pollster::block_on(self.session.confirm_delete()) {
            Ok(()) => log::info!("table deleted"),
            Err(error) => log::error!("table delete failed: {error}"),
        }
        self.sync_cell_field(window, cx);
        cx.notify();
    }

    /// Renders the selected note with sheetah-model's Markdown document.
    fn markdown_preview(&mut self, cx: &mut Context<Self>) -> Div {
        let source = self.notes.state().displayed_source().to_string();
        self.markdown_view(&source, cx)
    }

    /// Renders `source` with sheetah-model's Markdown document.
    fn markdown_view(&self, source: &str, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let document = render_markdown_cached(source);
        let lines = document.lines.into_iter().map(move |line| {
            let mut row = div().flex().flex_wrap();
            if !line.prefix.is_empty() {
                let color = match line.kind {
                    MarkdownLineKind::Heading(_) => colors.foreground,
                    _ => colors.muted_foreground,
                };
                row = row.child(div().text_color(color).child(line.prefix));
            }
            for span in line.spans {
                let mut el = div().child(span.text);
                if span.style.contains(InlineStyle::BOLD) {
                    el = el.font_weight(FontWeight::BOLD);
                }
                if span.style.contains(InlineStyle::ITALIC) {
                    el = el.italic();
                }
                if span.style.contains(InlineStyle::STRIKETHROUGH) {
                    el = el.line_through();
                }
                if span.style.contains(InlineStyle::CODE) {
                    el = el.bg(colors.muted).px_1();
                }
                if span.style.contains(InlineStyle::LINK) || span.style.contains(InlineStyle::IMAGE)
                {
                    el = el.underline().text_color(colors.primary);
                }
                row = row.child(el);
            }
            match line.kind {
                MarkdownLineKind::Heading(level) => {
                    let row = row.font_weight(FontWeight::BOLD);
                    match level {
                        1 => row.text_2xl(),
                        2 => row.text_xl(),
                        3 => row.text_lg(),
                        _ => row.text_base(),
                    }
                }
                MarkdownLineKind::CodeBlock => row.bg(colors.muted).px_2().font_family("monospace"),
                MarkdownLineKind::TableRow => row.font_family("monospace"),
                MarkdownLineKind::BlockQuote => row
                    .border_l_2()
                    .border_color(colors.border)
                    .pl_2()
                    .text_color(colors.muted_foreground),
                _ => row,
            }
        });
        div().flex().flex_col().gap_1().children(lines)
    }

    fn notes_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.notes.state();
        let visible = state.visible_notes();
        let selected = visible
            .iter()
            .position(|note| Some(&note.id) == state.selected.as_ref());
        let (chars, lines) = note_counts(state.displayed_source());
        let body: AnyElement = if self.preview {
            ScrollView::new("preview-scroll")
                .flex_1()
                .min_h_0()
                .child(self.markdown_preview(cx))
                .into_any_element()
        } else {
            self.note_field.clone().into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                SegmentedControl::new("notes")
                    .segments(
                        visible
                            .iter()
                            .map(|note| SegmentItem::new(note.title.clone())),
                    )
                    .selected(selected)
                    .on_change({
                        let demo = cx.entity().downgrade();
                        move |ix, window, cx| {
                            demo.update(cx, |this, cx| {
                                let notes = this.notes.state().visible_notes();
                                if let Some(summary) = notes.get(ix) {
                                    if let Err(error) = pollster::block_on(
                                        this.notes.select_note(summary.id.clone()),
                                    ) {
                                        log::error!("select note failed: {error}");
                                    }
                                    let source = this.notes.state().displayed_source().to_string();
                                    this.note_field.update(cx, |field, cx| {
                                        field.set_text(&source, window, cx)
                                    });
                                }
                                cx.notify();
                            })
                            .ok();
                        }
                    }),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .child(format!("{chars} chars · {lines} lines")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(Button::new("new-note").child("New").on_click(
                                cx.listener(|this, _, window, cx| this.new_note(window, cx)),
                            ))
                            .child(
                                Button::new("save-note")
                                    .variant(ButtonVariant::Primary)
                                    .child("Save")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.commit_note(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("preview")
                                    .child(if self.preview { "Edit" } else { "Preview" })
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.preview = !this.preview;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Create a note and show it in the editor.
    fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.notes.state().notes.len();
        let Ok(id) = NoteId::new(format!("note-{}", count + 1)) else {
            return;
        };
        if let Err(error) = pollster::block_on(self.notes.create_note(id, "# New note\n\n")) {
            log::error!("new note failed: {error}");
        }
        let source = self.notes.state().displayed_source().to_string();
        self.note_field
            .update(cx, |field, cx| field.set_text(&source, window, cx));
        cx.notify();
    }

    /// Save the editor draft, then show the committed source.
    fn commit_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match pollster::block_on(self.notes.commit_edit()) {
            Ok(()) => log::info!("note committed"),
            Err(error) => log::error!("note commit failed: {error}"),
        }
        let source = self.notes.state().displayed_source().to_string();
        self.note_field
            .update(cx, |field, cx| field.set_text(&source, window, cx));
        cx.notify();
    }

    fn files_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = Vec::new();
        flatten_tree(&self.tree, 0, &mut Vec::new(), &mut rows);
        let selected_path = self.selected.as_ref().map(|file| file.path.clone());
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;

        let tree: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(ix, row)| {
                let marker = if row.is_dir {
                    if row.expanded { "▾" } else { "▸" }
                } else {
                    "·"
                };
                let is_selected = selected_path.as_deref() == Some(&row.path[..]);
                let path = row.path;
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .pl(px(4. + row.depth as f32 * 16.))
                    .when(is_selected, |line| {
                        line.bg(primary).text_color(primary_foreground)
                    })
                    .child(div().text_sm().child(marker))
                    .child(div().text_sm().child(row.name))
                    .id(ElementId::named_usize("tree", ix))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        if let Some((_, content)) = activate_node(node_mut(&mut this.tree, &path)) {
                            this.selected = Some(SelectedFile {
                                path: path.clone(),
                                content,
                            });
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        let preview: AnyElement = match &self.selected {
            Some(file) => {
                let label = path_label(&self.tree, &file.path);
                let body: AnyElement = if sheetah_model::markdown::looks_like_markdown(file.content)
                {
                    self.markdown_view(file.content, cx).into_any_element()
                } else {
                    div().text_sm().child(file.content).into_any_element()
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().child(format!("Selected: {label}")))
                    .child(body)
                    .into_any_element()
            }
            None => div().text_sm().child("Select a file").into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(
                ScrollView::new("file-tree")
                    .flex_1()
                    .min_h_0()
                    .child(div().flex().flex_col().children(tree)),
            )
            .child(div().h(px(1.)).bg(cx.theme().colors.border))
            .child(
                ScrollView::new("file-preview").flex_1().min_h_0().child(
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().colors.border)
                        .child(preview),
                ),
            )
            .into_any_element()
    }

    fn sheet_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.session.state();
        let (selected_col, selected_row) = (state.selected_column(), state.selected_row());
        let border = cx.theme().colors.border;
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let muted = cx.theme().colors.muted;
        let muted_foreground = cx.theme().colors.muted_foreground;
        let columns = state.column_names.len();

        let header = div()
            .flex()
            .child(div().w_8())
            .children((0..columns).map(|c| {
                div()
                    .flex_1()
                    .text_center()
                    .text_sm()
                    .child(state.column_names[c].clone())
            }));

        let rows: Vec<AnyElement> = (0..state.cells.len())
            .map(|r| {
                div()
                    .flex()
                    .child(
                        div()
                            .w_8()
                            .text_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(format!("{}", r + 1)),
                    )
                    .children((0..columns).map(|c| {
                        let text = state.displayed_cell(c as u32, r as u32).to_owned();
                        div()
                            .flex_1()
                            .h_10()
                            .border_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(state.is_selected(c as u32, r as u32), |cell| {
                                cell.bg(primary).text_color(primary_foreground)
                            })
                            .child(text)
                            .id(ElementId::named_usize("cell", r * columns + c))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.session.select_cell(c as u32, r as u32);
                                this.sync_cell_field(window, cx);
                                cx.notify();
                            }))
                    }))
                    .into_any_element()
            })
            .collect();

        let nav_row = {
            let nav = |label: &'static str, id: &'static str, dx: i32, dy: i32| {
                Button::new(id)
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.session.move_selection(dx, dy);
                        this.sync_cell_field(window, cx);
                        cx.notify();
                    }))
            };
            div()
                .flex()
                .gap_2()
                .child(nav("◀", "nav-left", -1, 0))
                .child(nav("▲", "nav-up", 0, -1))
                .child(nav("▼", "nav-down", 0, 1))
                .child(nav("▶", "nav-right", 1, 0))
        };

        let address = format!(
            "{}{}",
            spreadsheet_column_name(selected_col as usize),
            selected_row + 1
        );
        let status = state.status.clone();
        let renaming = state.renaming;
        let pending_delete = state.pending_delete.is_some();
        let table_name = state.active_table_name().to_string();
        let rename_row = if renaming {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(self.rename_field.clone()))
                .child(
                    Button::new("rename-save")
                        .variant(ButtonVariant::Primary)
                        .child("Save")
                        .on_click(cx.listener(|this, _, _window, cx| this.commit_table_rename(cx))),
                )
                .child(
                    Button::new("rename-cancel")
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, _window, cx| this.cancel_table_rename(cx))),
                )
        } else if pending_delete {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .child(format!("Delete {table_name}?")),
                )
                .child(Button::new("delete-confirm").child("Delete").on_click(
                    cx.listener(|this, _, window, cx| this.confirm_table_delete(window, cx)),
                ))
                .child(
                    Button::new("delete-cancel")
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, _window, cx| this.cancel_table_delete(cx))),
                )
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().text_sm().child(table_name))
                .child(Button::new("rename").child("Rename").on_click(
                    cx.listener(|this, _, window, cx| this.begin_table_rename(window, cx)),
                ))
                .child(
                    Button::new("delete").child("Delete").on_click(
                        cx.listener(|this, _, _window, cx| this.request_table_delete(cx)),
                    ),
                )
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            // Table identity and its actions.
            .child(rename_row)
            // What is selected, and how to move the selection.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(muted)
                            .text_sm()
                            .child(address),
                    )
                    .child(nav_row),
            )
            // Editing the selected cell.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(self.cell_field.clone()))
                    .child(
                        Button::new("save")
                            .variant(ButtonVariant::Primary)
                            .child("Save")
                            .on_click(
                                cx.listener(|this, _, _window, cx| this.commit_cell_edit(cx)),
                            ),
                    )
                    .child(Button::new("cancel").child("Cancel").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.session.cancel_edit();
                            this.sync_cell_field(window, cx);
                            cx.notify();
                        },
                    ))),
            )
            .child(header)
            .child(
                ScrollView::new("grid-scroll")
                    .flex_1()
                    .min_h_0()
                    .child(div().children(rows)),
            )
            .child(div().text_sm().text_color(muted_foreground).child(status))
            .into_any_element()
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let content = match self.tab {
            0 => self.notes_tab(cx),
            1 => self.sheet_tab(cx),
            _ => self.files_tab(cx),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.background)
            .text_color(colors.foreground)
            .child(
                AppBar::new("app-bar")
                    .title("Sheetah")
                    .safe_area(true)
                    .action(
                        Button::new("appearance")
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(glyph(if cx.theme().appearance == Appearance::Dark {
                                        "☀"
                                    } else {
                                        "☾"
                                    }))
                                    .child(if cx.theme().appearance == Appearance::Dark {
                                        "Light"
                                    } else {
                                        "Dark"
                                    }),
                            )
                            .on_click(
                                cx.listener(|this, _, _window, cx| this.toggle_appearance(cx)),
                            ),
                    ),
            )
            .child(div().flex_1().min_h_0().child(content))
            .child(
                TabBar::new("nav")
                    .safe_area(true)
                    .selected(self.tab)
                    .item(TabBarItem::new("Notes").icon(glyph("▤")))
                    .item(TabBarItem::new("Sheet").icon(glyph("▦")))
                    .item(TabBarItem::new("Files").icon(glyph("▥")))
                    .on_select({
                        let demo = cx.entity().downgrade();
                        move |ix, _window, cx| {
                            demo.update(cx, |this, cx| {
                                this.tab = ix;
                                cx.notify();
                            })
                            .ok();
                        }
                    }),
            )
    }
}

pub fn launch(cx: &mut App) {
    parallax::widgets::init(cx);
}

pub fn open_window(cx: &mut App) {
    let opened = cx.open_window(WindowOptions::default(), |window, cx| {
        let demo = cx.new(Demo::new);
        demo.update(cx, |demo, cx| demo.init(window, cx));
        demo
    });
    if let Err(error) = opened {
        log::error!("cannot open the window: {error:#}");
    }
}

parallax::android_main!(launch, open_window);

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> SpreadsheetSession<InMemoryBackend> {
        let backend = Arc::new(tokio::sync::RwLock::new(InMemoryBackend::new(
            BackendOptions {
                name: "test".to_string(),
                version: "0".to_string(),
                relative_path: "test".into(),
            },
        )));
        let session = SpreadsheetSession::new(backend);
        pollster::block_on(session.open()).expect("open the in-memory session");
        session
    }

    #[test]
    fn replacing_the_draft_keeps_only_the_new_text() {
        let session = session();
        session.select_cell(0, 0);
        replace_draft(&session, "123");
        assert_eq!(session.state().draft, "123");
    }

    #[test]
    fn committing_a_cell_writes_it_through_the_session() {
        let session = session();
        session.select_cell(0, 0);
        replace_draft(&session, "42");
        pollster::block_on(session.commit_edit()).expect("commit the edit");
        assert_eq!(session.state().displayed_cell(0, 0), "42");
    }

    #[test]
    fn renaming_a_table_writes_it_through_the_session() {
        let session = session();
        session.begin_rename();
        replace_rename_draft(&session, "Renamed");
        pollster::block_on(session.commit_rename()).expect("commit the rename");
        assert_eq!(session.state().active_table_name(), "Renamed");
    }

    #[test]
    fn editing_a_column_writes_its_name_through_the_session() {
        let session = session();
        session.begin_column_editor(0);
        session.set_column_editor_name("Amount");
        pollster::block_on(session.commit_column_editor()).expect("commit the column");
        assert_eq!(session.state().column_names[0], "Amount");
    }

    #[test]
    fn file_tree_activation_toggles_folders_and_opens_files() {
        let mut tree = synthetic_tree();
        assert!(activate_node(node_mut(&mut tree, &[0])).is_none());
        assert!(!tree[0].expanded, "a folder toggles closed");
        let opened = activate_node(node_mut(&mut tree, &[0, 0, 0]));
        assert_eq!(opened.map(|(name, _)| name), Some("inbox.md"));
    }

    #[test]
    fn deleting_a_table_through_the_session_leaves_a_table() {
        let session = session();
        session.request_delete();
        assert!(session.state().pending_delete.is_some());
        pollster::block_on(session.confirm_delete()).expect("delete the table");
        let state = session.state();
        assert!(state.pending_delete.is_none());
        assert!(
            state.table_id.is_some(),
            "the session seeds a replacement table"
        );
    }

    #[test]
    fn path_label_names_each_level() {
        let tree = synthetic_tree();
        assert_eq!(path_label(&tree, &[0, 0, 0]), "vault / notes / inbox.md");
    }

    #[test]
    fn flatten_tree_hides_collapsed_children() {
        let mut tree = synthetic_tree();
        let mut rows = Vec::new();
        flatten_tree(&tree, 0, &mut Vec::new(), &mut rows);
        let expanded = rows.len();
        tree[0].expanded = false;
        rows.clear();
        flatten_tree(&tree, 0, &mut Vec::new(), &mut rows);
        assert_eq!(rows.len(), 1);
        assert!(expanded > 1);
    }

    #[test]
    fn editing_a_note_commits_through_the_session() {
        let store = Arc::new(tokio::sync::RwLock::new(InMemoryNoteStore::new()));
        let notes = NotesSession::new(store);
        pollster::block_on(notes.open()).expect("open the notes session");
        let id = NoteId::new("n1").expect("a valid note id");
        pollster::block_on(notes.create_note(id.clone(), "hello")).expect("create");
        pollster::block_on(notes.select_note(id)).expect("select");
        notes.start_edit();
        notes.set_draft("hello world");
        pollster::block_on(notes.commit_edit()).expect("commit");
        assert_eq!(notes.state().source, "hello world");
    }

    #[test]
    fn note_counts_counts_chars_and_lines() {
        // "héllo\nworld" is 12 bytes but 11 chars, on 2 lines.
        assert_eq!(note_counts("héllo\nworld"), (11, 2));
        assert_eq!(note_counts(""), (0, 0));
    }

    #[test]
    fn cycling_a_column_kind_wraps_the_options() {
        use sheetah_model::schema::ColumnKind;
        let session = session();
        session.begin_column_editor(0);
        let before = session
            .state()
            .column_editor
            .expect("open editor")
            .kind_index;
        session.cycle_column_editor_kind(1);
        let after = session
            .state()
            .column_editor
            .expect("open editor")
            .kind_index;
        assert_eq!(after, (before + 1) % ColumnKind::OPTIONS.len());
    }
}
