mod app;
mod fonts;
mod frontend;
mod icons;
mod theme;

use crate::icons::{app_icon, icon, Assets, IconName};
use crate::theme::{ActiveTheme, Theme};
use gpui::{
    div, img, prelude::*, px, size, uniform_list, AnyElement, App, Bounds, ClickEvent, Context,
    Decorations, Div, FocusHandle, Focusable, FontWeight, HighlightStyle, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, ScrollStrategy, Stateful,
    StyledText, TitlebarOptions, UniformListScrollHandle, Window, WindowBounds, WindowButton,
    WindowButtonLayout, WindowControlArea, WindowControls, WindowDecorations, WindowOptions,
    MAX_BUTTONS_PER_SIDE,
};
use gpui_platform::application;
use notify::Watcher as _;
use sheetah_model::frontend::{
    byte_offset, close_tab, column_editor_heading, column_type_dropdown_label,
    command_step_signature, csv_file_name_for_table, filter_draft_line, frontmatter_panel_value,
    is_markdown_path, note_link_label, notes_status_line, open_or_activate_tab,
    ordered_entry_indexes, record_recent, render_markdown_cached, search_empty_message,
    search_hit_detail, search_placeholder, selected_cell_address, selection_range,
    spreadsheet_status_line, strip_task_marker, task_indent, toggle_pin, ColorMode,
    ColumnAlignment, ColumnKind, Command, CommandPalette, CommandStep, FilePickerMode,
    FrontmatterKey, InlineStyle, InputMode, Key, KeyModifiers, LinkKind, MarkdownLine,
    MarkdownLineKind, MarkdownSpan, MarkdownTableRow, NodeId, NodeKind, NoteId, NoteTransclusion,
    NotesState, PathPrompt, ReplaceMode, ReplaceScope, Settings, SpreadsheetSession,
    SpreadsheetState, TableId, TaskMarker, TreeView, ViewDefinition, ViewId, WorkspaceTree,
};
#[cfg(test)]
use sheetah_model::frontend::{ColumnEditor, NoteLink, NoteSummary, NotesSearchMode};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use crate::app::{tab_title, AppView, OpenTab};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReplaceField {
    Query,
    Replacement,
}

struct SheetahApp {
    workspace: sheetah_model::frontend::WorkspaceSession<sheetah_model::frontend::AnyNoteStore>,
    /// Flattened visible rows and expansion state for the sidebar.
    tree_view: TreeView,
    settings: Settings,
    view: AppView,
    /// Open document tabs (tables, notes, Settings) and the active index, mirroring the
    /// Parallax shell. Seeded and pruned against the sessions in `sync_tabs`.
    tabs: Vec<OpenTab>,
    active_tab: usize,
    /// Whether the Files drawer is shown beside the content (the bottom-bar ☰ toggles it,
    /// as on Parallax).
    show_files: bool,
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
    /// Which field of the replace bar has focus when it is open.
    replace_focus: ReplaceField,
    /// Palette pin/recent ordering state, shared semantics with Parallax via the
    /// model presentation helpers (pinned first, then MRU, for an empty query).
    pinned_commands: Vec<&'static str>,
    recent_commands: Vec<&'static str>,
    table_trash: Vec<sheetah_model::frontend::TrashedTable>,
    table_trash_selected: usize,
    /// Uid of the selected note as last recorded in the global settings
    /// (`notes.last_opened`); render-time diffs record changes when they differ.
    last_recorded_note: Option<String>,
    /// Scroll handle for the virtualized grid rows.
    grid_scroll_handle: UniformListScrollHandle,
    keybinding_search: String,
    keybinding_scope: sheetah_model::settings::SettingsScope,
    keybinding_capture: Option<sheetah_model::settings::BindingId>,
    global_settings_history: sheetah_model::SettingsUndoHistory,
    focus_handle: FocusHandle,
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
        "delete" => Some(Key::Delete),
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

/// Notes key mapping lives in the model (`sheetah_model::notes_command::notes_key_action`).
/// This shell only interprets the resulting model action (dispatch vs. frontend-owned effects).
use sheetah_model::notes_command::{notes_key_action, NotesCommand, NotesKeyAction};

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
        let last_recorded_note = settings.notes.last_opened.clone();
        let note_store_kind = settings.notes.store;
        let spreadsheet = sheetah_model::frontend::local_at(database_path.clone());
        let notes = sheetah_model::frontend::notes_for(
            note_store_kind,
            notes_root,
            spreadsheet.active_backend_sync(),
        );
        let session = spreadsheet.clone();
        let notes_handle = notes.clone();
        let mut this = Self {
            workspace: sheetah_model::frontend::WorkspaceSession::new(spreadsheet, notes),
            tree_view: TreeView::new(&WorkspaceTree::new()),
            settings,
            view: AppView::Tables,
            tabs: Vec::new(),
            active_tab: 0,
            show_files: true,
            workspace_dir: None,
            vault_watcher: None,
            tokio: Arc::new(tokio::runtime::Runtime::new().expect("start tokio runtime")),
            titlebar_drag_armed: false,
            column_dropdown_open: false,
            dialog_notice: None,
            replace_focus: ReplaceField::Query,
            pinned_commands: Vec::new(),
            recent_commands: Vec::new(),
            table_trash: Vec::new(),
            table_trash_selected: 0,
            last_recorded_note,
            grid_scroll_handle: UniformListScrollHandle::default(),
            keybinding_search: String::new(),
            keybinding_scope: sheetah_model::settings::SettingsScope::Global,
            keybinding_capture: None,
            global_settings_history: sheetah_model::SettingsUndoHistory::default(),
            focus_handle: cx.focus_handle(),
        };
        this.workspace
            .notes()
            .load_preferences_from_settings(&this.settings.notes);
        let first_backend = sheetah_model::frontend::BackendConfig {
            name: "local".to_string(),
            kind: "sqlite".to_string(),
            version: "0".to_string(),
            relative_path: database_path,
            connection: None,
            sync: None,
            cache: None,
        };
        cx.spawn(async move |this, cx| {
            // Attach the workspace (backend manager) when one is configured;
            // the session still opens on the settings backend either way.
            let dir = workspace_dir;
            let _ = sheetah_model::frontend::attach_local_workspace(&session, &dir, first_backend)
                .await;
            let _ = Settings::record_workspace_in_global(&dir);
            let _ = session.open().await;
            let backend = session.backend_handle().await;
            let mut loaded = sheetah_model::frontend::WorkspaceTree::new();
            let store = sheetah_model::frontend::TreePersistence::new(backend.clone());
            let _ = store.load(&mut loaded).await;
            this.update(cx, |this, cx| {
                this.workspace.set_persistence(backend);
                *this.workspace.tree_mut() = loaded;
                let spreadsheet = this.workspace.spreadsheet().state();
                let backend_name = spreadsheet
                    .backends
                    .first()
                    .map_or("local", |b| b.name.as_str())
                    .to_string();
                let _ = this
                    .workspace
                    .sync_tables(&backend_name, &spreadsheet.tables);
                this.tree_view = TreeView::new(this.workspace.tree());
                if let Some(id) = spreadsheet.table_id {
                    this.tree_view
                        .select(&sheetah_model::frontend::NodeId::Table(id));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        let last_opened = this.settings.notes.last_opened.clone();
        this.spawn_notes_work(cx, async move {
            let _ = notes_handle.open().await;
            if let Some(uid) = last_opened {
                let _ = notes_handle.restore_by_uid(&uid).await;
            }
        });
        this.watch_vault(vault_root, cx);
        this
    }

    /// Activate the tab at `ix`, selecting its document in the matching session.
    fn activate_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix).cloned() else {
            return;
        };
        self.active_tab = ix;
        match tab {
            OpenTab::Table(id) => self.select_table(id, cx),
            OpenTab::Note(id) => self.select_note(id, cx),
            OpenTab::Settings => {
                self.view = AppView::Settings;
                cx.notify();
            }
        }
    }

    /// Close the tab at `ix`; closing the active tab activates its neighbour (selecting that
    /// document), as on Parallax.
    fn close_tab_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let was_active = ix == self.active_tab;
        close_tab(&mut self.tabs, &mut self.active_tab, ix);
        if self.tabs.is_empty() {
            // `sync_tabs` seeds a table tab again on the next render when one exists.
            self.view = AppView::Tables;
            cx.notify();
        } else if was_active {
            self.activate_tab(self.active_tab, cx);
        } else {
            cx.notify();
        }
    }

    /// Close the tab for `tab` if it is open (used when its document is deleted).
    fn close_tab_for(&mut self, tab: &OpenTab, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| t == tab) {
            self.close_tab_at(ix, cx);
        }
    }

    /// Open the Settings page as a tab.
    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.view = AppView::Settings;
        open_or_activate_tab(&mut self.tabs, &mut self.active_tab, OpenTab::Settings);
        cx.notify();
    }

    /// Open the frontend-owned keybindings panel.
    fn open_keybindings_panel(&mut self, cx: &mut Context<Self>) {
        self.view = AppView::Keybindings;
        cx.notify();
    }

    fn toggle_keybinding_scope(&mut self, cx: &mut Context<Self>) {
        self.keybinding_scope = match self.keybinding_scope {
            sheetah_model::settings::SettingsScope::Global => {
                sheetah_model::settings::SettingsScope::Workspace
            }
            sheetah_model::settings::SettingsScope::Workspace => {
                sheetah_model::settings::SettingsScope::Global
            }
        };
        cx.notify();
    }

    fn toggle_keybinding_capture(
        &mut self,
        id: sheetah_model::settings::BindingId,
        cx: &mut Context<Self>,
    ) {
        self.keybinding_capture = if self.keybinding_capture == Some(id) {
            None
        } else {
            Some(id)
        };
        cx.notify();
    }

    fn reset_keybinding(&mut self, id: sheetah_model::settings::BindingId, cx: &mut Context<Self>) {
        let command = sheetah_model::settings::SettingsCommand {
            scope: self.keybinding_scope,
            action: sheetah_model::settings::SettingsAction::ResetBinding { id },
        };
        self.dispatch_settings_command(command, cx);
    }

    fn set_keybinding(
        &mut self,
        id: sheetah_model::settings::BindingId,
        chord: sheetah_model::settings::KeyChord,
        cx: &mut Context<Self>,
    ) {
        let command = sheetah_model::settings::SettingsCommand {
            scope: self.keybinding_scope,
            action: sheetah_model::settings::SettingsAction::SetBinding { id, chord },
        };
        self.dispatch_settings_command(command, cx);
        self.keybinding_capture = None;
    }

    /// Single settings-command entry point (frontend-owned dispatch). Workspace-scope
    /// changes are persisted to the workspace config; global changes to global config.
    /// Global edits also feed a small local-only undo stack (not backed up/collab-synced).
    /// TODO: wire workspace-scope into workspace undo/sync and global user-device sync.
    fn dispatch_settings_command(
        &mut self,
        command: sheetah_model::settings::SettingsCommand,
        cx: &mut Context<Self>,
    ) {
        let before = self.settings.keybindings.clone();
        self.settings.apply_settings_command(&command);
        match command.scope {
            sheetah_model::settings::SettingsScope::Global => {
                self.global_settings_history.push(before);
                let Some(path) = Settings::global_path() else {
                    cx.notify();
                    return;
                };
                let mut global = Settings::load_from(Some(&path), None).unwrap_or_default();
                global.apply_settings_command(&command);
                let _ = global.write_to(&path);
            }
            sheetah_model::settings::SettingsScope::Workspace => {
                let dir = self.settings.workspace_dir();
                let _ = sheetah_model::frontend::WorkspaceConfig::update_at(&dir, |settings| {
                    settings.apply_settings_command(&command);
                });
            }
        }
        cx.notify();
    }

    fn undo_global_keybinding(&mut self, cx: &mut Context<Self>) {
        if self.keybinding_scope != sheetah_model::settings::SettingsScope::Global {
            return;
        }
        if self
            .global_settings_history
            .undo(&mut self.settings.keybindings)
        {
            self.persist_global_keybindings();
            cx.notify();
        }
    }

    fn redo_global_keybinding(&mut self, cx: &mut Context<Self>) {
        if self.keybinding_scope != sheetah_model::settings::SettingsScope::Global {
            return;
        }
        if self
            .global_settings_history
            .redo(&mut self.settings.keybindings)
        {
            self.persist_global_keybindings();
            cx.notify();
        }
    }

    fn persist_global_keybindings(&self) {
        let Some(path) = Settings::global_path() else {
            return;
        };
        let mut global = Settings::load_from(Some(&path), None).unwrap_or_default();
        global.keybindings = self.settings.keybindings.clone();
        let _ = global.write_to(&path);
    }

    /// Keep the tab list in step with the sessions: prune tabs whose document is gone, seed
    /// the first table tab when the session opens, and follow view switches that did not come
    /// from a tab click (keyboard navigation, palette flows). Only the tab *kind* is forced
    /// to match the view, so an async selection started by a tab click is never fought.
    fn sync_tabs(&mut self, spreadsheet: &SpreadsheetState, notes: &NotesState) {
        let active_before = self.tabs.get(self.active_tab).cloned();
        self.tabs.retain(|tab| match tab {
            OpenTab::Table(id) => spreadsheet.tables.iter().any(|t| t.id == *id),
            OpenTab::Note(id) => {
                notes.notes.is_empty()
                    || notes.notes.iter().any(|note| &note.id == id)
                    || notes.selected.as_ref() == Some(id)
            }
            OpenTab::Settings => true,
        });
        match &active_before {
            Some(tab) => {
                if let Some(ix) = self.tabs.iter().position(|t| t == tab) {
                    self.active_tab = ix;
                } else {
                    self.active_tab = self.active_tab.min(self.tabs.len().saturating_sub(1));
                }
            }
            None => self.active_tab = 0,
        }
        // Ensure the active table has a tab: opened silently when the app starts on a note,
        // activated by the kind-match below when the tables view is showing. The seeded
        // table goes first so tab order does not depend on whether Settings/a note opened
        // before the session finished starting up.
        if let Some(id) = spreadsheet.table_id {
            if !self.tabs.contains(&OpenTab::Table(id)) {
                self.tabs.insert(0, OpenTab::Table(id));
            }
        }
        match self.view {
            AppView::Tables => {
                if !matches!(self.tabs.get(self.active_tab), Some(OpenTab::Table(_))) {
                    if let Some(id) = spreadsheet.table_id {
                        open_or_activate_tab(
                            &mut self.tabs,
                            &mut self.active_tab,
                            OpenTab::Table(id),
                        );
                    }
                }
            }
            AppView::Notes => {
                if !matches!(self.tabs.get(self.active_tab), Some(OpenTab::Note(_))) {
                    if let Some(id) = &notes.selected {
                        open_or_activate_tab(
                            &mut self.tabs,
                            &mut self.active_tab,
                            OpenTab::Note(id.clone()),
                        );
                    }
                }
            }
            AppView::Settings => {
                if !matches!(self.tabs.get(self.active_tab), Some(OpenTab::Settings)) {
                    open_or_activate_tab(&mut self.tabs, &mut self.active_tab, OpenTab::Settings);
                }
            }
            AppView::Keybindings => {}
        }
    }

    /// After a spreadsheet command completes, follow the session's active table with a tab
    /// (palette table switches, create/delete) — but only while the tables view is showing,
    /// so background completions never yank the user off a note or Settings.
    fn sync_table_tab(&mut self) {
        if self.view == AppView::Tables {
            if let Some(id) = self.workspace.spreadsheet().table_id() {
                open_or_activate_tab(&mut self.tabs, &mut self.active_tab, OpenTab::Table(id));
            }
        }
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
                let markdown = event.paths.iter().any(|path| is_markdown_path(path));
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
        let notes = self.workspace.notes().clone();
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
        open_or_activate_tab(
            &mut self.tabs,
            &mut self.active_tab,
            OpenTab::Note(id.clone()),
        );
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.select_note(id).await;
            if entering {
                let _ = notes.refresh().await;
            }
        });
    }

    fn move_note_selection(&mut self, direction: i32, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        cx.spawn(async move |this, cx| {
            let _ = notes.select_adjacent_note(direction).await;
            this.update(cx, |this, cx| {
                // Keyboard navigation moves the selected note; follow it with a tab.
                if this.view == AppView::Notes {
                    if let Some(id) = this.workspace.notes().selected_note() {
                        open_or_activate_tab(
                            &mut this.tabs,
                            &mut this.active_tab,
                            OpenTab::Note(id),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn follow_note_link(&mut self, target: String, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.follow_link(&target).await;
        });
    }

    fn jump_note_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes
                .dispatch(sheetah_model::notes_command::NotesCommand::CursorToLine(
                    line,
                ))
                .await;
        });
    }

    fn create_note(&mut self, cx: &mut Context<Self>) {
        let name = self.workspace.notes().next_note_name();
        let source = format!("---\ntitle: {name}\n---\n\n");
        let notes = self.workspace.notes().clone();
        cx.spawn(async move |this, cx| {
            let _ = notes.create_note(&name, source).await;
            this.update(cx, |this, cx| {
                // The created note becomes the selected one; show it in its own tab.
                this.view = AppView::Notes;
                if let Some(id) = this.workspace.notes().selected_note() {
                    open_or_activate_tab(&mut this.tabs, &mut this.active_tab, OpenTab::Note(id));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_random_note(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        let exclude: Vec<sheetah_model::frontend::NoteUid> = self
            .tabs
            .iter()
            .filter_map(|tab| match tab {
                OpenTab::Note(id) => Some(id.uid),
                _ => None,
            })
            .collect();
        cx.spawn(async move |this, cx| {
            let _ = notes.random_note_excluding(&exclude).await;
            this.update(cx, |this, cx| {
                this.view = AppView::Notes;
                if let Some(id) = this.workspace.notes().selected_note() {
                    open_or_activate_tab(&mut this.tabs, &mut this.active_tab, OpenTab::Note(id));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        self.workspace.notes().toggle_bookmark();
        self.persist_note_preferences();
        cx.notify();
    }

    fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        self.workspace.notes().toggle_pin();
        self.persist_note_preferences();
        cx.notify();
    }

    fn persist_note_preferences(&self) {
        let state = self.workspace.notes().note_user_state();
        let dir = self.settings.workspace_dir();
        std::thread::spawn(move || {
            let _ = sheetah_model::frontend::WorkspaceConfig::update_at(&dir, |s| {
                let user = sheetah_model::frontend::NotesSettings::local_user_key();
                s.notes.set_note_user_state(user, state);
            });
        });
    }

    fn save_note(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.commit_edit().await;
        });
    }

    /// Delete the selected note immediately (undo restores it). Closes the
    /// doomed note's tab first so a neighbour activates immediately.
    fn delete_selected_note(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.workspace.notes().selected_note() {
            self.close_tab_for(&OpenTab::Note(id), cx);
        }
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.delete_note().await;
        });
    }

    fn apply_note_tag_filter(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.apply_tag_filter().await;
        });
    }

    fn clear_note_tag_filter(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.clear_tag_filter().await;
        });
    }

    fn clear_table_tag_filter(&mut self, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        cx.spawn(async move |this, cx| {
            let _ = session.clear_tag_filter().await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Open the one unified search (Ctrl+P and Ctrl+F land here).
    fn begin_search(&mut self, cx: &mut Context<Self>) {
        self.workspace.notes().begin_search();
        self.run_note_search(cx);
    }

    fn show_notes_trash(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        let session = self.workspace.spreadsheet().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes
                .dispatch(sheetah_model::notes_command::NotesCommand::ShowTrash)
                .await;
        });
        cx.spawn(async move |this, cx| {
            let trash = session.list_table_trash().await.unwrap_or_default();
            this.update(cx, |this, cx| {
                this.table_trash = trash;
                this.table_trash_selected = 0;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn hide_notes_trash(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        notes.set_trash_confirm(0);
        self.spawn_notes_work(cx, async move {
            let _ = notes
                .dispatch(sheetah_model::notes_command::NotesCommand::HideTrash)
                .await;
        });
    }

    fn restore_selected_trash(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        notes.set_trash_confirm(0);
        self.spawn_notes_work(cx, async move {
            let _ = notes
                .dispatch(sheetah_model::notes_command::NotesCommand::RestoreSelectedTrash)
                .await;
        });
    }

    fn purge_selected_trash(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        notes.set_trash_confirm(1);
        cx.notify();
    }

    fn purge_all_trash(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        notes.set_trash_confirm(2);
        cx.notify();
    }

    fn confirm_trash_purge(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        let confirm = notes.state().trash_confirm;
        notes.set_trash_confirm(0);
        match confirm {
            1 => self.spawn_notes_work(cx, async move {
                let _ = notes
                    .dispatch(sheetah_model::notes_command::NotesCommand::PurgeSelectedTrash)
                    .await;
            }),
            2 => self.spawn_notes_work(cx, async move {
                let _ = notes
                    .dispatch(sheetah_model::notes_command::NotesCommand::PurgeAllTrash)
                    .await;
            }),
            3 => {
                let Some(entry) = self.table_trash.get(self.table_trash_selected) else {
                    return;
                };
                let name = entry.trash_name.clone();
                let session = self.workspace.spreadsheet().clone();
                cx.spawn(async move |this, cx| {
                    let _ = session.purge_table_trash(Some(&name)).await;
                    let trash = session.list_table_trash().await.unwrap_or_default();
                    this.update(cx, |this, cx| {
                        this.table_trash = trash;
                        this.table_trash_selected = this
                            .table_trash_selected
                            .min(this.table_trash.len().saturating_sub(1));
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            4 => {
                let session = self.workspace.spreadsheet().clone();
                cx.spawn(async move |this, cx| {
                    let _ = session.purge_table_trash(None).await;
                    let trash = session.list_table_trash().await.unwrap_or_default();
                    this.update(cx, |this, cx| {
                        this.table_trash = trash;
                        this.table_trash_selected = 0;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            _ => {
                cx.notify();
            }
        }
    }

    fn restore_selected_table_trash(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.table_trash.get(self.table_trash_selected) else {
            return;
        };
        let name = entry.trash_name.clone();
        let session = self.workspace.spreadsheet().clone();
        cx.spawn(async move |this, cx| {
            let _ = session.restore_table_trash(&name).await;
            let trash = session.list_table_trash().await.unwrap_or_default();
            this.update(cx, |this, cx| {
                this.table_trash = trash;
                this.table_trash_selected = this
                    .table_trash_selected
                    .min(this.table_trash.len().saturating_sub(1));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn purge_selected_table_trash(&mut self, cx: &mut Context<Self>) {
        self.workspace.notes().set_trash_confirm(3);
        cx.notify();
    }

    fn purge_all_table_trash(&mut self, cx: &mut Context<Self>) {
        self.workspace.notes().set_trash_confirm(4);
        cx.notify();
    }

    fn select_table_trash(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.table_trash.is_empty() {
            self.table_trash_selected = 0;
        } else {
            self.table_trash_selected = index.min(self.table_trash.len() - 1);
        }
        cx.notify();
    }

    fn cancel_trash_confirm(&mut self, cx: &mut Context<Self>) {
        self.workspace.notes().set_trash_confirm(0);
        cx.notify();
    }

    fn run_note_search(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.run_search().await;
        });
    }

    fn open_note_search_result(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.open_selected_search_result().await;
        });
    }

    fn select_table(&mut self, id: TableId, cx: &mut Context<Self>) {
        self.view = AppView::Tables;
        open_or_activate_tab(&mut self.tabs, &mut self.active_tab, OpenTab::Table(id));
        self.run_command(Command::SelectTable(id), cx);
    }

    fn create_table(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.spreadsheet().table_id().is_none() {
            return;
        }
        self.run_command(Command::CreateTable, cx);
    }

    /// Create the next free `ViewN` on the active table and switch to it.
    fn create_view(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.spreadsheet().table_id().is_none() {
            return;
        }
        let name = self.workspace.spreadsheet().next_view_name();
        self.run_command(Command::CreateView(name), cx);
    }

    fn select_view(&mut self, id: ViewId, cx: &mut Context<Self>) {
        self.run_command(Command::SelectView(id), cx);
    }

    fn begin_view_rename(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.run_command(Command::BeginViewRename, cx);
    }

    /// Delete the active view; the session refuses to delete a table's last remaining view.
    fn delete_view(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .workspace
            .spreadsheet()
            .with_state(|state| state.table_id.map(|_| state.active_view))
        else {
            return;
        };
        self.run_command(Command::DeleteView(id), cx);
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

    /// Delete the active table immediately (undo restores it). Closes the
    /// doomed table's tab first; the replacement table the session seeds gets
    /// its own tab when the command completes (`sync_table_tab`).
    fn delete_active_table(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self
            .workspace
            .spreadsheet()
            .with_state(|state| state.table_id)
        {
            self.close_tab_for(&OpenTab::Table(id), cx);
        }
        self.run_command(Command::DeleteTable, cx);
    }

    /// Handle key input while the replace bar is open. Returns true when consumed.
    fn handle_replace_key(
        &mut self,
        blocked: bool,
        control: bool,
        key: &str,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "escape" => {
                self.run_command(Command::ReplaceClose, cx);
                return true;
            }
            "tab" => {
                self.replace_focus = match self.replace_focus {
                    ReplaceField::Query => ReplaceField::Replacement,
                    ReplaceField::Replacement => ReplaceField::Query,
                };
                cx.notify();
                return true;
            }
            "enter" => {
                self.run_command(Command::ReplaceFindNext, cx);
                return true;
            }
            "backspace" => {
                let (focus, query, replacement) = self.workspace.spreadsheet().with_state(|s| {
                    let r = s.replace.as_ref();
                    (
                        self.replace_focus,
                        r.map(|r| r.query.clone()).unwrap_or_default(),
                        r.map(|r| r.replacement.clone()).unwrap_or_default(),
                    )
                });
                match focus {
                    ReplaceField::Query => {
                        let mut next = query;
                        next.pop();
                        self.run_command(Command::ReplaceSetQuery(next), cx);
                    }
                    ReplaceField::Replacement => {
                        let mut next = replacement;
                        next.pop();
                        self.run_command(Command::ReplaceSetReplacement(next), cx);
                    }
                }
                return true;
            }
            _ => {}
        }
        if blocked || control {
            return false;
        }
        let Some(text) = ({
            match key_char {
                Some(text) if !text.is_empty() => Some(text.to_string()),
                _ if key.chars().count() == 1 => Some(key.to_string()),
                _ => None,
            }
        }) else {
            return false;
        };
        let (focus, query, replacement) = self.workspace.spreadsheet().with_state(|s| {
            let r = s.replace.as_ref();
            (
                self.replace_focus,
                r.map(|r| r.query.clone()).unwrap_or_default(),
                r.map(|r| r.replacement.clone()).unwrap_or_default(),
            )
        });
        match focus {
            ReplaceField::Query => {
                let mut next = query;
                next.push_str(&text);
                self.run_command(Command::ReplaceSetQuery(next), cx);
            }
            ReplaceField::Replacement => {
                let mut next = replacement;
                next.push_str(&text);
                self.run_command(Command::ReplaceSetReplacement(next), cx);
            }
        }
        true
    }

    fn handle_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        // Ctrl is left to the keymap so user bindings can use it; Alt/Platform/Function stay
        // blocked.
        let blocked = modifiers.alt || modifiers.platform || modifiers.function;
        let key = event.keystroke.key.as_str();
        let key_char = event.keystroke.key_char.as_deref();
        // The command palette/step is spreadsheet-session state rendered over any tab (the
        // bottom-bar Rising Bars button opens it from notes and Settings too), so while one
        // is open keys go to the tables keymap regardless of the active tab. The Settings
        // page itself takes no keys.
        let palette_open = self.workspace.spreadsheet().palette_or_step_open();
        let view = if palette_open {
            AppView::Tables
        } else {
            self.view
        };
        match view {
            AppView::Settings => return,
            AppView::Keybindings => {
                if blocked {
                    return;
                }
                if let Some(id) = self.keybinding_capture {
                    if key.eq_ignore_ascii_case("escape") {
                        self.keybinding_capture = None;
                        cx.notify();
                        return;
                    }
                    // Press-to-record: build a chord from the keystroke.
                    let name = key.to_ascii_lowercase();
                    let chord_str = format!(
                        "{}{}{}{}",
                        if modifiers.control { "ctrl+" } else { "" },
                        if modifiers.alt { "alt+" } else { "" },
                        if modifiers.shift && name.len() > 1 {
                            "shift+"
                        } else {
                            ""
                        },
                        name
                    );
                    if let Ok(chord) = chord_str.parse::<sheetah_model::settings::KeyChord>() {
                        self.set_keybinding(id, chord, cx);
                    }
                    return;
                }
                if key.eq_ignore_ascii_case("escape") {
                    self.open_settings(cx);
                    return;
                }
                if modifiers.control && key.eq_ignore_ascii_case("z") {
                    if modifiers.shift {
                        self.redo_global_keybinding(cx);
                    } else {
                        self.undo_global_keybinding(cx);
                    }
                    return;
                }
                if key.eq_ignore_ascii_case("backspace") {
                    self.keybinding_search.pop();
                    cx.notify();
                    return;
                }
                let text = key_char.unwrap_or(key).chars().collect::<String>();
                if !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform
                    && !modifiers.function
                {
                    let text = if text.is_empty() { String::new() } else { text };
                    if !text.is_empty() && !text.chars().any(char::is_control) {
                        self.keybinding_search.push_str(&text.to_ascii_lowercase());
                        cx.notify();
                    }
                }
                return;
            }
            AppView::Notes => {
                // Notes owns its modifier policy: Ctrl runs shortcuts (S/V/A/Z/Y), Shift
                // extends selections, and only Alt/Platform/Function stay blocked.
                let notes_blocked = modifiers.alt || modifiers.platform || modifiers.function;
                // Resolve the action under one brief borrow of the notes
                // state instead of cloning it for every keydown.
                let action = self.workspace.notes().with_state(|state| {
                    notes_key_action(
                        state,
                        notes_blocked,
                        modifiers.control,
                        modifiers.shift,
                        key,
                        key_char,
                        &self.settings.keybindings,
                    )
                });
                match action {
                    NotesKeyAction::Ignore => return,
                    NotesKeyAction::Notify => {}

                    NotesKeyAction::Paste => {
                        if let Some(item) = cx.read_from_clipboard() {
                            if let Some(text) = item.text() {
                                self.workspace.notes().insert_text(&text);
                            }
                        }
                    }
                    NotesKeyAction::Command(cmd) => match cmd {
                        // These need GPUI-side effects (tab selection / follow-up async work).
                        NotesCommand::Save | NotesCommand::CommitEdit => {
                            self.save_note(cx);
                            return;
                        }
                        NotesCommand::NewNote => {
                            self.create_note(cx);
                            return;
                        }
                        NotesCommand::RandomNote { .. } => {
                            self.open_random_note(cx);
                            return;
                        }
                        NotesCommand::ApplyTagFilter => {
                            self.apply_note_tag_filter(cx);
                            return;
                        }
                        NotesCommand::BeginQuickSwitch
                        | NotesCommand::BeginFullTextSearch
                        | NotesCommand::BeginSearch => {
                            self.begin_search(cx);
                            return;
                        }
                        NotesCommand::OpenSearchResult => {
                            self.open_note_search_result(cx);
                            return;
                        }
                        NotesCommand::MoveNoteSelection(direction) => {
                            self.move_note_selection(direction, cx);
                        }
                        NotesCommand::CommitProperty => {
                            self.commit_property(cx);
                            return;
                        }
                        // Search text edits run the search after mutating the query.
                        cmd @ (NotesCommand::PushSearchChar(_)
                        | NotesCommand::PopSearchChar
                        | NotesCommand::RunSearch) => {
                            let notes = self.workspace.notes().clone();
                            self.spawn_notes_work(cx, async move {
                                let _ = notes.dispatch(cmd).await;
                            });
                            return;
                        }
                        cmd @ (NotesCommand::Undo | NotesCommand::Redo) => {
                            let notes = self.workspace.notes().clone();
                            self.spawn_notes_work(cx, async move {
                                let _ = notes.dispatch(cmd).await;
                            });
                            return;
                        }
                        // Everything else is a plain model command (sync or async) with no
                        // extra GPUI-side effect beyond the repaint below.
                        other => match other {
                            NotesCommand::CancelEdit => self.workspace.notes().cancel_edit(),
                            NotesCommand::Backspace => self.workspace.notes().backspace(),
                            NotesCommand::DeleteForward => self.workspace.notes().delete_forward(),
                            NotesCommand::InsertText(text) => {
                                self.workspace.notes().insert_text(&text)
                            }
                            NotesCommand::StartEdit => {
                                // Live preview: entering the document keeps the
                                // cursor where it is (first body line after load)
                                // instead of resetting to the top of the draft.
                                self.workspace.notes().ensure_editing();
                                let line = self.workspace.notes().body_line_offset();
                                self.workspace.notes().cursor_to_line(line);
                            }
                            NotesCommand::CancelTagFilter => {
                                self.workspace.notes().cancel_tag_filter()
                            }
                            NotesCommand::PopTagFilterChar => {
                                self.workspace.notes().pop_tag_filter_char()
                            }
                            NotesCommand::PushTagFilterChar(ch) => {
                                self.workspace.notes().push_tag_filter_char(ch)
                            }
                            NotesCommand::CancelSearch => self.workspace.notes().cancel_search(),
                            NotesCommand::MoveSearchSelection(direction) => {
                                self.workspace.notes().move_search_selection(direction)
                            }
                            NotesCommand::MoveCursor { movement, extend } => {
                                self.workspace.notes().move_cursor(movement, extend)
                            }
                            NotesCommand::SelectAll => self.workspace.notes().select_all(),
                            NotesCommand::CancelProperty => {
                                self.workspace.notes().cancel_property_edit()
                            }
                            NotesCommand::PopPropertyChar => {
                                self.workspace.notes().pop_property_char()
                            }
                            NotesCommand::PushPropertyChar(text) => {
                                self.workspace.notes().push_property_text(&text)
                            }
                            async_cmd => {
                                let notes = self.workspace.notes().clone();
                                self.spawn_notes_work(cx, async move {
                                    let _ = notes.dispatch(async_cmd).await;
                                });
                                return;
                            }
                        },
                    },
                }
            }
            AppView::Tables => {
                // Replace bar captures text input while open (it has focused fields).
                // Palette/step keep their normal keymap handling.
                if !self.workspace.spreadsheet().palette_or_step_open()
                    && self
                        .workspace
                        .spreadsheet()
                        .with_state(|s| s.replace.is_some())
                    && self.handle_replace_key(blocked, modifiers.control, key, key_char, cx)
                {
                    return;
                }
                let Some(key) = translate_key(blocked, key, key_char) else {
                    return;
                };
                let key_modifiers = KeyModifiers {
                    ctrl: modifiers.control,
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                };
                // Resolve under one brief borrow; dispatch happens after.
                let Some(command) = self.workspace.spreadsheet().with_state(|state| {
                    self.settings
                        .keybindings
                        .command_for(state, &key, key_modifiers)
                }) else {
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
    fn apply_pending_tree_selection(&mut self) {
        if let Some(node) = self.workspace.take_pending_tree_selection() {
            let _ = self.tree_view.select(&node);
        }
    }

    fn run_command(&mut self, command: Command, cx: &mut Context<Self>) {
        if matches!(command, Command::OpenKeybindingsPanel) {
            self.open_keybindings_panel(cx);
            return;
        }
        if let Command::RandomFile { exclude } = &command {
            self.workspace.pick_random_file(exclude);
            self.apply_pending_tree_selection();
            cx.notify();
            return;
        }
        // The type dropdown is window chrome, not session state: close it whenever a key begins,
        // commits, or cancels the column editor, and leave it open while its name is typed.
        if closes_column_dropdown(&command, self.workspace.spreadsheet().input_mode()) {
            self.column_dropdown_open = false;
        }
        if matches!(command, Command::BeginReplace) {
            self.replace_focus = ReplaceField::Query;
        }
        self.dialog_notice = None;
        // Snapshot only what the completion handlers need, under one brief
        // borrow (previously a full state clone per command). Running the
        // highlighted palette entry records it as most-recently used
        // (shared ordering semantics with Parallax).
        let (recent_entry, step_before, prompt_before) =
            self.workspace.spreadsheet().with_state(|state| {
                let recent_entry = if matches!(command, Command::Commit) {
                    state
                        .command_palette
                        .as_ref()
                        .and_then(|palette| palette.entries.get(palette.selected))
                        .map(|entry| entry.id)
                } else {
                    None
                };
                (
                    recent_entry,
                    command_step_signature(state),
                    state.path_prompt,
                )
            });
        if let Some(entry_id) = recent_entry {
            record_recent(&mut self.recent_commands, entry_id);
        }
        let session = self.workspace.spreadsheet().clone();
        cx.spawn(async move |this, cx| {
            let _ = session.dispatch(command).await;
            this.update(cx, |this, cx| {
                if let Some(exclude) = this.workspace.spreadsheet().take_random_file_request() {
                    this.workspace.pick_random_file(&exclude);
                }
                this.apply_pending_tree_selection();
                // Pick up keybinding changes saved by the keybindings flow.
                if let Ok(s) = Settings::load() {
                    this.settings.keybindings = s.keybindings;
                }
                // The `appearance.theme` flow records its choice on the
                // session; pick it up here like the workspace switch.
                if let Some(stem) = this.workspace.spreadsheet().take_theme_request() {
                    this.set_theme(stem, cx);
                }
                if let Some((mode, target_kind)) =
                    this.workspace.spreadsheet().take_notes_migrate_request()
                {
                    let vault = this
                        .settings
                        .resolve_in_workspace(&this.settings.notes.vault_path);
                    let target = sheetah_model::frontend::note_store_for(
                        target_kind,
                        vault,
                        this.workspace.spreadsheet().active_backend_sync(),
                    );
                    let notes = this.workspace.notes().clone();
                    let session = this.workspace.spreadsheet().clone();
                    let dir = this.workspace_dir.clone();
                    cx.spawn(
                        async move |this, cx| match notes.migrate_into(target, mode).await {
                            Ok(report) => {
                                if let Some(dir) = dir {
                                    let _ = sheetah_model::frontend::WorkspaceConfig::update_at(
                                        &dir,
                                        |settings| {
                                            settings.notes.store = target_kind;
                                        },
                                    );
                                }
                                session.set_status(format!(
                                    "notes migrated: {} (skipped {}, removed {})",
                                    report.migrated, report.skipped, report.removed
                                ));
                                this.update(cx, |this, cx| {
                                    this.settings.notes.store = target_kind;
                                    cx.notify();
                                })
                                .ok();
                            }
                            Err(error) => {
                                session.set_status(format!("error: {error}"));
                                this.update(cx, |_, cx| cx.notify()).ok();
                            }
                        },
                    )
                    .detach();
                }
                if let Some(vault) = this.workspace.spreadsheet().take_notes_vault_request() {
                    let vault = vault.trim().to_string();
                    if !vault.is_empty() {
                        if vault.starts_with("content://") && !cfg!(target_os = "android") {
                            this.workspace.spreadsheet().set_status(
                                "error: content:// vault URIs are only supported on Android (use a filesystem path)"
                                    .to_string(),
                            );
                        } else {
                            let vault_path = std::path::PathBuf::from(&vault);
                            if let Some(dir) = this.workspace.spreadsheet().workspace_dir() {
                                let _ = sheetah_model::frontend::WorkspaceConfig::update_at(
                                    &dir,
                                    |settings| {
                                        settings.notes.vault_path = vault_path.clone();
                                        if vault.starts_with("content://") {
                                            settings.notes.store =
                                                sheetah_model::frontend::NoteStoreKind::File;
                                        }
                                    },
                                );
                            }
                            this.workspace
                                .spreadsheet()
                                .set_notes_vault_path(Some(vault_path.clone()));
                            this.reopen_notes_vault(vault_path, cx);
                            this.workspace
                                .spreadsheet()
                                .set_status("notes vault updated".to_string());
                        }
                    }
                }
                this.sync_notes_workspace(cx);
                this.sync_table_tab();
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
        let Some(kind) = self.workspace.spreadsheet().path_prompt() else {
            return;
        };
        if prompt_before == Some(kind) {
            return;
        }
        if self.settings.files.file_picker == FilePickerMode::InApp {
            // The in-app choice: leave the typed prompt as the surface.
            return;
        }
        let session = self.workspace.spreadsheet().clone();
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
                let directory = self
                    .workspace
                    .spreadsheet()
                    .workspace_dir()
                    .unwrap_or_else(|| PathBuf::from("."));
                let suggested =
                    csv_file_name_for_table(&self.workspace.spreadsheet().active_table_name());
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
        let (step, signature) = self
            .workspace
            .spreadsheet()
            .with_state(|state| (state.command_step.clone(), command_step_signature(state)));
        let Some(step) = step else {
            return;
        };
        if signature == step_before || !step.free_text {
            return;
        }
        if self.settings.files.file_picker == FilePickerMode::InApp {
            // The in-app choice: the typed step remains the surface (the
            // desktop shell has no filesystem browser of its own).
            return;
        }
        // (success label, failure label) for the status-line notice.
        let (picked_label, failed_label) = match (step.flow_id, step.answers.len()) {
            ("workspace.switch", 1) | ("workspace.create", 0) => {
                ("Workspace", "Workspace switch failed")
            }
            ("table.import", 1) => ("Imported", "Import failed"),
            ("table.export", 1) => ("Exported to", "Export failed"),
            ("backend.add", 2) => ("Backend added", "Add backend failed"),
            _ => return,
        };
        let directory = self
            .workspace
            .spreadsheet()
            .workspace_dir()
            .unwrap_or_else(|| PathBuf::from("."));
        let session = self.workspace.spreadsheet().clone();
        match (step.flow_id, step.answers.len()) {
            ("workspace.switch", 1) | ("workspace.create", 0) => {
                let title = if step.flow_id == "workspace.create" {
                    "Create workspace"
                } else {
                    "Switch workspace"
                };
                cx.spawn(async move |this, cx| {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title(title)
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
        let (workspace_dir, notes_vault_path) = self
            .workspace
            .spreadsheet()
            .with_state(|state| (state.workspace_dir.clone(), state.notes_vault_path.clone()));
        if workspace_dir == self.workspace_dir {
            return;
        }
        self.workspace_dir = workspace_dir.clone();
        if let Some(dir) = &workspace_dir {
            let _ = Settings::record_workspace_in_global(dir);
        }
        if let Some(vault) = notes_vault_path.clone() {
            let note_store_kind = self.settings.notes.store;
            let notes = sheetah_model::frontend::notes_for(
                note_store_kind,
                vault.clone(),
                self.workspace.spreadsheet().active_backend_sync(),
            );
            let notes_handle = notes.clone();
            self.workspace.rebind_notes(notes);
            let last_opened = self.settings.notes.last_opened.clone();
            self.spawn_notes_work(cx, async move {
                let _ = notes_handle.open().await;
                if let Some(uid) = last_opened {
                    let _ = notes_handle.restore_by_uid(&uid).await;
                }
            });
            self.watch_vault(vault, cx);
        } else {
            self.workspace.reset_tree();
        }
        self.tree_view = TreeView::new(self.workspace.tree());
        let session = self.workspace.spreadsheet().clone();
        cx.spawn(async move |this, cx| {
            let backend = session.backend_handle().await;
            let mut loaded = sheetah_model::frontend::WorkspaceTree::new();
            let store = sheetah_model::frontend::TreePersistence::new(backend.clone());
            let _ = store.load(&mut loaded).await;
            this.update(cx, |this, cx| {
                this.workspace.set_persistence(backend);
                *this.workspace.tree_mut() = loaded;
                let spreadsheet = this.workspace.spreadsheet().state();
                let backend_name = spreadsheet
                    .backends
                    .first()
                    .map_or("local", |b| b.name.as_str())
                    .to_string();
                let _ = this
                    .workspace
                    .sync_tables(&backend_name, &spreadsheet.tables);
                this.tree_view = TreeView::new(this.workspace.tree());
                if let Some(id) = spreadsheet.table_id {
                    this.tree_view
                        .select(&sheetah_model::frontend::NodeId::Table(id));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Persist selection changes as the last-opened note (restored on the
    /// next launch); called from render so every selection path is covered,
    /// with the diff keeping it to one global-settings write per change.
    /// The write itself runs detached on the notes runtime: synchronous
    /// settings IO in render stalls frames (and flakes the polling golden
    /// captures), while `spawn_notes_work`'s completion repaint would
    /// interleave extra renders with tab-sync races in the harness.
    fn record_last_opened_note(&mut self, notes: &NotesState) {
        let selected = notes.selected.as_ref().map(|id| id.uid.to_string());
        if selected != self.last_recorded_note {
            self.last_recorded_note = selected.clone();
            if let Some(uid) = selected {
                self.tokio.handle().spawn(async move {
                    Settings::update_global(|settings| {
                        settings.notes.last_opened = Some(uid);
                    });
                });
            }
        }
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
        self.workspace.spreadsheet().begin_column_editor(column);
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

    fn delete_selected_column(&mut self, cx: &mut Context<Self>) {
        self.run_command(Command::DeleteColumn, cx);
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
        let spreadsheet = self.workspace.spreadsheet().state();
        let notes = self.workspace.notes().state();
        let theme = cx.theme().clone();

        let backend_name = spreadsheet
            .backends
            .first()
            .map_or("local", |backend| backend.name.as_str())
            .to_string();
        if self
            .workspace
            .sync_tables(&backend_name, &spreadsheet.tables)
            .is_ok()
        {
            for delta in self.workspace.take_tree_deltas() {
                self.tree_view.apply(self.workspace.tree(), &delta);
            }
        }
        if self.tree_view.selected().is_none() {
            if let Some(id) = spreadsheet.table_id {
                self.tree_view.select(&NodeId::Table(id));
            }
        }

        self.record_last_opened_note(&notes);
        self.sync_tabs(&spreadsheet, &notes);

        // Shell chrome follows the Parallax layout: a document tab strip under the titlebar,
        // the Files drawer beside the content (toggled from the bottom bar), and one shared
        // bottom bar. Palette/step/search sheets overlay the content above that bar.
        let mut root = div()
            .id("sheetah")
            .key_context("Sheetah")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key))
            .flex()
            .flex_col()
            .relative()
            .size_full()
            .text_color(theme.foreground);
        if uses_custom_titlebar(window) {
            root = root.child(titlebar(window, cx));
        }
        let main = match self.view {
            AppView::Tables => self.tables_main(
                Arc::new(spreadsheet.clone()),
                f32::from(window.viewport_size().width),
                cx,
            ),
            AppView::Notes => self.notes_main(&notes, cx),
            AppView::Settings => self.settings_main(&spreadsheet, cx),
            AppView::Keybindings => self.keybindings_main(cx),
        };
        let mut content_row = div().flex().flex_1().min_h_0();
        if self.show_files {
            content_row = content_row.child(self.sidebar(
                &spreadsheet,
                &notes,
                self.workspace.tree(),
                &self.tree_view,
                cx,
            ));
        }
        content_row = content_row.child(main);
        root = root
            .child(self.tab_strip(&spreadsheet, &notes, cx))
            .child(content_row)
            .child(self.bottom_bar(&spreadsheet, &notes, cx));
        if let Some(palette) = &spreadsheet.command_palette {
            root = root.child(
                div()
                    .id("palette-sheet")
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(48.))
                    .child(self.command_palette_panel(palette, &theme, cx)),
            );
        } else if let Some(step) = &spreadsheet.command_step {
            root = root.child(
                div()
                    .id("step-sheet")
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(48.))
                    .child(self.command_step_panel(step, &theme, cx)),
            );
        }
        if spreadsheet.replace.is_some() {
            root = root.child(
                div()
                    .id("replace-sheet")
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(48.))
                    .child(self.replace_panel(&spreadsheet, &theme, cx)),
            );
        }
        if notes.search_mode.is_some() {
            root = root.child(
                div()
                    .id("note-search-sheet")
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(48.))
                    .child(self.note_search_panel(&notes, &theme, cx)),
            );
        }
        if notes.trash_confirm != 0 {
            root = root.child(self.trash_confirm_overlay(&notes, &theme, cx));
        }
        root.bg(theme.background)
    }
}

impl SheetahApp {
    /// Document tab strip: one chip per open note/table plus Settings. The title half
    /// activates the tab; the ✕ close button shows on the current document only, and the
    /// active chip is inverted (foreground pill) as on Parallax.
    fn tab_strip(
        &self,
        spreadsheet: &SpreadsheetState,
        notes: &NotesState,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let mut strip = div()
            .id("tab-strip")
            .flex()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(theme.border);
        for (ix, tab) in self.tabs.iter().enumerate() {
            let active = ix == self.active_tab;
            let icon_color = if active {
                theme.background
            } else {
                theme.foreground
            };
            let icon_name = match tab {
                OpenTab::Table(_) => IconName::Table,
                OpenTab::Note(_) => IconName::Note,
                OpenTab::Settings => IconName::Gear,
            };
            let mut chip = div()
                .id(format!("tab-chip-{ix}"))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .child(
                    div()
                        .id(format!("tab-{ix}"))
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.activate_tab(ix, cx);
                        }))
                        .child(icon(icon_name, icon_color, 14.0))
                        .child(div().text_sm().child(tab_title(
                            tab,
                            &spreadsheet.tables,
                            &notes.notes,
                        ))),
                );
            if active {
                chip = chip
                    .bg(theme.foreground)
                    .text_color(theme.background)
                    .child(
                        div()
                            .id(format!("tab-close-{ix}"))
                            .text_sm()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_tab_at(ix, cx);
                            }))
                            .child("✕"),
                    );
            }
            strip = strip.child(chip);
        }
        strip
    }

    /// The one shared bottom line: Files-drawer toggle and the active document's status on
    /// the left; new note, new table, and the commands (Rising Bars) button on the right.
    fn bottom_bar(
        &self,
        spreadsheet: &SpreadsheetState,
        notes: &NotesState,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let status_text = match self.view {
            AppView::Tables => spreadsheet_status_line(spreadsheet, self.dialog_notice.as_deref()),
            AppView::Notes => notes_status_line(notes),
            AppView::Settings => "Settings".to_string(),
            AppView::Keybindings => "Keyboard shortcuts".to_string(),
        };
        let palette_open =
            spreadsheet.command_palette.is_some() || spreadsheet.command_step.is_some();
        let mut palette_button = div()
            .id("bottom-palette")
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|style| style.bg(theme.surface_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                if palette_open {
                    this.run_command(Command::Cancel, cx);
                } else {
                    this.run_command(Command::BeginCommandPalette, cx);
                }
            }));
        palette_button = if palette_open {
            palette_button.child("✕")
        } else {
            // The commands button carries the app logo (Rising Bars), not a ⌘ glyph.
            palette_button.child(app_icon(18.0))
        };
        div()
            .id("bottom-bar")
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("toggle-files")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.surface_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_files = !this.show_files;
                                cx.notify();
                            }))
                            .child(if self.show_files { "✕" } else { "☰" }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .overflow_hidden()
                            .child(status_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_none()
                    .child(
                        div()
                            .id("bottom-new-note")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(theme.surface)
                            .hover(|style| style.bg(theme.surface_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.create_note(cx)))
                            .child(icon(IconName::FilePlus, theme.foreground, 16.0)),
                    )
                    .child(
                        div()
                            .id("bottom-new-table")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(theme.surface)
                            .hover(|style| style.bg(theme.surface_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(Self::create_table))
                            .child(icon(IconName::Table, theme.foreground, 16.0)),
                    )
                    .child(palette_button),
            )
    }

    /// The Files drawer (the Parallax side menu): the app header, then Tables and Notes as
    /// flat selectable rows — the active table's views nested beneath it, the selected
    /// note's links and backlinks underneath the notes — and a footer with CSV import/export
    /// and the Settings gear. Selecting a row inverts it; the active table carries rename
    /// (✎) and delete (✕) affordances like the Parallax tree's focused entry.
    fn sidebar(
        &self,
        state: &SpreadsheetState,
        notes: &NotesState,
        tree: &WorkspaceTree,
        tree_view: &TreeView,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let mut drawer = div()
            .id("file-tree")
            .w(px(self.settings.editor.sidebar_width))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(theme.panel_background)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(app_icon(28.0))
                    .child(div().flex_1().text_sm().child("Files"))
                    .child(ghost_icon_button(
                        &theme,
                        "random-file",
                        "Random file",
                        Some(IconName::Dice),
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(
                                Command::RandomFile {
                                    exclude: Vec::new(),
                                },
                                cx,
                            );
                        }),
                    )),
            );
        {
            // Middle-elide long paths so both ends (volume and folder) stay visible.
            let shown = state.workspace_dir.as_ref().map_or_else(
                || "No workspace".to_string(),
                |dir| {
                    let raw = dir.display().to_string();
                    let chars: Vec<char> = raw.chars().collect();
                    if chars.len() > 28 {
                        let head: String = chars[..10].iter().collect();
                        let tail: String = chars[chars.len() - 10..].iter().collect();
                        format!("{head}…{tail}")
                    } else {
                        raw
                    }
                },
            );
            drawer = drawer.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("workspace-switch")
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(theme.surface)
                            .border_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.surface_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_command(Command::BeginMultiStep("workspace.switch"), cx);
                            }))
                            .child(div().text_xs().child("⌂"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_xs()
                                    .child(shown),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("⇄"),
                            ),
                    )
                    .child(
                        div()
                            .id("workspace-create")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(theme.surface)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.surface_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_command(Command::BeginMultiStep("workspace.create"), cx);
                            }))
                            .child("+"),
                    ),
            );
        }
        // One tag search for both lists: clicking it begins the filter for the
        // active surface (tables or notes, by tab), and the bar shows that
        // surface's draft (falling back to the other draft, then to an active
        // filter, then the placeholder). Applied filters get clearable chips.
        let notes_active = matches!(self.tabs.get(self.active_tab), Some(OpenTab::Note(_)));
        let tag_label = {
            let draft = if notes_active && !notes.tag_filter_draft.is_empty() {
                notes.tag_filter_draft.clone()
            } else if !state.tag_filter_draft.is_empty() {
                state.tag_filter_draft.clone()
            } else if !notes.tag_filter_draft.is_empty() {
                notes.tag_filter_draft.clone()
            } else if let Some(filter) = &state.tag_filter {
                format!("#{filter}")
            } else if let Some(filter) = &notes.tag_filter {
                format!("#{filter}")
            } else {
                String::new()
            };
            if draft.is_empty() {
                "Search tags…".to_string()
            } else {
                draft
            }
        };
        let mut tag_chips = div().flex().flex_wrap().gap_1();
        if let Some(filter) = &state.tag_filter {
            tag_chips = tag_chips.child(
                div()
                    .id("tag-chip-table")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.surface_hover))
                    .on_click(
                        cx.listener(|this: &mut Self, _, _, cx| this.clear_table_tag_filter(cx)),
                    )
                    .child(format!("#{filter}"))
                    .child("✕"),
            );
        }
        if let Some(filter) = &notes.tag_filter {
            tag_chips = tag_chips.child(
                div()
                    .id("tag-chip-notes")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(theme.surface)
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.surface_hover))
                    .on_click(
                        cx.listener(|this: &mut Self, _, _, cx| this.clear_note_tag_filter(cx)),
                    )
                    .child(format!("#{filter}"))
                    .child("✕"),
            );
        }
        let tag_chips =
            (state.tag_filter.is_some() || notes.tag_filter.is_some()).then_some(tag_chips);
        drawer = drawer
            .child(
                div()
                    .id("tag-filter")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.surface_hover))
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        if matches!(this.tabs.get(this.active_tab), Some(OpenTab::Note(_))) {
                            this.workspace.notes().begin_tag_filter();
                            cx.notify();
                        } else {
                            this.run_command(Command::BeginTagFilter, cx);
                        }
                    }))
                    .child(icon(IconName::Search, theme.muted_foreground, 12.0))
                    .child(tag_label),
            )
            .children(tag_chips)
            .child(section_label(&theme, IconName::Table, "Tables"))
            .children(tree_view.rows().iter().filter_map(|row| {
                let node = tree.node(&row.id)?;
                let expanded = tree_view.is_expanded(&row.id);
                let selected = tree_view.selected() == Some(&row.id);
                let active = matches!(row.id, NodeId::Table(id) if Some(id) == state.table_id);
                let marker = match node.kind {
                    NodeKind::Backend | NodeKind::Vault | NodeKind::Directory => {
                        if expanded {
                            "▾"
                        } else {
                            "▸"
                        }
                    }
                    NodeKind::Table | NodeKind::Note | NodeKind::File(_) => "·",
                };
                let node_id = node.id.clone();
                let node_id_for_buttons = node_id.clone();
                let label = node.name.clone();
                let main_area = div()
                    .id(format!("node-{node_id}"))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this: &mut Self, _, _, cx| match node_id.clone() {
                            NodeId::Table(id) => this.select_table(id, cx),
                            other => {
                                this.tree_view.toggle(this.workspace.tree(), other);
                                cx.notify();
                            }
                        }),
                    )
                    .child(div().text_sm().child(marker))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_sm()
                            .child(label),
                    );
                let mut item = div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl(px(4.0 + row.depth as f32 * 16.0))
                    .pr_1()
                    .py_1()
                    .child(main_area);
                item = if selected {
                    item.bg(theme.foreground).text_color(theme.background)
                } else if active {
                    item.bg(theme.surface_hover)
                } else {
                    item.hover(|style| style.bg(theme.surface_hover))
                };
                if active {
                    item = item
                        .child(
                            div()
                                .id(format!("node-rename-{node_id_for_buttons}"))
                                .px_1()
                                .text_sm()
                                .cursor_pointer()
                                .on_click(cx.listener(Self::begin_rename))
                                .child("✎"),
                        )
                        .child(
                            div()
                                .id(format!("node-delete-{node_id_for_buttons}"))
                                .px_1()
                                .text_sm()
                                .cursor_pointer()
                                .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                                    this.delete_active_table(cx);
                                }))
                                .child("✕"),
                        );
                }
                // The active table lists its views beneath it, in the same row style.
                if active {
                    let mut column = div().flex().flex_col().child(item);
                    for view in &state.views {
                        let view_id = view.id;
                        let (row_id, label, is_active) = view_row(state, view);
                        let mut row = div()
                            .id(row_id)
                            .flex()
                            .items_center()
                            .gap_2()
                            .pl(px(4.0 + (row.depth + 1) as f32 * 16.0))
                            .pr_1()
                            .py_1()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_view(view_id, cx);
                            }))
                            .child(div().text_sm().child("·"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_sm()
                                    .child(label),
                            );
                        // The active view carries its rename/delete actions on its own
                        // row (like the active table's ✎/✕), instead of a loose text row.
                        if is_active {
                            row = row
                                .child(
                                    div()
                                        .id("view-rename")
                                        .px_1()
                                        .text_sm()
                                        .cursor_pointer()
                                        .on_click(cx.listener(
                                            |this: &mut Self, event, window, cx| {
                                                cx.stop_propagation();
                                                this.begin_view_rename(event, window, cx);
                                            },
                                        ))
                                        .child("✎"),
                                )
                                .child(
                                    div()
                                        .id("view-delete")
                                        .px_1()
                                        .text_sm()
                                        .cursor_pointer()
                                        .on_click(cx.listener(
                                            |this: &mut Self, event, window, cx| {
                                                cx.stop_propagation();
                                                this.delete_view(event, window, cx);
                                            },
                                        ))
                                        .child("✕"),
                                );
                        }
                        row = if is_active {
                            row.bg(theme.foreground).text_color(theme.background)
                        } else {
                            row.hover(|style| style.bg(theme.surface_hover))
                        };
                        column = column.child(row);
                    }
                    column = column.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .pl(px(20.0 + row.depth as f32 * 16.0))
                            .py_1()
                            .child(
                                div()
                                    .id("view-new")
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme.surface_hover))
                                    .on_click(cx.listener(Self::create_view))
                                    .child(icon(IconName::Plus, theme.muted_foreground, 12.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child("New view"),
                                    ),
                            ),
                    );
                    if state.renaming_view {
                        column = column.child(
                            div()
                                .id("view-rename-draft")
                                .mx_2()
                                .my_1()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .border_1()
                                .border_color(theme.border)
                                .child(state.view_rename_draft.clone()),
                        );
                    }
                    return Some(column.into_any_element());
                }
                Some(item.into_any_element())
            }))
            .children(
                (!state.tag_results.is_empty() || state.tag_filter.is_some())
                    .then(|| div().text_sm().child("Tag results")),
            );
        for table in &state.tag_results {
            let id = table.id;
            drawer = drawer.child(
                div()
                    .id(format!("tag-result-{}", id.raw()))
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.surface_hover))
                    .on_click(
                        cx.listener(move |this: &mut Self, _, _, cx| this.select_table(id, cx)),
                    )
                    .child(format!("# {}", table.name)),
            );
        }

        drawer = drawer.child(section_label(&theme, IconName::Note, "Notes"));
        for note in notes.visible_notes() {
            let id = note.id.clone();
            let selected = notes.selected.as_ref() == Some(&note.id);
            let main_area = div()
                .id(format!("note-{}", note.id))
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .pl_1()
                .cursor_pointer()
                .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                    this.select_note(id.clone(), cx);
                }))
                .child(div().text_sm().child("·"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .child(note.title.clone()),
                );
            let mut item = div().flex().items_center().gap_1().py_1().child(main_area);
            item = if selected {
                item.bg(theme.foreground).text_color(theme.background)
            } else {
                item.hover(|style| style.bg(theme.surface_hover))
            };
            if selected {
                item = item.child(
                    div()
                        .id(format!("note-delete-{}", note.id))
                        .px_1()
                        .text_sm()
                        .cursor_pointer()
                        .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                            this.delete_selected_note(cx);
                        }))
                        .child("✕"),
                );
            }
            drawer = drawer.child(item);
        }

        if !notes.links.is_empty() {
            drawer = drawer.child(div().text_sm().child("Links"));
            for link in &notes.links {
                let mut item = div()
                    .id(format!("note-link-{}", link.target))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .child(icon(IconName::Link, theme.muted_foreground, 12.0))
                    .child(div().text_sm().child(note_link_label(link)));
                if link.kind == LinkKind::Note {
                    let target = link.target.clone();
                    item = item
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.surface_hover))
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.follow_note_link(target.clone(), cx);
                        }));
                }
                drawer = drawer.child(item);
            }
        }
        if !notes.backlinks.is_empty() {
            drawer = drawer.child(div().text_sm().child("Backlinks"));
            for backlink in &notes.backlinks {
                let id = backlink.id.clone();
                drawer = drawer.child(
                    div()
                        .id(format!("note-backlink-{}", backlink.id))
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.surface_hover))
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.select_note(id.clone(), cx);
                        }))
                        .child(icon(IconName::Backlink, theme.muted_foreground, 12.0))
                        .child(div().text_sm().child(backlink.title.clone())),
                );
            }
        }
        if !notes.unlinked_mentions.is_empty() {
            drawer = drawer.child(div().text_sm().child("Unlinked mentions"));
            for mention in &notes.unlinked_mentions {
                let id = mention.id.clone();
                drawer = drawer.child(
                    div()
                        .id(format!("note-mention-{}", mention.id))
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.surface_hover))
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.select_note(id.clone(), cx);
                        }))
                        .child(icon(IconName::Link, theme.muted_foreground, 12.0))
                        .child(div().text_sm().child(mention.title.clone())),
                );
            }
        }
        if !notes.headings.is_empty() {
            drawer = drawer.child(div().text_sm().child("Outline"));
            for (index, heading) in notes.headings.iter().enumerate() {
                let line = heading.line;
                let indent = "  ".repeat(heading.level.saturating_sub(1) as usize);
                let label = format!("{indent}{}", heading.text);
                drawer = drawer.child(
                    div()
                        .id(format!("note-heading-{index}-{}", heading.line))
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.surface_hover))
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.jump_note_to_line(line, cx);
                        }))
                        .child(div().text_sm().child(label)),
                );
            }
        }

        drawer = drawer.child(div().h(px(1.)).bg(theme.border));
        let mut footer = div().flex().gap_2();
        if state.table_id.is_some() {
            footer = footer
                .child(
                    div()
                        .id("drawer-import-csv")
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(theme.surface)
                        .hover(|style| style.bg(theme.surface_hover))
                        .cursor_pointer()
                        .on_click(cx.listener(Self::begin_import_csv))
                        .child(icon(IconName::Download, theme.foreground, 14.0))
                        .child(div().text_sm().child("Import")),
                )
                .child(
                    div()
                        .id("drawer-export-csv")
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(theme.surface)
                        .hover(|style| style.bg(theme.surface_hover))
                        .cursor_pointer()
                        .on_click(cx.listener(Self::begin_export_csv))
                        .child(icon(IconName::Upload, theme.foreground, 14.0))
                        .child(div().text_sm().child("Export")),
                );
        }
        footer = footer.child(
            div()
                .id("drawer-settings")
                .px_2()
                .py_1()
                .rounded_md()
                .bg(theme.surface)
                .hover(|style| style.bg(theme.surface_hover))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx)))
                .child(icon(IconName::Gear, theme.foreground, 16.0)),
        );
        drawer.child(footer)
    }

    /// The Settings page, reached from the drawer footer's gear button: appearance and
    /// file-picker choices (applied immediately and persisted to the global settings file),
    /// then where this workspace's data lives.
    fn keybindings_main(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let rows = self.settings.keybindings.binding_rows();
        let query = self.keybinding_search.trim().to_ascii_lowercase();
        let mut list = div().id("keybindings-list").flex().flex_col().gap_1();
        for (ix, row) in rows.into_iter().enumerate() {
            let action = row.action.to_string();
            let chord = row.chord.to_string();
            let command = row.command_id.unwrap_or("").to_string();
            let hay = format!(
                "{} {} {}",
                action.to_ascii_lowercase(),
                chord.to_ascii_lowercase(),
                command.to_ascii_lowercase()
            );
            if !query.is_empty() && !hay.contains(&query) {
                continue;
            }
            let conflicts = self.settings.keybindings.lookup_by_chord(&row.chord);
            let conflict = conflicts.iter().any(|other| other.id != row.id);
            let is_capture = self.keybinding_capture == Some(row.id);
            let mut line = div()
                .id(("keybinding-row", ix))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(theme.surface);
            line = line.child(div().flex_1().min_w_0().text_sm().child(action.clone()));
            line = line.child(
                div()
                    .w(px(120.))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(if is_capture {
                        "Press keys...".to_string()
                    } else {
                        chord.clone()
                    }),
            );
            if conflict {
                let names: Vec<String> = conflicts
                    .iter()
                    .filter(|other| other.id != row.id)
                    .map(|other| other.action.to_string())
                    .collect();
                line = line.child(
                    div()
                        .text_xs()
                        .text_color(gpui::rgb(0xff6666))
                        .child(format!("Conflicts: {}", names.join(", "))),
                );
            }
            let id = row.id;
            line = line.child(
                div()
                    .id(("keybinding-reset", ix))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(theme.surface_hover)
                    .text_xs()
                    .child("Reset")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reset_keybinding(id, cx);
                    })),
            );
            let id = row.id;
            line = line.child(
                div()
                    .id(("keybinding-capture", ix))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(theme.accent)
                    .text_color(theme.accent_foreground)
                    .text_xs()
                    .child(if is_capture { "Cancel" } else { "Record" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_keybinding_capture(id, cx);
                    })),
            );
            list = list.child(line);
        }

        let scope_label = match self.keybinding_scope {
            sheetah_model::settings::SettingsScope::Global => "Global",
            sheetah_model::settings::SettingsScope::Workspace => "Workspace",
        };
        div()
            .id("keybindings-main")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(div().text_xl().child("Keyboard shortcuts"))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Remappable bindings only. Press Record, then a key chord."),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(button(
                        &theme,
                        "Back to Settings",
                        cx.listener(|this, _, _, cx| {
                            this.open_settings(cx);
                        }),
                    ))
                    .child(button(
                        &theme,
                        &format!("Scope: {scope_label}"),
                        cx.listener(|this, _, _, cx| {
                            this.toggle_keybinding_scope(cx);
                        }),
                    ))
                    .child(button(
                        &theme,
                        "Undo",
                        cx.listener(|this, _, _, cx| {
                            this.undo_global_keybinding(cx);
                        }),
                    ))
                    .child(button(
                        &theme,
                        "Redo",
                        cx.listener(|this, _, _, cx| {
                            this.redo_global_keybinding(cx);
                        }),
                    ))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "Search: {}",
                                if self.keybinding_search.is_empty() {
                                    "(type to filter)"
                                } else {
                                    &self.keybinding_search
                                }
                            )),
                    ),
            )
            .child(list)
    }

    fn settings_main(&self, state: &SpreadsheetState, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();

        let mut appearance_row = div()
            .id("appearance-mode")
            .flex()
            .gap_1()
            .p_1()
            .rounded_md()
            .bg(theme.surface);
        for (ix, mode) in ColorMode::ALL.into_iter().enumerate() {
            let label = mode.label();
            let selected = self.settings.appearance.color_mode == mode;
            let mut segment = div()
                .id(format!("appearance-mode-{ix}"))
                .flex_1()
                .min_w_0()
                .text_center()
                .text_sm()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_appearance_mode(mode, cx);
                }))
                .child(label);
            segment = if selected {
                segment.bg(theme.accent).text_color(theme.accent_foreground)
            } else {
                segment
                    .text_color(theme.muted_foreground)
                    .hover(|style| style.bg(theme.surface_hover))
            };
            appearance_row = appearance_row.child(segment);
        }

        let mut picker_row = div()
            .id("file-picker-mode")
            .flex()
            .gap_1()
            .p_1()
            .rounded_md()
            .bg(theme.surface);
        for (ix, mode) in FilePickerMode::ALL.into_iter().enumerate() {
            let selected = self.settings.files.file_picker == mode;
            let mut segment = div()
                .id(format!("file-picker-mode-{ix}"))
                .flex_1()
                .min_w_0()
                .text_center()
                .text_sm()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_file_picker_mode(mode, cx);
                }))
                .child(mode.label());
            segment = if selected {
                segment.bg(theme.accent).text_color(theme.accent_foreground)
            } else {
                segment
                    .text_color(theme.muted_foreground)
                    .hover(|style| style.bg(theme.surface_hover))
            };
            picker_row = picker_row.child(segment);
        }

        // Theme picker: every shipped palette (plus any dropped into
        // `assets/themes/`) with a preview chip in the candidate's own
        // colors. The list scrolls inside a capped height so the rest of
        // the Settings page stays reachable in short windows.
        let mut theme_list = div()
            .id("theme-picker")
            .flex()
            .flex_col()
            .gap_1()
            .flex_none()
            .h(px(172.))
            .overflow_y_scroll();
        for (ix, (stem, candidate)) in crate::theme::available_themes().into_iter().enumerate() {
            let selected = theme.name == candidate.name;
            let mode_label = candidate.mode.label();
            let swatch = theme_preview_chip(&candidate);
            let mut row = div()
                .id(format!("theme-option-{ix}"))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_theme(stem.clone(), cx);
                }))
                .child(swatch)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .child(candidate.name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(mode_label),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(14.))
                        .text_center()
                        .text_color(theme.accent)
                        .child(if selected { "✓" } else { "" }),
                );
            row = if selected {
                row.bg(theme.selected)
            } else {
                row.hover(|style| style.bg(theme.surface_hover))
            };
            theme_list = theme_list.child(row);
        }

        let database_path = self
            .settings
            .resolve_in_workspace(&self.settings.database.path);
        let vault_path = self
            .settings
            .resolve_in_workspace(&self.settings.notes.vault_path);
        let backend_summary = state
            .backends
            .iter()
            .map(|backend| format!("{} ({})", backend.name, backend.kind))
            .collect::<Vec<_>>()
            .join(", ");
        let database_line = if backend_summary.is_empty() {
            format!("Database: {}", database_path.display())
        } else {
            format!("Database: {} ({backend_summary})", database_path.display())
        };
        let mut storage = div().flex().flex_col().gap_1().text_sm();
        for line in [
            database_line,
            format!("Notes vault: {}", vault_path.display()),
        ] {
            storage = storage.child(div().text_color(theme.muted_foreground).child(line));
        }

        div()
            .id("settings-main")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(app_icon(44.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_xl().child("Sheetah"))
                            .child(
                                div()
                                    .text_sm()
                                    .child("A fast, local-first sheet for notes and data."),
                            ),
                    ),
            )
            .child(div().text_xl().child("Settings"))
            .child(div().text_sm().child("Appearance"))
            .child(appearance_row)
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "Active: {}; a named theme wins over the mode.",
                        theme.name
                    )),
            )
            .child(div().text_sm().child("Theme"))
            .child(theme_list)
            .child(div().text_sm().child("File picker"))
            .child(picker_row)
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("System uses the OS document picker; In-app keeps the typed prompt."),
            )
            .child(div().h(px(1.)).bg(theme.border))
            .child(div().text_sm().child("Keybindings"))
            .child(
                div().text_sm().text_color(theme.muted_foreground).child(
                    "Look up or change hotkeys. Save to device (global) or workspace settings.",
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button(
                        &theme,
                        "Open panel…",
                        cx.listener(|this, _, _, cx| {
                            this.run_command(Command::OpenKeybindingsPanel, cx);
                        }),
                    ))
                    .child(button(
                        &theme,
                        "Look up…",
                        cx.listener(|this, _, _, cx| {
                            this.run_command(Command::BeginMultiStep("keybindings.lookup"), cx);
                        }),
                    ))
                    .child(button(
                        &theme,
                        "Set…",
                        cx.listener(|this, _, _, cx| {
                            this.run_command(Command::BeginMultiStep("keybindings.set"), cx);
                        }),
                    ))
                    .child(button(
                        &theme,
                        "Conflicts",
                        cx.listener(|this, _, _, cx| {
                            this.run_command(Command::ShowKeybindingConflicts, cx);
                        }),
                    )),
            )
            .child({
                let loaded = Settings::load().unwrap_or_default();
                let conflicts = loaded.keybindings.conflicts();
                let conflict_text = if conflicts.is_empty() {
                    "No keybinding conflicts.".to_string()
                } else {
                    conflicts
                        .iter()
                        .map(|c| format!("{}:{} -> {}", c.scope, c.chord, c.actions.join(", ")))
                        .collect::<Vec<_>>()
                        .join("; ")
                };
                let mut list = div().id("keybindings-list").flex().flex_col().gap_1();
                list = list.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(conflict_text),
                );
                for entry in loaded.keybindings.entries() {
                    list = list.child(div().text_sm().child(format!(
                        "{}.{} = {}",
                        entry.scope, entry.action, entry.chord
                    )));
                }
                list
            })
            .child(div().h(px(1.)).bg(theme.border))
            .child(div().text_sm().child("Storage"))
            .child(storage)
            .child(button(
                &theme,
                "Choose vault…",
                cx.listener(Self::choose_vault),
            ))
    }

    /// Apply an appearance mode: swap the active palette now and persist the choice to the
    /// global settings file (a workspace overlay still wins on the next load).
    /// A mode pick clears any named theme, so the segmented control chooses
    /// the default palette for the mode instead of fighting the theme name.
    fn set_appearance_mode(&mut self, mode: ColorMode, cx: &mut Context<Self>) {
        self.settings.appearance.color_mode = mode;
        self.settings.appearance.theme = None;
        crate::theme::init(cx, &self.settings.appearance);
        Settings::update_global(|settings| {
            settings.appearance.color_mode = mode;
            settings.appearance.theme = None;
        });
        cx.notify();
    }

    /// Apply a named theme by stem: swap the active palette now, sync the
    /// color mode to the theme's own mode (so the segmented control agrees),
    /// and persist both to the global settings file. Also the landing spot
    /// for the command palette's `appearance.theme` flow, whose recorded
    /// request the shell picks up after dispatch.
    fn set_theme(&mut self, stem: String, cx: &mut Context<Self>) {
        let Some((_, candidate)) = crate::theme::available_themes()
            .into_iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(&stem))
        else {
            return;
        };
        let mode = candidate.mode;
        self.settings.appearance.theme = Some(stem.clone());
        self.settings.appearance.color_mode = mode;
        crate::theme::init(cx, &self.settings.appearance);
        Settings::update_global(|settings| {
            settings.appearance.theme = Some(stem.clone());
            settings.appearance.color_mode = mode;
        });
        cx.notify();
    }

    /// Pick a new notes vault directory (Settings → Storage): the pick is
    /// persisted to the global settings and the notes session is re-rooted
    /// at it live, restoring the last-opened note by uid when present there.
    fn choose_vault(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = rfd::AsyncFileDialog::new()
                .set_title("Choose notes vault")
                .pick_folder()
                .await
                .map(|file| file.path().to_path_buf());
            if let Some(dir) = picked {
                this.update(cx, |this, cx| {
                    this.apply_vault(dir, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn apply_vault(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        Settings::update_global(|settings| settings.notes.vault_path = dir.clone());
        self.reopen_notes_vault(dir, cx);
    }

    fn reopen_notes_vault(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.settings.notes.vault_path = dir.clone();
        let notes = sheetah_model::frontend::notes_for(
            self.settings.notes.store,
            dir.clone(),
            self.workspace.spreadsheet().active_backend_sync(),
        );
        let notes_handle = notes.clone();
        self.workspace.replace_notes(notes);
        let last_opened = self.settings.notes.last_opened.clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes_handle.open().await;
            if let Some(uid) = last_opened {
                let _ = notes_handle.restore_by_uid(&uid).await;
            }
        });
        self.tree_view = TreeView::new(self.workspace.tree());
        self.watch_vault(dir, cx);
    }

    /// Apply a file-picker mode for this session and persist it globally.
    fn set_file_picker_mode(&mut self, mode: FilePickerMode, cx: &mut Context<Self>) {
        self.settings.files.file_picker = mode;
        Settings::update_global(|settings| settings.files.file_picker = mode);
        cx.notify();
    }

    fn tables_main(
        &self,
        state: Arc<SpreadsheetState>,
        viewport_width_px: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let all_column_widths = state.desired_column_widths();
        let editor_column = state.column_editor.as_ref().map(|editor| editor.column);
        // Horizontal window: render only columns around the selection so wide
        // tables don't build thousands of elements. Budget is in character
        // widths (same unit as desired_column_widths).
        let gutter_px = 32.0;
        let padding_px = 48.0;
        let char_w = self.settings.editor.column_width_per_char.max(1.0);
        let column_budget =
            (((viewport_width_px - gutter_px - padding_px) / char_w).max(20.0) as u16).min(400);
        let (start_col, end_col) = visible_column_range(
            state.selected_column() as usize,
            &all_column_widths
                .iter()
                .map(|w| *w as u16)
                .collect::<Vec<_>>(),
            column_budget,
        );
        let column_widths: Vec<(usize, usize)> = (start_col..end_col)
            .map(|c| (c, all_column_widths.get(c).copied().unwrap_or(8)))
            .collect();

        // Header row: a gutter corner over the row numbers, then button-like headings on a
        // raised surface (the selected column lifts to the hover surface). The heading's name
        // cycles the sort; the `⊂` chip beside it opens a filter draft for the column. Sibling
        // targets, so one click cannot trigger both. The edit pencil shows only on the selected
        // column; the column being edited is inverted. The name renders bold with the effective
        // type and view markers muted after it, so `Amount · text (manual)` scans as one heading.
        // Columns flex to fill the grid width, keeping their desired width as the minimum.
        let mut header = div()
            .id("grid-header")
            .flex()
            .child(div().w(px(32.)).flex_shrink_0());
        for (column, width_chars) in &column_widths {
            let column = *column;
            let column_u32 = column as u32;
            let width = px(*width_chars as f32 * self.settings.editor.column_width_per_char);
            let editing = editor_column == Some(column_u32);
            let chip_color = if editing {
                theme.background
            } else {
                theme.muted_foreground
            };
            let heading = state.column_heading(column_u32);
            let name = state.column_name(column_u32).into_owned();
            let type_part = heading
                .strip_prefix(&name)
                .unwrap_or(&heading)
                .trim_start()
                .to_string();
            let mut header_cell = div()
                .id(format!("column-{column}"))
                .flex_1()
                .min_w(width)
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .border_1()
                .border_color(theme.border)
                .bg(if state.selected_column() == column_u32 {
                    theme.surface_hover
                } else {
                    theme.surface
                })
                .child(
                    div()
                        .id(format!("column-name-{column}"))
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.run_command(Command::CycleSortAt(column_u32), cx);
                        }))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .child(name.clone()),
                        )
                        .child(div().text_xs().text_color(chip_color).child(type_part)),
                )
                .child(
                    div()
                        .id(format!("column-filter-{column}"))
                        .text_xs()
                        .text_color(chip_color)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.run_command(Command::BeginFilterAt(column_u32), cx);
                        }))
                        .child("⊂"),
                );
            if state.selected_column() == column_u32 {
                // The edit pencil shows only on the selected column.
                header_cell = header_cell.child(
                    div()
                        .id(format!("column-edit-{column}"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            // Keep the preselect synchronous: dispatching
                            // SelectCell then BeginColumnEditor separately could
                            // let the editor open on the previous column.
                            let row = this
                                .workspace
                                .spreadsheet()
                                .with_state(|state| state.selected_row());
                            this.workspace.spreadsheet().select_cell(column_u32, row);
                            this.run_command(Command::BeginColumnEditor, cx);
                        }))
                        .child(icon(
                            IconName::Pencil,
                            if editing {
                                theme.background
                            } else {
                                theme.foreground
                            },
                            14.0,
                        )),
                );
            }
            if editing {
                header_cell = header_cell
                    .bg(theme.foreground)
                    .text_color(theme.background);
            }
            header = header.child(header_cell);
        }

        // Body rows: virtualized vertically (uniform_list) and windowed
        // horizontally to the selected column, so huge tables stay responsive.
        // `row_order` is the list of visible rows after sorts and filters;
        // `displayed_cell` maps each display row back to its stored row.
        let total_rows = state.row_order.len();
        let selected_row = state.selected_row() as usize;
        self.grid_scroll_handle.scroll_to_item(
            selected_row.min(total_rows.saturating_sub(1)),
            ScrollStrategy::Nearest,
        );

        let grid_state = state.clone();
        let grid_theme = theme.clone();
        let grid_columns = column_widths.clone();
        let char_w = self.settings.editor.column_width_per_char;
        let rows_list = uniform_list(
            "grid-rows",
            total_rows,
            cx.processor(move |_this, range: std::ops::Range<usize>, _window, _cx| {
                range
                    .map(|row| {
                        let row_u32 = row as u32;
                        let gutter_color = if row_u32 == grid_state.selected_row() {
                            grid_theme.foreground
                        } else {
                            grid_theme.muted_foreground
                        };
                        let mut row_element = div().flex().child(
                            div()
                                .w(px(32.))
                                .h(px(28.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .text_color(gutter_color)
                                .child(format!("{}", row + 1)),
                        );
                        for (column, width_chars) in &grid_columns {
                            let column_u32 = *column as u32;
                            let width = px(*width_chars as f32 * char_w);
                            let selected = grid_state.is_selected(column_u32, row_u32);
                            let text = grid_state.displayed_cell(column_u32, row_u32);
                            let mut cell = div()
                                .id(format!("cell-{column}-{row}"))
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    _cx.listener(move |this: &mut Self, _, _, cx| {
                                        this.run_command(
                                            Command::SelectCell {
                                                column: column_u32,
                                                row: row_u32,
                                            },
                                            cx,
                                        );
                                    }),
                                )
                                .flex_1()
                                .min_w(width)
                                .h(px(28.))
                                .px_2()
                                .border_1()
                                .border_color(grid_theme.border)
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .text_sm()
                                .child(markdown_cell_text(
                                    grid_state.as_ref(),
                                    column_u32,
                                    text,
                                    &grid_theme,
                                ));
                            cell = match grid_cell_alignment(
                                grid_state
                                    .column_schema(column_u32)
                                    .map(|schema| schema.kind),
                            ) {
                                ColumnAlignment::Right => cell.justify_end(),
                                ColumnAlignment::Center => cell.justify_center(),
                                ColumnAlignment::Left | ColumnAlignment::None => {
                                    cell.justify_start()
                                }
                            };
                            if selected {
                                cell = cell
                                    .bg(grid_theme.accent)
                                    .text_color(grid_theme.accent_foreground);
                            }
                            row_element = row_element.child(cell);
                        }
                        row_element
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.grid_scroll_handle)
        .flex_1()
        .min_h_0();

        // An add-row affordance at the grid's own edge, so growing the sheet is discoverable
        // where the empty space below the last row otherwise reads as dead canvas.
        let add_row = div()
            .flex()
            .child(div().w(px(32.)).flex_shrink_0())
            .child(ghost_button(
                &theme,
                "grid-add-row",
                "+ Add row",
                cx.listener(Self::add_row),
            ));

        // The column editor sits directly under the header, as on Parallax: heading, name
        // field, type dropdown, Save/Cancel.
        let editor_panel = state.column_editor.clone().map(|editor| {
            let dropdown_label = column_type_dropdown_label(&editor, self.column_dropdown_open);
            let mut panel = div()
                .relative()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.editor_background)
                .child(
                    div()
                        .text_sm()
                        .child(column_editor_heading(state.as_ref(), &editor)),
                )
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
                                .border_color(theme.border)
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
                                .border_color(theme.border)
                                .cursor_pointer()
                                .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                                    this.column_dropdown_open = !this.column_dropdown_open;
                                    cx.notify();
                                }))
                                .child(dropdown_label),
                        ),
                );
            if self.column_dropdown_open {
                // The list scrolls inside a capped height so the editor panel (and its
                // Save/Cancel row) stays within the window below the toolbar.
                panel = panel.child(
                    div()
                        .id("column-type-list")
                        .ml(px(56.))
                        .max_h(px(176.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .p_1()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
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
                                        this.column_dropdown_open = false;
                                        this.run_command(
                                            Command::SelectColumnEditorKindAt(index),
                                            cx,
                                        );
                                    }))
                                    .child(if selected {
                                        format!("✓ {}", kind.label())
                                    } else {
                                        kind.label()
                                    });
                                if selected {
                                    option =
                                        option.bg(theme.accent).text_color(theme.accent_foreground);
                                } else {
                                    option = option.hover(|style| style.bg(theme.surface_hover));
                                }
                                option
                            },
                        )),
                );
            }
            panel = panel.child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(primary_icon_button(
                        &theme,
                        "Save",
                        Some(IconName::Save),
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
            panel
        });

        // Transient lines (filter draft, rename, path prompt) render above the
        // toolbar; the toolbar panel itself is built after
        // them and sits directly above the grid header.
        let mut stack = div().flex().flex_col().gap_2();
        if let Some(line) = filter_draft_line(state.as_ref()) {
            stack = stack.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(line),
            );
        }
        if state.renaming {
            stack = stack.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("rename-draft")
                            .flex_1()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.border)
                            .child(format!("{}▏", state.rename_draft)),
                    )
                    .child(ghost_button(
                        &theme,
                        "rename-save",
                        "Save",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(Command::Commit, cx);
                        }),
                    ))
                    .child(ghost_button(
                        &theme,
                        "rename-cancel",
                        "Cancel",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(Command::Cancel, cx);
                        }),
                    )),
            );
        }
        if state.path_prompt.is_some() {
            stack = stack.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("path-draft")
                            .flex_1()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.border)
                            .child(state.path_prompt_label().unwrap_or_default()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Enter confirm · Esc cancel"),
                    ),
            );
        }
        let address = selected_cell_address(state.as_ref());
        let nav_button = |label: &'static str,
                          id: &'static str,
                          columns: i32,
                          rows_delta: i32,
                          cx: &mut Context<Self>|
         -> Stateful<Div> {
            ghost_button(
                &theme,
                id,
                label,
                cx.listener(move |this: &mut Self, _, _, cx| {
                    this.run_command(
                        Command::MoveSelection {
                            columns,
                            rows: rows_delta,
                        },
                        cx,
                    );
                }),
            )
        };
        // Toolbar panel above the grid: the primary structure commands share their row with
        // the selection address and its navigation pad (right-aligned, wrapping below on
        // narrow windows); the quieter structural edits wrap on the second row.
        let toolbar = div()
            .id("grid-toolbar")
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.editor_background)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(icon_button(
                        &theme,
                        "Row",
                        Some(IconName::RowPlus),
                        cx.listener(Self::add_row),
                    ))
                    .child(icon_button(
                        &theme,
                        "Column",
                        Some(IconName::ColumnPlus),
                        cx.listener(Self::add_column),
                    ))
                    .child(icon_button(
                        &theme,
                        "Save",
                        Some(IconName::Save),
                        cx.listener(Self::save),
                    ))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("cell-address")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(theme.surface)
                            .text_sm()
                            .child(address),
                    )
                    .child(nav_button("◀", "nav-left", -1, 0, cx))
                    .child(nav_button("▲", "nav-up", 0, -1, cx))
                    .child(nav_button("▼", "nav-down", 0, 1, cx))
                    .child(nav_button("▶", "nav-right", 1, 0, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(ghost_icon_button(
                        &theme,
                        "insert-row",
                        "Insert row",
                        Some(IconName::RowInsert),
                        cx.listener(|this: &mut Self, _, _, cx| this.insert_row_at(cx)),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "insert-column",
                        "Insert column",
                        Some(IconName::ColumnInsert),
                        cx.listener(|this: &mut Self, _, _, cx| this.insert_column_at(cx)),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "replace-open",
                        "Replace",
                        Some(IconName::Search),
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.replace_focus = ReplaceField::Query;
                            this.run_command(Command::BeginReplace, cx);
                        }),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "delete-row",
                        "Delete row",
                        Some(IconName::RowDelete),
                        cx.listener(|this: &mut Self, _, _, cx| this.delete_row(cx)),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "delete-column",
                        "Delete column",
                        Some(IconName::ColumnDelete),
                        cx.listener(|this: &mut Self, _, _, cx| this.delete_selected_column(cx)),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "move-column-left",
                        "Move col",
                        Some(IconName::MoveColumnLeft),
                        cx.listener(|this: &mut Self, _, _, cx| this.move_column_by(-1, cx)),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "move-column-right",
                        "Move col",
                        Some(IconName::MoveColumnRight),
                        cx.listener(|this: &mut Self, _, _, cx| this.move_column_by(1, cx)),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "import-csv",
                        "Import CSV",
                        Some(IconName::Download),
                        cx.listener(Self::begin_import_csv),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "export-csv",
                        "Export CSV",
                        Some(IconName::Upload),
                        cx.listener(Self::begin_export_csv),
                    ))
                    .child(ghost_icon_button(
                        &theme,
                        "random-table",
                        "Random table",
                        Some(IconName::Dice),
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(
                                Command::RandomTable {
                                    exclude: Vec::new(),
                                },
                                cx,
                            );
                        }),
                    )),
            );

        div()
            .id("tables-main")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(stack)
            // While the column editor is open it takes the space the toolbar would,
            // keeping its Save/Cancel row in view instead of pushing it off-window.
            .children((state.column_editor.is_none()).then_some(toolbar))
            .child(header)
            .children(editor_panel)
            .child(rows_list)
            .child(add_row)
    }

    /// The command palette sheet: ranked entries first (scrolling), the query field below
    /// them, Parallax-style. The highlighted row is inverted and runnable by click as well
    /// as by Enter.
    fn command_palette_panel(
        &self,
        palette: &CommandPalette,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut rows: Vec<AnyElement> = Vec::new();
        if palette.entries.is_empty() {
            rows.push(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No matching commands")
                    .into_any_element(),
            );
        } else {
            // With an empty query, pinned then recent commands lead (shared ordering
            // with Parallax); a typed query uses the session's ranking as-is.
            let ordered: Vec<usize> = if palette.query.is_empty() {
                ordered_entry_indexes(
                    &palette.entries,
                    &self.pinned_commands,
                    &self.recent_commands,
                )
            } else {
                (0..palette.entries.len()).collect()
            };
            for index in ordered {
                let entry = &palette.entries[index];
                let entry_id = entry.id;
                let is_pinned = self.pinned_commands.contains(&entry_id);
                let mut row = div()
                    .id(format!("command-{}", entry.id))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .child(
                        div()
                            .id(format!("command-run-{index}"))
                            .flex_1()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                                this.run_command(Command::RunPaletteEntryAt(index), cx);
                            }))
                            .child(entry.label),
                    )
                    .child(
                        div()
                            .id(format!("command-pin-{index}"))
                            .text_sm()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                                toggle_pin(&mut this.pinned_commands, entry_id);
                                cx.notify();
                            }))
                            .child(if is_pinned { "★" } else { "☆" }),
                    );
                row = if index == palette.selected {
                    row.bg(theme.accent).text_color(theme.accent_foreground)
                } else {
                    row.hover(|style| style.bg(theme.surface_hover))
                };
                rows.push(row.into_any_element());
            }
        }
        div()
            .id("command-palette")
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.editor_background)
            .max_h(px(320.))
            .child(
                div()
                    .id("command-palette-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows),
            )
            .child(
                div()
                    .id("command-palette-query")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(theme.border)
                    .child(format!("> {}", palette.query)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Type to filter · ↑↓ choose · Enter run · Esc close"),
            )
    }

    /// One step of a multi-step command as a sheet: the prompt, the filtered choices
    /// (clickable as well as Enter-runnable), and the typed draft field at the bottom.
    fn command_step_panel(
        &self,
        step: &CommandStep,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut rows: Vec<AnyElement> = Vec::new();
        if !step.free_text {
            let options = step.filtered_options();
            if options.is_empty() {
                rows.push(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("No matching choices")
                        .into_any_element(),
                );
            } else {
                // Theme answers carry a live preview chip in the normal
                // dropdown rows (the Switch theme… flow): resolve each
                // option stem to its palette once for the whole panel.
                let theme_candidates = if step.flow_id == "appearance.theme" {
                    crate::theme::available_themes()
                } else {
                    Vec::new()
                };
                for (index, option) in options.iter().enumerate() {
                    let preview = theme_candidates
                        .iter()
                        .find(|(stem, _)| stem.eq_ignore_ascii_case(&option.value))
                        .map(|(_, candidate)| candidate);
                    let mut row = div()
                        .id(format!("command-step-option-{index}"))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                            this.run_command(Command::RunCommandStepOptionAt(index), cx);
                        }));
                    row = match preview {
                        Some(candidate) => row
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(theme_preview_chip(candidate))
                            .child(div().flex_1().min_w_0().child(option.label.clone())),
                        None => row.child(option.label.clone()),
                    };
                    row = if index == step.selected {
                        row.bg(theme.accent).text_color(theme.accent_foreground)
                    } else {
                        row.hover(|style| style.bg(theme.surface_hover))
                    };
                    rows.push(row.into_any_element());
                }
            }
        }
        div()
            .id("command-step")
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.editor_background)
            .max_h(px(320.))
            .child(
                div()
                    .text_sm()
                    .px_2()
                    .py_1()
                    .child(format!("{}: {}", step.title, step.prompt)),
            )
            .child(
                div()
                    .id("command-step-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows),
            )
            .child(
                div()
                    .id("command-step-draft")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(theme.border)
                    .child(format!("> {}", step.draft)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Type to answer/filter · ↑↓ choose · Enter next · Esc cancel"),
            )
    }

    /// Replace bar: query/replacement inputs and controls wired to replace commands.
    fn replace_panel(
        &self,
        state: &SpreadsheetState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let replace = state
            .replace
            .as_ref()
            .expect("replace panel requires open replace");
        let query_focused = self.replace_focus == ReplaceField::Query;
        let repl_focused = self.replace_focus == ReplaceField::Replacement;
        let field = |id: &'static str,
                     label: &'static str,
                     value: &str,
                     focused: bool,
                     target: ReplaceField,
                     cx: &mut Context<Self>| {
            let mut box_style = div()
                .id(id)
                .flex_1()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(if focused { theme.accent } else { theme.border })
                .bg(theme.editor_background)
                .cursor_text()
                .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                    this.replace_focus = target;
                    cx.notify();
                }))
                .child(if focused {
                    format!("{value}▏")
                } else if value.is_empty() {
                    label.to_string()
                } else {
                    value.to_string()
                });
            if !focused && value.is_empty() {
                box_style = box_style.text_color(theme.muted_foreground);
            }
            box_style
        };

        let scope_button = |id: &'static str,
                            label: &'static str,
                            scope: ReplaceScope,
                            active: bool,
                            cx: &mut Context<Self>| {
            let mut b = div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_sm()
                .text_sm()
                .cursor_pointer()
                .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                    this.run_command(Command::ReplaceSetScope(scope), cx);
                }))
                .child(label);
            b = if active {
                b.bg(theme.accent).text_color(theme.accent_foreground)
            } else {
                b.text_color(theme.muted_foreground)
                    .hover(|s| s.bg(theme.surface_hover).text_color(theme.foreground))
            };
            b
        };
        let mode_button = |id: &'static str,
                           label: &'static str,
                           mode: ReplaceMode,
                           active: bool,
                           cx: &mut Context<Self>| {
            let mut b = div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_sm()
                .text_sm()
                .cursor_pointer()
                .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                    this.run_command(Command::ReplaceSetMode(mode), cx);
                }))
                .child(label);
            b = if active {
                b.bg(theme.accent).text_color(theme.accent_foreground)
            } else {
                b.text_color(theme.muted_foreground)
                    .hover(|s| s.bg(theme.surface_hover).text_color(theme.foreground))
            };
            b
        };

        let capture_on = replace.regex_capture_groups;
        let capture_btn = {
            let mut b = div()
                .id("replace-capture-toggle")
                .px_2()
                .py_1()
                .rounded_sm()
                .text_sm()
                .cursor_pointer()
                .on_click(cx.listener(|this: &mut Self, _, _, cx| {
                    this.run_command(Command::ReplaceToggleCaptureGroups, cx);
                }))
                .child(if capture_on {
                    "$1 capture: on"
                } else {
                    "$1 capture: off"
                });
            b = if capture_on {
                b.bg(theme.accent).text_color(theme.accent_foreground)
            } else {
                b.text_color(theme.muted_foreground)
                    .hover(|s| s.bg(theme.surface_hover).text_color(theme.foreground))
            };
            b
        };

        div()
            .id("replace-bar")
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.editor_background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().w(px(80.)).child("Find"))
                    .child(field(
                        "replace-query",
                        "Query (text or /regex/)",
                        &replace.query,
                        query_focused,
                        ReplaceField::Query,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().w(px(80.)).child("Replace"))
                    .child(field(
                        "replace-replacement",
                        "Replacement",
                        &replace.replacement,
                        repl_focused,
                        ReplaceField::Replacement,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Scope:"),
                    )
                    .child(scope_button(
                        "replace-scope-next",
                        "Next",
                        ReplaceScope::Next,
                        replace.scope == ReplaceScope::Next,
                        cx,
                    ))
                    .child(scope_button(
                        "replace-scope-table",
                        "Table",
                        ReplaceScope::Table,
                        replace.scope == ReplaceScope::Table,
                        cx,
                    ))
                    .child(scope_button(
                        "replace-scope-workspace",
                        "Workspace DB",
                        ReplaceScope::Workspace,
                        replace.scope == ReplaceScope::Workspace,
                        cx,
                    ))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Mode:"),
                    )
                    .child(mode_button(
                        "replace-mode-values",
                        "Values",
                        ReplaceMode::Values,
                        replace.mode == ReplaceMode::Values,
                        cx,
                    ))
                    .child(mode_button(
                        "replace-mode-formulas",
                        "Formulas",
                        ReplaceMode::Formulas,
                        replace.mode == ReplaceMode::Formulas,
                        cx,
                    ))
                    .child(mode_button(
                        "replace-mode-both",
                        "Both",
                        ReplaceMode::Both,
                        replace.mode == ReplaceMode::Both,
                        cx,
                    ))
                    .child(capture_btn),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(ghost_button(
                        theme,
                        "replace-find-next",
                        "Find next",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(Command::ReplaceFindNext, cx);
                        }),
                    ))
                    .child(ghost_button(
                        theme,
                        "replace-current",
                        "Replace",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(Command::ReplaceCurrent, cx);
                        }),
                    ))
                    .child(ghost_button(
                        theme,
                        "replace-skip",
                        "Skip",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(Command::ReplaceSkip, cx);
                        }),
                    ))
                    .child(ghost_button(
                        theme,
                        "replace-all",
                        "Replace all",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(Command::ReplaceAll, cx);
                        }),
                    ))
                    .child(ghost_button(
                        theme,
                        "replace-close",
                        "Close",
                        cx.listener(|this: &mut Self, _, _, cx| {
                            this.run_command(Command::ReplaceClose, cx);
                        }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{} · {} match(es)",
                                replace.status, replace.match_count
                            )),
                    ),
            )
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                "Type to edit focused field · Tab switch field · Enter find next · Esc close",
            ))
    }

    fn notes_main(&self, state: &NotesState, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        // The note reads in a centred measure column (properties card, scrolling
        // document, and the fixed action bar share its width), so long lines stay
        // readable and the actions never sit under overflowing content.
        let main = div()
            .id("notes-main")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(620.))
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(self.note_properties_panel(state, &theme, cx))
                            .child(if state.show_trash {
                                self.notes_trash_panel(state, &theme, cx)
                            } else {
                                div()
                            })
                            .child(self.live_note_pane(state, &theme, cx))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(primary_icon_button(
                                        &theme,
                                        "Save",
                                        Some(IconName::Save),
                                        cx.listener(|this: &mut Self, _, _, cx| this.save_note(cx)),
                                    ))
                                    .child(icon_button(
                                        &theme,
                                        "Delete",
                                        Some(IconName::Trash),
                                        cx.listener(|this: &mut Self, _, _, cx| {
                                            this.delete_selected_note(cx);
                                        }),
                                    ))
                                    .child(icon_button(
                                        &theme,
                                        "Search",
                                        Some(IconName::Search),
                                        cx.listener(|this: &mut Self, _, _, cx| {
                                            this.begin_search(cx)
                                        }),
                                    ))
                                    .child(icon_button(
                                        &theme,
                                        "Random",
                                        Some(IconName::Dice),
                                        cx.listener(|this: &mut Self, _, _, cx| {
                                            this.open_random_note(cx)
                                        }),
                                    ))
                                    .child(icon_button(
                                        &theme,
                                        "Bookmark",
                                        Some(IconName::Bookmark),
                                        cx.listener(|this: &mut Self, _, _, cx| {
                                            this.toggle_bookmark(cx);
                                        }),
                                    ))
                                    .child(icon_button(
                                        &theme,
                                        "Pin",
                                        Some(IconName::Pin),
                                        cx.listener(|this: &mut Self, _, _, cx| {
                                            this.toggle_pin(cx);
                                        }),
                                    ))
                                    .child(icon_button(
                                        &theme,
                                        "Trash",
                                        Some(IconName::Trash),
                                        cx.listener(|this: &mut Self, _, _, cx| {
                                            this.show_notes_trash(cx)
                                        }),
                                    )),
                            ),
                    ),
            );
        main
    }

    /// The quick switcher / full-text find sheet: ranked results first, the query field at
    /// the bottom (Parallax palette style), rendered over the notes view.
    fn note_search_panel(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let placeholder = search_placeholder(state);
        let mut rows = Vec::new();
        if state.search_results.is_empty() {
            let message = search_empty_message(state);
            rows.push(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(message)
                    .into_any_element(),
            );
        } else {
            for (index, hit) in state.search_results.iter().enumerate() {
                let id = hit.id.clone();
                let selected = index == state.search_selected;
                let detail = search_hit_detail(hit);
                let mut row = div()
                    .id(format!("note-search-result-{}", hit.id))
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                        this.workspace.notes().cancel_search();
                        this.select_note(id.clone(), cx);
                    }))
                    .child(div().child(hit.title.clone()));
                if !detail.is_empty() {
                    row = row.child(
                        div()
                            .text_sm()
                            .text_color(if selected {
                                theme.accent_foreground
                            } else {
                                theme.muted_foreground
                            })
                            .child(detail),
                    );
                }
                row = if selected {
                    row.bg(theme.accent).text_color(theme.accent_foreground)
                } else {
                    row.hover(|style| style.bg(theme.surface_hover))
                };
                rows.push(row.into_any_element());
            }
        }
        div()
            .id("note-search")
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.editor_background)
            .max_h(px(320.))
            .child(
                div()
                    .id("note-search-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows),
            )
            .child(
                div()
                    .id("note-search-query")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(theme.border)
                    .child(icon(IconName::Search, theme.muted_foreground, 12.0))
                    .child(if state.search_query.is_empty() {
                        placeholder.to_string()
                    } else {
                        state.search_query.clone()
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Enter open · ↑↓ move · Esc close"),
            )
    }

    /// The one notes surface (live preview): pretty-rendered body lines
    /// everywhere except the cursor/selection lines, which render as raw
    /// source with the block cursor. Clicking a pretty line places the
    /// cursor there (the line flips to source); clicking a pretty link
    /// follows it. There is no separate display/edit mode.
    fn live_note_pane(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let offset = state.body_line_offset();
        let active = state.active_line_range();
        let draft_lines: Vec<&str> = state.draft.split('\n').collect();
        // Selection range and per-line char starts are recomputed here once
        // per frame; editor lines used to rescan the whole draft for each.
        let selection = state
            .selection_anchor
            .map(|anchor| selection_range(&state.draft, anchor, state.cursor));
        let mut line_starts: Vec<usize> = Vec::with_capacity(draft_lines.len());
        let mut next_start = 0usize;
        for raw in &draft_lines {
            line_starts.push(next_start);
            next_start += raw.chars().count() + 1;
        }
        let document = render_markdown_cached(state.draft_body());
        let mut lines: Vec<AnyElement> = Vec::new();
        for line in document.lines.iter().cloned() {
            let draft_line = offset + line.source_line;
            if active.contains(&draft_line) {
                let raw = draft_lines.get(draft_line).copied().unwrap_or("");
                let line_start = line_starts.get(draft_line).copied().unwrap_or(next_start);
                lines.push(self.editor_line_element(
                    state,
                    draft_line,
                    raw,
                    (selection.clone(), line_start),
                    theme,
                    cx,
                ));
            } else if let Some(task) = line.task {
                let pretty = self.task_line_element(line, task, theme, state, cx);
                lines.push(self.live_line_click(pretty, draft_line, cx));
            } else {
                let pretty = self.live_pretty_line(line, theme, state, cx);
                lines.push(self.live_line_click(pretty, draft_line, cx));
            }
        }
        // The document scrolls inside its own region: tall notes (and embeds) can
        // never overflow onto the properties card or the action bar below.
        div()
            .id("note-body-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .child(div().id("note-body").flex().flex_col().children(lines))
    }

    /// One raw source line with selection highlight and block cursor;
    /// clicking places the cursor on it.
    fn editor_line_element(
        &self,
        state: &NotesState,
        line_index: usize,
        line: &str,
        // (selection range, line's char start), computed once per frame by
        // `live_note_pane` instead of rescanning the draft per active line.
        selection_and_start: (Option<std::ops::Range<usize>>, usize),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (selection, line_start) = selection_and_start;
        let cursor_column = (state.cursor.line == line_index).then_some(state.cursor.column);
        let mut element = div()
            .id(format!("editor-line-{line_index}"))
            .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                this.workspace.notes().ensure_editing();
                this.workspace.notes().cursor_to_line(line_index);
                cx.notify();
            }))
            .child(
                StyledText::new(line.to_owned()).with_highlights(editor_line_highlights(
                    line,
                    line_start,
                    selection,
                    cursor_column,
                    theme,
                )),
            );
        if line.is_empty() {
            element = element.h(px(22.));
        }
        element.into_any_element()
    }

    /// Wrap a pretty line so clicking it places the cursor on its source line.
    fn live_line_click(
        &self,
        element: AnyElement,
        draft_line: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(format!("note-live-line-{draft_line}"))
            .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                this.workspace.notes().ensure_editing();
                this.workspace.notes().cursor_to_line(draft_line);
                cx.notify();
            }))
            .child(element)
            .into_any_element()
    }

    /// A pretty body line. Lines carrying followable note links (and no
    /// image embeds) render span-by-span so links are clickable; everything
    /// else uses the shared embed-aware renderer.
    fn live_pretty_line(
        &self,
        line: MarkdownLine,
        theme: &Theme,
        state: &NotesState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let followable =
            |span: &MarkdownSpan| span.link.as_deref().is_some_and(followable_note_link_dest);
        if line.spans.iter().any(|span| span.image.is_some())
            || !line.spans.iter().any(followable)
            || !matches!(
                line.kind,
                MarkdownLineKind::Paragraph | MarkdownLineKind::ListItem
            )
        {
            return note_line_element(line, theme, Some(state), true);
        }
        let mut row = div().flex().flex_wrap().items_center();
        if !line.prefix.is_empty() {
            row = row.child(div().child(line.prefix.clone()));
        }
        for (span_index, span) in line.spans.iter().enumerate() {
            let mut element = div()
                .id(format!("note-link-{}-{span_index}", line.source_line))
                .child(span.text.clone());
            if span.style.contains(InlineStyle::BOLD) {
                element = element.font_weight(FontWeight::BOLD);
            }
            if span.style.contains(InlineStyle::ITALIC) {
                element = element.italic();
            }
            if span.style.contains(InlineStyle::STRIKETHROUGH) {
                element = element.line_through();
            }
            if span.style.contains(InlineStyle::CODE) {
                element = element.bg(theme.code_background);
            }
            if span.style.contains(InlineStyle::LINK) || span.style.contains(InlineStyle::IMAGE) {
                element = element.underline().text_color(theme.link);
            }
            if let Some(dest) = span.link.as_deref() {
                let target = dest.to_string();
                if dest.starts_with("http://") || dest.starts_with("https://") {
                    element = element.cursor_pointer().on_click(cx.listener(
                        move |_this: &mut Self, _, _, cx| {
                            cx.stop_propagation();
                            cx.open_url(&target);
                        },
                    ));
                } else if followable_note_link_dest(dest) {
                    element = element.cursor_pointer().on_click(cx.listener(
                        move |this: &mut Self, _, _, cx| {
                            cx.stop_propagation();
                            this.follow_note_link(target.clone(), cx);
                        },
                    ));
                }
            }
            row = row.child(element);
        }
        row.into_any_element()
    }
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
        .iter()
        .cloned()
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
        source_line: line.source_line,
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
            source_line: pending.source_line,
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
            source_line: 0,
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

/// How a grid cell's content aligns, from the column's effective kind: numbers and dates
/// right (so digit columns scan down their edges), booleans centred, everything else left.
/// `ColumnAlignment` is the shared vocabulary the Markdown table renderer already uses.
/// Visible column window around `selected`, using character widths as the budget unit.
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
    (start, end)
}

fn grid_cell_alignment(kind: Option<ColumnKind>) -> ColumnAlignment {
    match kind {
        Some(ColumnKind::Number(_) | ColumnKind::Date) => ColumnAlignment::Right,
        Some(ColumnKind::Bool) => ColumnAlignment::Center,
        _ => ColumnAlignment::Left,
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

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenshotState {
    Default,
    Editor,
    Notes,
    NotesEditing,
    NotesQuickSwitch,
    NotesSearch,
    NotesTrash,
    SortAscending,
    SortDescending,
    FilterDraft,
    Formula,
    CsvPathPrompt,
    CommandPalette,
    SettingsPage,
    RipAndTearTheme,
    BurgundyTheme,
    ThemePicker,
    ReplaceBar,
    KeybindingsPanel,
}

#[cfg(test)]
fn screenshot_state(value: &str) -> ScreenshotState {
    match value {
        "editor" => ScreenshotState::Editor,
        "notes" => ScreenshotState::Notes,
        "notes-editing" => ScreenshotState::NotesEditing,
        "notes-quick-switch" => ScreenshotState::NotesQuickSwitch,
        "notes-search" => ScreenshotState::NotesSearch,
        "notes-trash" => ScreenshotState::NotesTrash,
        "sort" => ScreenshotState::SortAscending,
        "sort-desc" => ScreenshotState::SortDescending,
        "filter-draft" => ScreenshotState::FilterDraft,
        "formula" => ScreenshotState::Formula,
        "csv-path-prompt" => ScreenshotState::CsvPathPrompt,
        "command-palette" => ScreenshotState::CommandPalette,
        "settings" => ScreenshotState::SettingsPage,
        "theme-rip-and-tear" => ScreenshotState::RipAndTearTheme,
        "theme-burgundy" => ScreenshotState::BurgundyTheme,
        "theme-picker" => ScreenshotState::ThemePicker,
        "keybindings" => ScreenshotState::KeybindingsPanel,
        _ => ScreenshotState::Default,
    }
}

/// Seed a throwaway notes directory for the notes screenshot: notes that link to each
/// other and include an unlinked mention + headings so the sidebar shows links, backlinks,
/// unlinked mentions, and the outline.
#[cfg(test)]
fn seed_notes_screenshot_dir() -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("sheetah-notes-screenshot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create notes screenshot directory");
    std::fs::write(
        root.join("spring-trip.md"),
        "---\ntitle: Spring Trip\ntags: [travel, photo]\naliases: [Falls]\nuid: 11111111-1111-4111-8111-111111111111\n---\n\n# Spring Trip\n\nPacking for the falls. See [[Packing|the full list]]; the ~~old plan~~ is cancelled.\n\n## Checklist\n\n- [ ] Tent and sleeping bag\n- [x] Camera *and* a spare battery\n\n## Gear\n\n| Item | Qty |\n| :--- | --: |\n| Tent | 2 |\n| Stove | 10 |\n\nPacked ![[map.png]] for the trail.\n\n## Embedded\n\n![[Packing]]\n\n```text\nroute: falls -> basecamp\n```\n",
    )
    .expect("seed spring trip note");
    std::fs::write(
        root.join("packing.md"),
        "---\ntitle: Packing\ntags: [travel]\nuid: 22222222-2222-4222-8222-222222222222\n---\n\nSee [[Spring Trip]] for the itinerary.\n",
    )
    .expect("seed packing note");
    std::fs::write(
        root.join("ideas.md"),
        "---\ntitle: Ideas\ntags: [travel]\nuid: 33333333-3333-4333-8333-333333333333\n---\n\nMaybe revisit Spring Trip next year.\n",
    )
    .expect("seed ideas note");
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

/// A theme preview chip: an `Aa` swatch in the candidate palette's own
/// background/foreground/border, plus a dot in its accent (the signature
/// color that distinguishes otherwise-similar dark themes). Shared by the
/// Settings theme picker and the Switch theme… dropdown rows.
fn theme_preview_chip(candidate: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .flex_none()
                .w(px(30.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_1()
                .border_color(candidate.border)
                .bg(candidate.background)
                .text_color(candidate.foreground)
                .text_xs()
                .child("Aa"),
        )
        .child(
            div()
                .flex_none()
                .w(px(6.))
                .h(px(6.))
                .rounded_sm()
                .bg(candidate.accent),
        )
}

fn button(
    theme: &Theme,
    label: impl Into<String>,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    icon_button(theme, label, None, listener)
}

/// A `button` with a leading icon for common actions (add row/column, save,
/// delete, search): the icon is tinted to the surrounding text colour.
fn icon_button(
    theme: &Theme,
    label: impl Into<String>,
    icon_name: Option<IconName>,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    let mut element = div()
        .id(label.clone())
        .flex()
        .items_center()
        .gap_1()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(theme.surface)
        .hover(|style| style.bg(theme.surface_hover))
        .cursor_pointer()
        .on_click(listener);
    if let Some(name) = icon_name {
        element = element.child(icon(name, theme.foreground, 14.0));
    }
    element.child(label)
}

/// The primary action in a form: the owned accent fill (see `docs/branding.md`),
/// reserved for the one button that commits, unlike the quiet `button` chrome,
/// with a leading icon tinted to the on-accent colour.
fn primary_icon_button(
    theme: &Theme,
    label: impl Into<String>,
    icon_name: Option<IconName>,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = label.into();
    let mut element = div()
        .id(label.clone())
        .flex()
        .items_center()
        .gap_1()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(theme.accent)
        .text_color(theme.accent_foreground)
        .font_weight(FontWeight::BOLD)
        .cursor_pointer()
        .on_click(listener);
    if let Some(name) = icon_name {
        element = element.child(icon(name, theme.accent_foreground, 14.0));
    }
    element.child(label)
}

/// A quiet text button for the sheet's secondary structural row: no fill until hovered.
fn ghost_button(
    theme: &Theme,
    id: &'static str,
    label: impl Into<String>,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    ghost_icon_button(theme, id, label, None, listener)
}

/// A `ghost_button` with a leading icon for the secondary structural actions.
fn ghost_icon_button(
    theme: &Theme,
    id: &'static str,
    label: impl Into<String>,
    icon_name: Option<IconName>,
    listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let mut element = div()
        .id(id)
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_sm()
        .text_sm()
        .text_color(theme.muted_foreground)
        .hover(|style| style.bg(theme.surface_hover).text_color(theme.foreground))
        .cursor_pointer()
        .on_click(listener);
    if let Some(name) = icon_name {
        element = element.child(icon(name, theme.muted_foreground, 14.0));
    }
    element.child(label.into())
}

fn field_label(theme: &Theme, label: &'static str) -> impl IntoElement {
    div()
        .w(px(48.))
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(label)
}

/// The selected note's document as one live surface: the body pretty-rendered
/// with clickable task checkboxes and links, except the cursor/selection
/// lines, which show source (see `live_note_pane`). Frontmatter stays in the
/// properties panel above it.
impl SheetahApp {
    fn notes_trash_panel(&self, state: &NotesState, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let mut col = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface);
        col = col.child(
            div()
                .flex()
                .gap_2()
                .child(div().child("Trash"))
                .child(icon_button(
                    theme,
                    "Close",
                    None,
                    cx.listener(|this: &mut Self, _, _, cx| this.hide_notes_trash(cx)),
                ))
                .child(icon_button(
                    theme,
                    "Restore",
                    None,
                    cx.listener(|this: &mut Self, _, _, cx| this.restore_selected_trash(cx)),
                ))
                .child(icon_button(
                    theme,
                    "Purge",
                    None,
                    cx.listener(|this: &mut Self, _, _, cx| this.purge_selected_trash(cx)),
                ))
                .child(icon_button(
                    theme,
                    "Purge all",
                    None,
                    cx.listener(|this: &mut Self, _, _, cx| this.purge_all_trash(cx)),
                )),
        );
        if state.trash.is_empty() {
            col = col.child(div().child("Trash is empty."));
        } else {
            for (i, entry) in state.trash.iter().enumerate() {
                let name = entry.note_name.clone().unwrap_or_else(|| "?".to_owned());
                let title = entry.title.clone().unwrap_or_default();
                let selected = i == state.trash_selected;
                let label = format!("{} {}  {}", if selected { ">" } else { " " }, name, title);
                let mut row = div()
                    .id(("trash-row", i))
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this: &mut Self, _, _, cx| {
                            let notes = this.workspace.notes().clone();
                            this.spawn_notes_work(cx, async move {
                                let _ = notes
                                    .dispatch(
                                        sheetah_model::notes_command::NotesCommand::SelectTrash(i),
                                    )
                                    .await;
                            });
                        }),
                    );
                if selected {
                    row = row.bg(theme.selected);
                }
                col = col.child(row);
            }
            // Table trash section
            col = col.child(div().mt_2().child("Table trash"));
            if self.table_trash.is_empty() {
                col = col.child(div().child("No trashed tables."));
            } else {
                for (i, entry) in self.table_trash.iter().enumerate() {
                    let selected = i == self.table_trash_selected;
                    let label = format!(
                        "{} {}  {}",
                        if selected { ">" } else { " " },
                        entry.table_name,
                        entry.trash_name
                    );
                    let mut row = div()
                        .id(("table-trash-row", i))
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .child(label)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this: &mut Self, _, _, cx| {
                                this.select_table_trash(i, cx);
                            }),
                        );
                    if selected {
                        row = row.bg(theme.selected);
                    }
                    col = col.child(row);
                }
                col = col.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(icon_button(
                            theme,
                            "Restore table",
                            None,
                            cx.listener(|this: &mut Self, _, _, cx| {
                                this.restore_selected_table_trash(cx)
                            }),
                        ))
                        .child(icon_button(
                            theme,
                            "Purge table",
                            None,
                            cx.listener(|this: &mut Self, _, _, cx| {
                                this.purge_selected_table_trash(cx)
                            }),
                        ))
                        .child(icon_button(
                            theme,
                            "Purge all tables",
                            None,
                            cx.listener(|this: &mut Self, _, _, cx| this.purge_all_table_trash(cx)),
                        )),
                );
            }
        }
        col
    }

    fn trash_confirm_overlay(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let msg = match state.trash_confirm {
            1 => "Permanently delete the selected trashed note? This cannot be undone.",
            2 => "Permanently delete ALL trashed notes? This cannot be undone.",
            3 => "Permanently delete the selected trashed table? This cannot be undone.",
            _ => "Permanently delete ALL trashed tables? This cannot be undone.",
        };
        div()
            .id("trash-confirm-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.45))
            .child(
                div()
                    .id("trash-confirm-modal")
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .max_w(px(520.))
                    .rounded_md()
                    .border_1()
                    .border_color(theme.accent)
                    .bg(theme.surface)
                    .occlude()
                    .child(div().text_lg().child("Confirm permanent delete"))
                    .child(div().child(msg))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .justify_end()
                            .child(icon_button(
                                theme,
                                "Cancel",
                                None,
                                cx.listener(|this: &mut Self, _, _, cx| {
                                    this.cancel_trash_confirm(cx)
                                }),
                            ))
                            .child(icon_button(
                                theme,
                                "Delete permanently",
                                None,
                                cx.listener(|this: &mut Self, _, _, cx| {
                                    this.confirm_trash_purge(cx)
                                }),
                            )),
                    ),
            )
    }

    /// Frontmatter as editable property rows; clicking a row starts an inline edit.
    fn note_properties_panel(
        &self,
        state: &NotesState,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Frontmatter renders as a bordered properties card above the body; a
        // muted pencil at each row's right edge marks it as click-to-edit.
        let mut panel = div()
            .id("note-properties")
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.editor_background)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("PROPERTIES"),
            );
        for key in FrontmatterKey::ALL {
            let saved = key.display_value(&state.frontmatter);
            let editing = state.property_edit.as_ref().filter(|edit| edit.key == key);
            let (value, muted) = match editing {
                Some(edit) => (format!("{}▏", edit.draft), false),
                None => (
                    frontmatter_panel_value(key, &state.frontmatter),
                    saved.is_empty(),
                ),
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
                            .flex_1()
                            .min_w_0()
                            .text_color(if muted {
                                theme.muted_foreground
                            } else {
                                theme.foreground
                            })
                            .child(value),
                    )
                    .children(
                        editing
                            .is_none()
                            .then(|| icon(IconName::Pencil, theme.muted_foreground, 12.0)),
                    ),
            );
        }
        panel
    }

    fn begin_property_edit(&mut self, key: FrontmatterKey, cx: &mut Context<Self>) {
        self.workspace.notes().begin_property_edit(key);
        cx.notify();
    }

    fn commit_property(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.commit_property_edit().await;
        });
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
        line.prefix = task_indent(&line.prefix);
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
        let notes = self.workspace.notes().clone();
        self.spawn_notes_work(cx, async move {
            let _ = notes.toggle_task(index).await;
        });
    }
}

/// Whether a pretty link destination is an internal note link a click should
/// follow (external URLs and table references are not note follows).
fn followable_note_link_dest(dest: &str) -> bool {
    !dest.is_empty()
        && !dest.starts_with("http://")
        && !dest.starts_with("https://")
        && !dest.starts_with("sheetah:table/")
        && !dest.starts_with("table:")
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

fn main() {
    run_app();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Tiling;
    use sheetah_model::frontend::render_markdown;
    use sheetah_model::{
        frontend::ColumnFilterDraft,
        frontend::CursorMovement,
        frontend::Keybindings,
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
    fn grid_cell_alignment_follows_the_column_kind() {
        use sheetah_model::frontend::NumberKind;
        assert_eq!(
            grid_cell_alignment(Some(ColumnKind::Number(NumberKind::I32))),
            ColumnAlignment::Right
        );
        assert_eq!(
            grid_cell_alignment(Some(ColumnKind::Date)),
            ColumnAlignment::Right
        );
        assert_eq!(
            grid_cell_alignment(Some(ColumnKind::Bool)),
            ColumnAlignment::Center
        );
        assert_eq!(
            grid_cell_alignment(Some(ColumnKind::Text)),
            ColumnAlignment::Left
        );
        assert_eq!(grid_cell_alignment(None), ColumnAlignment::Left);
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

    fn native_script_key(expected: &Key) -> (&str, Option<&str>) {
        match expected {
            Key::Text(text) if text == ":" => (":", Some(":")),
            Key::Text(text) if text == " " => ("space", Some(" ")),
            Key::Text(text) => (text.as_str(), None),
            Key::Enter => ("enter", None),
            Key::Escape => ("escape", None),
            Key::Backspace => ("backspace", None),
            Key::Delete => ("delete", None),
            Key::Up => ("up", None),
            Key::Down => ("down", None),
            Key::Left => ("left", None),
            Key::Right => ("right", None),
            Key::Home => ("home", None),
            Key::End => ("end", None),
            Key::Tab => ("tab", None),
        }
    }

    fn translate_script_key(expected: &Key) -> Key {
        let (key, key_char) = native_script_key(expected);
        let translated = translate_key(false, key, key_char).expect("script key translates");
        assert_eq!(&translated, expected);
        translated
    }

    #[test]
    fn key_script_translation_matches_shared_script_keys() {
        // Same canonical key scripts as sheetah-conformance: GPUI native key names/chars must
        // translate to the same platform-neutral Keys.
        for script in sheetah_conformance::key_script::canonical_scripts() {
            for expected in &script.keys {
                let (key, key_char) = native_script_key(expected);
                assert_eq!(
                    translate_key(false, key, key_char),
                    Some(expected.clone()),
                    "script {} key translation mismatch for native {key:?}",
                    script.name
                );
            }
        }
    }

    #[test]
    fn key_script_traces_match_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            for script in sheetah_conformance::key_script::canonical_scripts() {
                let id = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("time")
                    .as_nanos();
                let dir = std::env::temp_dir().join(format!(
                    "sheetah-gpui-key-script-{}-{id}-{}",
                    std::process::id(),
                    script.name
                ));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).expect("create temp dir");
                let session = sheetah_model::frontend::local_workspace_at(&dir)
                    .await
                    .expect("open workspace");
                let settings = script.settings.clone();
                let mut trace = Vec::new();
                for expected in &script.keys {
                    let translated = translate_script_key(expected);
                    let command = session.with_state(|state| {
                        settings.keybindings.command_for(
                            state,
                            &translated,
                            sheetah_model::frontend::KeyModifiers::default(),
                        )
                    });
                    let outcome = match &command {
                        Some(command) => {
                            Some(session.dispatch(command.clone()).await.expect("dispatch"))
                        }
                        None => None,
                    };
                    trace.push(sheetah_conformance::key_script::KeyStepTrace {
                        key: translated,
                        command,
                        outcome,
                        state: session.state(),
                    });
                }
                let commands: Vec<Option<_>> =
                    trace.iter().map(|step| step.command.clone()).collect();
                let expected_cmds: Vec<Option<_>> =
                    script.expected_commands.iter().cloned().map(Some).collect();
                assert_eq!(
                    commands, expected_cmds,
                    "command mismatch for {}",
                    script.name
                );
                let actual = sheetah_conformance::key_script::format_trace(&trace);
                let conformance_golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../sheetah-conformance/tests/golden")
                    .join(format!("{}_key_script_trace.txt", script.name));
                let expected_trace =
                    std::fs::read_to_string(&conformance_golden).unwrap_or_else(|e| {
                        panic!(
                            "missing conformance golden {} ({e})",
                            conformance_golden.display()
                        )
                    });
                assert_eq!(
                    actual, expected_trace,
                    "GPUI trace diverged from shared conformance golden for {}",
                    script.name
                );
                let _ = std::fs::remove_dir_all(dir);
            }
        });
    }

    #[test]
    fn rebound_key_script_trace_matches_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let script = sheetah_conformance::key_script::canonical_scripts()
                .into_iter()
                .find(|s| s.name == "rebound_grid")
                .expect("rebound_grid script");
            let dir = std::env::temp_dir().join(format!(
                "sheetah-gpui-rebound-{}-{}",
                std::process::id(),
                script.name
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            let session = sheetah_model::frontend::local_workspace_at(&dir)
                .await
                .expect("open workspace");
            let trace = sheetah_conformance::key_script::run_translated_key_script(
                &session,
                &script.settings,
                &script.keys,
                translate_script_key,
            )
            .await;
            let commands: Vec<Option<_>> = trace.iter().map(|step| step.command.clone()).collect();
            let expected: Vec<Option<_>> =
                script.expected_commands.iter().cloned().map(Some).collect();
            assert_eq!(commands, expected);
            assert_eq!(
                sheetah_conformance::key_script::format_trace(&trace),
                sheetah_conformance::key_script::read_golden("rebound_grid_key_script_trace.txt")
            );
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn rebound_modifier_key_script_trace_matches_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let dir = std::env::temp_dir()
                .join(format!("sheetah-gpui-rebound-mod-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            let session = sheetah_model::frontend::local_workspace_at(&dir)
                .await
                .expect("open workspace");
            let settings = sheetah_conformance::key_script::rebound_keybindings_settings();
            let steps = sheetah_conformance::key_script::rebound_modifier_script_steps();
            let trace = sheetah_conformance::key_script::run_translated_modifier_key_script(
                &session,
                &settings,
                &steps,
                translate_script_key,
            )
            .await;
            let commands: Vec<Option<_>> = trace.iter().map(|step| step.command.clone()).collect();
            let expected: Vec<Option<_>> =
                sheetah_conformance::key_script::rebound_modifier_script_expected_commands()
                    .into_iter()
                    .map(Some)
                    .collect();
            assert_eq!(commands, expected);
            assert_eq!(
                sheetah_conformance::key_script::format_trace(&trace),
                sheetah_conformance::key_script::read_golden(
                    "rebound_modifier_key_script_trace.txt"
                )
            );
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    fn native_notes_key(
        key: &sheetah_conformance::notes_key_script::NotesKey,
    ) -> sheetah_conformance::notes_key_script::NotesKey {
        use sheetah_conformance::notes_key_script::NotesKey;
        let native_key = key.key.clone();
        let native_char = key.key_char.clone();
        let translated = translate_key(false, &native_key, native_char.as_deref())
            .expect("GPUI native notes key translates");
        let expected = match key.key_char.as_deref() {
            Some(ch) => Key::text(ch),
            None => match native_key.as_str() {
                "enter" => Key::Enter,
                "escape" => Key::Escape,
                "backspace" => Key::Backspace,
                "delete" => Key::Delete,
                "up" => Key::Up,
                "down" => Key::Down,
                "left" => Key::Left,
                "right" => Key::Right,
                "home" => Key::Home,
                "end" => Key::End,
                "tab" => Key::Tab,
                _ => panic!("unsupported notes script key {native_key:?}"),
            },
        };
        assert_eq!(
            translated, expected,
            "GPUI native notes key translation mismatch"
        );
        NotesKey {
            key: native_key,
            key_char: native_char,
            ctrl: key.ctrl,
            shift: key.shift,
        }
    }

    #[test]
    fn notes_key_script_trace_matches_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let session = sheetah_model::frontend::memory_notes();
            session.open().await.expect("open notes");
            session
                .dispatch(sheetah_model::notes_command::NotesCommand::CreateNote {
                    name: "Alpha".to_owned(),
                    source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
                })
                .await
                .expect("create note");
            let keys = sheetah_model::frontend::Settings::default().keybindings;
            let trace = sheetah_conformance::notes_key_script::run_translated_notes_key_script(
                &session,
                &keys,
                &sheetah_conformance::notes_key_script::list_edit_search_script_keys(),
                native_notes_key,
            )
            .await;
            let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
            assert_eq!(
                actions,
                sheetah_conformance::notes_key_script::list_edit_search_script_expected_commands()
            );
            let actual = sheetah_conformance::notes_key_script::format_trace(&trace);
            assert_eq!(
                actual,
                sheetah_conformance::notes_key_script::read_golden("notes_key_script_trace.txt")
            );
        });
    }

    #[test]
    fn notes_ctrl_chords_key_script_trace_matches_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let session = sheetah_model::frontend::memory_notes();
            session.open().await.expect("open notes");
            session
                .dispatch(sheetah_model::notes_command::NotesCommand::CreateNote {
                    name: "Alpha".to_owned(),
                    source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
                })
                .await
                .expect("create note");
            let keys = sheetah_model::frontend::Settings::default().keybindings;
            let trace = sheetah_conformance::notes_key_script::run_translated_notes_key_script(
                &session,
                &keys,
                &sheetah_conformance::notes_key_script::ctrl_chords_script_keys(),
                native_notes_key,
            )
            .await;
            let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
            assert_eq!(
                actions,
                sheetah_conformance::notes_key_script::ctrl_chords_script_expected_commands()
            );
            let actual = sheetah_conformance::notes_key_script::format_trace(&trace);
            assert_eq!(
                actual,
                sheetah_conformance::notes_key_script::read_golden(
                    "notes_ctrl_chords_key_script_trace.txt"
                )
            );
        });
    }

    #[test]
    fn notes_rebound_ctrl_chords_key_script_trace_matches_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let session = sheetah_model::frontend::memory_notes();
            session.open().await.expect("open notes");
            session
                .dispatch(sheetah_model::notes_command::NotesCommand::CreateNote {
                    name: "Alpha".to_owned(),
                    source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
                })
                .await
                .expect("create note");
            let keys = sheetah_conformance::notes_key_script::rebound_notes_keybindings();
            let trace = sheetah_conformance::notes_key_script::run_translated_notes_key_script(
                &session,
                &keys,
                &sheetah_conformance::notes_key_script::rebound_ctrl_chords_script_keys(),
                native_notes_key,
            )
            .await;
            let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
            assert_eq!(
                actions,
                sheetah_conformance::notes_key_script::rebound_ctrl_chords_script_expected_commands(
                )
            );
            assert_eq!(
                sheetah_conformance::notes_key_script::format_trace(&trace),
                sheetah_conformance::notes_key_script::read_golden(
                    "notes_rebound_ctrl_chords_key_script_trace.txt"
                )
            );
        });
    }

    #[test]
    fn command_step_cancel_key_script_trace_matches_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!(
                "sheetah-gpui-stepc-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            let session = sheetah_model::frontend::local_workspace_at(&dir)
                .await
                .expect("open workspace");
            let settings = sheetah_model::frontend::Settings::default();
            session
                .dispatch(sheetah_conformance::key_script::command_step_cancel_setup_command())
                .await
                .expect("setup");
            let trace = sheetah_conformance::key_script::run_translated_key_script(
                &session,
                &settings,
                &sheetah_conformance::key_script::command_step_cancel_script_keys(),
                |expected| {
                    let (key, key_char): (&str, Option<&str>) = match expected {
                        Key::Text(text) if text == ":" => (":", Some(":")),
                        Key::Text(text) if text == " " => ("space", Some(" ")),
                        Key::Text(text) => (text.as_str(), None),
                        Key::Enter => ("enter", None),
                        Key::Escape => ("escape", None),
                        Key::Backspace => ("backspace", None),
                        Key::Delete => ("delete", None),
                        Key::Up => ("up", None),
                        Key::Down => ("down", None),
                        Key::Left => ("left", None),
                        Key::Right => ("right", None),
                        Key::Home => ("home", None),
                        Key::End => ("end", None),
                        Key::Tab => ("tab", None),
                    };
                    translate_key(false, key, key_char).expect("script key translates")
                },
            )
            .await;
            let commands: Vec<Option<_>> = trace.iter().map(|s| s.command.clone()).collect();
            let expected: Vec<Option<_>> =
                sheetah_conformance::key_script::command_step_cancel_script_expected_commands()
                    .into_iter()
                    .map(Some)
                    .collect();
            assert_eq!(commands, expected);
            assert_eq!(
                sheetah_conformance::key_script::format_trace(&trace),
                sheetah_conformance::key_script::read_golden(
                    "command_step_cancel_key_script_trace.txt"
                )
            );
            let _ = std::fs::remove_dir_all(dir);
        });
    }
    #[test]
    fn command_step_key_script_trace_matches_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!(
                "sheetah-gpui-step-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            let session = sheetah_model::frontend::local_workspace_at(&dir)
                .await
                .expect("open workspace");
            let settings = sheetah_model::frontend::Settings::default();
            session
                .dispatch(sheetah_conformance::key_script::command_step_setup_command())
                .await
                .expect("setup");
            let trace = sheetah_conformance::key_script::run_translated_key_script(
                &session,
                &settings,
                &sheetah_conformance::key_script::command_step_script_keys(),
                |expected| {
                    let (key, key_char): (&str, Option<&str>) = match expected {
                        Key::Text(text) if text == ":" => (":", Some(":")),
                        Key::Text(text) if text == " " => ("space", Some(" ")),
                        Key::Text(text) => (text.as_str(), None),
                        Key::Enter => ("enter", None),
                        Key::Escape => ("escape", None),
                        Key::Backspace => ("backspace", None),
                        Key::Delete => ("delete", None),
                        Key::Up => ("up", None),
                        Key::Down => ("down", None),
                        Key::Left => ("left", None),
                        Key::Right => ("right", None),
                        Key::Home => ("home", None),
                        Key::End => ("end", None),
                        Key::Tab => ("tab", None),
                    };
                    translate_key(false, key, key_char).expect("script key translates")
                },
            )
            .await;
            let commands: Vec<Option<_>> = trace.iter().map(|s| s.command.clone()).collect();
            let expected: Vec<Option<_>> =
                sheetah_conformance::key_script::command_step_script_expected_commands()
                    .into_iter()
                    .map(Some)
                    .collect();
            assert_eq!(commands, expected);
            let actual = sheetah_conformance::key_script::format_trace(&trace);
            assert_eq!(
                actual,
                sheetah_conformance::key_script::read_golden("command_step_key_script_trace.txt")
            );
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn undo_redo_key_script_trace_matches_shared_conformance() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let dir =
                std::env::temp_dir().join(format!("sheetah-gpui-undo-redo-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            let session = sheetah_model::frontend::local_workspace_at(&dir)
                .await
                .expect("open workspace");
            let settings = sheetah_model::frontend::Settings::default();
            let steps = sheetah_conformance::key_script::undo_redo_script_steps();
            let trace = sheetah_conformance::key_script::run_translated_modifier_key_script(
                &session,
                &settings,
                &steps,
                |expected| {
                    let (key, key_char): (&str, Option<&str>) = match expected {
                        Key::Text(text) => (text.as_str(), None),
                        _ => panic!("unexpected key in undo/redo script"),
                    };
                    translate_key(false, key, key_char).expect("script key translates")
                },
            )
            .await;
            let commands: Vec<Option<_>> = trace.iter().map(|s| s.command.clone()).collect();
            let expected_cmds: Vec<Option<_>> =
                sheetah_conformance::key_script::undo_redo_script_expected_commands()
                    .into_iter()
                    .map(Some)
                    .collect();
            assert_eq!(commands, expected_cmds);
            let actual = sheetah_conformance::key_script::format_trace(&trace);
            assert_eq!(
                actual,
                sheetah_conformance::key_script::read_golden("undo_redo_key_script_trace.txt")
            );
            let _ = std::fs::remove_dir_all(dir);
        });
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
            ("delete", Key::Delete),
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
        assert_eq!(spreadsheet_status_line(&state, None), "Sheet1 — ready");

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

        assert_eq!(state.path_prompt_label(), None);
        state.path_prompt = Some(PathPrompt::ImportCsv);
        state.path_draft = "leads.csv".to_string();
        assert_eq!(
            state.path_prompt_label().as_deref(),
            Some("Import CSV from: leads.csv")
        );
        state.path_prompt = Some(PathPrompt::ExportCsv);
        assert_eq!(
            state.path_prompt_label().as_deref(),
            Some("Export CSV to: leads.csv")
        );
        state.path_prompt = None;

        state.table_id = None;
        state.status = "error: boom".to_string();
        assert_eq!(
            spreadsheet_status_line(&state, None),
            "Untitled — error: boom"
        );
    }

    #[test]
    fn tab_titles_name_notes_and_settings() {
        // Table titles come from the shared model helper (`table_title`, tested in
        // sheetah-model); this covers the shell-side note resolution and Settings label.
        let tables = Vec::new();
        let notes = vec![NoteSummary {
            id: note_id("Trip"),
            title: "Trip".to_string(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }];
        assert_eq!(
            tab_title(&OpenTab::Note(note_id("Trip")), &tables, &notes),
            "Trip"
        );
        assert_eq!(
            tab_title(&OpenTab::Note(note_id("Missing")), &tables, &notes),
            "missing"
        );
        assert_eq!(tab_title(&OpenTab::Settings, &tables, &notes), "Settings");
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
        assert_eq!(screenshot_state("settings"), ScreenshotState::SettingsPage);
        assert_eq!(
            screenshot_state("theme-rip-and-tear"),
            ScreenshotState::RipAndTearTheme
        );
        assert_eq!(
            screenshot_state("theme-burgundy"),
            ScreenshotState::BurgundyTheme
        );
        assert_eq!(
            screenshot_state("theme-picker"),
            ScreenshotState::ThemePicker
        );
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
        let mut line = render_markdown_cached("- [x] done\n").lines[0].clone();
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
    fn task_indent_drops_the_list_marker_but_keeps_indentation() {
        assert_eq!(task_indent("- "), "");
        assert_eq!(task_indent("  - "), "  ");
        assert_eq!(task_indent("    * "), "    ");
        assert_eq!(task_indent("1. "), "");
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

    /// Wait until the startup attach/open has settled: the loaded-table signal
    /// is present *and* has been stable for two seconds. Demo commits made
    /// before `open()` lands can be discarded by its reload (epoch guards),
    /// which flaked the sort/formula captures on slow runners.
    fn wait_for_settled_open(cx: &mut gpui::HeadlessAppContext, app: &gpui::Entity<SheetahApp>) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut stable_since: Option<std::time::Instant> = None;
        loop {
            cx.run_until_parked();
            let open = app.update(cx, |this, _| {
                let state = this.workspace.spreadsheet().state();
                state.table_id.is_some()
                    && !state.backends.is_empty()
                    && state.workspace_dir.is_some()
            });
            let now = std::time::Instant::now();
            if open {
                if stable_since
                    .is_some_and(|t| now.duration_since(t) >= std::time::Duration::from_secs(2))
                {
                    break;
                }
                if stable_since.is_none() {
                    stable_since = Some(now);
                }
            } else {
                stable_since = None;
            }
            if now >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }

    /// Capture knobs for [`render_screenshot_state_with`]: a seeded notes
    /// vault to point the notes states at, the note to open there, and the
    /// headless window size.
    #[derive(Clone, Debug)]
    struct CaptureOptions {
        notes_root: Option<PathBuf>,
        note_name: String,
        size: (f32, f32),
    }

    impl CaptureOptions {
        /// The fixed defaults the golden test is pinned to: exported capture
        /// variables cannot drift it.
        fn goldens() -> Self {
            Self {
                notes_root: None,
                note_name: "Spring Trip".to_string(),
                size: (900., 560.),
            }
        }

        /// The opt-in capture test's knobs, from the `SHEETAH_SCREENSHOT_*`
        /// variables (see `scripts/capture-use-case-shots.sh`).
        fn from_env() -> Self {
            let number = |name: &str, default: f32| {
                std::env::var(name)
                    .ok()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(default)
            };
            Self {
                notes_root: std::env::var_os("SHEETAH_SCREENSHOT_NOTES_ROOT").map(PathBuf::from),
                note_name: std::env::var("SHEETAH_SCREENSHOT_NOTE")
                    .unwrap_or_else(|_| "Spring Trip".to_string()),
                size: (
                    number("SHEETAH_SCREENSHOT_WIDTH", 900.),
                    number("SHEETAH_SCREENSHOT_HEIGHT", 560.),
                ),
            }
        }
    }

    /// Switch to the notes view, open `note_name`, and wait until it is really
    /// selected: a late-completing notes `open()` can reset the selection to the
    /// first note, and `run_until_parked` does not wait for Tokio wall-time, so
    /// poll (with brief sleeps) until it sticks.
    fn select_note_for_capture(
        cx: &mut gpui::HeadlessAppContext,
        window: &gpui::WindowHandle<SheetahApp>,
        note_name: &str,
    ) {
        let app = window.entity(cx).expect("screenshot entity");
        app.update(cx, |this, cx| {
            this.view = AppView::Notes;
            let notes = this.workspace.notes().clone();
            let wanted = note_name.to_string();
            this.spawn_notes_work(cx, async move {
                let _ = notes.select_note_by_name(&wanted).await;
            });
            cx.notify();
        });
        cx.run_until_parked();
        // A missing vault or a mistyped note title would otherwise render an
        // empty panel and quietly produce a bad capture; assert instead.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let app = window.entity(cx).expect("screenshot entity");
            let mut settled = false;
            app.update(cx, |this, cx| {
                let wanted_note = this
                    .workspace
                    .notes()
                    .state()
                    .notes
                    .iter()
                    .find(|note| note.title == note_name)
                    .map(|note| note.id.clone());
                settled = wanted_note
                    .as_ref()
                    .map(|id| this.workspace.notes().state().selected.as_ref() == Some(id))
                    .unwrap_or(false);
                if !settled {
                    if let Some(id) = wanted_note {
                        this.select_note(id, cx);
                    }
                }
            });
            cx.run_until_parked();
            if settled {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "note {note_name:?} never became selected for the capture"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Render one prepared screenshot state in a fresh headless window (900x560) and return
    /// the capture. Shared by the opt-in capture test below and the golden tests.
    fn render_screenshot_state(prepared: ScreenshotState) -> image::RgbaImage {
        render_screenshot_state_with(prepared, CaptureOptions::goldens())
    }

    /// The capture variant of [`render_screenshot_state`]: the options may
    /// point the notes states at a seeded vault (kept, not deleted) and
    /// choose the note and window size.
    fn render_screenshot_state_with(
        prepared: ScreenshotState,
        capture: CaptureOptions,
    ) -> image::RgbaImage {
        let CaptureOptions {
            notes_root: fixture_notes,
            note_name,
            size: (width, height),
        } = capture;
        let remove_notes_root = fixture_notes.is_none();
        let notes_root = matches!(
            prepared,
            ScreenshotState::Notes
                | ScreenshotState::NotesEditing
                | ScreenshotState::NotesQuickSwitch
                | ScreenshotState::NotesSearch
                | ScreenshotState::NotesTrash
        )
        .then(|| fixture_notes.unwrap_or_else(seed_notes_screenshot_dir));

        let mut cx = gpui::HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(Assets),
            gpui_platform::current_headless_renderer,
        );
        // The Rip and Tear / Burgundy states render the whole shell in
        // that palette: install it as the active theme before the window
        // opens (the settings snapshot below keeps the app in sync).
        let capture_stem = match prepared {
            ScreenshotState::RipAndTearTheme => Some("rip-and-tear"),
            ScreenshotState::BurgundyTheme => Some("burgundy"),
            _ => None,
        };
        let capture_appearance = match capture_stem {
            Some(stem) => sheetah_model::frontend::AppearanceSettings {
                theme: Some(stem.to_owned()),
                color_mode: ColorMode::Dark,
            },
            None => sheetah_model::frontend::AppearanceSettings::default(),
        };
        assert!(cx.update(|app| {
            theme::init(app, &capture_appearance);
            fonts::load_fonts(app)
        }));

        let bounds = Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: size(px(width), px(height)),
        };
        let window = cx
            .update(|app| {
                app.open_window(app_window_options(bounds), |_, cx| {
                    cx.new(|cx| match &notes_root {
                        Some(root) => {
                            SheetahApp::with_notes_root(screenshot_settings(), root.clone(), cx)
                        }
                        None => SheetahApp::new(screenshot_settings(), cx),
                    })
                })
            })
            .expect("open screenshot window");

        // Wait for the startup attach/open to settle (it runs on Tokio-backed IO that
        // `run_until_parked` does not wait out): capturing earlier shows the pre-open
        // state (no seeded table tab, unsynced tree), which made captures flaky. The
        // deadline matches `wait_for_settled_open`: a contended CI runner can take
        // seconds where a parked loop alone returns in milliseconds, and the old
        // fixed 50x10ms budget gave up silently and captured mid-load
        // ("Untitled — loading", a palette with no matching commands).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let app = window.entity(&cx).expect("screenshot entity");
        loop {
            cx.run_until_parked();
            let settled = app.update(&mut cx, |this, _| {
                this.workspace.spreadsheet().state().table_id.is_some()
            });
            if settled {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "startup open did not settle for screenshot capture"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        match prepared {
            ScreenshotState::Notes => {
                select_note_for_capture(&mut cx, &window, &note_name);
            }
            ScreenshotState::NotesEditing => {
                select_note_for_capture(&mut cx, &window, &note_name);
                // Open the editor, type a sentence, and select its last word so the capture
                // shows the block cursor, the selection background, and the "edited" status.
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.workspace.notes().start_edit();
                    this.workspace.notes().cursor_to_line(6); // the blank line under the heading
                    this.workspace
                        .notes()
                        .insert_text("double-check the tent seams ");
                    for _ in 0..5 {
                        this.workspace
                            .notes()
                            .move_cursor(CursorMovement::Left, true);
                    }
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::NotesQuickSwitch => {
                select_note_for_capture(&mut cx, &window, &note_name);
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.workspace.notes().begin_quick_switch();
                    this.workspace.notes().set_search_query("falls");
                    let notes = this.workspace.notes().clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.run_search().await;
                    });
                    cx.notify();
                });
                cx.run_until_parked();
                // Poll until the Tokio search lands (parked does not wait for it).
                let mut done = false;
                for _attempt in 0..600 {
                    done = app.update(&mut cx, |this, _| {
                        !this.workspace.notes().state().search_results.is_empty()
                    });
                    if done {
                        break;
                    }
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(done, "search results did not land for golden capture");
                for _ in 0..5 {
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            ScreenshotState::NotesSearch => {
                select_note_for_capture(&mut cx, &window, &note_name);
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.workspace.notes().begin_full_text_search();
                    this.workspace.notes().set_search_query("tent");
                    let notes = this.workspace.notes().clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.run_search().await;
                    });
                    cx.notify();
                });
                cx.run_until_parked();
                // Poll until the Tokio search lands (parked does not wait for it).
                let mut done = false;
                for _attempt in 0..600 {
                    done = app.update(&mut cx, |this, _| {
                        !this.workspace.notes().state().search_results.is_empty()
                    });
                    if done {
                        break;
                    }
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(done, "search results did not land for golden capture");
                for _ in 0..5 {
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            ScreenshotState::NotesTrash => {
                select_note_for_capture(&mut cx, &window, &note_name);
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    let notes = this.workspace.notes().clone();
                    this.spawn_notes_work(cx, async move {
                        let _ = notes.delete_note().await;
                        let _ = notes
                            .dispatch(sheetah_model::notes_command::NotesCommand::ShowTrash)
                            .await;
                    });
                    cx.notify();
                });
                cx.run_until_parked();
                let mut done = false;
                for _attempt in 0..600 {
                    done = app.update(&mut cx, |this, _| {
                        let state = this.workspace.notes().state();
                        state.show_trash && !state.trash.is_empty()
                    });
                    if done {
                        break;
                    }
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(done, "trash did not load for golden capture");
                for _ in 0..5 {
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            ScreenshotState::Editor => {
                let spreadsheet = window.entity(&cx).expect("screenshot entity");
                spreadsheet.update(&mut cx, |this, cx| {
                    this.begin_column_editor(0, cx);
                    this.workspace
                        .spreadsheet()
                        .set_column_editor_name("Amount");
                    this.workspace.spreadsheet().select_column_editor_kind(0);
                    this.column_dropdown_open = true;
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::SortAscending | ScreenshotState::SortDescending => {
                let cycles = match prepared {
                    ScreenshotState::SortDescending => 2,
                    _ => 1,
                };
                let spreadsheet = window.entity(&cx).expect("screenshot entity");
                let session =
                    spreadsheet.update(&mut cx, |this, _| this.workspace.spreadsheet().clone());
                let weak = spreadsheet.downgrade();
                // Wait for the startup attach/open to settle first: demo commits made
                // against the pre-attach in-memory backend would be lost when `open()`
                // reloads state from the workspace backend.
                wait_for_settled_open(&mut cx, &spreadsheet);
                // Run the demo sequence on the app's Tokio runtime: `cycle_sort` persists
                // the view through the workspace backend, which needs a Tokio reactor
                // (GPUI's executor would pend forever).
                let tokio_handle =
                    spreadsheet.update(&mut cx, |this, _| this.tokio.handle().clone());
                cx.update(|app| {
                    app.spawn(async move |cx| {
                        let _ = tokio_handle
                            .spawn(async move {
                                session.begin_column_editor(0);
                                session.set_column_editor_name("Item");
                                session.select_column_editor_kind(0);
                                session
                                    .commit_column_editor()
                                    .await
                                    .expect("set demo column schema");
                                for (row, text) in
                                    ["item10", "item2", "10", "2"].into_iter().enumerate()
                                {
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
                            })
                            .await;
                        weak.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .detach();
                });
                // Session commits run on backend IO that `run_until_parked` does not wait
                // out; poll until the sorted values are visible. The budget covers
                // slow shared runners: expiring silently used to capture the
                // unsorted grid as a pixel drift instead of failing loudly.
                let first_row_value = if cycles == 2 { "item10" } else { "2" };
                let sort_marker = if cycles == 2 { '▼' } else { '▲' };
                let mut done: bool;
                // Wall-clock budget, not attempt count: slow CI runners need
                // real seconds for the Tokio demo sequence to land.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                loop {
                    cx.run_until_parked();
                    done = spreadsheet.update(&mut cx, |this, _| {
                        let state = this.workspace.spreadsheet().state();
                        state.displayed_cell(0, 0) == first_row_value
                            && state.column_heading(0).contains(sort_marker)
                    });
                    if done || std::time::Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                assert!(done, "sort demo sequence did not settle for golden capture");
                // Let the settled state present: capture grabs the last
                // presented frame, which can lag the state predicate above.
                for _ in 0..5 {
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            ScreenshotState::FilterDraft => {
                let app = window.entity(&cx).expect("screenshot entity");
                // Poll until the draft sticks (a late startup `open()` can reset it).
                let mut settled = false;
                for _attempt in 0..600 {
                    settled = false;
                    app.update(&mut cx, |this, cx| {
                        let draft = this.workspace.spreadsheet().state().filter_draft.clone();
                        settled = draft
                            .as_ref()
                            .map(|draft| draft.text == "=0")
                            .unwrap_or(false);
                        if !settled && draft.is_none() {
                            this.workspace.spreadsheet().begin_filter(0);
                            for character in "=0".chars() {
                                this.workspace.spreadsheet().push_filter_char(character);
                            }
                            cx.notify();
                        }
                    });
                    cx.run_until_parked();
                    if settled {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(settled, "filter draft did not stick for golden capture");
            }
            ScreenshotState::ReplaceBar => {
                let spreadsheet = window.entity(&cx).expect("screenshot entity");
                let session =
                    spreadsheet.update(&mut cx, |this, _| this.workspace.spreadsheet().clone());
                let weak = spreadsheet.downgrade();
                // Wait for startup attach/open to settle (see the sort arm).
                wait_for_settled_open(&mut cx, &spreadsheet);
                let tokio_handle =
                    spreadsheet.update(&mut cx, |this, _| this.tokio.handle().clone());
                cx.update(|app| {
                    app.spawn(async move |cx| {
                        let _ = tokio_handle
                            .spawn(async move {
                                // Column 0 is numeric in the demo DB, so use numbers.
                                for (row, text) in ["12", "120", "5", "30"].into_iter().enumerate()
                                {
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
                                session
                                    .dispatch(Command::BeginReplace)
                                    .await
                                    .expect("begin replace session");
                                session
                                    .dispatch(Command::ReplaceSetQuery("12".to_owned()))
                                    .await
                                    .expect("set replace query");
                                session
                                    .dispatch(Command::ReplaceSetReplacement("99".to_owned()))
                                    .await
                                    .expect("set replace replacement");
                                session
                                    .dispatch(Command::ReplaceFindNext)
                                    .await
                                    .expect("find first replace match");
                            })
                            .await;
                        weak.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .detach();
                });
                // Poll until the replace session has a live match highlighted
                // (see the sort arm for the budget rationale).
                let mut done: bool;
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                loop {
                    cx.run_until_parked();
                    done = spreadsheet.update(&mut cx, |this, _| {
                        let state = this.workspace.spreadsheet().state();
                        state
                            .replace
                            .as_ref()
                            .is_some_and(|replace| replace.match_count == 2)
                    });
                    if done || std::time::Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                assert!(
                    done,
                    "replace demo sequence did not settle for golden capture"
                );
                for _ in 0..5 {
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            ScreenshotState::Formula => {
                let spreadsheet = window.entity(&cx).expect("screenshot entity");
                let session =
                    spreadsheet.update(&mut cx, |this, _| this.workspace.spreadsheet().clone());
                let weak = spreadsheet.downgrade();
                // Wait for startup attach/open to settle (see the sort arm).
                wait_for_settled_open(&mut cx, &spreadsheet);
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
                // Poll until the formula results are visible (see the sort arm).
                let mut done: bool;
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                loop {
                    cx.run_until_parked();
                    done = spreadsheet.update(&mut cx, |this, _| {
                        let state = this.workspace.spreadsheet().state();
                        state.displayed_cell(1, 0) == "100" && state.displayed_cell(1, 1) == "25"
                    });
                    if done || std::time::Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                assert!(
                    done,
                    "formula demo sequence did not settle for golden capture"
                );
                for _ in 0..5 {
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            ScreenshotState::CsvPathPrompt => {
                let app = window.entity(&cx).expect("screenshot entity");
                // Poll until the prompt sticks (a late startup `open()` can reset it).
                let mut settled = false;
                for _attempt in 0..600 {
                    settled = false;
                    app.update(&mut cx, |this, cx| {
                        let state = this.workspace.spreadsheet().state();
                        settled = state.path_prompt.is_some() && state.path_draft == "leads.csv";
                        if !settled && state.path_prompt.is_none() {
                            this.workspace.spreadsheet().begin_import_csv();
                            for character in "leads.csv".chars() {
                                this.workspace.spreadsheet().push_path_char(character);
                            }
                            cx.notify();
                        }
                    });
                    cx.run_until_parked();
                    if settled {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(settled, "path prompt did not stick for golden capture");
            }
            ScreenshotState::CommandPalette => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.workspace.spreadsheet().begin_command_palette();
                    for character in "csv".chars() {
                        this.workspace.spreadsheet().push_palette_char(character);
                    }
                    cx.notify();
                });
                cx.run_until_parked();
                // A late-completing startup `open()` can reset the session state (and with
                // it the just-opened palette) during the park above; reopen if so.
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    if this
                        .workspace
                        .spreadsheet()
                        .state()
                        .command_palette
                        .is_none()
                    {
                        this.workspace.spreadsheet().begin_command_palette();
                        for character in "csv".chars() {
                            this.workspace.spreadsheet().push_palette_char(character);
                        }
                        cx.notify();
                    }
                });
                cx.run_until_parked();
            }
            ScreenshotState::SettingsPage => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.open_settings(cx);
                });
                cx.run_until_parked();
            }
            ScreenshotState::KeybindingsPanel => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.open_keybindings_panel(cx);
                });
                cx.run_until_parked();
            }
            ScreenshotState::RipAndTearTheme | ScreenshotState::BurgundyTheme => {
                // The palette was installed before the window opened; mirror
                // it into the app's snapshot (without persisting, unlike a
                // real pick) so any settings surface agrees.
                let stem = if prepared == ScreenshotState::BurgundyTheme {
                    "burgundy"
                } else {
                    "rip-and-tear"
                };
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.settings.appearance = sheetah_model::frontend::AppearanceSettings {
                        theme: Some(stem.to_owned()),
                        color_mode: ColorMode::Dark,
                    };
                    cx.notify();
                });
                cx.run_until_parked();
            }
            ScreenshotState::ThemePicker => {
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    this.workspace
                        .spreadsheet()
                        .begin_multi_step("appearance.theme");
                    cx.notify();
                });
                cx.run_until_parked();
                // A late-completing startup `open()` can reset the session
                // state during the park above; reopen if so (see the
                // command-palette arm).
                let app = window.entity(&cx).expect("screenshot entity");
                app.update(&mut cx, |this, cx| {
                    if this.workspace.spreadsheet().state().command_step.is_none() {
                        this.workspace
                            .spreadsheet()
                            .begin_multi_step("appearance.theme");
                        cx.notify();
                    }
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

        if remove_notes_root {
            if let Some(root) = notes_root {
                let _ = std::fs::remove_dir_all(root);
            }
        }
        screenshot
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
        render_screenshot_state_with(screenshot_state(&state), CaptureOptions::from_env())
            .save(std::path::Path::new(&directory).join(name))
            .expect("save screenshot");
    }

    /// Settings for screenshot renders: a fixed relative workspace dir so the
    /// sidebar workspace label renders identically on every machine (the
    /// checkout path must never leak into a golden) and the test database
    /// lives at a known location (`screenshot_workspace_dir`).
    fn screenshot_settings() -> Settings {
        Settings {
            active_workspace: Some(PathBuf::from("sheetah")),
            ..Settings::default()
        }
    }

    /// The screenshot workspace directory under the crate manifest dir:
    /// `screenshot_settings`' relative dir resolved against the test cwd
    /// (cargo runs unit tests with cwd at the package root).
    fn screenshot_workspace_dir() -> PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sheetah")
    }

    /// Remove the screenshot workspace (test database included) so the next
    /// render seeds a fresh Sheet1, matching what `scripts/capture-screenshot.sh`
    /// does between captures.
    fn reset_screenshot_db() {
        let _ = std::fs::remove_dir_all(screenshot_workspace_dir());
    }

    /// Compare one rendered golden against its committed PNG. In update mode the render
    /// overwrites the golden instead. Comparison tolerates cross-machine font/antialiasing
    /// variance (a few percent of pixels, spread over every text run, differing slightly
    /// between font versions) but fails on concentrated drift: more than 6% of pixels
    /// differing by over 8 per channel overall, or a tile of an 8x6 grid where many
    /// pixels changed a lot (over 15% differing with mean channel diff over 32) — the
    /// signature of a moved control or relaid-out panel.
    fn check_golden(screenshot: &image::RgbaImage, committed: &std::path::Path, update: bool) {
        if std::env::var_os("SHEETAH_GOLDEN_DEBUG").is_some() {
            let name = committed
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "golden.png".to_string());
            let _ =
                screenshot.save(std::env::temp_dir().join(format!("sheetah-golden-dbg-{name}")));
        }
        if update {
            screenshot.save(committed).unwrap_or_else(|error| {
                panic!("overwrite golden {}: {error}", committed.display())
            });
            eprintln!("updated golden {}", committed.display());
            return;
        }
        let expected = image::open(committed)
            .unwrap_or_else(|error| {
                panic!(
                    "golden {} is missing or unreadable ({error}); regenerate with SHEETAH_UPDATE_GOLDENS=1",
                    committed.display()
                )
            })
            .to_rgba8();
        let actual = screenshot;
        assert_eq!(
            actual.dimensions(),
            expected.dimensions(),
            "golden {} changed size; regenerate with SHEETAH_UPDATE_GOLDENS=1",
            committed.display()
        );
        let width = actual.width();
        let height = actual.height();
        let mut differing = 0u64;
        let mut max_diff = 0u8;
        let mut tile_diff = [0u64; 48];
        let mut tile_total = [0u64; 48];
        let mut tile_abs_sum = [0u64; 48];
        for (i, (p, q)) in actual.pixels().zip(expected.pixels()).enumerate() {
            let x = (i as u32) % width;
            let y = (i as u32) / width;
            let tile =
                ((y * 6 / height.max(1)) as usize * 8 + (x * 8 / width.max(1)) as usize).min(47);
            tile_total[tile] += 1;
            let mut channel_sum = 0u64;
            let mut diff = 0u8;
            for (a, b) in p.0.iter().zip(q.0.iter()) {
                let channel_diff = a.abs_diff(*b);
                channel_sum += u64::from(channel_diff);
                diff = diff.max(channel_diff);
            }
            tile_abs_sum[tile] += channel_sum;
            if diff > 8 {
                differing += 1;
                tile_diff[tile] += 1;
            }
            max_diff = max_diff.max(diff);
        }
        let total = u64::from(width) * u64::from(height);
        // Concentrated drift: a tile where many pixels changed *and* changed a lot.
        // Font-version noise trips the first condition in dense text tiles (up to ~19%
        // of pixels) but stays below the mean-diff gate (~25 vs ~40 for a real swap).
        let (worst_tile_pct, worst_tile_mean, concentrated) = tile_diff
            .iter()
            .zip(tile_total.iter())
            .zip(tile_abs_sum.iter())
            .fold(
                (0u64, 0u64, false),
                |(pct, mean, found), ((diff, count), abs_sum)| {
                    let count = (*count).max(1);
                    let tile_pct = *diff * 100 / count;
                    let tile_mean = *abs_sum / (3 * count);
                    (
                        pct.max(tile_pct),
                        mean.max(tile_mean),
                        found || (tile_pct > 15 && tile_mean > 32),
                    )
                },
            );
        assert!(
            differing * 100 <= total * 6 && !concentrated,
            "golden {} drifted: {differing}/{total} pixels differ beyond tolerance (max channel diff {max_diff}, worst tile {worst_tile_pct}% / mean {worst_tile_mean}); if intentional, regenerate with SHEETAH_UPDATE_GOLDENS=1 and commit the PNG",
            committed.display()
        );
    }

    /// Seed the manual column-schema overrides the column screenshot pair needs, mirroring
    /// `scripts/capture-gpui-column-shots.sh` (the bootstrap render must have created the
    /// test database first).
    fn seed_column_shots_db() {
        let db = screenshot_workspace_dir().join("sheetah.sqlite");
        let sql = "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); \
            c.execute(\"UPDATE sheetah_meta_fields SET name='Amount', source='manual', column_kind='text', number_kind=NULL WHERE field_id=1\"); \
            c.execute(\"UPDATE sheetah_meta_fields SET name='Active', source='manual', column_kind='bool', number_kind=NULL WHERE field_id=2\"); \
            c.commit(); c.close()";
        let status = std::process::Command::new("python3")
            .args(["-c", sql, &db.to_string_lossy()])
            .status()
            .expect("run python3 to seed the column-shot DB");
        assert!(
            status.success(),
            "python3 seeding of the column-shot DB failed"
        );
    }

    /// Golden screenshot tests: every documented GPUI state is re-rendered headlessly and
    /// compared against the committed PNG in `docs/screenshots/`, so a layout change
    /// without regenerated goldens fails. Env-gated like the capture harness (CI sets
    /// `SHEETAH_GOLDEN_SCREENSHOTS=1`; rendering needs a headless GPU adapter, which
    /// plain `cargo test` environments may not have); regenerate with
    /// `SHEETAH_UPDATE_GOLDENS=1 cargo test -p sheetah-gpui
    /// golden_screenshots_match_committed` and commit the PNGs.
    #[test]
    fn golden_screenshots_match_committed() {
        let update = std::env::var_os("SHEETAH_UPDATE_GOLDENS").is_some();
        if !update && std::env::var_os("SHEETAH_GOLDEN_SCREENSHOTS").is_none() {
            return;
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/screenshots");
        let cases: &[(ScreenshotState, &[&str])] = &[
            (
                ScreenshotState::Default,
                &["multi-table.png", "backend-tree-tags-gpui.png"],
            ),
            (ScreenshotState::Notes, &["notes-view.png"]),
            (ScreenshotState::NotesEditing, &["notes-editing.png"]),
            (
                ScreenshotState::NotesQuickSwitch,
                &["notes-quick-switch.png"],
            ),
            (ScreenshotState::NotesSearch, &["notes-search.png"]),
            (ScreenshotState::NotesTrash, &["notes-trash.png"]),
            (ScreenshotState::SortAscending, &["gpui-sort-ascending.png"]),
            (
                ScreenshotState::SortDescending,
                &["gpui-sort-descending.png"],
            ),
            (ScreenshotState::FilterDraft, &["filter-draft.png"]),
            (ScreenshotState::Formula, &["formulas.png"]),
            (ScreenshotState::CsvPathPrompt, &["csv-path-prompt.png"]),
            (
                ScreenshotState::CommandPalette,
                &["gpui-command-palette.png"],
            ),
            (ScreenshotState::SettingsPage, &["gpui-settings.png"]),
            (ScreenshotState::KeybindingsPanel, &["gpui-keybindings.png"]),
            (
                ScreenshotState::RipAndTearTheme,
                &["gpui-theme-rip-and-tear.png"],
            ),
            (ScreenshotState::BurgundyTheme, &["gpui-theme-burgundy.png"]),
            (ScreenshotState::ThemePicker, &["gpui-theme-picker.png"]),
            (ScreenshotState::ReplaceBar, &["gpui-replace-bar.png"]),
        ];
        for (state, files) in cases {
            reset_screenshot_db();
            let screenshot = render_screenshot_state(*state);
            for file in *files {
                check_golden(&screenshot, &dir.join(file), update);
            }
        }
        // The column pair needs the seeded manual-schema DB: bootstrap a fresh database,
        // apply the overrides, then render both states against it (no reset between).
        reset_screenshot_db();
        let _ = render_screenshot_state(ScreenshotState::Default);
        seed_column_shots_db();
        check_golden(
            &render_screenshot_state(ScreenshotState::Default),
            &dir.join("gpui-column-headings.png"),
            update,
        );
        check_golden(
            &render_screenshot_state(ScreenshotState::Editor),
            &dir.join("gpui-column-editor.png"),
            update,
        );
        reset_screenshot_db();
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
            NotesKeyAction::Command(NotesCommand::StartEdit)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "n", None),
            NotesKeyAction::Command(NotesCommand::NewNote)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "up", None),
            NotesKeyAction::Command(NotesCommand::MoveNoteSelection(-1))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "down", None),
            NotesKeyAction::Command(NotesCommand::MoveNoteSelection(1))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "x", None),
            NotesKeyAction::Notify
        );

        let mut state = notes_state();
        state.editing = true;
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None),
            NotesKeyAction::Command(NotesCommand::InsertText("\n".to_owned()))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "escape", None),
            NotesKeyAction::Command(NotesCommand::CancelEdit)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "backspace", None),
            NotesKeyAction::Command(NotesCommand::Backspace)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "delete", None),
            NotesKeyAction::Command(NotesCommand::DeleteForward)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "left", None),
            NotesKeyAction::Command(NotesCommand::MoveCursor {
                movement: CursorMovement::Left,
                extend: false
            })
        );
        assert_eq!(
            notes_key_action(&state, false, false, true, "right", None),
            NotesKeyAction::Command(NotesCommand::MoveCursor {
                movement: CursorMovement::Right,
                extend: true
            })
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "home", None),
            NotesKeyAction::Command(NotesCommand::MoveCursor {
                movement: CursorMovement::LineStart,
                extend: false
            })
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "end", None),
            NotesKeyAction::Command(NotesCommand::MoveCursor {
                movement: CursorMovement::LineEnd,
                extend: false
            })
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "7", None),
            NotesKeyAction::Command(NotesCommand::InsertText("7".to_owned()))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "tab", None),
            NotesKeyAction::Ignore
        );

        let mut state = notes_state();
        state.tag_filter_editing = true;
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None),
            NotesKeyAction::Command(NotesCommand::ApplyTagFilter)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "escape", None),
            NotesKeyAction::Command(NotesCommand::CancelTagFilter)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "backspace", None),
            NotesKeyAction::Command(NotesCommand::PopTagFilterChar)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "delete", None),
            NotesKeyAction::Ignore
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "tab", None),
            NotesKeyAction::Ignore
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "t", Some("t")),
            NotesKeyAction::Command(NotesCommand::PushTagFilterChar('t'))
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

        assert_eq!(
            action("enter", None),
            NotesKeyAction::Command(NotesCommand::CommitProperty)
        );
        assert_eq!(
            action("escape", None),
            NotesKeyAction::Command(NotesCommand::CancelProperty)
        );
        assert_eq!(
            action("backspace", None),
            NotesKeyAction::Command(NotesCommand::PopPropertyChar)
        );
        assert_eq!(action("delete", None), NotesKeyAction::Ignore);
        assert_eq!(
            action("a", Some("a")),
            NotesKeyAction::Command(NotesCommand::PushPropertyChar("a".to_owned()))
        );
        assert_eq!(
            notes_key_action(&state, false, true, false, "s", None),
            NotesKeyAction::Command(NotesCommand::CommitProperty)
        );
    }

    #[test]
    fn notes_key_action_opens_search_and_maps_search_keys() {
        let state = notes_state();
        assert_eq!(
            notes_key_action(&state, false, true, false, "p", None),
            NotesKeyAction::Command(NotesCommand::BeginQuickSwitch)
        );
        assert_eq!(
            notes_key_action(&state, false, true, false, "f", None),
            NotesKeyAction::Command(NotesCommand::BeginFullTextSearch)
        );

        let mut state = notes_state();
        state.search_mode = Some(NotesSearchMode::Search);
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None),
            NotesKeyAction::Command(NotesCommand::OpenSearchResult)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "escape", None),
            NotesKeyAction::Command(NotesCommand::CancelSearch)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "up", None),
            NotesKeyAction::Command(NotesCommand::MoveSearchSelection(-1))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "down", None),
            NotesKeyAction::Command(NotesCommand::MoveSearchSelection(1))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "backspace", None),
            NotesKeyAction::Command(NotesCommand::PopSearchChar)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "delete", None),
            NotesKeyAction::Ignore
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "a", Some("a")),
            NotesKeyAction::Command(NotesCommand::PushSearchChar('a'))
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
            NotesKeyAction::Command(NotesCommand::Save)
        );

        let mut editing = notes_state();
        editing.editing = true;
        assert_eq!(
            notes_key_action(&editing, false, true, false, "s", None),
            NotesKeyAction::Command(NotesCommand::Save)
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "v", None),
            NotesKeyAction::Paste
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "a", None),
            NotesKeyAction::Command(NotesCommand::SelectAll)
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "z", None),
            NotesKeyAction::Command(NotesCommand::Undo)
        );
        assert_eq!(
            notes_key_action(&editing, false, true, true, "z", None),
            NotesKeyAction::Command(NotesCommand::Redo)
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "y", None),
            NotesKeyAction::Command(NotesCommand::Redo)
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
    fn notes_presentation_helpers_render_the_shared_state() {
        let state = notes_state();
        assert_eq!(notes_status_line(&state), "27 chars · 5 lines");

        let mut dirty = notes_state();
        dirty.editing = true;
        dirty.draft = "changed".to_string();
        assert!(dirty.is_dirty());
        assert_eq!(notes_status_line(&dirty), "7 chars · 1 lines · edited");

        let mut filtered = notes_state();
        filtered.tag_filter = Some("travel".to_string());
        filtered.status = "saved".to_string();
        assert_eq!(notes_status_line(&filtered), "27 chars · 5 lines · #travel");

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
