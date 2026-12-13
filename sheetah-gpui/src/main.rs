#![cfg_attr(target_family = "wasm", no_main)]

mod fonts;
mod icons;
mod theme;

use crate::icons::{app_icon, icon, Assets, IconName};
use crate::theme::{ActiveTheme, Theme};
use gpui::{
    div, img, prelude::*, px, size, AnyElement, App, Bounds, ClickEvent, Context, Decorations, Div,
    FocusHandle, Focusable, FontWeight, HighlightStyle, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Render, Stateful, StyledText, TitlebarOptions, Window,
    WindowBounds, WindowButton, WindowButtonLayout, WindowControlArea, WindowControls,
    WindowDecorations, WindowOptions, MAX_BUTTONS_PER_SIDE,
};
use gpui_platform::application;
use notify::Watcher as _;
use sheetah_model::frontend::ColumnKind;
use sheetah_model::frontend::FileNoteStore;
use sheetah_model::frontend::TableId;
use sheetah_model::frontend::{
    next_view_name, ColumnEditor, InputMode, PathPrompt, SpreadsheetSession, SpreadsheetState,
};
use sheetah_model::frontend::{
    normalize_note_id, FrontmatterKey, LinkKind, NoteId, NoteLink, NoteSummary,
};
use sheetah_model::frontend::{
    render_markdown_cached, ColumnAlignment, InlineStyle, MarkdownLine, MarkdownLineKind,
    MarkdownTableRow, TaskMarker,
};
use sheetah_model::frontend::{selection_range, CursorMovement};
use sheetah_model::frontend::{Command, CommandPalette, CommandStep, Key};
use sheetah_model::frontend::{FilePickerMode, KeyModifiers, Keybindings, Settings};
use sheetah_model::frontend::{NodeId, NodeKind, TreeView, WorkspaceTree};
use sheetah_model::frontend::{
    NoteTransclusion, NotesInputMode, NotesSearchMode, NotesSession, NotesState,
};
use sheetah_model::frontend::{ViewDefinition, ViewId};
use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

/// Which top-level view the window shows. Both views share the window chrome and focus handling.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AppView {
    Tables,
    Notes,
}

struct SheetahApp {
    session: SpreadsheetSession,
    notes: NotesSession<FileNoteStore>,
    /// Unified workspace tree mirrored from the spreadsheet state.
    tree: WorkspaceTree,
    /// Flattened visible rows and expansion state for the sidebar.
    tree_view: TreeView,
    settings: Settings,
    view: AppView,
    /// Workspace directory the notes session is currently rooted in, so a
    /// workspace switch in the spreadsheet session re-roots notes too.
    workspace_dir: Option<PathBuf>,
    /// Watches the notes vault for external edits; replaced on workspace switch.
    vault_watcher: Option<notify::RecommendedWatcher>,
    /// Notes storage uses `tokio::fs`, which needs a real Tokio reactor; GPUI's executor is not
    /// one. Session futures run on this runtime and only the completion wakes GPUI.
    tokio: Arc<tokio::runtime::Runtime>,
    titlebar_drag_armed: bool,
    column_dropdown_open: bool,
    /// Outcome of the last native file dialog (picked path or the error it
    /// surfaced), shown beside the status line until the next command runs.
    dialog_notice: Option<String>,
    focus_handle: FocusHandle,
}

/// A key press reduced to the platform-neutral key the shared keymap understands.
fn typed_text(key: &str, key_char: Option<&str>) -> String {
    key_char.unwrap_or(key).chars().collect()
}

/// Translate a GPUI keystroke into the platform-neutral [`Key`]. `blocked` marks modifiers the
/// tables view does not bind, so modified combos never reach the shared keymap as text.
fn translate_key(blocked: bool, key: &str, key_char: Option<&str>) -> Option<Key> {
    if blocked {
        return None;
    }
    match key {
        "enter" => Some(Key::Enter),
        "escape" => Some(Key::Escape),
        "backspace" => Some(Key::Backspace),
        "up" => Some(Key::Up),
        "down" => Some(Key::Down),
        "left" => Some(Key::Left),
        "right" => Some(Key::Right),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "tab" => Some(Key::Tab),
        _ => {
            let text = match key_char {
                Some(text) if !text.is_empty() => text,
                _ if key.chars().count() == 1 => key,
                _ => return None,
            };
            Some(Key::text(text))
        }
    }
}

/// Whether running `command` in `mode` should close the column-type dropdown: opening the
/// editor or committing/cancelling it does; typing into it does not.
fn closes_column_dropdown(command: &Command, mode: InputMode) -> bool {
    matches!(command, Command::BeginColumnEditor)
        || (matches!(command, Command::Commit | Command::Cancel) && mode == InputMode::ColumnEditor)
}

/// A key press in the notes view reduced to the session command it means. Same purity contract as
/// [`KeyAction`]: the GPUI event handler stays a thin dispatcher and every mode is testable.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NotesKeyAction {
    /// No state change and no repaint.
    Ignore,
    /// A state change that still needs the generic repaint at the end of `handle_key`.
    Notify,
    ConfirmDelete,
    CancelDelete,
    CommitEdit,
    CancelEdit,
    Backspace,
    InsertEdit(String),
    StartEdit,
    NewNote,
    ApplyTagFilter,
    CancelTagFilter,
    PopTagFilterChar,
    InsertTagFilter(String),
    BeginQuickSwitch,
    BeginFullTextSearch,
    OpenSearchResult,
    CancelSearch,
    MoveSearchSelection(i32),
    PopSearchChar,
    InsertSearchChar(String),
    /// One cursor movement; the flag extends the selection instead of moving it.
    MoveCursor(CursorMovement, bool),
    SelectAll,
    Undo,
    Redo,
    Paste,
    MoveNoteSelection(i32),
    CommitProperty,
    CancelProperty,
    PopPropertyChar,
    InsertPropertyChar(String),
}

fn notes_key_action(
    state: &NotesState,
    blocked: bool,
    ctrl: bool,
    shift: bool,
    key: &str,
    key_char: Option<&str>,
    keys: &Keybindings,
) -> NotesKeyAction {
    if blocked {
        return NotesKeyAction::Ignore;
    }
    // Ctrl shortcuts work in every notes mode; Ctrl+S saves from wherever you are.
    if ctrl {
        if state.property_edit.is_some() && key == "s" {
            return NotesKeyAction::CommitProperty;
        }
        let editing = state.input_mode() == NotesInputMode::Editing;
        if keys.notes.save.matches(key, true, shift, false) {
            return NotesKeyAction::CommitEdit;
        }
        if keys.notes.quick_switch.matches(key, true, shift, false) {
            return NotesKeyAction::BeginQuickSwitch;
        }
        if keys.notes.full_text_search.matches(key, true, shift, false) {
            return NotesKeyAction::BeginFullTextSearch;
        }
        return match (editing, key) {
            (true, "v") => NotesKeyAction::Paste,
            (true, "a") => NotesKeyAction::SelectAll,
            (true, "z") if shift => NotesKeyAction::Redo,
            (true, "z") => NotesKeyAction::Undo,
            (true, "y") => NotesKeyAction::Redo,
            _ => NotesKeyAction::Ignore,
        };
    }
    let typed = typed_text(key, key_char);
    match state.input_mode() {
        NotesInputMode::ConfirmDelete => match key {
            "y" | "enter" => NotesKeyAction::ConfirmDelete,
            "n" | "escape" => NotesKeyAction::CancelDelete,
            _ => NotesKeyAction::Ignore,
        },
        NotesInputMode::Search => match key {
            "enter" => NotesKeyAction::OpenSearchResult,
            "escape" => NotesKeyAction::CancelSearch,
            "up" => NotesKeyAction::MoveSearchSelection(-1),
            "down" => NotesKeyAction::MoveSearchSelection(1),
            "backspace" => NotesKeyAction::PopSearchChar,
            _ => match key_char {
                Some(text) => NotesKeyAction::InsertSearchChar(text.to_owned()),
                None => NotesKeyAction::Ignore,
            },
        },
        NotesInputMode::TagFilter => match key {
            "enter" => NotesKeyAction::ApplyTagFilter,
            "escape" => NotesKeyAction::CancelTagFilter,
            "backspace" => NotesKeyAction::PopTagFilterChar,
            _ => NotesKeyAction::InsertTagFilter(typed),
        },
        NotesInputMode::Property => match key {
            "enter" => NotesKeyAction::CommitProperty,
            "escape" => NotesKeyAction::CancelProperty,
            "backspace" => NotesKeyAction::PopPropertyChar,
            _ => match key_char {
                Some(text) => NotesKeyAction::InsertPropertyChar(text.to_owned()),
                None => NotesKeyAction::Ignore,
            },
        },
        NotesInputMode::Editing => match key {
            "enter" => NotesKeyAction::InsertEdit("\n".to_owned()),
            "escape" => NotesKeyAction::CancelEdit,
            "backspace" => NotesKeyAction::Backspace,
            "up" => NotesKeyAction::MoveCursor(CursorMovement::Up, shift),
            "down" => NotesKeyAction::MoveCursor(CursorMovement::Down, shift),
            "left" => NotesKeyAction::MoveCursor(CursorMovement::Left, shift),
            "right" => NotesKeyAction::MoveCursor(CursorMovement::Right, shift),
            "home" => NotesKeyAction::MoveCursor(CursorMovement::LineStart, shift),
            "end" => NotesKeyAction::MoveCursor(CursorMovement::LineEnd, shift),
            _ => NotesKeyAction::InsertEdit(typed),
        },
        NotesInputMode::List => {
            if keys.notes.new_note.matches(key, false, shift, false) {
                return NotesKeyAction::NewNote;
            }
            match key {
                "enter" => NotesKeyAction::StartEdit,
                "escape" => NotesKeyAction::CancelEdit,
                "up" => NotesKeyAction::MoveNoteSelection(-1),
                "down" => NotesKeyAction::MoveNoteSelection(1),
                _ => NotesKeyAction::Notify,
            }
        }
    }
}

#[cfg(test)]
fn note_id(name: &str) -> NoteId {
    let mut hash: u128 = 0xcbf2_9ce4_8422_2325;
    let slug = name.trim().to_lowercase();

    let slug = slug.strip_suffix(".md").unwrap_or(&slug).replace(' ', "-");

    for byte in slug.bytes() {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    NoteId::new(sheetah_model::frontend::NoteUid::from_u128(hash | 1), name)
        .expect("test note name should be valid")
}

/// Name for the next note created from the UI, avoiding ids that already exist.
fn next_note_name(notes: &[NoteSummary]) -> String {
    let taken: BTreeSet<String> = notes
        .iter()
        .map(|note| note.id.as_str().to_owned())
        .collect();
    let mut index = 1u32;
    loop {
        let name = if index == 1 {
            "Note".to_owned()
        } else {
            format!("Note {index}")
        };
        if let Some(slug) = normalize_note_id(&name) {
            if !taken.contains(&slug) {
                return name;
            }
        }
        index += 1;
    }
}

fn notes_status_line(state: &NotesState) -> String {
    let mut line = format!("{} — {}", state.title(), state.status);
    if state.is_dirty() {
        line.push_str(" — edited");
    }
    if let Some(tag) = &state.tag_filter {
        line.push_str(&format!(" — #{tag}"));
    }
    line
}

/// Sidebar text for one parsed link: the label when present, otherwise the target, with `!`
/// marking embeds.
fn note_link_label(link: &NoteLink) -> String {
    let text = link.label.clone().unwrap_or_else(|| link.target.clone());
    if link.embed {
        format!("! {text}")
    } else {
        text
    }
}

impl SheetahApp {
    fn new(mut settings: Settings, cx: &mut Context<Self>) -> Self {
        let dir = settings.workspace_dir();
        if let Err(error) = settings.overlay_workspace_config(&dir) {
            eprintln!("sheetah: {error}; ignoring workspace settings overlay");
        }
        let notes_root = settings.resolve_in_workspace(&settings.notes.vault_path);
        Self::with_notes_root(settings, notes_root, cx)
    }

    /// Construct the app with an explicit notes directory so the screenshot harness can seed a
    /// temporary vault instead of touching the runtime one.
    fn with_notes_root(
        mut settings: Settings,
        notes_root: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let overlay_dir = settings.workspace_dir();
        if let Err(error) = settings.overlay_workspace_config(&overlay_dir) {
            eprintln!("sheetah: {error}; ignoring workspace settings overlay");
        }
        let database_path = settings.resolve_in_workspace(&settings.database.path);
        let workspace_dir = settings.workspace_dir();
        let vault_root = notes_root.clone();
        let mut this = Self {
            session: sheetah_model::frontend::local_at(database_path.clone()),
            notes: sheetah_model::frontend::local_notes(notes_root),
            tree: WorkspaceTree::new(),
            tree_view: TreeView::new(&WorkspaceTree::new()),
            settings,
            view: AppView::Tables,
            workspace_dir: None,
            vault_watcher: None,
            tokio: Arc::new(tokio::runtime::Runtime::new().expect("start tokio runtime")),
            titlebar_drag_armed: false,
            column_dropdown_open: false,
            dialog_notice: None,
            focus_handle: cx.focus_handle(),
        };
        let session = this.session.clone();
        let first_backend = sheetah_model::frontend::BackendConfig {
            name: "local".to_string(),
            kind: "sqlite".to_string(),
            version: "0".to_string(),
            relative_path: database_path,
        };
        cx.spawn(async move |this, cx| {
            // Attach the workspace (backend manager) when one is configured;
            // the session still opens on the settings backend either way.
            let dir = workspace_dir;
            let _ = sheetah_model::frontend::attach_local_workspace(&session, &dir, first_backend)
                .await;
            let _ = Settings::record_workspace_in_global(&dir);
            let _ = session.open().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        let notes = this.notes.clone();
        this.spawn_notes_work(cx, async move {
            let _ = notes.open().await;
        });
        this.watch_vault(vault_root, cx);
        this
    }

    fn state(&self) -> SpreadsheetState {
        self.session.state()
    }

    /// Run a notes session command on the Tokio runtime, then repaint once it completes.
    fn spawn_notes_work(
        &self,
        cx: &mut Context<Self>,
        work: impl Future<Output = ()> + Send + 'static,
    ) {
        let handle = self.tokio.handle().clone();
        cx.spawn(async move |this, cx| {
            let _ = handle.spawn(work).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Watch `vault` for external edits (a local editor saving, renaming, or
    /// deleting a note) and refresh the notes session when they settle. The
    /// watcher runs on its own thread and events are debounced in a Tokio
    /// task, so neither the UI thread nor session queries ever block on the
    /// filesystem scan; refresh itself applies epoch-guarded state only.
    fn watch_vault(&mut self, vault: PathBuf, cx: &mut Context<Self>) {
        let _ = std::fs::create_dir_all(&vault);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let mut watcher = match notify::RecommendedWatcher::new(
            move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                let markdown = event.paths.iter().any(|path| {
                    path.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                });
                if markdown {
                    let _ = tx.send(());
                }
            },
            notify::Config::default(),
        ) {
            Ok(watcher) => watcher,
            Err(error) => {
                eprintln!("sheetah: vault watcher unavailable: {error}");
                return;
            }
        };
        if let Err(error) = watcher.watch(&vault, notify::RecursiveMode::Recursive) {
            eprintln!("sheetah: cannot watch vault {}: {error}", vault.display());
            return;
        }
        self.vault_watcher = Some(watcher);
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            while rx.recv().await.is_some() {
                // Coalesce a burst (editor rename-over, multi-file saves)
                // into one refresh after a short quiet period.
                while tokio::time::timeout(std::time::Duration::from_millis(250), rx.recv())
                    .await
                    .is_ok()
                {}
                let _ = notes.refresh().await;
            }
        });
    }

    fn select_note(&mut self, id: NoteId, cx: &mut Context<Self>) {
        // Entering the notes surface resyncs from the store (external renames/edits), chained
        // after the selection so the refresh preserves the just-selected note by uid.
        let entering = self.view != AppView::Notes;
        self.view = AppView::Notes;
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.select_note(id).await;
            if entering {
                let _ = notes.refresh().await;
            }
        });
    }

    fn move_note_selection(&mut self, direction: i32, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.select_adjacent_note(direction).await;
        });
    }

    fn follow_note_link(&mut self, target: String, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.follow_link(&target).await;
        });
    }

    fn create_note(&mut self, cx: &mut Context<Self>) {
        let name = next_note_name(&self.notes.state().notes);
        let source = format!("---\ntitle: {name}\n---\n\n");
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.create_note(&name, source).await;
        });
    }

    fn save_note(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.commit_edit().await;
        });
    }

    fn confirm_note_delete(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.confirm_delete().await;
        });
    }

    fn apply_note_tag_filter(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.apply_tag_filter().await;
        });
    }

    fn clear_note_tag_filter(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.clear_tag_filter().await;
        });
    }

    fn begin_quick_switch(&mut self, cx: &mut Context<Self>) {
        self.notes.begin_quick_switch();
        self.run_note_search(cx);
    }

    fn begin_full_text_search(&mut self, cx: &mut Context<Self>) {
        self.notes.begin_full_text_search();
        self.run_note_search(cx);
    }

    fn run_note_search(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.run_search().await;
        });
    }

    fn open_note_search_result(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.open_selected_search_result().await;
        });
    }

    fn select_table(&mut self, id: TableId, cx: &mut Context<Self>) {
        self.view = AppView::Tables;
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
        self.run_command(Command::CreateTable, cx);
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
        self.run_command(Command::BeginRename, cx);
    }

    fn begin_import_csv(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.run_command(Command::BeginImportCsv, cx);
    }

    fn begin_export_csv(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.run_command(Command::BeginExportCsv, cx);
    }

    fn request_delete(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::RequestDelete, cx);
    }

    fn cancel_delete(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.run_command(Command::Cancel, cx);
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::ConfirmDelete, cx);
    }

    fn handle_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        // Ctrl is left to the keymap so user bindings can use it; Alt/Platform/Function stay
        // blocked.
        let blocked = modifiers.alt || modifiers.platform || modifiers.function;
        let key = event.keystroke.key.as_str();
        let key_char = event.keystroke.key_char.as_deref();
        match self.view {
            AppView::Notes => {
                // Notes owns its modifier policy: Ctrl runs shortcuts (S/V/A/Z/Y), Shift
                // extends selections, and only Alt/Platform/Function stay blocked.
                let notes_blocked = modifiers.alt || modifiers.platform || modifiers.function;
                let state = self.notes.state();
                match notes_key_action(
                    &state,
                    notes_blocked,
                    modifiers.control,
                    modifiers.shift,
                    key,
                    key_char,
                    &self.settings.keybindings,
                ) {
                    NotesKeyAction::Ignore => return,
                    NotesKeyAction::Notify => {}
                    NotesKeyAction::ConfirmDelete => {
                        self.confirm_note_delete(cx);
                        return;
                    }
                    NotesKeyAction::CancelDelete => self.notes.cancel_delete(),
                    NotesKeyAction::CommitEdit => {
                        self.save_note(cx);
                        return;
                    }
                    NotesKeyAction::CancelEdit => self.notes.cancel_edit(),
                    NotesKeyAction::Backspace => self.notes.backspace(),
                    NotesKeyAction::InsertEdit(text) => self.notes.insert_text(&text),
                    NotesKeyAction::StartEdit => self.notes.start_edit(),
                    NotesKeyAction::NewNote => {
                        self.create_note(cx);
                        return;
                    }
                    NotesKeyAction::ApplyTagFilter => {
                        self.apply_note_tag_filter(cx);
                        return;
                    }
                    NotesKeyAction::CancelTagFilter => self.notes.cancel_tag_filter(),
                    NotesKeyAction::PopTagFilterChar => self.notes.pop_tag_filter_char(),
                    NotesKeyAction::InsertTagFilter(text) => {
                        for character in text.chars() {
                            self.notes.push_tag_filter_char(character);
                        }
                    }
                    NotesKeyAction::BeginQuickSwitch => {
                        self.begin_quick_switch(cx);
                        return;
                    }
                    NotesKeyAction::BeginFullTextSearch => {
                        self.begin_full_text_search(cx);
                        return;
                    }
                    NotesKeyAction::OpenSearchResult => {
                        self.open_note_search_result(cx);
                        return;
                    }
                    NotesKeyAction::CancelSearch => self.notes.cancel_search(),
                    NotesKeyAction::MoveSearchSelection(direction) => {
                        self.notes.move_search_selection(direction)
                    }
                    NotesKeyAction::PopSearchChar => {
                        self.notes.pop_search_char();
                        self.run_note_search(cx);
                        return;
                    }
                    NotesKeyAction::InsertSearchChar(text) => {
                        for character in text.chars() {
                            self.notes.push_search_char(character);
                        }
                        self.run_note_search(cx);
                        return;
                    }
                    NotesKeyAction::MoveCursor(movement, extend) => {
                        self.notes.move_cursor(movement, extend)
                    }
                    NotesKeyAction::SelectAll => self.notes.select_all(),
                    NotesKeyAction::Undo => {
                        self.notes.undo();
                    }
                    NotesKeyAction::Redo => {
                        self.notes.redo();
                    }
                    NotesKeyAction::Paste => {
                        if let Some(item) = cx.read_from_clipboard() {
                            if let Some(text) = item.text() {
                                self.notes.insert_text(&text);
                            }
                        }
                    }
                    NotesKeyAction::MoveNoteSelection(direction) => {
                        self.move_note_selection(direction, cx)
                    }
                    NotesKeyAction::CommitProperty => {
                        self.commit_property(cx);
                        return;
                    }
                    NotesKeyAction::CancelProperty => self.notes.cancel_property_edit(),
                    NotesKeyAction::PopPropertyChar => self.notes.pop_property_char(),
                    NotesKeyAction::InsertPropertyChar(text) => {
                        self.notes.push_property_text(&text)
                    }
                }
            }
            AppView::Tables => {
                let state = self.state();
                let Some(key) = translate_key(blocked, key, key_char) else {
                    return;
                };
                let key_modifiers = KeyModifiers {
                    ctrl: modifiers.control,
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                };
                let Some(command) =
                    self.settings
                        .keybindings
                        .command_for(&state, &key, key_modifiers)
                else {
                    return;
                };
                self.run_command(command, cx);
                return;
            }
        }
        cx.notify();
    }

    /// Run one shared command on the session and repaint when it completes. Commands are spawned
    /// through the entity context so backend work never blocks rendering; the session's epoch
    /// guards make overlapping commands safe.
    ///
    /// CSV import/export prompts and multi-step path answers open the
    /// platform file dialog instead of relying on typed paths (see
    /// `open_path_prompt_dialog` and `open_step_path_dialog`); cancelling
    /// the dialog leaves the typed prompt/step open as the fallback.
    fn run_command(&mut self, command: Command, cx: &mut Context<Self>) {
        // The type dropdown is window chrome, not session state: close it whenever a key begins,
        // commits, or cancels the column editor, and leave it open while its name is typed.
        if closes_column_dropdown(&command, self.state().input_mode()) {
            self.column_dropdown_open = false;
        }
        self.dialog_notice = None;
        let state = self.state();
        let step_before = command_step_signature(&state);
        let prompt_before = state.path_prompt;
        let session = self.session.clone();
        cx.spawn(async move |this, cx| {
            let _ = session.dispatch(command).await;
            this.update(cx, |this, cx| {
                this.sync_notes_workspace(cx);
                this.open_path_prompt_dialog(prompt_before, cx);
                this.open_step_path_dialog(step_before, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// When a dispatch opens a CSV path prompt (toolbar button, `i`/`w` key,
    /// or the palette entries — whose typed prompt appears inside the
    /// session's own dispatch loop, past `run_command`), open the matching
    /// platform dialog and answer the prompt with the pick. The prompt is
    /// already open at that point, so the pick only syncs the draft and
    /// commits; cancelling leaves the typed prompt as the fallback. The
    /// outcome is surfaced beside the status line (`dialog_notice`).
    fn open_path_prompt_dialog(
        &mut self,
        prompt_before: Option<PathPrompt>,
        cx: &mut Context<Self>,
    ) {
        let state = self.state();
        let Some(kind) = state.path_prompt else {
            return;
        };
        if prompt_before == Some(kind) {
            return;
        }
        if self.settings.files.file_picker == FilePickerMode::InApp {
            // The in-app choice: leave the typed prompt as the surface.
            return;
        }
        let session = self.session.clone();
        match kind {
            PathPrompt::ImportCsv => {
                cx.spawn(async move |this, cx| {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title("Import CSV")
                        .pick_file()
                        .await
                        .map(|file| file.path().to_path_buf());
                    let notice = match picked {
                        Some(path) => {
                            session.set_path_draft(path.to_string_lossy().into_owned());
                            match session.dispatch(Command::Commit).await {
                                Ok(_) => Some(format!("Imported {}", path.display())),
                                Err(error) => Some(format!("Import failed: {error}")),
                            }
                        }
                        None => None,
                    };
                    this.update(cx, |this, cx| {
                        this.dialog_notice = notice;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            PathPrompt::ExportCsv => {
                let directory = state
                    .workspace_dir
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("."));
                let suggested = format!("{}.csv", state.active_table_name().replace('/', "-"));
                cx.spawn(async move |this, cx| {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title("Export CSV")
                        .set_directory(&directory)
                        .set_file_name(&suggested)
                        .save_file()
                        .await
                        .map(|file| file.path().to_path_buf());
                    let notice = match picked {
                        Some(path) => {
                            session.set_path_draft(path.to_string_lossy().into_owned());
                            match session.dispatch(Command::Commit).await {
                                Ok(_) => Some(format!("Exported to {}", path.display())),
                                Err(error) => Some(format!("Export failed: {error}")),
                            }
                        }
                        None => None,
                    };
                    this.update(cx, |this, cx| {
                        this.dialog_notice = notice;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// If `command` advanced a multi-step flow into a path step (workspace
    /// directory, import/export path, backend path), open the matching
    /// platform dialog and answer the step with the pick. Typing stays
    /// available when the dialog is cancelled or unavailable. The outcome
    /// is surfaced beside the status line (`dialog_notice`).
    fn open_step_path_dialog(
        &mut self,
        step_before: Option<(String, usize, String)>,
        cx: &mut Context<Self>,
    ) {
        let step = self.state().command_step.clone();
        let Some(step) = step else {
            return;
        };
        if command_step_signature(&self.state()) == step_before || !step.free_text {
            return;
        }
        if self.settings.files.file_picker == FilePickerMode::InApp {
            // The in-app choice: the typed step remains the surface (the
            // desktop shell has no filesystem browser of its own).
            return;
        }
        // (success label, failure label) for the status-line notice.
        let (picked_label, failed_label) = match (step.flow_id, step.answers.len()) {
            ("workspace.switch", 1) => ("Workspace", "Workspace switch failed"),
            ("table.import", 1) => ("Imported", "Import failed"),
            ("table.export", 1) => ("Exported to", "Export failed"),
            ("backend.add", 2) => ("Backend added", "Add backend failed"),
            _ => return,
        };
        let directory = self
            .state()
            .workspace_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));
        let session = self.session.clone();
        match (step.flow_id, step.answers.len()) {
            ("workspace.switch", 1) => {
                cx.spawn(async move |this, cx| {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title("Switch workspace")
                        .pick_folder()
                        .await
                        .map(|file| file.path().to_path_buf());
                    let notice = apply_step_pick(session, picked, picked_label, failed_label).await;
                    this.update(cx, |this, cx| {
                        this.dialog_notice = notice;
                        this.sync_notes_workspace(cx);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            ("table.import", 1) => {
                cx.spawn(async move |this, cx| {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title("Import CSV")
                        .pick_file()
                        .await
                        .map(|file| file.path().to_path_buf());
                    let notice = apply_step_pick(session, picked, picked_label, failed_label).await;
                    this.update(cx, |this, cx| {
                        this.dialog_notice = notice;
                        this.sync_notes_workspace(cx);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            ("table.export", 1) => {
                cx.spawn(async move |this, cx| {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title("Export CSV")
                        .set_directory(&directory)
                        .set_file_name("export.csv")
                        .save_file()
                        .await
                        .map(|file| file.path().to_path_buf());
                    let notice = apply_step_pick(session, picked, picked_label, failed_label).await;
                    this.update(cx, |this, cx| {
                        this.dialog_notice = notice;
                        this.sync_notes_workspace(cx);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            ("backend.add", 2) => {
                let suggested = format!("{}.sqlite", step.answers[1]);
                cx.spawn(async move |this, cx| {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title("Add backend")
                        .set_directory(&directory)
                        .set_file_name(&suggested)
                        .save_file()
                        .await
                        .map(|file| file.path().to_path_buf());
                    let notice = apply_step_pick(session, picked, picked_label, failed_label).await;
                    this.update(cx, |this, cx| {
                        this.dialog_notice = notice;
                        this.sync_notes_workspace(cx);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            _ => {}
        }
    }

    /// When the spreadsheet session switched workspace (palette flow), point
    /// the notes session at the new workspace's vault and record the switch.
    fn sync_notes_workspace(&mut self, cx: &mut Context<Self>) {
        let state = self.session.state();
        if state.workspace_dir == self.workspace_dir {
            return;
        }
        self.workspace_dir = state.workspace_dir.clone();
        if let Some(dir) = &state.workspace_dir {
            let _ = Settings::record_workspace_in_global(dir);
        }
        if let Some(vault) = state.notes_vault_path.clone() {
            self.notes = sheetah_model::frontend::local_notes(vault.clone());
            let notes = self.notes.clone();
            self.spawn_notes_work(cx, async move {
                let _ = notes.open().await;
            });
            self.watch_vault(vault, cx);
        }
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

    fn cancel_column_editor(&mut self, cx: &mut Context<Self>) {
        self.column_dropdown_open = false;
        self.run_command(Command::Cancel, cx);
    }

    fn commit_column_editor(&mut self, cx: &mut Context<Self>) {
        // `run_command` closes the type dropdown for a commit in column-editor mode.
        self.run_command(Command::Commit, cx);
    }

    /// Open the column editor from the screenshot harness; the interactive path dispatches
    /// `Command::BeginColumnEditor` through the shared command layer.
    #[cfg(test)]
    fn begin_column_editor(&mut self, column: u32, cx: &mut Context<Self>) {
        self.column_dropdown_open = false;
        self.session.begin_column_editor(column);
        cx.notify();
    }

    fn add_row(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.run_command(Command::AddRow, cx);
    }

    fn add_column(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.run_command(Command::AddColumn, cx);
    }

    /// Delete the selected row. Rows are not destructive enough to need a confirmation.
    fn delete_row(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::DeleteRow, cx);
    }

    fn insert_row_at(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::InsertRowAt, cx);
    }

    fn insert_column_at(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::InsertColumnAt, cx);
    }

    fn request_delete_column(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::RequestDeleteColumn, cx);
    }

    fn cancel_delete_column(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::Cancel, cx);
    }

    fn confirm_delete_column(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::Commit, cx);
    }

    /// Move the selected column one slot in `delta` direction; a move past the grid edge is
    /// ignored by the shared command handler.
    fn move_column_by(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.run_command(Command::MoveColumn(delta), cx);
    }

    fn save(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.run_command(Command::Save, cx);
    }
}

impl Focusable for SheetahApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SheetahApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let spreadsheet = self.session.state();
        let notes = self.notes.state();
        let theme = cx.theme().clone();

        let backend_name = spreadsheet
            .backends
            .first()
            .map_or("local", |backend| backend.name.as_str())
            .to_string();
        if let Ok(delta) = self.tree.sync_tables(&backend_name, &spreadsheet.tables) {
            self.tree_view.apply(&self.tree, &delta);
        }
        if self.tree_view.selected().is_none() {
            if let Some(id) = spreadsheet.table_id {
                self.tree_view.select(&NodeId::Table(id));
            }
        }

        let mut root = div()
            .id("sheetah")
            .key_context("Sheetah")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key))
            .flex()
            .flex_col()
            .size_full()
            .text_color(theme.foreground);
        if uses_custom_titlebar(window) {
            root = root.child(titlebar(window, cx));
        }
        let sidebar = self.sidebar(&spreadsheet, &notes, &self.tree, &self.tree_view, cx);
        let main = match self.view {
            AppView::Tables => self.tables_main(&spreadsheet, cx),
            AppView::Notes => self.notes_main(&notes, cx),
        };
        root.bg(theme.background)
            .child(div().flex().flex_1().child(sidebar).child(main))
    }
}

impl SheetahApp {
    /// The file tree: the project backend on top, then every table and note as selectable
    /// files, with the selected note's links and backlinks underneath.
    fn sidebar(
        &self,
        state: &SpreadsheetState,
        notes: &NotesState,
        tree: &WorkspaceTree,
        tree_view: &TreeView,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let mut tree = div()
            .id("file-tree")
            .w(px(self.settings.editor.sidebar_width))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(theme.panel_background)
            .child(div().text_sm().child("Project"))
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.background)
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
                    item.bg(theme.surface_hover)
                } else {
                    item.bg(theme.surface)
                };
                item
            }))
            .children(state.workspace_dir.as_ref().map(|dir| {
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .child(format!("Workspace: {}", dir.display()))
            }))
            .child(div().text_sm().child("Files"))
            .child(section_label(&theme, IconName::Table, "Tables"))
            .child(
                div()
                    .id("tag-filter")
                    .flex()
                    .items_center()
                    .gap_1()
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        this.run_command(Command::BeginTagFilter, cx)
                    }))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(if state.tag_filter_editing {
                        theme.surface_hover
                    } else {
                        theme.surface
                    })
                    .child(icon(IconName::Search, theme.muted_foreground, 12.0))
                    .child(if state.tag_filter_draft.is_empty() {
                        "Search table tags...".to_string()
                    } else {
                        state.tag_filter_draft.clone()
                    }),
            )
            .children(tree_view.rows().iter().filter_map(|row| {
                let node = tree.node(&row.id)?;
                let expanded = tree_view.is_expanded(&row.id);
                let selected = tree_view.selected() == Some(&row.id);
                let active = matches!(row.id, NodeId::Table(id) if Some(id) == state.table_id);
                let glyph = match node.kind {
                    NodeKind::Backend => "◈",
                    NodeKind::Vault => "⌂",
                    NodeKind::Directory => {
                        if expanded {
                            "▾"
                        } else {
                            "▸"
                        }
                    }
                    NodeKind::Table => "▦",
                    NodeKind::Note => "▤",
                    NodeKind::File(_) => "▢",
                };
                let node_id = node.id.clone();
                let label = node.name.clone();
                let mut item = div()
                    .id(format!("node-{node_id}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(px(8.0 + row.depth as f32 * 12.0))
                    .pr_2()
                    .py_1()
                    .rounded_md()
                    .on_click(
                        cx.listener(move |this: &mut Self, _, _, cx| match node_id.clone() {
                            NodeId::Table(id) => this.select_table(id, cx),
                            other => {
                                this.tree_view.toggle(&this.tree, other);
                                cx.notify();
                            }
                        }),
                    )
                    .child(glyph)
                    .child(label);
                item = if selected {
                    item.bg(theme.selected)
                } else if active {
                    item.bg(theme.surface_hover)
                } else {
                    item.bg(theme.surface)
                        .hover(|style| style.bg(theme.surface_hover))
                };
                // The active table lists its views beneath it, in the same row style.
                if active {
                    let mut column = div().id("active-table-views").flex().flex_col().child(item);
                    for view in &state.views {
                        let view_id = view.id;
                        let (row_id, label, is_active) = view_row(state, view);
                        let mut row = div()
                            .id(row_id)
                            .pl(px(8.0 + (row.depth + 1) as f32 * 12.0))
                            .pr_2()
                            .py_1()
                            .rounded_md()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_view(view_id, cx);
                            }))
                            .child(label);
                        row = if is_active {
                            row.bg(theme.selected)
                        } else {
                            row.bg(theme.surface)
                                .hover(|style| style.bg(theme.surface_hover))
                        };
                        column = column.child(row);
                    }
                    return Some(column);
                }
                Some(item)
            }))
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
                    .bg(theme.surface)
                    .hover(|style| style.bg(theme.surface_hover))
                    .on_click(
                        cx.listener(move |this: &mut Self, _, _, cx| this.select_table(id, cx)),
                    )
                    .child(format!("# {}", table.name))
            }))
            .child(button(&theme, "New table", cx.listener(Self::create_table)))
            .child(button(&theme, "New view", cx.listener(Self::create_view)));
        if state.table_id.is_some() {
            tree = tree
                .child(button(&theme, "Rename", cx.listener(Self::begin_rename)))
                .child(button(
                    &theme,
                    "Import CSV",
                    cx.listener(Self::begin_import_csv),
                ))
                .child(button(
                    &theme,
                    "Export CSV",
                    cx.listener(Self::begin_export_csv),
                ))
                .child(button(
                    &theme,
                    "Delete",
                    cx.listener(|this: &mut Self, _, _, cx| {
                        this.request_delete(cx);
                    }),
                ))
                .child(button(
                    &theme,
                    "Rename view",
                    cx.listener(Self::begin_view_rename),
                ))
                .child(button(
                    &theme,
                    "Delete view",
                    cx.listener(Self::delete_view),
                ));
        }
        if state.renaming {
            tree = tree.child(
                div()
                    .id("rename-draft")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .child(state.rename_draft.clone()),
            );
        }
        if state.path_prompt.is_some() {
            tree = tree.child(
                div()
                    .id("path-draft")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .child(path_prompt_label(state)),
            );
        }
        if state.renaming_view {
            tree = tree.child(
                div()
                    .id("view-rename-draft")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .child(state.view_rename_draft.clone()),
            );
        }

        tree =
            tree.child(section_label(&theme, IconName::Note, "Notes"))
                .child(
                    div()
                        .id("note-tag-filter")
                        .flex()
                        .items_center()
                        .gap_1()
                        .on_click(cx.listener(move |this: &mut Self, _, _, _cx| {
                            this.notes.begin_tag_filter()
                        }))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(if notes.tag_filter_editing {
                            theme.surface_hover
                        } else {
                            theme.surface
                        })
                        .child(icon(IconName::Search, theme.muted_foreground, 12.0))
                        .child(if notes.tag_filter_draft.is_empty() {
                            "Search note tags...".to_string()
                        } else {
                            notes.tag_filter_draft.clone()
                        }),
                );
        if notes.tag_filter.is_some() {
            tree = tree.child(button(
                &theme,
                "Clear filter",
                cx.listener(|this: &mut Self, _, _, cx| this.clear_note_tag_filter(cx)),
            ));
        }
        for note in notes.visible_notes() {
            let id = note.id.clone();
            let selected = notes.selected.as_ref() == Some(&note.id);
            let mut item = div()
                .id(format!("note-{}", note.id))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                    this.select_note(id.clone(), cx);
                }))
                .child(icon(
                    IconName::Note,
                    if selected {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    },
                    14.0,
                ))
                .child(note.title.clone());
            item = if selected {
                item.bg(theme.selected)
            } else {
                item.bg(theme.surface)
                    .hover(|style| style.bg(theme.surface_hover))
            };
            tree = tree.child(item);
        }
        tree = tree.child(button(
            &theme,
            "New note",
            cx.listener(|this: &mut Self, _, _, cx| this.create_note(cx)),
        ));

        if !notes.links.is_empty() {
            tree = tree.child(div().text_sm().child("Links"));
            for link in &notes.links {
                let mut item = div()
                    .id(format!("note-link-{}", link.target))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .child(icon(IconName::Link, theme.muted_foreground, 12.0))
                    .child(note_link_label(link));
                if link.kind == LinkKind::Note {
                    let target = link.target.clone();
                    item = item
                        .bg(theme.surface)
                        .hover(|style| style.bg(theme.surface_hover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.follow_note_link(target.clone(), cx);
                        }));
                } else {
                    item = item.bg(theme.background);
                }
                tree = tree.child(item);
            }
        }
        if !notes.backlinks.is_empty() {
            tree = tree.child(div().text_sm().child("Backlinks"));
            for backlink in &notes.backlinks {
                let id = backlink.id.clone();
                tree = tree.child(
                    div()
                        .id(format!("note-backlink-{}", backlink.id))
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(theme.surface)
                        .hover(|style| style.bg(theme.surface_hover))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.select_note(id.clone(), cx);
                        }))
                        .child(icon(IconName::Backlink, theme.muted_foreground, 12.0))
                        .child(backlink.title.clone()),
                );
            }
        }
        tree
    }

    fn tables_main(&self, state: &SpreadsheetState, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let column_count = state.cells.first().map_or(0, Vec::len);
        let column_widths = state.desired_column_widths();
        let mut columns: Vec<Stateful<Div>> = Vec::new();
        for column in 0..column_count {
            let column = column as u32;
            let width =
                px(column_widths[column as usize] as f32
                    * self.settings.editor.column_width_per_char);
            // The heading's name cycles the sort; the `⊂` chip beside it opens a filter draft
            // for the column. Sibling targets, so one click cannot trigger both.
            let mut header = div()
                .id(format!("column-{column}"))
                .w(width)
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(theme.surface_hover)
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
                // The edit pencil shows only on the selected column.
                header = header.bg(theme.selected).child(
                    div()
                        .id(format!("column-edit-{column}"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            // Keep the preselect synchronous: dispatching
                            // SelectCell then BeginColumnEditor separately could
                            // let the editor open on the previous column.
                            let row = this.session.state().selected_row();
                            this.session.select_cell(column, row);
                            this.run_command(Command::BeginColumnEditor, cx);
                        }))
                        .child(icon(IconName::Pencil, theme.foreground, 14.0)),
                );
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
                    this.run_command(Command::SelectCell { column, row }, cx);
                });

                let mut cell = div()
                    .id(format!("cell-{column}-{row}"))
                    .on_click(listener)
                    .w(width)
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .child(markdown_cell_text(state, column, text, &theme));
                if selected {
                    cell = cell.bg(theme.selected);
                }
                column_element = column_element.child(cell);
            }
            columns.push(column_element);
        }

        let palette_panel = state
            .command_palette
            .clone()
            .map(|palette| self.command_palette_panel(&palette, &theme, cx));
        let step_panel = state
            .command_step
            .clone()
            .map(|step| self.command_step_panel(&step, &theme, cx));

        let mut main = div()
            .id("tables-main")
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
                    .child(button(&theme, "Add row", cx.listener(Self::add_row)))
                    .child(button(&theme, "Add column", cx.listener(Self::add_column)))
                    .child(button(
                        &theme,
                        "Insert row",
                        cx.listener(|this: &mut Self, _, _, cx| this.insert_row_at(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Insert column",
                        cx.listener(|this: &mut Self, _, _, cx| this.insert_column_at(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Delete row",
                        cx.listener(|this: &mut Self, _, _, cx| this.delete_row(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Delete column",
                        cx.listener(|this: &mut Self, _, _, cx| this.request_delete_column(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Col ◀",
                        cx.listener(|this: &mut Self, _, _, cx| this.move_column_by(-1, cx)),
                    ))
                    .child(button(
                        &theme,
                        "Col ▶",
                        cx.listener(|this: &mut Self, _, _, cx| this.move_column_by(1, cx)),
                    ))
                    .child(button(&theme, "Save", cx.listener(Self::save)))
                    .child(commands_button(
                        &theme,
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(Command::BeginCommandPalette, cx);
                        }),
                    )),
            )
            .child(
                div()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .child(match &self.dialog_notice {
                        Some(notice) => format!("{} — {notice}", status_line(state)),
                        None => status_line(state),
                    }),
            )
            .children(
                filter_draft_line(state).map(|line| div().px_4().py_1().text_sm().child(line)),
            )
            .children(palette_panel)
            .children(step_panel)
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
                .border_color(theme.border)
                .bg(theme.editor_background)
                .child(div().text_sm().child(column_editor_heading(state, &editor)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(field_label(&theme, "Name"))
                        .child(
                            div()
                                .id("column-name-field")
                                .flex_1()
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(theme.surface)
                                .border_1()
                                .border_color(theme.selected)
                                .child(editor.name.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(field_label(&theme, "Type"))
                        .child(
                            div()
                                .id("column-type-dropdown")
                                .flex_1()
                                .px_3()
                                .py_1()
                                .rounded_sm()
                                .bg(theme.surface)
                                .border_1()
                                .border_color(theme.selected)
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
                            &theme,
                            "Save",
                            cx.listener(|this: &mut Self, _, _, cx| this.commit_column_editor(cx)),
                        ))
                        .child(button(
                            &theme,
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
                        .border_color(theme.selected)
                        .bg(theme.surface)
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
                                    option = option.bg(theme.selected);
                                } else {
                                    option = option.hover(|style| style.bg(theme.surface_hover));
                                }
                                option
                            },
                        )),
                );
            }
            main = main.child(panel);
        }
        if state.pending_delete.is_some() {
            let name = pending_delete_name(state);
            main = main.child(
                div()
                    .mx_4()
                    .mb_2()
                    .flex()
                    .gap_2()
                    .items_center()
                    .rounded_md()
                    .bg(theme.danger_background)
                    .p_3()
                    .child(format!("Delete '{name}'?"))
                    .child(button(
                        &theme,
                        "Confirm",
                        cx.listener(|this: &mut Self, _, _, cx| this.confirm_delete(cx)),
                    ))
                    .child(button(&theme, "Cancel", cx.listener(Self::cancel_delete))),
            );
        }
        if state.pending_column_delete.is_some() {
            let name = pending_column_delete_name(state);
            main = main.child(
                div()
                    .mx_4()
                    .mb_2()
                    .flex()
                    .gap_2()
                    .items_center()
                    .rounded_md()
                    .bg(theme.danger_background)
                    .p_3()
                    .child(format!("Delete column '{name}'?"))
                    .child(button(
                        &theme,
                        "Confirm",
                        cx.listener(|this: &mut Self, _, _, cx| this.confirm_delete_column(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Cancel",
                        cx.listener(|this: &mut Self, _, _, cx| this.cancel_delete_column(cx)),
                    )),
            );
        }

        main
    }

    /// The command palette: a query line and the ranked commands, with the highlighted row
    /// runnable by click as well as by Enter.
    fn command_palette_panel(
        &self,
        palette: &CommandPalette,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut panel = div()
            .id("command-palette")
            .mx_4()
            .mb_2()
            .p_3()
            .w(px(420.))
            .flex()
            .flex_col()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(theme.selected)
            .bg(theme.editor_background)
            .child(
                div()
                    .id("command-palette-query")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .child(format!("> {}", palette.query)),
            );
        if palette.entries.is_empty() {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No matching commands"),
            );
        } else {
            for (index, entry) in palette.entries.iter().enumerate() {
                let mut row = div()
                    .id(format!("command-{}", entry.id))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        this.session.select_palette_entry(index);
                        this.run_command(Command::Commit, cx);
                    }))
                    .child(entry.label);
                row = if index == palette.selected {
                    row.bg(theme.selected)
                } else {
                    row.bg(theme.surface)
                        .hover(|style| style.bg(theme.surface_hover))
                };
                panel = panel.child(row);
            }
        }
        panel.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Type to filter · ↑↓ choose · Enter run · Esc close"),
        )
    }

    /// One step of a multi-step command: the prompt, the typed draft (or the
    /// filtered choices, clickable as well as Enter-runnable), and the keys.
    fn command_step_panel(
        &self,
        step: &CommandStep,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut panel = div()
            .id("command-step")
            .mx_4()
            .mb_2()
            .p_3()
            .w(px(420.))
            .flex()
            .flex_col()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(theme.selected)
            .bg(theme.editor_background)
            .child(
                div()
                    .text_sm()
                    .child(format!("{}: {}", step.title, step.prompt)),
            )
            .child(
                div()
                    .id("command-step-draft")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .child(format!("> {}", step.draft)),
            );
        if !step.free_text {
            let options = step.filtered_options();
            if options.is_empty() {
                panel = panel.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("No matching choices"),
                );
            } else {
                for (index, option) in options.iter().enumerate() {
                    let mut row = div()
                        .id(format!("command-step-option-{index}"))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.session.select_command_step_option(index);
                            this.run_command(Command::Commit, cx);
                        }))
                        .child(option.label.clone());
                    row = if index == step.selected {
                        row.bg(theme.selected)
                    } else {
                        row.bg(theme.surface)
                            .hover(|style| style.bg(theme.surface_hover))
                    };
                    panel = panel.child(row);
                }
            }
        }
        panel.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Type to answer/filter · ↑↓ choose · Enter next · Esc cancel"),
        )
    }

    fn notes_main(&self, state: &NotesState, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let mut main = div()
            .id("notes-main")
            .flex_1()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .p_4()
                    .pb_0()
                    .child(button(
                        &theme,
                        "New note",
                        cx.listener(|this: &mut Self, _, _, cx| this.create_note(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Edit",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.notes.start_edit();
                            cx.notify();
                        }),
                    ))
                    .child(button(
                        &theme,
                        "Save",
                        cx.listener(|this: &mut Self, _, _, cx| this.save_note(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Delete",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.notes.request_delete();
                            cx.notify();
                        }),
                    ))
                    .child(button(
                        &theme,
                        "Quick switch",
                        cx.listener(|this: &mut Self, _, _, cx| this.begin_quick_switch(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Find",
                        cx.listener(|this: &mut Self, _, _, cx| this.begin_full_text_search(cx)),
                    )),
            )
            .child(
                div()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .child(notes_status_line(state)),
            )
            .child(if state.search_mode.is_some() {
                self.note_search_panel(state, &theme, cx).into_any_element()
            } else if state.editing {
                self.editor_pane(state, &theme, cx).into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(self.note_properties_panel(state, &theme, cx))
                    .child(self.note_body_element(state, &theme, cx))
                    .into_any_element()
            });
        if state.pending_delete.is_some() {
            main = main.child(
                div()
                    .id("note-delete-confirm")
                    .mx_4()
                    .mb_2()
                    .flex()
                    .gap_2()
                    .items_center()
                    .rounded_md()
                    .bg(theme.danger_background)
                    .p_3()
                    .child(format!("Delete '{}'?", state.title()))
                    .child(button(
                        &theme,
                        "Confirm",
                        cx.listener(|this: &mut Self, _, _, cx| this.confirm_note_delete(cx)),
                    ))
                    .child(button(
                        &theme,
                        "Cancel",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.notes.cancel_delete();
                            cx.notify();
                        }),
                    )),
            );
        }
        main
    }

    /// The quick switcher / full-text find overlay: a query field and ranked results.
    fn note_search_panel(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let placeholder = match state.search_mode {
            Some(NotesSearchMode::QuickSwitch) => "Quick switch to a note…",
            Some(NotesSearchMode::FullText) => "Search note bodies…",
            None => "",
        };
        let mut panel = div()
            .id("note-search")
            .flex_1()
            .mx_4()
            .mb_4()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.panel_background)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("note-search-query")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .child(icon(IconName::Search, theme.muted_foreground, 12.0))
                    .child(if state.search_query.is_empty() {
                        placeholder.to_string()
                    } else {
                        state.search_query.clone()
                    }),
            );
        if state.search_results.is_empty() {
            let message = if state.search_query.trim().is_empty() {
                if state.search_mode == Some(NotesSearchMode::FullText) {
                    "Type to search note bodies"
                } else {
                    "Type to filter notes"
                }
            } else {
                "No matches"
            };
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(message),
            );
        } else {
            for (index, hit) in state.search_results.iter().enumerate() {
                let id = hit.id.clone();
                let selected = index == state.search_selected;
                let detail = if hit.line > 0 {
                    format!("L{} · {}", hit.line, hit.detail)
                } else {
                    hit.detail.clone()
                };
                let mut row = div()
                    .id(format!("note-search-result-{}", hit.id))
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        this.notes.cancel_search();
                        this.select_note(id.clone(), cx);
                    }))
                    .child(div().child(hit.title.clone()));
                if !detail.is_empty() {
                    row = row.child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(detail),
                    );
                }
                row = if selected {
                    row.bg(theme.selected)
                } else {
                    row.bg(theme.surface)
                        .hover(|style| style.bg(theme.surface_hover))
                };
                panel = panel.child(row);
            }
        }
        panel.child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Enter open · ↑↓ move · Esc close"),
        )
    }

    /// The editing pane: one clickable line per draft row, with the selection highlighted and a
    /// block cursor on the character at the cursor. Clicks move the cursor to the clicked line.
    fn editor_pane(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selection = state
            .selection_anchor
            .map(|anchor| selection_range(&state.draft, anchor, state.cursor));
        let cursor = state.cursor;
        let mut char_offset = 0usize;
        let mut lines = Vec::new();
        for (line_index, line) in state.draft.split('\n').enumerate() {
            let line_start = char_offset;
            char_offset += line.chars().count() + 1;
            let index = line_index;
            let cursor_column = (cursor.line == line_index).then_some(cursor.column);
            let mut element = div()
                .id(format!("editor-line-{index}"))
                .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                    this.notes.cursor_to_line(index);
                    cx.notify();
                }))
                .child(
                    StyledText::new(line.to_owned()).with_highlights(editor_line_highlights(
                        line,
                        line_start,
                        selection.clone(),
                        cursor_column,
                        theme,
                    )),
                );
            if line.is_empty() {
                element = element.h(px(22.));
            }
            lines.push(element);
        }
        div()
            .id("note-editor")
            .flex_1()
            .mx_4()
            .mb_4()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.editor_background)
            .flex()
            .flex_col()
            .children(lines)
    }
}

fn status_line(state: &SpreadsheetState) -> String {
    let mut line = format!("{} — {}", state.active_table_name(), state.status);
    if let Some(tag) = &state.tag_filter {
        line.push_str(&format!(" — #{}", tag));
    }
    line
}

fn markdown_cell_text(
    state: &SpreadsheetState,
    column: u32,
    text: &str,
    theme: &Theme,
) -> impl IntoElement {
    let Some(schema) = state.column_schema(column) else {
        return div().child(text.to_string()).into_any_element();
    };
    if schema.kind != ColumnKind::Text || !sheetah_model::frontend::looks_like_markdown(text) {
        return div().child(text.to_string()).into_any_element();
    }
    rendered_markdown(text, theme).into_any_element()
}

/// Render Markdown source as styled lines with the theme's code and link colors. Line kinds map
/// to their visual form: headings scale by level, code blocks and table rows go monospace, and
/// blockquotes get a muted bar.
fn rendered_markdown(text: &str, theme: &Theme) -> Div {
    rendered_markdown_lines(text, theme, None, false)
}

/// What an image embed in Markdown resolves to.
#[derive(Debug)]
enum NoteEmbed<'a> {
    Media(PathBuf),
    Note(&'a NoteTransclusion),
}

/// Resolve an image embed target: an existing media file in the vault wins, then a note
/// transclusion when allowed.
fn note_embed<'a>(state: &'a NotesState, target: &str, transclude: bool) -> Option<NoteEmbed<'a>> {
    if let Some(path) = state.media_path(target).filter(|path| path.is_file()) {
        return Some(NoteEmbed::Media(path));
    }
    if !transclude {
        return None;
    }
    state.transclusion_for_name(target).map(NoteEmbed::Note)
}

/// Render Markdown source as styled lines. Image embeds resolve to a bitmap or, when
/// `transclude` is set, to an inline note body; unresolvable embeds keep their styled alt text.
fn rendered_markdown_lines(
    text: &str,
    theme: &Theme,
    state: Option<&NotesState>,
    transclude: bool,
) -> Div {
    let document = render_markdown_cached(text);
    let lines: Vec<AnyElement> = document
        .lines
        .into_iter()
        .map(|line| note_line_element(line, theme, state, transclude))
        .collect();
    div().flex().flex_col().children(lines)
}

/// One Markdown line with embeds resolved to bitmaps or inline note bodies.
fn note_line_element(
    line: MarkdownLine,
    theme: &Theme,
    state: Option<&NotesState>,
    transclude: bool,
) -> AnyElement {
    let kind = line.kind;
    let mut pending = MarkdownLine {
        kind,
        prefix: line.prefix,
        spans: Vec::new(),
        task: line.task,
        table: line.table,
    };
    let mut segments: Vec<AnyElement> = Vec::new();
    for span in line.spans {
        let embed = span
            .image
            .as_deref()
            .and_then(|target| state.and_then(|state| note_embed(state, target, transclude)));
        match embed {
            Some(NoteEmbed::Media(path)) => {
                flush_pending(&mut pending, &mut segments, theme);
                segments.push(img(path).max_w(px(360.)).max_h(px(240.)).into_any_element());
            }
            Some(NoteEmbed::Note(note)) => {
                flush_pending(&mut pending, &mut segments, theme);
                segments.push(note_transclusion_element(note, theme, state).into_any_element());
            }
            None => pending.spans.push(span),
        }
    }
    if !pending.spans.is_empty() {
        segments.push(line_text_element(pending, theme).into_any_element());
    }
    match segments.len() {
        0 => div().into_any_element(),
        1 => segments.pop().expect("one segment"),
        _ => div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(segments)
            .into_any_element(),
    }
}

/// Emit the text pending before an embed as its own styled element.
fn flush_pending(pending: &mut MarkdownLine, segments: &mut Vec<AnyElement>, theme: &Theme) {
    if pending.spans.is_empty() {
        return;
    }
    let kind = pending.kind;
    let task = pending.task;
    let table = pending.table.take();
    let line = std::mem::replace(
        pending,
        MarkdownLine {
            kind,
            prefix: String::new(),
            spans: Vec::new(),
            task,
            table,
        },
    );
    segments.push(line_text_element(line, theme).into_any_element());
}

/// An embedded note: its title plus its body rendered inline. Nested note embeds are not
/// expanded, so cycles cannot recurse.
fn note_transclusion_element(
    note: &NoteTransclusion,
    theme: &Theme,
    state: Option<&NotesState>,
) -> Div {
    let body = rendered_markdown_lines(&note.body, theme, state, false);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .my_1()
        .px_3()
        .py_2()
        .rounded_md()
        .border_l_2()
        .border_color(theme.link)
        .bg(theme.surface)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.muted_foreground)
                .child(note.title.clone()),
        )
        .child(body)
}

/// One Markdown line as a styled text element: prefix markers highlighted separately, spans
/// styled by their inline style, and line kinds mapped to their visual form.
fn line_text_element(line: MarkdownLine, theme: &Theme) -> Div {
    if let Some(table) = line.table {
        return table_row_element(&table, theme);
    }
    let mut highlights = Vec::new();
    let mut full = String::new();
    if !line.prefix.is_empty() {
        let start = full.len();
        full.push_str(&line.prefix);
        let end = full.len();
        highlights.push((start..end, prefix_style(line.kind, theme)));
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
        if span.style.contains(InlineStyle::STRIKETHROUGH) {
            style.strikethrough = Some(gpui::StrikethroughStyle {
                thickness: px(1.0),
                color: Some(theme.muted_foreground),
            });
        }
        if span.style.contains(InlineStyle::CODE) {
            style.background_color = Some(theme.code_background);
        }
        if span.style.contains(InlineStyle::LINK) {
            style.underline = Some(gpui::UnderlineStyle {
                thickness: px(1.0),
                color: Some(theme.link),
                wavy: false,
            });
        }
        if span.style.contains(InlineStyle::IMAGE) {
            style.color = Some(theme.muted_foreground);
            style.font_style = Some(gpui::FontStyle::Italic);
            style.underline = Some(gpui::UnderlineStyle {
                thickness: px(1.0),
                color: Some(theme.link),
                wavy: false,
            });
        }
        if style != HighlightStyle::default() {
            highlights.push((start..end, style));
        }
    }
    let text_element = div().child(StyledText::new(full).with_highlights(highlights));
    match line.kind {
        MarkdownLineKind::Heading(level) => {
            let heading = text_element.font_weight(FontWeight::BOLD);
            match level {
                1 => heading.text_2xl(),
                2 => heading.text_xl(),
                3 => heading.text_lg(),
                _ => heading.text_base(),
            }
        }
        MarkdownLineKind::CodeBlock => text_element
            .font_family("monospace")
            .px_2()
            .bg(theme.code_background),
        MarkdownLineKind::TableRow => text_element.font_family("monospace"),
        MarkdownLineKind::BlockQuote => text_element
            .border_l_2()
            .border_color(theme.border)
            .pl_2()
            .text_color(theme.muted_foreground),
        _ => text_element,
    }
}

/// One table row laid out as real cells, sized from the model's column widths. The divider row
/// carries no content and is skipped.
fn table_row_element(table: &MarkdownTableRow, theme: &Theme) -> Div {
    if table.divider {
        return div();
    }
    let mut row = div()
        .flex()
        .w_full()
        .border_b_1()
        .border_color(theme.border);
    if table.header {
        row = row.bg(theme.surface).font_weight(FontWeight::BOLD);
    }
    for (column, width) in table.widths.iter().enumerate() {
        let cell_line = MarkdownLine {
            kind: MarkdownLineKind::Paragraph,
            prefix: String::new(),
            spans: table.cells.get(column).cloned().unwrap_or_default(),
            task: None,
            table: None,
        };
        let mut cell = div()
            .w(px((*width).max(1) as f32 * 8.0 + 32.0))
            .px_2()
            .py_1()
            .child(line_text_element(cell_line, theme));
        cell = match table.alignment.get(column).copied().unwrap_or_default() {
            ColumnAlignment::Right => cell.text_right(),
            ColumnAlignment::Center => cell.text_center(),
            ColumnAlignment::Left | ColumnAlignment::None => cell.text_left(),
        };
        row = row.child(cell);
    }
    row
}

/// Prefix markers (`> `) read as chrome, not content: bold for headings, muted for every other
/// marker.
fn prefix_style(kind: MarkdownLineKind, theme: &Theme) -> HighlightStyle {
    match kind {
        MarkdownLineKind::Heading(_) => HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        },
        _ => HighlightStyle {
            color: Some(theme.muted_foreground),
            ..HighlightStyle::default()
        },
    }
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

/// Answer a multi-step path step from a native-dialog pick and report the
/// outcome for the status line. A cancelled dialog (`None`) leaves the
/// typed step open and reports nothing.
async fn apply_step_pick(
    session: SpreadsheetSession,
    picked: Option<PathBuf>,
    picked_label: &str,
    failed_label: &str,
) -> Option<String> {
    let path = picked?;
    session.set_command_step_draft(path.to_string_lossy().into_owned());
    Some(match session.dispatch(Command::Commit).await {
        Ok(_) => format!("{picked_label} {}", path.display()),
        Err(error) => format!("{failed_label}: {error}"),
    })
}

/// Identity of the active command step (flow, answers so far, prompt), used
/// to notice when a dispatch advances a flow into a new step.
fn command_step_signature(state: &SpreadsheetState) -> Option<(String, usize, String)> {
    state.command_step.as_ref().map(|step| {
        (
            step.flow_id.to_string(),
            step.answers.len(),
            step.prompt.clone(),
        )
    })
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
        .map(|column| state.column_name(column as u32).into_owned())
        .unwrap_or_else(|| "this column".to_string())
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenshotState {
    Default,
    Editor,
    Notes,
    NotesEditing,
    NotesQuickSwitch,
    NotesSearch,
    SortAscending,
    SortDescending,
    FilterDraft,
    Formula,
    CsvPathPrompt,
    CommandPalette,
}

#[cfg(test)]
fn screenshot_state(value: &str) -> ScreenshotState {
    match value {
        "editor" => ScreenshotState::Editor,
        "notes" => ScreenshotState::Notes,
        "notes-editing" => ScreenshotState::NotesEditing,
        "notes-quick-switch" => ScreenshotState::NotesQuickSwitch,
        "notes-search" => ScreenshotState::NotesSearch,
        "sort" => ScreenshotState::SortAscending,
        "sort-desc" => ScreenshotState::SortDescending,
        "filter-draft" => ScreenshotState::FilterDraft,
        "formula" => ScreenshotState::Formula,
        "csv-path-prompt" => ScreenshotState::CsvPathPrompt,
        "command-palette" => ScreenshotState::CommandPalette,
        _ => ScreenshotState::Default,
    }
}

/// Seed a throwaway notes directory for the notes screenshot: two tagged notes that link to each
/// other so the sidebar shows the list, links, and backlinks at once.
#[cfg(test)]
fn seed_notes_screenshot_dir() -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("sheetah-notes-screenshot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create notes screenshot directory");
    std::fs::write(
        root.join("spring-trip.md"),
        "---\ntitle: Spring Trip\ntags: [travel, photo]\naliases: [Falls]\n---\n\n# Spring Trip\n\nPacking for the falls. See [[Packing|the full list]]; the ~~old plan~~ is cancelled.\n\n## Checklist\n\n- [ ] Tent and sleeping bag\n- [x] Camera *and* a spare battery\n\n## Gear\n\n| Item | Qty |\n| :--- | --: |\n| Tent | 2 |\n| Stove | 10 |\n\nPacked ![[map.png]] for the trail.\n\n## Embedded\n\n![[Packing]]\n\n```text\nroute: falls -> basecamp\n```\n",
    )
    .expect("seed spring trip note");
    std::fs::write(
        root.join("packing.md"),
        "---\ntitle: Packing\ntags: [travel]\n---\n\nSee [[Spring Trip]] for the itinerary.\n",
    )
    .expect("seed packing note");
    let map = image::RgbImage::from_fn(240, 135, |x, y| {
        image::Rgb([(x / 2) as u8, (y * 3 / 2) as u8, 160])
    });
    map.save(root.join("map.png")).expect("seed map image");
    root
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
    theme: &Theme,
    label: impl Into<String>,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    div()
        .id(label.clone())
        .px_3()
        .py_1()
        .rounded_md()
        .bg(theme.surface)
        .hover(|style| style.bg(theme.surface_hover))
        .cursor_pointer()
        .on_click(listener)
        .child(label)
}

/// The commands launcher: the Sheetah logo (Rising Bars) is the command icon.
fn commands_button(
    theme: &Theme,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id("open-commands")
        .px_3()
        .py_1()
        .rounded_md()
        .bg(theme.surface)
        .hover(|style| style.bg(theme.surface_hover))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_2()
        .on_click(listener)
        .child(app_icon(16.0))
        .child("Commands")
}

fn field_label(theme: &Theme, label: &'static str) -> impl IntoElement {
    div()
        .w(px(48.))
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(label)
}

/// The selected note's document in view mode: the body rendered as Markdown with clickable task
/// checkboxes. Frontmatter stays in the editor buffer and is not part of the rendered page; the
/// editing pane is [`SheetahApp::editor_pane`].
impl SheetahApp {
    /// Frontmatter as editable property rows; clicking a row starts an inline edit.
    fn note_properties_panel(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut panel = div()
            .id("note-properties")
            .mx_4()
            .mb_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap_1();
        for key in FrontmatterKey::ALL {
            let saved = key.display_value(&state.frontmatter);
            let editing = state.property_edit.as_ref().filter(|edit| edit.key == key);
            let (value, muted) = match editing {
                Some(edit) => (format!("{}▏", edit.draft), false),
                None if saved.is_empty() => ("empty".to_owned(), true),
                None => (saved, false),
            };
            panel = panel.child(
                div()
                    .id(format!("note-property-{}", key.label()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_sm()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.surface_hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.begin_property_edit(key, cx)))
                    .child(
                        div()
                            .w(px(56.))
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(key.label()),
                    )
                    .child(
                        div()
                            .text_color(if muted {
                                theme.muted_foreground
                            } else {
                                theme.foreground
                            })
                            .child(value),
                    ),
            );
        }
        panel
    }

    fn begin_property_edit(&mut self, key: FrontmatterKey, cx: &mut Context<Self>) {
        self.notes.begin_property_edit(key);
        cx.notify();
    }

    fn commit_property(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.commit_property_edit().await;
        });
    }

    fn note_body_element(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let body = if state.body.trim().is_empty() {
            div().child("Empty note").into_any_element()
        } else {
            self.note_document(state, theme, cx)
        };
        div()
            .id("note-body")
            .flex_1()
            .mx_4()
            .mb_4()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.editor_background)
            .child(body)
    }

    /// The note body line by line: task lines get a clickable checkbox, everything else goes
    /// through the shared embed renderer.
    fn note_document(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let document = render_markdown_cached(&state.body);
        let mut lines: Vec<AnyElement> = Vec::new();
        for line in document.lines {
            match line.task {
                Some(task) => lines.push(self.task_line_element(line, task, theme, state, cx)),
                None => lines.push(note_line_element(line, theme, Some(state), true)),
            }
        }
        div().flex().flex_col().children(lines).into_any_element()
    }

    /// One task line: a clickable checkbox plus the line text without its `[ ] ` marker or list
    /// bullet.
    fn task_line_element(
        &self,
        mut line: MarkdownLine,
        task: TaskMarker,
        theme: &Theme,
        state: &NotesState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        strip_task_marker(&mut line);
        line.prefix = task_prefix(&line.prefix);
        let checked = task.checked;
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id(format!("note-task-{}", task.index))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(14.))
                    .h(px(14.))
                    .rounded_sm()
                    .border_1()
                    .border_color(if checked { theme.link } else { theme.border })
                    .bg(if checked {
                        theme.link
                    } else {
                        theme.editor_background
                    })
                    .text_color(theme.editor_background)
                    .cursor_pointer()
                    .hover(|style| style.border_color(theme.link))
                    .child(if checked { "✓" } else { "" })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_task(task.index, cx))),
            )
            .child(note_line_element(line, theme, Some(state), true))
            .into_any_element()
    }

    fn toggle_task(&mut self, index: usize, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.toggle_task(index).await;
        });
    }
}

/// Remove the leading `[ ] ` / `[x] ` marker text from a task line.
fn strip_task_marker(line: &mut MarkdownLine) {
    let Some(first) = line.spans.first_mut() else {
        return;
    };
    for marker in ["[ ] ", "[x] ", "[X] "] {
        if let Some(rest) = first.text.strip_prefix(marker) {
            first.text = rest.to_owned();
            return;
        }
    }
    if matches!(first.text.as_str(), "[ ]" | "[x]" | "[X]") {
        first.text.clear();
    }
}

/// Drop a task line's list marker, keeping its indentation so nested tasks stay indented.
fn task_prefix(prefix: &str) -> String {
    " ".repeat(prefix.chars().take_while(|ch| *ch == ' ').count())
}

/// Byte-indexed text highlights for one editor line: a background over the selection's slice of
/// the line, plus an inverted block cursor on the character at the cursor column.
fn editor_line_highlights(
    line: &str,
    line_char_start: usize,
    selection: Option<std::ops::Range<usize>>,
    cursor_column: Option<usize>,
    theme: &Theme,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let mut highlights = Vec::new();
    let line_length = line.chars().count();

    if let Some(range) = selection {
        // Clamp the document-wide range to this line's window before dividing out the line
        // start, so lines entirely before or after the selection stay plain.
        let start = range.start.max(line_char_start);
        let end = range.end.min(line_char_start + line_length);
        if start < end {
            highlights.push((
                byte_offset(line, start - line_char_start)
                    ..byte_offset(line, end - line_char_start),
                HighlightStyle {
                    background_color: Some(theme.selected),
                    ..HighlightStyle::default()
                },
            ));
        }
    }

    if let Some(column) = cursor_column {
        let column = column.min(line_length);
        if column < line_length {
            highlights.push((
                byte_offset(line, column)..byte_offset(line, column + 1),
                HighlightStyle {
                    color: Some(theme.background),
                    background_color: Some(theme.foreground),
                    ..HighlightStyle::default()
                },
            ));
        }
    }

    highlights
}

/// The byte offset of a character index within `text`.
fn byte_offset(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// A muted tree section header with its icon.
fn section_label(theme: &Theme, name: IconName, label: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(icon(name, theme.muted_foreground, 12.0))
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

fn titlebar(window: &mut Window, cx: &mut Context<SheetahApp>) -> impl IntoElement {
    let theme = cx.theme().clone();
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
        .gap_2()
        .child(app_icon(20.0))
        .child("Sheetah");

    if uses_explicit_titlebar_actions() {
        drag_area = drag_area
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this: &mut SheetahApp, _event: &MouseDownEvent, _, _| {
                    this.titlebar_drag_armed = true;
                }),
            )
            .on_mouse_move(cx.listener(
                |this: &mut SheetahApp, _event: &MouseMoveEvent, window: &mut Window, _| {
                    if this.titlebar_drag_armed {
                        this.titlebar_drag_armed = false;
                        window.start_window_move();
                    }
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this: &mut SheetahApp, _event: &MouseUpEvent, _, _| {
                    this.titlebar_drag_armed = false;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this: &mut SheetahApp, _event: &MouseUpEvent, _, _| {
                    this.titlebar_drag_armed = false;
                }),
            )
            .on_click(cx.listener(
                |_: &mut SheetahApp, event: &ClickEvent, window: &mut Window, _| {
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
        .bg(theme.editor_background)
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
    cx: &Context<SheetahApp>,
) -> Vec<Stateful<Div>> {
    let theme = cx.theme().clone();
    buttons
        .iter()
        .flatten()
        .copied()
        .filter(|button| button_supported(*button, controls, resizable, minimizable))
        .map(|button| {
            let hover_color = if button == WindowButton::Close {
                theme.danger
            } else {
                theme.surface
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
    let settings = Settings::load().unwrap_or_else(|error| {
        eprintln!("sheetah: {error}; using default settings");
        Settings::default()
    });
    application().with_assets(Assets).run(move |cx| {
        theme::init(cx, &settings.appearance);
        if !fonts::load_fonts(&*cx) {
            return;
        }

        let bounds = Bounds::centered(None, size(px(720.), px(480.)), cx);
        let window_settings = settings.clone();
        cx.open_window(app_window_options(bounds), move |window, cx| {
            let spreadsheet = cx.new(|cx| SheetahApp::new(window_settings.clone(), cx));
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
    use sheetah_model::frontend::render_markdown;
    use sheetah_model::{
        frontend::ColumnFilterDraft,
        frontend::PropertyEdit,
        frontend::TableSummary,
        frontend::ViewSpec,
        frontend::{ColumnKind, ColumnSchema},
        frontend::{Index, Pos},
    };

    /// The keymap tests below exercise the default bindings; keybinding-specific behavior is
    /// covered in `sheetah-model`'s settings tests.
    fn notes_key_action(
        state: &NotesState,
        blocked: bool,
        ctrl: bool,
        shift: bool,
        key: &str,
        key_char: Option<&str>,
    ) -> NotesKeyAction {
        super::notes_key_action(
            state,
            blocked,
            ctrl,
            shift,
            key,
            key_char,
            &Keybindings::default(),
        )
    }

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

        let widths = state.desired_column_widths();
        assert_eq!(widths[0] * 8, 120);
        assert_eq!(widths[1] * 8, 176);

        state.cells[0][1] = "x".repeat(64);
        let widths = state.desired_column_widths();
        assert_eq!(widths[1] * 8, 256);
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
    fn translate_key_maps_gpui_keystrokes_to_platform_neutral_keys() {
        assert_eq!(translate_key(false, "enter", None), Some(Key::Enter));
        assert_eq!(translate_key(false, "escape", None), Some(Key::Escape));
        assert_eq!(
            translate_key(false, "backspace", None),
            Some(Key::Backspace)
        );
        for (name, key) in [
            ("up", Key::Up),
            ("down", Key::Down),
            ("left", Key::Left),
            ("right", Key::Right),
            ("home", Key::Home),
            ("end", Key::End),
            ("tab", Key::Tab),
        ] {
            assert_eq!(translate_key(false, name, None), Some(key));
        }
        assert_eq!(translate_key(false, "a", None), Some(Key::text("a")));
        // The platform's key char wins: Shift+; arrives as key ";" and char ":".
        assert_eq!(translate_key(false, ";", Some(":")), Some(Key::text(":")));
        assert_eq!(
            translate_key(false, "space", Some(" ")),
            Some(Key::text(" "))
        );
        // Blocked modifiers and keys that type nothing never reach the keymap.
        assert_eq!(translate_key(true, "a", None), None);
        assert_eq!(translate_key(false, "f1", None), None);
    }

    #[test]
    fn column_dropdown_closes_only_when_the_editor_opens_commits_or_cancels() {
        assert!(closes_column_dropdown(
            &Command::BeginColumnEditor,
            InputMode::Grid
        ));
        assert!(closes_column_dropdown(
            &Command::Commit,
            InputMode::ColumnEditor
        ));
        assert!(closes_column_dropdown(
            &Command::Cancel,
            InputMode::ColumnEditor
        ));
        assert!(!closes_column_dropdown(
            &Command::Commit,
            InputMode::Editing
        ));
        assert!(!closes_column_dropdown(
            &Command::InsertText("a".to_string()),
            InputMode::ColumnEditor
        ));
        assert!(!closes_column_dropdown(
            &Command::MoveSelection {
                columns: 0,
                rows: 1
            },
            InputMode::Grid
        ));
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
    fn screenshot_state_selects_each_prepared_view() {
        assert_eq!(screenshot_state("editor"), ScreenshotState::Editor);
        assert_eq!(screenshot_state("notes"), ScreenshotState::Notes);
        assert_eq!(
            screenshot_state("notes-editing"),
            ScreenshotState::NotesEditing
        );
        assert_eq!(
            screenshot_state("notes-quick-switch"),
            ScreenshotState::NotesQuickSwitch
        );
        assert_eq!(
            screenshot_state("notes-search"),
            ScreenshotState::NotesSearch
        );
        assert_eq!(screenshot_state("sort"), ScreenshotState::SortAscending);
        assert_eq!(
            screenshot_state("sort-desc"),
            ScreenshotState::SortDescending
        );
        assert_eq!(
            screenshot_state("filter-draft"),
            ScreenshotState::FilterDraft
        );
        assert_eq!(
            screenshot_state("csv-path-prompt"),
            ScreenshotState::CsvPathPrompt
        );
        assert_eq!(screenshot_state("formula"), ScreenshotState::Formula);
        assert_eq!(
            screenshot_state("command-palette"),
            ScreenshotState::CommandPalette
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
        let theme = Theme::default_theme();
        let _ = button(&theme, "Save", |_, _, _| {}).into_element();
        let _ = field_label(&theme, "Name").into_element();
        let _ = section_label(&theme, IconName::Table, "Tables");
        let _ = rendered_markdown("# Heading\n\n**bold** and `code`", &theme);
        let _ = rendered_markdown(
            "## Scaled heading\n\n~~struck~~\n\n> quoted\n\n```text\nplain code\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |",
            &theme,
        );
        let notes = notes_state();
        let _ = rendered_markdown_lines(&notes.body, &theme, Some(&notes), true);
        for line in render_markdown("| Name | Qty |\n| --- | --: |\n| Tent | 2 |\n").lines {
            let _ = line_text_element(line, &theme);
        }
        let _ = icon(IconName::Note, theme.foreground, 16.0);
    }

    #[test]
    fn task_marker_is_stripped_from_rendered_task_lines() {
        let mut line = render_markdown_cached("- [x] done\n").lines.remove(0);
        assert_eq!(
            line.task,
            Some(TaskMarker {
                index: 0,
                checked: true,
            })
        );
        strip_task_marker(&mut line);
        assert_eq!(line.plain_text(), "done");
    }

    #[test]
    fn task_prefix_drops_the_list_marker_but_keeps_indentation() {
        assert_eq!(task_prefix("- "), "");
        assert_eq!(task_prefix("  - "), "  ");
        assert_eq!(task_prefix("    * "), "    ");
        assert_eq!(task_prefix("1. "), "");
    }

    #[test]
    fn note_media_embeds_render_as_images_when_the_target_exists() {
        let theme = Theme::default_theme();
        let root = std::env::temp_dir().join(format!("sheetah-note-media-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("create media directory");
        std::fs::write(root.join("map.png"), b"placeholder").expect("write media file");
        let state = NotesState {
            body: "Packed ![[map.png]] for the trail.".to_string(),
            media_root: Some(root.clone()),
            ..notes_state()
        };

        let _ = rendered_markdown_lines(&state.body, &theme, Some(&state), true);

        std::fs::remove_dir_all(root).expect("remove media directory");
    }

    #[test]
    fn note_embeds_prefer_media_files_and_skip_nested_transclusions() {
        let root = std::env::temp_dir().join(format!("sheetah-note-embed-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("create media directory");
        std::fs::write(root.join("map.png"), b"placeholder").expect("write media file");
        let mut transclusions = std::collections::BTreeMap::new();
        transclusions.insert(
            note_id("Packing").uid,
            NoteTransclusion {
                id: note_id("Packing"),
                title: "Packing".to_string(),
                body: "Socks.\n".to_string(),
            },
        );
        let state = NotesState {
            media_root: Some(root.clone()),
            transclusions,
            ..notes_state()
        };

        assert!(matches!(
            note_embed(&state, "map.png", true),
            Some(NoteEmbed::Media(path)) if path == root.join("map.png")
        ));
        assert!(matches!(
            note_embed(&state, "Packing", true),
            Some(NoteEmbed::Note(note)) if note.title == "Packing"
        ));
        assert!(note_embed(&state, "Packing", false).is_none());
        assert!(note_embed(&state, "Missing", true).is_none());

        let body = NotesState {
            body: "![[Packing]]".to_string(),
            ..state
        };
        let theme = Theme::default_theme();
        let _ = rendered_markdown_lines(&body.body, &theme, Some(&body), true);

        std::fs::remove_dir_all(root).expect("remove media directory");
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
        let prepared = screenshot_state(&state);
        let notes_root = matches!(
            prepared,
            ScreenshotState::Notes
                | ScreenshotState::NotesEditing
                | ScreenshotState::NotesQuickSwitch
                | ScreenshotState::NotesSearch
        )
        .then(seed_notes_screenshot_dir);

        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(Assets),
            gpui_platform::current_headless_renderer,
        );
        assert!(cx.update(|app| {
            theme::init(app, &sheetah_model::frontend::AppearanceSettings::default());
            fonts::load_fonts(app)
        }));

        let bounds = Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: size(px(900.), px(560.)),
        };
        let window = cx
            .update(|app| {
                app.open_window(app_window_options(bounds), |_, cx| {
                    cx.new(|cx| match &notes_root {
                        Some(root) => {
                            SheetahApp::with_notes_root(Settings::default(), root.clone(), cx)
                        }
                        None => SheetahApp::new(Settings::default(), cx),
                    })
                })
            })
            .expect("open screenshot window");

        cx.run_until_parked();
        match prepared {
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
            ScreenshotState::Notes => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.view = AppView::Notes;
                    let notes = this.notes.clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.select_note(note_id("Spring Trip")).await;
                    });
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::NotesEditing => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.view = AppView::Notes;
                    let notes = this.notes.clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.select_note(note_id("Spring Trip")).await;
                    });
                    cx.notify();
                });
                cx.run_until_parked();
                // Open the editor, type a sentence, and select its last word so the capture
                // shows the block cursor, the selection background, and the "edited" status.
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.notes.start_edit();
                    this.notes.cursor_to_line(6); // the blank line under the heading
                    this.notes.insert_text("double-check the tent seams ");
                    for _ in 0..5 {
                        this.notes.move_cursor(CursorMovement::Left, true);
                    }
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::NotesQuickSwitch => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.view = AppView::Notes;
                    let notes = this.notes.clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.select_note(note_id("Spring Trip")).await;
                    });
                    cx.notify();
                });
                cx.run_until_parked();
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.notes.begin_quick_switch();
                    this.notes.set_search_query("falls");
                    let notes = this.notes.clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.run_search().await;
                    });
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::NotesSearch => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.view = AppView::Notes;
                    let notes = this.notes.clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.select_note(note_id("Spring Trip")).await;
                    });
                    cx.notify();
                });
                cx.run_until_parked();
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.notes.begin_full_text_search();
                    this.notes.set_search_query("tent");
                    let notes = this.notes.clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.run_search().await;
                    });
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
                        session.begin_column_editor(0);
                        session.set_column_editor_name("Item");
                        session.select_column_editor_kind(0);
                        session
                            .commit_column_editor()
                            .await
                            .expect("set demo column schema");
                        for (row, text) in ["item10", "item2", "10", "2"].into_iter().enumerate() {
                            session.select_cell(0, row as u32);
                            session.start_edit();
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
                        weak.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .detach();
                });
                cx.run_until_parked();
            }
            ScreenshotState::FilterDraft => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.session.begin_filter(0);
                    for character in "=0".chars() {
                        this.session.push_filter_char(character);
                    }
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::Formula => {
                let spreadsheet = window.entity(&cx).expect("screenshot entity");
                let session = spreadsheet.update(&mut cx, |this, _| this.session.clone());
                let weak = spreadsheet.downgrade();
                cx.update(|app| {
                    app.spawn(async move |cx| {
                        for (row, text) in ["10", "20", "30", "40"].into_iter().enumerate() {
                            session.select_cell(0, row as u32);
                            session.start_edit();
                            session.pop_edit_char();
                            for character in text.chars() {
                                session.push_edit_char(character);
                            }
                            session
                                .commit_edit()
                                .await
                                .expect("commit demo input for screenshot");
                        }
                        for (column, row, text) in [(1, 0, "=SUM(A1:A4)"), (1, 1, "=A1*2+5")] {
                            session.select_cell(column, row);
                            session.start_edit();
                            session.pop_edit_char();
                            for character in text.chars() {
                                session.push_edit_char(character);
                            }
                            session
                                .commit_edit()
                                .await
                                .expect("commit demo formula for screenshot");
                        }
                        session.select_cell(1, 0);
                        weak.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .detach();
                });
                cx.run_until_parked();
            }
            ScreenshotState::CsvPathPrompt => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.session.begin_import_csv();
                    for character in "leads.csv".chars() {
                        this.session.push_path_char(character);
                    }
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::CommandPalette => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.session.begin_command_palette();
                    for character in "csv".chars() {
                        this.session.push_palette_char(character);
                    }
                    cx.notify();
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

        if let Some(root) = notes_root {
            let _ = std::fs::remove_dir_all(root);
        }
    }
    fn notes_state() -> NotesState {
        NotesState {
            notes: vec![NoteSummary {
                id: note_id("Trip"),
                title: "Trip".to_string(),
                tags: vec!["travel".to_string()],
                aliases: Vec::new(),
            }],
            selected: Some(note_id("Trip")),
            source: "---\ntitle: Trip\n---\n\nBody.\n".to_string(),
            status: "ready".to_string(),
            ..NotesState::default()
        }
    }

    #[test]
    fn notes_key_action_maps_list_editing_and_confirmation_keys() {
        let state = notes_state();
        assert_eq!(
            notes_key_action(&state, true, false, false, "y", None),
            NotesKeyAction::Ignore
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None),
            NotesKeyAction::StartEdit
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "n", None),
            NotesKeyAction::NewNote
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "up", None),
            NotesKeyAction::MoveNoteSelection(-1)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "down", None),
            NotesKeyAction::MoveNoteSelection(1)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "x", None),
            NotesKeyAction::Notify
        );

        let mut state = notes_state();
        state.editing = true;
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None),
            NotesKeyAction::InsertEdit("\n".to_string())
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "escape", None),
            NotesKeyAction::CancelEdit
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "backspace", None),
            NotesKeyAction::Backspace
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "left", None),
            NotesKeyAction::MoveCursor(CursorMovement::Left, false)
        );
        assert_eq!(
            notes_key_action(&state, false, false, true, "right", None),
            NotesKeyAction::MoveCursor(CursorMovement::Right, true)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "home", None),
            NotesKeyAction::MoveCursor(CursorMovement::LineStart, false)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "end", None),
            NotesKeyAction::MoveCursor(CursorMovement::LineEnd, false)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "7", None),
            NotesKeyAction::InsertEdit("7".to_string())
        );

        let mut state = notes_state();
        state.tag_filter_editing = true;
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None),
            NotesKeyAction::ApplyTagFilter
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "escape", None),
            NotesKeyAction::CancelTagFilter
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "backspace", None),
            NotesKeyAction::PopTagFilterChar
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "t", Some("t")),
            NotesKeyAction::InsertTagFilter("t".to_string())
        );

        let mut state = notes_state();
        state.pending_delete = state.selected.clone();
        assert_eq!(
            notes_key_action(&state, false, false, false, "y", None),
            NotesKeyAction::ConfirmDelete
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None),
            NotesKeyAction::ConfirmDelete
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "n", None),
            NotesKeyAction::CancelDelete
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "x", None),
            NotesKeyAction::Ignore
        );
    }

    #[test]
    fn notes_key_action_maps_property_editing() {
        let mut state = notes_state();
        state.property_edit = Some(PropertyEdit {
            key: FrontmatterKey::Title,
            draft: "Trip".to_string(),
        });
        let action = |key: &str, key_char: Option<&str>| {
            notes_key_action(&state, false, false, false, key, key_char)
        };

        assert_eq!(action("enter", None), NotesKeyAction::CommitProperty);
        assert_eq!(action("escape", None), NotesKeyAction::CancelProperty);
        assert_eq!(action("backspace", None), NotesKeyAction::PopPropertyChar);
        assert_eq!(
            action("a", Some("a")),
            NotesKeyAction::InsertPropertyChar("a".to_string())
        );
        assert_eq!(
            notes_key_action(&state, false, true, false, "s", None),
            NotesKeyAction::CommitProperty
        );
    }

    #[test]
    fn notes_key_action_opens_search_and_maps_search_keys() {
        let state = notes_state();
        assert_eq!(
            notes_key_action(&state, false, true, false, "p", None),
            NotesKeyAction::BeginQuickSwitch
        );
        assert_eq!(
            notes_key_action(&state, false, true, false, "f", None),
            NotesKeyAction::BeginFullTextSearch
        );

        let mut state = notes_state();
        state.search_mode = Some(NotesSearchMode::QuickSwitch);
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None),
            NotesKeyAction::OpenSearchResult
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "escape", None),
            NotesKeyAction::CancelSearch
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "up", None),
            NotesKeyAction::MoveSearchSelection(-1)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "down", None),
            NotesKeyAction::MoveSearchSelection(1)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "backspace", None),
            NotesKeyAction::PopSearchChar
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "a", Some("a")),
            NotesKeyAction::InsertSearchChar("a".to_string())
        );
        // Navigation keys have no character, so they must not be typed into the query.
        assert_eq!(
            notes_key_action(&state, false, false, false, "left", None),
            NotesKeyAction::Ignore
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "tab", None),
            NotesKeyAction::Ignore
        );
    }

    #[test]
    fn notes_key_action_maps_editor_shortcuts() {
        // Ctrl+S saves from wherever you are in the notes view.
        let list = notes_state();
        assert_eq!(
            notes_key_action(&list, false, true, false, "s", None),
            NotesKeyAction::CommitEdit
        );

        let mut editing = notes_state();
        editing.editing = true;
        assert_eq!(
            notes_key_action(&editing, false, true, false, "s", None),
            NotesKeyAction::CommitEdit
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "v", None),
            NotesKeyAction::Paste
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "a", None),
            NotesKeyAction::SelectAll
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "z", None),
            NotesKeyAction::Undo
        );
        assert_eq!(
            notes_key_action(&editing, false, true, true, "z", None),
            NotesKeyAction::Redo
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "y", None),
            NotesKeyAction::Redo
        );
        // Shortcuts outside the editor are ignored, and unknown combos never type.
        assert_eq!(
            notes_key_action(&list, false, true, false, "v", None),
            NotesKeyAction::Ignore
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "q", None),
            NotesKeyAction::Ignore
        );
    }

    #[test]
    fn editor_line_highlights_mark_selection_and_block_cursor() {
        let theme = Theme::default_theme();
        // Selection 1..4 over "héllo", cursor on the first character.
        let highlights = editor_line_highlights("héllo", 10, Some(11..14), Some(0), &theme);
        // Selection over characters 1..4 → bytes 1..5 (the two-byte é sits inside).
        assert_eq!(highlights[0].0, 1..5);
        assert_eq!(highlights[0].1.background_color, Some(theme.selected));
        // Block cursor over character 0 → byte 0..1.
        assert_eq!(highlights[1].0, 0..1);
        assert_eq!(highlights[1].1.color, Some(theme.background));

        // The cursor past the line end disappears; other lines have no highlights.
        assert!(editor_line_highlights("hi", 0, None, Some(9), &theme).is_empty());
        assert!(editor_line_highlights("hi", 0, None, None, &theme).is_empty());
        // Lines entirely before a later selection stay plain (document offsets 20..23).
        assert!(editor_line_highlights("hi", 0, Some(20..23), Some(1), &theme).len() == 1);
        assert!(editor_line_highlights("hi", 0, Some(20..23), None, &theme).is_empty());
    }

    #[test]
    fn next_note_name_avoids_existing_ids() {
        assert_eq!(next_note_name(&[]), "Note");
        let first = NoteSummary {
            id: note_id("Note"),
            title: "Note".to_string(),
            tags: Vec::new(),
            aliases: Vec::new(),
        };
        assert_eq!(next_note_name(std::slice::from_ref(&first)), "Note 2");
        let second = NoteSummary {
            id: note_id("Note 2"),
            title: "Note 2".to_string(),
            tags: Vec::new(),
            aliases: Vec::new(),
        };
        assert_eq!(next_note_name(&[first, second]), "Note 3");
    }

    #[test]
    fn notes_presentation_helpers_render_the_shared_state() {
        let state = notes_state();
        assert_eq!(notes_status_line(&state), "Trip — ready");

        let mut dirty = notes_state();
        dirty.editing = true;
        dirty.draft = "changed".to_string();
        assert!(dirty.is_dirty());
        assert_eq!(notes_status_line(&dirty), "Trip — ready — edited");

        let mut filtered = notes_state();
        filtered.tag_filter = Some("travel".to_string());
        filtered.status = "saved".to_string();
        assert_eq!(notes_status_line(&filtered), "Trip — saved — #travel");

        let link = NoteLink {
            kind: LinkKind::Note,
            target: "trip".to_string(),
            label: Some("the trip".to_string()),
            embed: false,
            raw: "[[Trip|the trip]]".to_string(),
        };
        assert_eq!(note_link_label(&link), "the trip");

        let embed = NoteLink {
            kind: LinkKind::Media,
            target: "map.png".to_string(),
            label: None,
            embed: true,
            raw: "![[map.png]]".to_string(),
        };
        assert_eq!(note_link_label(&embed), "! map.png");
    }
}
