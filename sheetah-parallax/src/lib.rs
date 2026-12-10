//! Sheetah's Parallax shell: notes, a spreadsheet grid and a vault tree backed
//! by the shared [`sheetah_model`] sessions.
//!
//! The spreadsheet grid renders `SpreadsheetSession` state and drives cell
//! selection, editing, movement and table rename through the session, so the
//! same domain model powers this shell and the GPUI desktop shell. Notes run on
//! `NotesSession`; the vault tree is loaded from the sessions (see
//! `load_tree_files`) until the workspace filesystem backends land.

use parallax::gpui::{FontWeight, Subscription};
use parallax::prelude::*;
use parallax::widgets::text_field::{TextField, TextFieldEvent};
use parallax::widgets::{AppBar, ScrollView, SegmentItem, SegmentedControl, TabBar, TabBarItem};
use sheetah_model::frontend::{
    self, ColorMode, Command, InlineStyle, MarkdownLineKind, MemoryNotesSession, MemorySession,
    looks_like_markdown, render_markdown_cached, spreadsheet_column_name,
};

/// Replace the session's edit draft with `text`, using the session's char-level
/// edit API (there is no whole-text setter).
fn replace_draft(session: &MemorySession, text: &str) {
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
fn replace_rename_draft(session: &MemorySession, text: &str) {
    let draft = session.state().rename_draft;
    for _ in draft.chars() {
        session.pop_rename_char();
    }
    for ch in text.chars() {
        session.push_rename_char(ch);
    }
}

/// Open the column editor for `column` and return the name to seed the field with.
fn open_column_editor(session: &MemorySession, column: u32) -> Option<String> {
    session.begin_column_editor(column);
    session.state().column_editor.map(|editor| editor.name)
}

/// Replace the column editor's name draft with `text` via its char-level API.
fn replace_column_editor_name(session: &MemorySession, text: &str) {
    let Some(editor) = session.state().column_editor else {
        return;
    };
    for _ in editor.name.chars() {
        session.pop_column_editor_char();
    }
    for ch in text.chars() {
        session.push_column_editor_char(ch);
    }
}

/// Write `text` into the column editor and commit it through the session.
fn commit_column_editor_text(session: &MemorySession, text: &str) {
    replace_column_editor_name(session, text);
    match pollster::block_on(session.commit_column_editor()) {
        Ok(()) => log::info!("column committed"),
        Err(error) => log::error!("column commit failed: {error}"),
    }
}

fn cycle_column_kind(session: &MemorySession, delta: i32) {
    session.cycle_column_editor_kind(delta);
}

/// Run one spreadsheet command through the session dispatcher (the shell's
/// table toolbar goes through `Command`, not session mutators directly).
fn dispatch(session: &MemorySession, command: Command) {
    if let Err(error) = pollster::block_on(session.dispatch(command)) {
        log::error!("dispatch failed: {error}");
    }
}

fn dispatch_add_row(session: &MemorySession) {
    dispatch(session, Command::AddRow);
}

fn dispatch_add_column(session: &MemorySession) {
    dispatch(session, Command::AddColumn);
}

fn dispatch_select_adjacent_table(session: &MemorySession, direction: i32) {
    dispatch(session, Command::SelectAdjacentTable(direction));
}

/// The appearance mode the shell starts in: follow the OS until the user picks
/// a forced mode in settings. (Persisting the choice in the global/workspace
/// config file arrives with the workspace-config phases; see
/// `docs/workspace_backends_plan.md`.)
const DEFAULT_APPEARANCE_MODE: ColorMode = ColorMode::Auto;

fn appearance_label(mode: ColorMode) -> &'static str {
    match mode {
        ColorMode::Auto => "Auto",
        ColorMode::Light => "Light",
        ColorMode::Dark => "Dark",
    }
}

fn appearance_index(mode: ColorMode) -> usize {
    match mode {
        ColorMode::Auto => 0,
        ColorMode::Light => 1,
        ColorMode::Dark => 2,
    }
}

fn appearance_mode_at(ix: usize) -> ColorMode {
    match ix {
        0 => ColorMode::Auto,
        1 => ColorMode::Light,
        _ => ColorMode::Dark,
    }
}

/// Character and line counts for the notes footer (not bytes).
fn note_counts(text: &str) -> (usize, usize) {
    (text.chars().count(), text.lines().count())
}

/// One file handed to the tree builder by a loader: a workspace-relative
/// path plus its loaded content. This is the seam the filesystem backends in
/// `docs/workspace_backends_plan.md` will feed.
struct TreeFile {
    path: std::path::PathBuf,
    content: String,
}

/// One node of the vault tree. `content` is `Some` for files.
struct FileNode {
    name: String,
    expanded: bool,
    content: Option<String>,
    children: Vec<FileNode>,
}

impl FileNode {
    fn dir(name: impl Into<String>, children: Vec<FileNode>) -> Self {
        Self {
            name: name.into(),
            expanded: true,
            content: None,
            children,
        }
    }

    fn file(name: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            expanded: false,
            content: Some(content.into()),
            children: Vec::new(),
        }
    }
}

/// Group loaded files into a directory tree by path components, sorted by
/// path (directories and files interleaved by name at each level).
fn tree_from_files(files: &[TreeFile]) -> Vec<FileNode> {
    fn insert(nodes: &mut Vec<FileNode>, components: &[std::ffi::OsString], content: &str) {
        let Some(first) = components.first() else {
            return;
        };
        let name = first.to_string_lossy().into_owned();
        if components.len() == 1 {
            nodes.push(FileNode::file(name, content));
            return;
        }
        let ix = match nodes
            .iter()
            .position(|n| n.content.is_none() && n.name == name)
        {
            Some(ix) => ix,
            None => {
                nodes.push(FileNode::dir(name, Vec::new()));
                nodes.len() - 1
            }
        };
        insert(&mut nodes[ix].children, &components[1..], content);
    }

    fn sort_level(nodes: &mut [FileNode]) {
        nodes.sort_by(|a, b| a.name.cmp(&b.name));
        for node in nodes.iter_mut() {
            sort_level(&mut node.children);
        }
    }

    let mut sorted: Vec<&TreeFile> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut roots: Vec<FileNode> = Vec::new();
    for file in sorted {
        let components: Vec<std::ffi::OsString> = file
            .path
            .components()
            .map(|c| c.as_os_str().to_owned())
            .collect();
        if !components.is_empty() {
            insert(&mut roots, &components, &file.content);
        }
    }
    sort_level(&mut roots);
    roots
}

/// The active spreadsheet as CSV text for the file tree's sheet preview.
fn sheet_csv(session: &MemorySession) -> String {
    let state = session.state();
    let mut out = state.column_names.join(",");
    for row in 0..state.cells.len() {
        out.push('\n');
        let cells: Vec<String> = (0..state.column_names.len())
            .map(|c| state.displayed_cell(c as u32, row as u32).to_owned())
            .collect();
        out.push_str(&cells.join(","));
    }
    out
}

/// Load the file tree's contents from the live sessions: every note (by
/// name, with its stored source) under `notes/`, and every table as CSV
/// under `sheets/<table name>.csv`. Until Android storage exists these
/// come from the in-memory sessions seeded at startup.
fn load_tree_files(notes: &MemoryNotesSession, session: &MemorySession) -> Vec<TreeFile> {
    let mut files = Vec::new();
    for summary in notes.state().notes.iter() {
        match pollster::block_on(notes.note_source(&summary.id)) {
            Ok(source) => files.push(TreeFile {
                path: std::path::PathBuf::from("notes").join(format!("{}.md", summary.id.as_str())),
                content: source,
            }),
            Err(error) => log::error!("loading {} for the file tree failed: {error}", summary.id),
        }
    }
    // Every table as a CSV file under sheets/, named by table. Loading them
    // walks the session's table switcher; restore the active table afterwards.
    let tables = session.state().tables.clone();
    let active = session.state().table_id;
    for table in &tables {
        if let Err(error) = pollster::block_on(session.select_table(table.id)) {
            log::error!("loading {} for the file tree failed: {error}", table.name);
            continue;
        }
        let safe_name = table.name.replace('/', "-");
        files.push(TreeFile {
            path: std::path::PathBuf::from("sheets").join(format!("{safe_name}.csv")),
            content: sheet_csv(session),
        });
    }
    if let Some(active) = active {
        let _ = pollster::block_on(session.select_table(active));
    }
    files
}

/// What picking a tree entry switches to, derived from its path.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TreeActivation {
    Folder,
    Note(String),
    Sheet(String),
    File,
}

/// Map a tree path label (`notes / inbox.md`, separators in either form) to
/// the switch action picking it performs in the side menu.
fn activation_for_label(label: &str) -> TreeActivation {
    let path = label.replace(" / ", "/");
    if let Some(rest) = path.strip_prefix("notes/") {
        return TreeActivation::Note(rest.strip_suffix(".md").unwrap_or(rest).to_string());
    }
    if let Some(rest) = path.strip_prefix("sheets/") {
        return TreeActivation::Sheet(rest.strip_suffix(".csv").unwrap_or(rest).to_string());
    }
    if path.contains('/') || path.ends_with(".md") || path.ends_with(".csv") {
        TreeActivation::File
    } else {
        TreeActivation::Folder
    }
}

const TAB_NOTES: usize = 0;
const TAB_SHEET: usize = 1;
const TAB_FILES: usize = 2;
/// Settings lives outside the tab bar; it is reached from the side menu's
/// gear button.
const TAB_SETTINGS: usize = 3;

/// One visible line of the tree: index path, depth, label, and whether it is an
/// expanded folder.
struct TreeRow {
    path: Vec<usize>,
    depth: usize,
    name: String,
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
            name: node.name.clone(),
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
    content: String,
}

fn path_label(nodes: &[FileNode], path: &[usize]) -> String {
    let mut label = Vec::new();
    let mut level = nodes;
    for index in path {
        let node = &level[*index];
        label.push(node.name.clone());
        level = &node.children;
    }
    label.join(" / ")
}

/// Toggle a folder, or return a file's content.
fn activate_node(node: &mut FileNode) -> Option<(String, String)> {
    match node.content.clone() {
        Some(content) => Some((node.name.clone(), content)),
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
    /// The autohide side menu (file/table switcher) is open.
    show_menu: bool,
    /// Show the selected note rendered as Markdown instead of in the editor.
    preview: bool,
    note_field: Entity<TextField>,
    cell_field: Entity<TextField>,
    rename_field: Entity<TextField>,
    column_field: Entity<TextField>,
    notes: MemoryNotesSession,
    /// The vault tree loaded from the sessions, and the file opened from it.
    tree: Vec<FileNode>,
    selected: Option<SelectedFile>,
    session: MemorySession,
    behaviour: Option<parallax::platform::behaviour::Behaviour>,
    /// Auto (the default) follows the OS light/dark setting; Light/Dark force a mode.
    /// Chosen from the sidebar settings, not from app-bar chrome.
    appearance_mode: ColorMode,
    _appearance: Option<Subscription>,
    _subs: Vec<Subscription>,
}

impl Demo {
    fn new(cx: &mut Context<Self>) -> Self {
        let note_field = cx.new(|cx| TextField::new("note", cx).multi_line(6, Some(12), None));
        let cell_field = cx.new(|cx| TextField::new("cell", cx));
        let rename_field = cx.new(|cx| TextField::new("rename", cx));
        let column_field = cx.new(|cx| TextField::new("column", cx));
        let notes = frontend::memory_notes();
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
            pollster::block_on(notes.create_note(id, source)).expect("seed a note");
        }
        pollster::block_on(notes.select_note_by_name("inbox")).expect("select the first note");
        let session = frontend::memory();
        pollster::block_on(session.open()).expect("open the in-memory session");
        let tree = tree_from_files(&load_tree_files(&notes, &session));

        let mut demo = Self {
            tab: TAB_NOTES,
            show_menu: false,
            preview: false,
            note_field,
            cell_field,
            rename_field,
            column_field,
            notes,
            tree,
            selected: None,
            session,
            behaviour: None,
            appearance_mode: DEFAULT_APPEARANCE_MODE,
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
        let column_sub = cx.subscribe(&demo.column_field, |this, _, event: &TextFieldEvent, cx| {
            if matches!(event, TextFieldEvent::Submit) {
                this.commit_column_editor(cx);
            }
        });
        demo._subs = vec![note_sub, cell_sub, rename_sub, column_sub];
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
                self.apply_appearance_mode(window, cx);
            }
            Err(error) => log::error!("no behaviour row: {error}"),
        }
    }

    /// Apply the current appearance mode: Auto (re)subscribes to OS appearance
    /// changes; Light/Dark force that palette and drop the subscription.
    fn apply_appearance_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.behaviour else {
            return;
        };
        self._appearance = None;
        match self.appearance_mode {
            ColorMode::Auto => {
                self._appearance = Some(Theme::sync_system_appearance(
                    window,
                    cx,
                    move |appearance| Theme::neutral(appearance, &row),
                ));
            }
            ColorMode::Light => Theme::neutral(Appearance::Light, &row).set(cx),
            ColorMode::Dark => Theme::neutral(Appearance::Dark, &row).set(cx),
        }
    }

    fn set_appearance_mode(
        &mut self,
        mode: ColorMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.appearance_mode = mode;
        self.apply_appearance_mode(window, cx);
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

    /// Open the column editor for `column` and seed its name field.
    fn begin_column_editor(&mut self, column: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = open_column_editor(&self.session, column) {
            self.column_field
                .update(cx, |field, cx| field.set_text(&name, window, cx));
        }
        cx.notify();
    }

    /// Write the field's name into the column editor, then commit it.
    fn commit_column_editor(&mut self, cx: &mut Context<Self>) {
        let text = self.column_field.read(cx).text().to_string();
        commit_column_editor_text(&self.session, &text);
        cx.notify();
    }

    fn cancel_column_editor(&mut self, cx: &mut Context<Self>) {
        self.session.cancel_column_editor();
        cx.notify();
    }

    fn cycle_column_kind(&mut self, delta: i32, cx: &mut Context<Self>) {
        cycle_column_kind(&self.session, delta);
        cx.notify();
    }

    /// Run a table command through the dispatcher, then resync the edit field
    /// and grid (selection/table may have changed underneath us).
    fn after_table_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_cell_field(window, cx);
        cx.notify();
    }

    fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dispatch_add_row(&self.session);
        self.after_table_command(window, cx);
    }

    fn add_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dispatch_add_column(&self.session);
        self.after_table_command(window, cx);
    }

    fn select_adjacent_table(
        &mut self,
        direction: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        dispatch_select_adjacent_table(&self.session, direction);
        self.after_table_command(window, cx);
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
        let name = format!("note-{}", count + 1);
        if let Err(error) = pollster::block_on(self.notes.create_note(&name, "# New note\n\n")) {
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

    /// The autohide side menu: the file/table switcher. Picking a note or a
    /// table switches to it and closes the menu; the gear button opens the
    /// Settings page.
    fn side_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some((_, content)) = activate_node(node_mut(&mut this.tree, &path)) {
                            let label = path_label(&this.tree, &path);
                            this.selected = Some(SelectedFile {
                                path: path.clone(),
                                content,
                            });
                            match activation_for_label(&label) {
                                TreeActivation::Note(name) => {
                                    if let Err(error) =
                                        pollster::block_on(this.notes.select_note_by_name(&name))
                                    {
                                        log::error!("select note {name} failed: {error}");
                                    }
                                    let source = this.notes.state().displayed_source().to_string();
                                    this.note_field.update(cx, |field, cx| {
                                        field.set_text(&source, window, cx)
                                    });
                                    this.tab = TAB_NOTES;
                                }
                                TreeActivation::Sheet(name) => {
                                    let id = this
                                        .session
                                        .state()
                                        .tables
                                        .iter()
                                        .find(|table| table.name == name)
                                        .map(|table| table.id);
                                    if let Some(id) = id {
                                        if let Err(error) =
                                            pollster::block_on(this.session.select_table(id))
                                        {
                                            log::error!("select table {name} failed: {error}");
                                        }
                                    }
                                    this.sync_cell_field(window, cx);
                                    this.tab = TAB_SHEET;
                                }
                                TreeActivation::File => this.tab = TAB_FILES,
                                TreeActivation::Folder => {}
                            }
                            this.show_menu = false;
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        div()
            .w(px(260.))
            .h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_r_1()
            .border_color(cx.theme().colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_sm().child("Files"))
                    .child(
                        Button::new("menu-settings")
                            .child(glyph("⚙"))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.tab = TAB_SETTINGS;
                                this.show_menu = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("menu-close")
                            .child(glyph("✕"))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.show_menu = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                ScrollView::new("file-tree")
                    .flex_1()
                    .min_h_0()
                    .child(div().flex().flex_col().children(tree)),
            )
            .into_any_element()
    }

    fn files_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let preview: AnyElement = match &self.selected {
            Some(file) => {
                let label = path_label(&self.tree, &file.path);
                let body: AnyElement = if looks_like_markdown(&file.content) {
                    self.markdown_view(&file.content, cx).into_any_element()
                } else {
                    div()
                        .text_sm()
                        .child(file.content.clone())
                        .into_any_element()
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().child(format!("Selected: {label}")))
                    .child(body)
                    .into_any_element()
            }
            None => div()
                .text_sm()
                .child("Select a file from the side menu (top left).")
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .gap_2()
            .p_4()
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

    /// Settings page, reached from the side menu's gear button. Appearance
    /// mode lives here (its persistent home is the app config/workspace file;
    /// see `docs/workspace_backends_plan.md`).
    fn settings_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(div().text_xl().child("Settings"))
            .child(div().text_sm().child("Appearance"))
            .child(
                SegmentedControl::new("appearance-mode")
                    .segments(
                        [ColorMode::Auto, ColorMode::Light, ColorMode::Dark]
                            .map(|mode| SegmentItem::new(appearance_label(mode))),
                    )
                    .selected(appearance_index(self.appearance_mode))
                    .on_change({
                        let demo = cx.entity().downgrade();
                        move |ix, window, cx| {
                            demo.update(cx, |this, cx| {
                                this.set_appearance_mode(appearance_mode_at(ix), window, cx)
                            })
                            .ok();
                        }
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .child("Auto follows the OS light/dark setting."),
            )
            .child(div().h(px(1.)).bg(cx.theme().colors.border))
            .child(div().text_sm().child("Storage"))
            .child(
                div()
                    .text_sm()
                    .child("In-memory sessions until workspace backends land on Android."),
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

        let editor_column = state.column_editor.as_ref().map(|editor| editor.column);
        let header = div()
            .flex()
            .child(div().w_8())
            .children((0..columns).map(|c| {
                div()
                    .flex_1()
                    .text_center()
                    .text_sm()
                    .when(editor_column == Some(c as u32), |cell| {
                        cell.bg(primary).text_color(primary_foreground)
                    })
                    .child(state.column_names[c].clone())
                    .id(ElementId::named_usize("column", c))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_column_editor(c as u32, window, cx)
                    }))
            }));

        let editor_row = state.column_editor.clone().map(|editor| {
            let heading = format!("Edit column {}", state.column_name(editor.column));
            let kind = editor.kind().label().to_string();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .border_1()
                .border_color(border)
                .rounded_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().child(heading))
                        .child(div().flex_1())
                        .child(Button::new("kind-prev").child("◀").on_click(
                            cx.listener(|this, _, _window, cx| this.cycle_column_kind(-1, cx)),
                        ))
                        .child(div().text_sm().child(kind))
                        .child(Button::new("kind-next").child("▶").on_click(
                            cx.listener(|this, _, _window, cx| this.cycle_column_kind(1, cx)),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(self.column_field.clone()))
                        .child(
                            Button::new("column-save")
                                .variant(ButtonVariant::Primary)
                                .child("Save")
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.commit_column_editor(cx)
                                })),
                        )
                        .child(Button::new("column-cancel").child("Cancel").on_click(
                            cx.listener(|this, _, _window, cx| this.cancel_column_editor(cx)),
                        )),
                )
        });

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
            // Table structure commands, dispatched through the session.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("prev-table")
                            .child("◀ Table")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_adjacent_table(-1, window, cx)
                            })),
                    )
                    .child(Button::new("next-table").child("Table ▶").on_click(
                        cx.listener(|this, _, window, cx| {
                            this.select_adjacent_table(1, window, cx)
                        }),
                    ))
                    .child(
                        Button::new("add-row")
                            .child("+ Row")
                            .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx))),
                    )
                    .child(
                        Button::new("add-column").child("+ Column").on_click(
                            cx.listener(|this, _, window, cx| this.add_column(window, cx)),
                        ),
                    ),
            )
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
            .children(editor_row)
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
            TAB_NOTES => self.notes_tab(cx),
            TAB_SHEET => self.sheet_tab(cx),
            TAB_SETTINGS => self.settings_tab(cx),
            _ => self.files_tab(cx),
        };
        let drawer = if self.show_menu {
            vec![self.side_menu(cx)]
        } else {
            Vec::new()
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
                    .leading(Button::new("menu").child(glyph("☰")).on_click(cx.listener(
                        |this, _, _window, cx| {
                            this.show_menu = !this.show_menu;
                            cx.notify();
                        },
                    ))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .children(drawer)
                    .child(div().flex_1().min_h_0().child(content)),
            )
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
                                if ix == TAB_NOTES {
                                    // Entering the notes tab resyncs from the store.
                                    let _ = pollster::block_on(this.notes.refresh());
                                }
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

    fn session() -> MemorySession {
        let session = frontend::memory();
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
    fn opening_the_column_editor_seeds_the_current_column_name() {
        let session = session();
        let current = session.state().column_names[0].clone();
        let seeded = open_column_editor(&session, 0).expect("editor opens");
        assert_eq!(seeded, current);
        assert!(session.state().column_editor.is_some());
    }

    #[test]
    fn committing_the_column_editor_field_renames_the_column() {
        let session = session();
        open_column_editor(&session, 0);
        commit_column_editor_text(&session, "Amount");
        assert_eq!(session.state().column_names[0], "Amount");
        assert!(session.state().column_editor.is_none());
    }

    #[test]
    fn cycling_the_column_kind_from_the_shell_wraps_the_options() {
        use sheetah_model::frontend::ColumnKind;
        let session = session();
        open_column_editor(&session, 0);
        let before = session
            .state()
            .column_editor
            .expect("open editor")
            .kind_index;
        cycle_column_kind(&session, 1);
        let after = session
            .state()
            .column_editor
            .expect("open editor")
            .kind_index;
        assert_eq!(after, (before + 1) % ColumnKind::OPTIONS.len());
    }

    #[test]
    fn file_tree_activation_toggles_folders_and_opens_files() {
        let mut tree = tree_from_files(&[
            loaded_file("vault/notes/inbox.md", "# Inbox"),
            loaded_file("vault/README.md", "# Vault"),
        ]);
        assert!(activate_node(node_mut(&mut tree, &[0])).is_none());
        assert!(!tree[0].expanded, "a folder toggles closed");
        // Children sort by name: "README.md" sorts before "notes".
        let opened = activate_node(node_mut(&mut tree, &[0, 1, 0]));
        assert_eq!(opened.map(|(name, _)| name), Some("inbox.md".to_string()));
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
        let tree = tree_from_files(&[loaded_file("vault/notes/inbox.md", "# Inbox")]);
        assert_eq!(path_label(&tree, &[0, 0, 0]), "vault / notes / inbox.md");
    }

    #[test]
    fn flatten_tree_hides_collapsed_children() {
        let mut tree = tree_from_files(&[
            loaded_file("vault/notes/inbox.md", "# Inbox"),
            loaded_file("vault/README.md", "# Vault"),
        ]);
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
        let notes = frontend::memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("n1", "hello")).expect("create");
        pollster::block_on(notes.select_note_by_name("n1")).expect("select");
        notes.start_edit();
        notes.set_draft("hello world");
        pollster::block_on(notes.commit_edit()).expect("commit");
        assert_eq!(notes.state().source, "hello world");
    }

    fn loaded_file(path: &str, content: &str) -> TreeFile {
        TreeFile {
            path: std::path::PathBuf::from(path),
            content: content.to_string(),
        }
    }

    #[test]
    fn tree_from_files_groups_notes_under_the_notes_folder() {
        let tree = tree_from_files(&[
            loaded_file("notes/inbox.md", "# Inbox"),
            loaded_file("notes/ideas.md", "# Ideas"),
            loaded_file("sheets/sheet1.csv", "a,b"),
        ]);
        assert_eq!(tree.len(), 2);
        let notes_dir = &tree[0];
        assert_eq!(notes_dir.name, "notes");
        let names: Vec<&str> = notes_dir.children.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["ideas.md", "inbox.md"], "files sorted by name");
    }

    #[test]
    fn the_file_tree_loads_note_sources_from_the_notes_session() {
        let notes = frontend::memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("inbox", "# Real inbox\n\nLoaded.")).expect("create");
        let sheet = session();
        let files = load_tree_files(&notes, &sheet);
        let inbox = files
            .iter()
            .find(|f| f.path == std::path::Path::new("notes/inbox.md"))
            .expect("inbox listed by the loader");
        assert_eq!(inbox.content, "# Real inbox\n\nLoaded.");
        assert!(
            files
                .iter()
                .any(|f| f.path == std::path::Path::new("sheets/Sheet1.csv")),
            "active sheet exposed as csv under its table name, got: {:?}",
            files.iter().map(|f| &f.path).collect::<Vec<_>>()
        );
    }

    #[test]
    fn load_tree_files_lists_every_table_and_restores_the_active_one() {
        let notes = frontend::memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        let sheet = session();
        pollster::block_on(sheet.create_table()).expect("create a second table");
        let active_before = sheet.state().table_id;
        let names: Vec<String> = sheet
            .state()
            .tables
            .iter()
            .map(|t| t.name.clone())
            .collect();
        assert_eq!(names.len(), 2, "seeded Sheet1 plus the created table");

        let files = load_tree_files(&notes, &sheet);
        for name in &names {
            let expected = std::path::PathBuf::from("sheets").join(format!("{name}.csv"));
            assert!(
                files.iter().any(|f| f.path == expected),
                "tree lists table {name} at {expected:?}, got: {:?}",
                files.iter().map(|f| &f.path).collect::<Vec<_>>()
            );
        }
        assert_eq!(
            sheet.state().table_id,
            active_before,
            "loading the tree must not change the active table"
        );
    }

    #[test]
    fn drawer_activation_maps_notes_and_sheets_to_switch_actions() {
        assert_eq!(
            activation_for_label("notes/inbox.md"),
            TreeActivation::Note("inbox".to_string())
        );
        assert_eq!(
            activation_for_label("sheets/Budget.csv"),
            TreeActivation::Sheet("Budget".to_string())
        );
        assert_eq!(activation_for_label("archive/q4.md"), TreeActivation::File);
        assert_eq!(activation_for_label("notes"), TreeActivation::Folder);
    }

    #[test]
    fn settings_page_is_a_tab_outside_the_tab_bar() {
        assert_eq!(TAB_NOTES, 0);
        assert_eq!(TAB_SHEET, 1);
        assert_eq!(TAB_FILES, 2);
        assert_eq!(TAB_SETTINGS, 3);
    }

    #[test]
    fn note_counts_counts_chars_and_lines() {
        // "héllo\nworld" is 12 bytes but 11 chars, on 2 lines.
        assert_eq!(note_counts("héllo\nworld"), (11, 2));
        assert_eq!(note_counts(""), (0, 0));
    }

    #[test]
    fn shell_add_row_dispatch_grows_the_grid() {
        let session = session();
        let before = session.state().cells.len();
        dispatch_add_row(&session);
        assert_eq!(session.state().cells.len(), before + 1);
    }

    #[test]
    fn shell_add_column_dispatch_grows_the_columns() {
        let session = session();
        let before = session.state().column_names.len();
        dispatch_add_column(&session);
        assert_eq!(session.state().column_names.len(), before + 1);
    }

    #[test]
    fn shell_table_switch_dispatch_cycles_tables() {
        let session = session();
        pollster::block_on(session.create_table()).expect("create a second table");
        let first = session.state().active_table_name().to_owned();
        dispatch_select_adjacent_table(&session, 1);
        let second = session.state().active_table_name().to_owned();
        assert_ne!(first, second, "next table selects the other table");
        dispatch_select_adjacent_table(&session, -1);
        assert_eq!(session.state().active_table_name(), first);
    }

    #[test]
    fn appearance_defaults_to_auto_and_follows_the_os() {
        assert_eq!(DEFAULT_APPEARANCE_MODE, ColorMode::Auto);
        assert_eq!(DEFAULT_APPEARANCE_MODE.resolved(true), ColorMode::Dark);
        assert_eq!(DEFAULT_APPEARANCE_MODE.resolved(false), ColorMode::Light);
    }

    #[test]
    fn appearance_mode_cycles_auto_light_dark() {
        for mode in [ColorMode::Auto, ColorMode::Light, ColorMode::Dark] {
            assert_eq!(appearance_mode_at(appearance_index(mode)), mode);
        }
        assert_eq!(appearance_label(ColorMode::Auto), "Auto");
        assert_eq!(appearance_label(ColorMode::Light), "Light");
        assert_eq!(appearance_label(ColorMode::Dark), "Dark");
    }

    #[test]
    fn cycling_a_column_kind_wraps_the_options() {
        use sheetah_model::frontend::ColumnKind;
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
