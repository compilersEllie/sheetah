//! Sheetah's Parallax shell: notes, a spreadsheet grid and a vault tree backed
//! by the shared [`sheetah_model`] sessions.
//!
//! The spreadsheet grid renders `SpreadsheetSession` state and drives cell
//! selection, editing, movement and table rename through the session, so the
//! same domain model powers this shell and the GPUI desktop shell. Notes run on
//! `NotesSession`; the vault tree is loaded from the sessions (see
//! `load_tree_files`) until the workspace filesystem backends land.

mod capability;

#[cfg(target_os = "android")]
mod android_saf;

use markdown_editor::{cell_plain, invalid_cells_for_kind, is_table_divider};
use parallax::gpui::{
    Autocapitalize, FontWeight, InteractiveElement, KeyDownEvent, PathPromptOptions, Subscription,
    TextInputAction, TextInputConfiguration, transparent_black,
};
use parallax::prelude::*;
use parallax::widgets::text_field::{TextField, TextFieldEvent, TextFieldPart};
use parallax::widgets::{ControlSize, ScrollView, SegmentItem, SegmentedControl};
use sheetah_model::frontend::{
    self, ColorMode, Command, CursorMovement, FilePickerMode, InlineStyle, InputMode, LinkKind,
    MarkdownLineKind, NodeId as TreeNodeId, NoteId, NotesSession, PathPrompt, SessionWorker,
    SpreadsheetSession, TableId, TableSummary, ThemePalette, TreeView, ViewId, WorkspaceTree,
    close_tab, column_editor_heading, command_step_signature, csv_file_name_for_table,
    filtered_options, looks_like_markdown, note_counts, open_or_activate_tab,
    ordered_entry_indexes, record_recent, render_markdown_cached, selected_cell_address,
    spreadsheet_column_name, table_title, toggle_pin,
};
#[cfg(feature = "backend-sqlite")]
use sheetah_model::frontend::{BackendConfig, Settings};
use std::future::Future;

/// Notes session backing the shell: runtime-selected (file vault or backend).
type NotesHandle = frontend::SharedNotesSession;

// Whole-string draft sync for IME-backed fields goes through the model's
// whole-draft setters (`set_edit_draft`, `set_rename_draft`,
// `set_column_editor_name`, `set_path_draft`, `set_palette_query`) instead of
// replaying char-by-char edits.

fn build_any_note_store(
    kind: frontend::NoteStoreKind,
    session: &SpreadsheetSession,
    vault: std::path::PathBuf,
) -> frontend::AnyNoteStore {
    match kind {
        frontend::NoteStoreKind::Backend => frontend::AnyNoteStore::Backend(
            frontend::BackendNoteStore::new(session.active_backend_sync()),
        ),
        frontend::NoteStoreKind::File => {
            let vault_str = vault.to_string_lossy();
            if vault_str.starts_with("content://") {
                #[cfg(target_os = "android")]
                {
                    frontend::AnyNoteStore::Saf(frontend::SafNoteStore::new(
                        vault_str.into_owned(),
                        std::sync::Arc::new(crate::android_saf::AndroidSafBridge),
                    ))
                }
                #[cfg(not(target_os = "android"))]
                {
                    let _ = vault_str;
                    frontend::AnyNoteStore::Memory(frontend::InMemoryNoteStore::new())
                }
            } else {
                frontend::AnyNoteStore::File(frontend::FileNoteStore::new(vault))
            }
        }
    }
}

/// Translate a Parallax key event into the shared platform-neutral key used
/// by the grid command keymap. This is the Parallax adapter for the
/// `sheetah-conformance` key-script scripts.
fn translate_ctrl_key(key: &str, key_char: Option<&str>) -> Option<sheetah_model::frontend::Key> {
    let ch = key_char.or(Some(key)).and_then(|s| s.chars().next())?;
    Some(sheetah_model::frontend::Key::char(ch.to_ascii_lowercase()))
}

fn translate_grid_key(key: &str, key_char: Option<&str>) -> Option<sheetah_model::frontend::Key> {
    match key.to_ascii_lowercase().as_str() {
        "left" => Some(sheetah_model::frontend::Key::Left),
        "right" => Some(sheetah_model::frontend::Key::Right),
        "up" => Some(sheetah_model::frontend::Key::Up),
        "down" => Some(sheetah_model::frontend::Key::Down),
        "enter" => Some(sheetah_model::frontend::Key::Enter),
        "escape" => Some(sheetah_model::frontend::Key::Escape),
        "tab" => Some(sheetah_model::frontend::Key::Tab),
        "backspace" => Some(sheetah_model::frontend::Key::Backspace),
        "delete" => Some(sheetah_model::frontend::Key::Delete),
        "home" => Some(sheetah_model::frontend::Key::Home),
        "end" => Some(sheetah_model::frontend::Key::End),
        "pageup" | "pagedown" => None,
        _ => {
            let s = key_char.unwrap_or(key);
            let mut chars = s.chars();
            let ch = chars.next()?;
            (chars.next().is_none()).then(|| sheetah_model::frontend::Key::char(ch))
        }
    }
}
fn build_notes_handle(
    kind: frontend::NoteStoreKind,
    session: &SpreadsheetSession,
    vault: std::path::PathBuf,
) -> NotesHandle {
    use std::sync::Arc;
    use tokio::sync::RwLock;
    frontend::NotesSession::new(Arc::new(RwLock::new(build_any_note_store(
        kind, session, vault,
    ))))
}

/// Open the column editor for `column` and return the name to seed the field
/// with. The shared `Command::BeginColumnEditor` opens on the *selected*
/// column, so a tapped column that is not selected still opens directly.
fn open_column_editor(session: &SpreadsheetSession, column: u32) -> Option<String> {
    let _ = pollster::block_on(session.dispatch(Command::BeginColumnEditorAt(column)));
    session.column_editor().map(|editor| editor.name)
}

/// Write `text` into the column editor and commit it through the session.
async fn commit_column_editor_text(session: &SpreadsheetSession, text: &str) {
    let _ = session
        .dispatch(Command::SetDraftText(text.to_owned()))
        .await;
    match session.dispatch(Command::Commit).await {
        Ok(_) if session.column_editor().is_some() => {
            let (status, editor, cells) = session.with_state(|state| {
                (
                    state.status.clone(),
                    state.column_editor.clone(),
                    state.cells.clone(),
                )
            });
            log::error!("column commit rejected: {status}");
            if let Some(editor) = editor {
                let invalid = invalid_cells_for_kind(&cells, editor.column as usize, editor.kind());
                for (row, cell) in invalid {
                    log::error!(
                        "invalid cell r{}c{} cannot convert to {}: {cell:?}",
                        row + 1,
                        editor.column + 1,
                        editor.kind().label(),
                    );
                }
            }
        }
        Ok(_) => log::info!("column committed"),
        Err(error) => log::error!("column commit failed: {error}"),
    }
}

/// Which shell text field an IME configuration is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldKind {
    Note,
    Cell,
    Rename,
    Column,
    Palette,
    NewFolder,
    TreeRename,
}

/// IME configuration for a field. The widget default disables all text
/// assistance (`TextInputConfiguration::default`), which also turns off
/// Gboard glide typing and suggestions; every field opts back in here so
/// swipe typing, speech-to-text, autocomplete and multi-language IMEs work.
fn ime_configuration(kind: FieldKind) -> TextInputConfiguration {
    TextInputConfiguration {
        autocorrect: true,
        autocapitalize: match kind {
            FieldKind::Note => Autocapitalize::Sentences,
            _ => Autocapitalize::None,
        },
        suggestions: true,
        input_action: match kind {
            FieldKind::Note => TextInputAction::Unspecified,
            _ => TextInputAction::Done,
        },
        keyboard_type: parallax::gpui::KeyboardType::Text,
        secure: false,
        autofill: None,
    }
}

/// Create the next free `ViewN` on the active table and switch to it.
async fn create_next_view(session: &SpreadsheetSession) {
    let name = session.next_view_name();
    if let Err(error) = session.dispatch(Command::CreateView(name)).await {
        log::error!("create view failed: {error}");
    }
}

/// Switch the active table to `id`'s view.
async fn select_view_by_id(session: &SpreadsheetSession, id: ViewId) {
    let _ = session.dispatch(Command::SelectView(id)).await;
}

/// Delete a view of the active table (the session refuses the last view).
async fn delete_view_by_id(session: &SpreadsheetSession, id: ViewId) {
    if let Err(error) = session.dispatch(Command::DeleteView(id)).await {
        log::error!("delete view failed: {error}");
    }
}

/// Write `text` into the view rename draft and commit it through the session.
async fn commit_view_rename_text(session: &SpreadsheetSession, text: &str) {
    let _ = session
        .dispatch(Command::SetDraftText(text.to_owned()))
        .await;
    if let Err(error) = session.dispatch(Command::Commit).await {
        log::error!("view rename failed: {error}");
    }
}

/// Cycle the open column editor's type through the command layer.
async fn cycle_column_kind(session: &SpreadsheetSession, delta: i32) {
    dispatch(session, Command::CycleColumnKind(delta)).await;
}

/// Run one spreadsheet command through the session dispatcher (the shell's
/// table toolbar goes through `Command`, not session mutators directly).
async fn dispatch(session: &SpreadsheetSession, command: Command) {
    if let Err(error) = session.dispatch(command).await {
        log::error!("dispatch failed: {error}");
    }
}

async fn dispatch_add_row(session: &SpreadsheetSession) {
    dispatch(session, Command::AddRow).await;
}

async fn dispatch_add_column(session: &SpreadsheetSession) {
    dispatch(session, Command::AddColumn).await;
}

async fn dispatch_cycle_sort_at(session: &SpreadsheetSession, column: u32) {
    dispatch(session, Command::CycleSortAt(column)).await;
}

async fn dispatch_begin_filter_at(session: &SpreadsheetSession, column: u32) {
    dispatch(session, Command::BeginFilterAt(column)).await;
}

async fn dispatch_delete_row(session: &SpreadsheetSession) {
    dispatch(session, Command::DeleteRow).await;
}

async fn dispatch_insert_row_at(session: &SpreadsheetSession) {
    dispatch(session, Command::InsertRowAt).await;
}

async fn dispatch_insert_column_at(session: &SpreadsheetSession) {
    dispatch(session, Command::InsertColumnAt).await;
}

async fn dispatch_delete_column(session: &SpreadsheetSession) {
    dispatch(session, Command::DeleteColumn).await;
}

async fn dispatch_move_column(session: &SpreadsheetSession, delta: i32) {
    dispatch(session, Command::MoveColumn(delta)).await;
}

/// Autosave one cell-field change: replace the draft and commit it through
/// the session in one step (no Save button). A programmatic echo of the
/// already-displayed value is skipped.
async fn autosave_cell(session: &SpreadsheetSession, text: &str) {
    let (displayed, mode) = session.with_state(|state| {
        (
            state
                .displayed_cell(state.selected_column(), state.selected_row())
                .to_string(),
            state.input_mode(),
        )
    });
    if displayed == text && mode != InputMode::Editing {
        return;
    }
    let _ = session.dispatch(Command::StartEdit).await;
    let _ = session
        .dispatch(Command::SetDraftText(text.to_owned()))
        .await;
    if let Err(error) = session.dispatch(Command::Commit).await {
        log::error!("cell autosave failed: {error}");
    }
}

/// Zero-width sentinel seeded at the start of the inline line field. The
/// field emits no event for backspace at position 0, so deleting this
/// invisible prefix (caret lands at 0 with the line text unchanged) is how
/// backspace-at-line-start joins onto the previous line.
const LINE_SENTINEL: &str = "\u{200b}";

/// Whether a pretty link destination is an internal note link a tap should
/// follow (external URLs and table references are not note follows).
fn open_note_names(panes: &[Pane]) -> Vec<String> {
    panes
        .iter()
        .filter_map(|pane| match pane {
            Pane::Note(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

fn followable_note_link_dest(dest: &str) -> bool {
    !dest.is_empty()
        && !dest.starts_with("http://")
        && !dest.starts_with("https://")
        && !dest.starts_with("sheetah:table/")
        && !dest.starts_with("table:")
}

/// Autosave one inline line-field change onto draft line `line_index`:
/// re-anchor the cursor to that line, replace its contents with the field
/// text, and commit. Re-anchoring per change makes the splice idempotent no
/// matter where the model cursor drifted. Echoes of the current line are
/// skipped. When the field text gained newlines (Enter in the multi-line
/// field), returns a reseed `(line, text, caret)` for the segment after the
/// caret so the field can move to the new line.
async fn autosave_note_line<S: sheetah_model::frontend::NoteStore>(
    notes: &NotesSession<S>,
    line_index: usize,
    text: &str,
    caret: usize,
) -> Option<(usize, String, usize)> {
    use sheetah_model::notes_command::NotesCommand;
    let _ = notes.dispatch(NotesCommand::EnsureEditing).await;
    let current = notes.draft_line(line_index);
    if current == text {
        return None;
    }
    let _ = notes.dispatch(NotesCommand::CursorToLine(line_index)).await;
    let _ = notes
        .dispatch(NotesCommand::MoveCursor {
            movement: CursorMovement::LineStart,
            extend: false,
        })
        .await;
    let _ = notes
        .dispatch(NotesCommand::MoveCursor {
            movement: CursorMovement::LineEnd,
            extend: true,
        })
        .await;
    let _ = notes
        .dispatch(NotesCommand::InsertText(text.to_string()))
        .await;
    if let Err(error) = notes.dispatch(NotesCommand::CommitEdit).await {
        log::error!("note line autosave failed: {error}");
        return None;
    }
    if !text.contains('\n') {
        return None;
    }
    let caret = caret.min(text.len());
    let prefix = &text[..caret];
    let added_lines = prefix.matches('\n').count();
    let reseed_text = text[caret..].split('\n').next().unwrap_or("").to_string();
    Some((line_index + added_lines, reseed_text, 0))
}

/// Join draft line `line_index` onto the previous line (backspace at the
/// start of the inline field). Returns a reseed for the joined line with
/// the caret at the junction.
async fn join_note_line<S: sheetah_model::frontend::NoteStore>(
    notes: &NotesSession<S>,
    line_index: usize,
) -> Option<(usize, String, usize)> {
    if line_index == 0 {
        return None;
    }
    use sheetah_model::notes_command::NotesCommand;
    let _ = notes.dispatch(NotesCommand::EnsureEditing).await;
    // Out-of-range line: nothing to join (draft_line would mask it).
    let previous = notes.with_state(|state| {
        state
            .draft
            .split('\n')
            .nth(line_index - 1)
            .map(str::to_string)
    })?;
    let junction = previous.len();
    let _ = notes.dispatch(NotesCommand::CursorToLine(line_index)).await;
    let _ = notes
        .dispatch(NotesCommand::MoveCursor {
            movement: CursorMovement::LineStart,
            extend: false,
        })
        .await;
    let _ = notes.dispatch(NotesCommand::Backspace).await;
    if let Err(error) = notes.dispatch(NotesCommand::CommitEdit).await {
        log::error!("note line join failed: {error}");
        return None;
    }
    let joined = notes.draft_line(line_index - 1);
    Some((line_index - 1, joined, junction))
}

/// Open an external URL: Android `ACTION_VIEW` intent on device, the
/// platform opener on desktop builds.
fn open_external_url(window: &mut Window, cx: &mut Context<Demo>, url: &str) {
    #[cfg(target_os = "android")]
    {
        let _ = cx;
        android_open_url(window, url);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = window;
        cx.open_url(url);
    }
}

#[cfg(target_os = "android")]
fn android_open_url(window: &Window, url: &str) {
    use parallax::android::jni::objects::JValue;
    let _ = parallax::android::with_activity(window, |env, activity| {
        let url_string = env.new_string(url).ok()?;
        let uri = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&url_string)],
            )
            .ok()?
            .l()
            .ok()?;
        let action = env.new_string("android.intent.action.VIEW").ok()?;
        let intent = env
            .new_object(
                "android/content/Intent",
                "(Ljava/lang/String;Landroid/net/Uri;)V",
                &[JValue::Object(&action), JValue::Object(&uri)],
            )
            .ok()?;
        env.call_method(
            activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )
        .ok()?;
        Some(())
    });
}

/// Autosave one note-field change: start editing if needed, replace the
/// draft, and commit it. Echoes of the displayed source are skipped.
/// (Superseded in the shell by `autosave_note_line`; kept for its test.)
#[cfg(test)]
async fn autosave_note<S: sheetah_model::frontend::NoteStore>(notes: &NotesSession<S>, text: &str) {
    let state = notes.state();
    if text == state.displayed_source() {
        return;
    }
    if !state.editing {
        notes.start_edit();
    }
    notes.set_draft(text.to_string());
    if let Err(error) = notes.commit_edit().await {
        log::error!("note autosave failed: {error}");
    }
}

/// Open the session command palette (the Android entry point: the app-bar
/// Commands button, since there is no keyboard shortcut harness here).
async fn open_palette(session: &SpreadsheetSession) {
    dispatch(session, Command::BeginCommandPalette).await;
}

/// Choose palette entry `ix` and run it in one atomic dispatch, so the
/// absolute-index selection cannot race the `Commit` that executes it.
async fn run_palette_entry(session: &SpreadsheetSession, ix: usize) {
    dispatch(session, Command::RunPaletteEntryAt(ix)).await;
}

/// The appearance mode the shell starts in: follow the OS until the user picks
/// a forced mode in settings. (Persisting the choice in the global/workspace
/// config file arrives with the workspace-config phases; see
/// `docs/workspace_backends_plan.md`.)
#[cfg(not(feature = "backend-sqlite"))]
const DEFAULT_APPEARANCE_MODE: ColorMode = ColorMode::Auto;

fn set_caret(
    field: &mut TextField,
    caret: usize,
    window: &mut Window,
    cx: &mut Context<TextField>,
) {
    let mut selection = field.selection();
    selection.base = caret;
    selection.extent = caret;
    field.set_selection(selection, window, cx);
}

/// Render one GFM table block (header + divider + body, no surrounding
/// blank lines) as a real grid.
fn render_markdown_table(
    block: &str,
    ix: usize,
    cx: &mut Context<Demo>,
) -> parallax::gpui::Stateful<Div> {
    let colors = cx.theme().colors;
    let document = render_markdown_cached(block);
    let mut grid: Vec<AnyElement> = Vec::new();
    for line in document.lines.iter().cloned() {
        if !matches!(line.kind, MarkdownLineKind::TableRow) {
            continue;
        }
        let Some(table) = line.table.clone() else {
            continue;
        };
        if table.divider {
            continue;
        }
        let header = table.header;
        let mut row_div = div().flex().w_full();
        for cell in &table.cells {
            let cell_div = div()
                .flex_1()
                .px_1()
                .py_1()
                .border_1()
                .border_color(colors.border)
                .when(header, |cell| cell.font_weight(FontWeight::BOLD))
                .child(cell_plain(cell));
            row_div = row_div.child(cell_div);
        }
        grid.push(row_div.into_any_element());
    }
    let table = div().flex().flex_col().w_full().children(grid);
    // Wide tables scroll horizontally instead of overflowing.
    div()
        .id(ElementId::named_usize("note-table-scroll", ix))
        .w_full()
        .overflow_x_scroll()
        .child(table)
}

/// Fixed row height (dp) for a note line, by heading level. Rendered and
/// editing rows share it so entering edit mode does not shift other lines.
fn line_row_height(line: &str) -> f32 {
    let trimmed = line.trim_start();
    if trimmed.starts_with("# ") {
        44.0
    } else if trimmed.starts_with("## ") {
        40.0
    } else {
        36.0
    }
}

/// One entry handed to the tree builder by a loader: a workspace-relative
/// path plus its loaded content (`None` for an explicit empty directory).
/// This is the seam the filesystem backends in
/// `docs/workspace_backends_plan.md` will feed.
#[derive(Clone)]
struct TreeFile {
    path: std::path::PathBuf,
    content: Option<String>,
}

/// One entry of the in-app filesystem browser (see `Demo::fs_browser_dir`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct FsEntry {
    name: String,
    path: std::path::PathBuf,
    is_dir: bool,
}

/// What answering from the filesystem browser means: the workspace step
/// takes the browsed folder, an import takes the tapped file, and an
/// export takes the browsed folder plus the suggested file name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FsBrowserAction {
    Workspace,
    Import,
    Export,
}

/// List `dir`'s entries, directories first then files, each name-sorted.
/// Errors carry the path so the browser can show *why* a folder is empty.
fn list_fs_entries(dir: &std::path::Path) -> Result<Vec<FsEntry>, String> {
    let mut entries = Vec::new();
    let read = std::fs::read_dir(dir)
        .map_err(|error| format!("Cannot read {}: {error}", dir.display()))?;
    for entry in read {
        let entry = entry.map_err(|error| error.to_string())?;
        entries.push(FsEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path(),
            is_dir: entry.file_type().is_ok_and(|kind| kind.is_dir()),
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// Sanitise a user-typed directory path: relative, non-empty components, no
/// traversal. Returns `None` for anything else.
fn sanitized_dir_path(input: &str) -> Option<std::path::PathBuf> {
    if input.trim().starts_with('/') {
        return None;
    }
    let trimmed = input.trim().trim_matches('/');
    if trimmed.is_empty()
        || trimmed
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(std::path::PathBuf::from(trimmed))
}

/// Rewrite every entry path equal to `from` or under `from/` to the same
/// suffix under `to`. Returns the number of entries rewritten.
fn rewrite_path_prefix(
    files: &mut [TreeFile],
    from: &std::path::Path,
    to: &std::path::Path,
) -> usize {
    let mut rewritten = 0;
    for entry in files.iter_mut() {
        if entry.path == from {
            entry.path = to.to_path_buf();
            rewritten += 1;
        } else if let Ok(suffix) = entry.path.strip_prefix(from) {
            entry.path = to.join(suffix);
            rewritten += 1;
        }
    }
    rewritten
}

/// Rename a file or directory path prefix in the loaded entries. Returns
/// false when nothing matches or a target path already exists.
fn rename_path_prefix(
    files: &mut [TreeFile],
    from: &std::path::Path,
    to: &std::path::Path,
) -> bool {
    if from == to {
        return false;
    }
    let targets: Vec<std::path::PathBuf> = files
        .iter()
        .filter_map(|f| {
            if f.path == from {
                Some(to.to_path_buf())
            } else {
                f.path.strip_prefix(from).ok().map(|suffix| to.join(suffix))
            }
        })
        .collect();
    if targets.is_empty()
        || targets.iter().any(|t| {
            files
                .iter()
                .any(|f| &f.path == t && !targets.contains(&f.path))
        })
    {
        return false;
    }
    rewrite_path_prefix(files, from, to) > 0
}

/// Move the file or directory at `from` under directory `to_dir`. A file
/// keeps its name under the target; a directory moves with its contents.
/// `extra_dirs` (created directories with no entries) are rewritten in
/// place. Returns false for missing sources, existing targets, or moving a
/// directory into itself.
fn move_path_under_dir(
    files: &mut [TreeFile],
    extra_dirs: &mut [std::path::PathBuf],
    from: &std::path::Path,
    to_dir: &std::path::Path,
) -> bool {
    let Some(file_name) = from.file_name() else {
        return false;
    };
    if to_dir == from || to_dir.starts_with(from) {
        return false;
    }
    let target = to_dir.join(file_name);
    let source_in_files = files.iter().any(|f| f.path.strip_prefix(from).is_ok());
    let source_in_dirs = extra_dirs.iter().any(|d| d.strip_prefix(from).is_ok());
    if !source_in_files && !source_in_dirs {
        return false;
    }
    if files.iter().any(|f| f.path == target) || extra_dirs.iter().any(|d| d == &target) {
        return false;
    }
    let rewritten_files = if source_in_files {
        rename_path_prefix(files, from, &target)
    } else {
        false
    };
    let mut rewritten_dirs = false;
    for dir in extra_dirs.iter_mut() {
        if dir.as_path() == from {
            *dir = target.clone();
            rewritten_dirs = true;
        } else if let Ok(suffix) = dir.strip_prefix(from) {
            *dir = target.join(suffix);
            rewritten_dirs = true;
        }
    }
    rewritten_files || rewritten_dirs
}

/// What a tree entry renames through: notes and sheets keep their session
/// identity; directories and other files are path rewrites.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RenameTarget {
    Note(String),
    Sheet(String),
    Directory(std::path::PathBuf),
    File(std::path::PathBuf),
}

fn rename_target_for_label(label: &str) -> RenameTarget {
    let path = label.replace(" / ", "/");
    if let Some(rest) = path.strip_prefix("notes/")
        && let Some(name) = rest.strip_suffix(".md")
    {
        return RenameTarget::Note(name.to_string());
    }
    if let Some(rest) = path.strip_prefix("sheets/")
        && let Some(name) = rest.strip_suffix(".csv")
    {
        return RenameTarget::Sheet(name.to_string());
    }
    let path_buf = std::path::PathBuf::from(&path);
    let is_file = path_buf
        .file_name()
        .map(|n| n.to_string_lossy().contains('.'))
        .unwrap_or(false);
    if is_file {
        RenameTarget::File(path_buf)
    } else {
        RenameTarget::Directory(path_buf)
    }
}

/// Walk the whole tree (expanded or not), collecting `(path, is_dir)`
/// per entry; `names` accumulates path components. Collapsed children
/// included.
fn collect_all_names(nodes: &[FileNode], names: &mut Vec<String>, out: &mut Vec<(String, bool)>) {
    for node in nodes {
        names.push(node.name.clone());
        let path = names.join("/");
        let is_dir = node.content.is_none();
        out.push((path, is_dir));
        collect_all_names(&node.children, names, out);
        names.pop();
    }
}

/// One in-flight column type conversion with invalid cells.
#[derive(Clone, Debug)]
struct ConversionInFlight {
    id: usize,
    table_name: String,
    column_name: String,
    column: usize,
    kind_index: usize,
    kind_label: String,
    invalid: Vec<(usize, String)>,
}

impl ConversionInFlight {
    fn kind(&self) -> sheetah_model::frontend::ColumnKind {
        let options = sheetah_model::frontend::ColumnKind::OPTIONS;
        options[self.kind_index % options.len()]
    }
}

/// Flattened conversion error row for the shared error list.
#[derive(Clone, Debug)]
struct ConversionError {
    conversion_id: usize,
    conversion_title: String,
    row: usize,
    column: usize,
    value: String,
    error_index: usize,
}

/// One option in a `PaletteFlow` step.
#[derive(Clone, Debug)]
struct PaletteOption {
    label: String,
    value: String,
}

/// A multi-step question + answer command-palette flow. Each `submit`
/// answers one question; when all questions are answered, `complete`
/// runs. All fields required by a command are collected before it runs.
#[derive(Clone, Debug)]
struct PaletteFlow {
    /// What is being asked (`folder-move`, ...).
    id: String,
    /// Short title.
    title: String,
    /// Current question text.
    prompt: String,
    /// Choices for this step.
    options: Vec<PaletteOption>,
    /// Answers collected so far.
    answers: Vec<String>,
    /// Highlight index in the filtered options.
    selected: usize,
    /// Current query (from the palette field).
    query: String,
    /// This step takes free text rather than picking an option.
    free_text: bool,
}

/// A single-component file/new name: trimmed, no separators or traversal.
fn sanitized_file_name(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Rename the selected note (uid preserved by the session) and return its
/// new slug label.
async fn rename_note_to<S: sheetah_model::frontend::NoteStore>(
    notes: &NotesSession<S>,
    new_name: &str,
) -> Option<String> {
    if notes.rename_note(new_name).await.is_err() {
        return None;
    }
    notes.selected_note().map(|id| id.as_str().to_string())
}

/// Follow a note link from the Links list at the foot of a note (the
/// session creates an unresolved target note, like GPUI's drawer).
async fn follow_link_to<S: sheetah_model::frontend::NoteStore>(
    notes: &NotesSession<S>,
    target: &str,
) {
    if let Err(error) = notes.follow_link(target).await {
        log::error!("follow note link {target} failed: {error}");
    }
}

/// Open a note by id (a tap on a Backlinks row).
async fn open_note_by_id<S: sheetah_model::frontend::NoteStore>(
    notes: &NotesSession<S>,
    id: &NoteId,
) {
    if let Err(error) = notes.select_note(id.clone()).await {
        log::error!("open note failed: {error}");
    }
}

/// Rename a table (identity preserved) through the session rename form API.
async fn rename_sheet_to(session: &SpreadsheetSession, id: TableId, new_name: &str) {
    if session.dispatch(Command::SelectTable(id)).await.is_err() {
        return;
    }
    dispatch(session, Command::BeginRename).await;
    session.set_rename_draft(new_name);
    if let Err(error) = session.commit_rename().await {
        log::error!("rename table failed: {error}");
    }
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
            expanded: false,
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
    fn insert(nodes: &mut Vec<FileNode>, components: &[std::ffi::OsString], content: Option<&str>) {
        let Some(first) = components.first() else {
            return;
        };
        let name = first.to_string_lossy().into_owned();
        if components.len() == 1 {
            if let Some(content) = content {
                nodes.push(FileNode::file(name, content));
            } else if !nodes.iter().any(|n| n.content.is_none() && n.name == name) {
                nodes.push(FileNode::dir(name, Vec::new()));
            }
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
            insert(&mut roots, &components, file.content.as_deref());
        }
    }
    sort_level(&mut roots);
    roots
}

/// Load the file tree's contents from the live sessions: every note (by
/// name, with its stored source) under `notes/`, and every table as CSV
/// under `sheets/<table name>.csv`. Until Android storage exists these
/// come from the in-memory sessions seeded at startup.
async fn load_tree_files<S: sheetah_model::frontend::NoteStore>(
    notes: &NotesSession<S>,
    session: &SpreadsheetSession,
) -> Vec<TreeFile> {
    let mut files = Vec::new();
    for summary in notes.note_summaries().iter() {
        let rel = if summary.title.contains('/') {
            summary.title.trim_end_matches(".md").to_string()
        } else {
            format!("{}.md", summary.id.as_str())
        };
        // Lazy: don't read all note bodies at startup.
        files.push(TreeFile {
            path: std::path::PathBuf::from("notes").join(rel),
            content: Some(String::new()),
        });
    }
    // Every table as a CSV file under sheets/, named by table, read with
    // `snapshot_table` so loading never switches the active table. The
    // header comes from the active table's column names; other tables use
    // the default spreadsheet column names (snapshots carry no headings).
    let tables = session.tables();
    let active_table = session.table_id();
    let column_names = session.with_state(|state| state.column_names.clone());
    for table in &tables {
        match session.snapshot_table(table.id).await {
            Ok(rows) => {
                let header: Vec<String> = if Some(table.id) == active_table {
                    column_names.clone()
                } else {
                    let width = rows.first().map_or(0, Vec::len);
                    (0..width).map(spreadsheet_column_name).collect()
                };
                let mut records = vec![header];
                records.extend(rows);
                files.push(TreeFile {
                    path: std::path::PathBuf::from("sheets")
                        .join(csv_file_name_for_table(&table.name)),
                    content: Some(frontend::csv::write(&records)),
                });
            }
            Err(error) => log::error!("loading {} for the file tree failed: {error}", table.name),
        }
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

/// One open document (or the Settings page). Tabs are documents, not modes:
/// each tab is a note, a table, a previewed file, or Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pane {
    /// A note, by its (slug) name.
    Note(String),
    /// A spreadsheet table, by id.
    Sheet(TableId),
    /// A previewed file, by tree index path.
    File(Vec<usize>),
    Settings,
}

fn pane_title(pane: &Pane, tables: &[TableSummary]) -> String {
    match pane {
        Pane::Note(name) => name.clone(),
        Pane::Sheet(id) => table_title(tables, *id),
        Pane::File(_) => "File".to_string(),
        Pane::Settings => "Settings".to_string(),
    }
}

/// Tab icon key for `pane`: a vendored Lucide name resolved by [`icon`]
/// (`note` is the lined document, `table` the square grid, `settings` the
/// gear), except previewed files, which keep the `▥` glyph. The document
/// vs grid pair replaces the old `▤`/`▦` glyphs, near-identical small
/// filled squares that were hard to tell apart in the tab strip.
fn pane_icon(pane: &Pane) -> &'static str {
    match pane {
        Pane::Note(_) => "note",
        Pane::Sheet(_) => "table",
        Pane::File(_) => "▥",
        Pane::Settings => "settings",
    }
}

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

fn collapse_all_dirs(nodes: &mut [FileNode]) {
    for node in nodes {
        if node.content.is_none() {
            node.expanded = false;
            collapse_all_dirs(&mut node.children);
        }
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

fn node_content_by_path(nodes: &[FileNode], path: &[usize]) -> Option<String> {
    let (first, rest) = path.split_first()?;
    let node = nodes.get(*first)?;
    if rest.is_empty() {
        node.content.clone()
    } else {
        node_content_by_path(&node.children, rest)
    }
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

/// Rising Bars app-icon colours (left → right) and bar heights in the 256px master space.
const RISING_BAR_COLORS: [u32; 5] = [0x8A7663, 0xB99B78, 0xD8BE96, 0xED8F2F, 0xF07F24];
const RISING_BAR_HEIGHTS: [f32; 5] = [32., 52., 78., 108., 142.];

/// The Rising Bars app icon drawn from divs (same no-`AssetSource` constraint as [`glyph`]):
/// dark rounded tile, five ascending bars on a shared baseline, cream axis rule. Geometry mirrors
/// `packaging/icons/sheetah.svg` at 256px (24px bars, 12px gaps starting at x=44, bottoms at y=184,
/// baseline y=196) — keep in sync with `docs/branding.md`.
fn rising_bars(tile: f32) -> impl IntoElement {
    let s = tile / 256.;
    let mut icon = div()
        .relative()
        .size(px(tile))
        .rounded(px(24. * s))
        .overflow_hidden()
        .bg(parallax::gpui::rgb(0x17120F));
    for (ix, (height, color)) in RISING_BAR_HEIGHTS.iter().zip(RISING_BAR_COLORS).enumerate() {
        icon = icon.child(
            div()
                .absolute()
                .left(px((44. + ix as f32 * 36.) * s))
                .top(px((184. - height) * s))
                .w(px(24. * s))
                .h(px(height * s))
                .bg(parallax::gpui::rgb(color)),
        );
    }
    icon.child(
        div()
            .absolute()
            .left(px(36. * s))
            .top(px(196. * s))
            .w(px(184. * s))
            .h(px(8. * s))
            .bg(parallax::gpui::rgb(0xD8BE96)),
    )
}

/// An SVG icon from a vendored MIT/ISC pack (Lucide). `currentColor` is
/// replaced with `color_hex`; no `AssetSource` hook is needed because
/// `Svg` accepts inline data. Returns a `size` dp square element.
fn lucide_icon(svg_source: &str, color_hex: &str, size: f32) -> impl IntoElement {
    let svg = svg_source.replace("currentColor", color_hex);
    let bytes = svg.into_bytes();
    let color = if color_hex == "#FFFFFF" {
        parallax::gpui::Hsla::white()
    } else {
        parallax::gpui::Hsla::black()
    };
    parallax::gpui::svg()
        .data(&bytes)
        .w(px(size))
        .h(px(size))
        .flex_none()
        .text_color(color)
}

/// Hex colour for icons: black on light, white on dark (monochrome match).
fn icon_color_hex(cx: &Context<Demo>) -> &'static str {
    match cx.theme().appearance {
        parallax::widgets::Appearance::Light => "#000000",
        parallax::widgets::Appearance::Dark => "#FFFFFF",
    }
}

/// The vendored SVG source for a Lucide icon `name` (`sheetah-parallax/icons/`).
fn icon_source(name: &str) -> &'static str {
    match name {
        "settings" => include_str!("../icons/settings.svg"),
        "folder-plus" => include_str!("../icons/folder-plus.svg"),
        "folder-arrow" => include_str!("../icons/folder-symlink.svg"),
        "file-plus" => include_str!("../icons/file-plus.svg"),
        "note" => include_str!("../icons/note.svg"),
        "table" => include_str!("../icons/table.svg"),
        "bookmark" => include_str!("../icons/bookmark.svg"),
        "pin" => include_str!("../icons/pin.svg"),
        "dice" => include_str!("../icons/dice.svg"),
        _ => include_str!("../icons/arrow-right.svg"),
    }
}

/// A Lucide icon `name`, vendored under `sheetah-parallax/icons/`, tinted
/// black/white for the current appearance.
fn icon(name: &str, cx: &Context<Demo>) -> impl IntoElement {
    lucide_icon(icon_source(name), icon_color_hex(cx), 18.)
}

/// Icon colour for a tab chip: the active chip inverts to the theme's
/// primary background, so its icon takes the opposite tint to the
/// appearance-based [`icon_color_hex`] an inactive chip uses.
fn tab_icon_color_hex(cx: &Context<Demo>, active: bool) -> &'static str {
    tab_icon_color_hex_for(cx.theme().appearance, active)
}

fn tab_icon_color_hex_for(appearance: parallax::widgets::Appearance, active: bool) -> &'static str {
    use parallax::widgets::Appearance;
    match (appearance, active) {
        (Appearance::Light, true) | (Appearance::Dark, false) => "#FFFFFF",
        (Appearance::Light, false) | (Appearance::Dark, true) => "#000000",
    }
}

struct Demo {
    /// Open documents (notes, tables, files) plus the Settings pane. Tabs
    /// are documents, not modes.
    tabs: Vec<Pane>,
    active_tab: usize,
    /// The autohide side menu (file/table switcher) is open.
    show_menu: bool,
    /// `Some(cursor line)`: that line renders as the inline field, every
    /// other line pretty (live preview, no whole-note edit mode).
    editing_line: Option<usize>,
    /// The line field was seeded with a leading zero-width sentinel (see
    /// `LINE_SENTINEL`): deleting it via backspace-at-line-start is the
    /// join-with-previous-line gesture.
    line_field_sentinel: bool,
    /// Reseed queued by a worker job (line split/join), applied next render
    /// where a window is available for `set_text`: (line, text, caret byte).
    pending_line_field: Option<(usize, String, usize)>,
    /// Visited-file history for Android/system back-forward navigation.
    nav_back: Vec<Pane>,
    nav_forward: Vec<Pane>,
    /// Suppress the next line-row click (used when a checkbox consumed the tap).
    suppress_next_note_line_click: bool,
    /// Top line index of the rendered note window (virtualization for large notes).
    note_window_start: usize,
    /// Show frontmatter/properties panel.
    show_frontmatter: bool,
    pending_begin_file_move: bool,
    pending_begin_new_folder: bool,
    pending_begin_file_rename: bool,
    pending_begin_delete_folder: bool,
    line_field: Entity<TextField>,
    cell_field: Entity<TextField>,
    rename_field: Entity<TextField>,
    filter_field: Entity<TextField>,
    column_field: Entity<TextField>,
    palette_field: Entity<TextField>,
    tag_filter_field: Entity<TextField>,
    new_folder_field: Entity<TextField>,
    /// Loaded tree entries (the loader's last snapshot); `tree` derives from
    /// these plus `extra_dirs` and `moved_files`.
    files: Vec<TreeFile>,
    /// Directories created in the side menu (empty dirs have no file entry).
    extra_dirs: Vec<std::path::PathBuf>,
    /// Presentation moves: (loaded path, moved-to path), reapplied on refresh.
    moved_files: Vec<(std::path::PathBuf, std::path::PathBuf)>,
    show_new_folder: bool,
    /// When set, the next folder tap in the tree moves this entry there.
    move_from: Option<std::path::PathBuf>,
    tree_rename_field: Entity<TextField>,
    show_rename_form: bool,
    rename_target: Option<RenameTarget>,
    /// Last tapped tree entry (file or folder), by index path.
    selected_entry: Option<Vec<usize>>,
    /// Multi-step question + answer command-palette flow, when active.
    palette_flow: Option<PaletteFlow>,
    /// In-flight type conversions with invalid cells (shared error list).
    conversions: Vec<ConversionInFlight>,
    /// Next conversion id.
    next_conversion_id: usize,
    /// Cursor into combined conversion error list for ConversionNext/Prev.
    conversion_error_cursor: usize,
    /// Clear `palette_field` on next render (needs `window`).
    pending_palette_clear: bool,
    /// Clear `tag_filter_field` on next render (needs `window`).
    pending_tag_filter_clear: bool,
    /// Seed `palette_field` for note search on next render (needs `window`).
    seed_palette_for_note_search: bool,
    /// Seed `palette_field` for table tag filter on next render (needs `window`).
    seed_palette_for_tag_filter: bool,

    /// Set when a palette run opened the rename/column form; consumed in
    /// `render` (which has the window needed to seed the field).
    seed_rename_field: bool,
    seed_filter_field: bool,
    pending_filter_clear: bool,
    seed_column_field: bool,
    seed_tag_filter_field: bool,
    /// Set by worker completions that changed the selection/table; consumed
    /// in `render` to resync the cell field (which needs a window).
    pending_cell_sync: bool,
    /// Sessions are still opening on the worker; `render` shows the loading
    /// pane instead of an empty workspace.
    starting: bool,
    /// Outcome of the last native file dialog (picked path or the error it
    /// surfaced), shown beside the sheet status until the next dialog runs.
    dialog_notice: Option<String>,
    /// Uid of the selected note as last recorded (`notes.last_opened`, in the
    /// workspace config and the global settings); render-time diffs record
    /// changes when they differ.
    last_recorded_note: Option<String>,
    /// Workspace directory last-opened notes are recorded into (retained from
    /// startup; `None` on in-memory builds).
    persistent_dir: Option<std::path::PathBuf>,
    /// `System` opens the OS document picker for CSV paths; `InApp` uses
    /// the filesystem browser below instead (the workspace step always
    /// browses: the platform layer has no folder picker).
    file_picker_mode: FilePickerMode,
    /// Where notes are stored (file vault or backend table).
    note_store_kind: frontend::NoteStoreKind,
    /// Directory the working-area filesystem browser is showing, while a
    /// `workspace.switch` step is open (`None` until the step first appears).
    fs_browser_dir: Option<std::path::PathBuf>,
    fs_browser_entries: Vec<FsEntry>,
    fs_browser_error: Option<String>,
    /// The window handle, kept for committing Android save-dialog cache
    /// files back to their chosen documents (`commit_saved_file`).
    window_handle: Option<parallax::gpui::AnyWindowHandle>,
    /// Serial worker for session jobs: submitted futures run on its own
    /// thread/runtime in submission order; `cx.spawn` only awaits results.
    worker: SessionWorker,
    /// Palette LRU: recently run entry ids, most-recent first (capped).
    recent_commands: Vec<String>,
    /// Palette pins, in pin order; always listed before recent entries.
    pinned_commands: Vec<String>,
    /// The vault tree loaded from the sessions, and the file opened from it.
    tree: Vec<FileNode>,
    selected: Option<SelectedFile>,
    tree_view: TreeView,
    /// Spreadsheet, notes, and workspace tree (single session entry point).
    workspace: frontend::WorkspaceSession<frontend::AnyNoteStore>,
    behaviour: Option<parallax::platform::behaviour::Behaviour>,
    /// Auto (the default) follows the OS light/dark setting; Light/Dark force a mode.
    /// Chosen from the sidebar settings, not from app-bar chrome.
    appearance_mode: ColorMode,
    /// Named shipped theme (stem) chosen in settings or via the command
    /// palette, when one is active. While set it wins over
    /// `appearance_mode` (which it keeps synced to the theme's own mode);
    /// picking Auto/Light/Dark clears it back to the neutral palette.
    theme_stem: Option<String>,
    _appearance: Option<Subscription>,
    _subs: Vec<Subscription>,
}

/// Persist an appearance choice (mode plus optional named theme) into the
/// attached workspace's config file (best-effort write; works on Android
/// too, where the workspace dir is the app-private files dir).
#[cfg(feature = "backend-sqlite")]
fn persist_appearance_mode(dir: &std::path::Path, mode: ColorMode, theme: Option<String>) {
    if let Err(error) = sheetah_model::frontend::WorkspaceConfig::update_at(dir, |settings| {
        settings.appearance.color_mode = mode;
        settings.appearance.theme = theme;
    }) {
        log::warn!("cannot persist appearance choice: {error}");
    }
}

/// Persist a file-picker choice into the workspace config (best-effort).
#[cfg(feature = "backend-sqlite")]
fn persist_file_picker_mode(dir: &std::path::Path, mode: FilePickerMode) {
    if let Err(error) = sheetah_model::frontend::WorkspaceConfig::update_at(dir, |settings| {
        settings.files.file_picker = mode;
    }) {
        log::warn!("cannot persist file picker choice: {error}");
    }
}

#[cfg(feature = "backend-sqlite")]
fn persist_note_store_kind(dir: &std::path::Path, kind: frontend::NoteStoreKind) {
    if let Err(error) = sheetah_model::frontend::WorkspaceConfig::update_at(dir, |settings| {
        settings.notes.store = kind;
    }) {
        log::warn!("cannot persist note store choice: {error}");
    }
}

#[cfg(feature = "backend-sqlite")]
fn persist_notes_vault_path(dir: &std::path::Path, vault: &str) {
    if let Err(error) = sheetah_model::frontend::WorkspaceConfig::update_at(dir, |settings| {
        settings.notes.vault_path = std::path::PathBuf::from(vault);
        if vault.starts_with("content://") {
            settings.notes.store = frontend::NoteStoreKind::File;
        }
    }) {
        log::warn!("cannot persist notes vault path: {error}");
    }
}

/// Where the persistent sessions live on this platform. Builds without the
/// SQLite feature have no persistent root; the fields are cfg-gated so the
/// same type flows through startup on every target.
struct PersistentRoot {
    #[cfg(feature = "backend-sqlite")]
    dir: std::path::PathBuf,
    #[cfg(feature = "backend-sqlite")]
    settings: Settings,
}

/// Normalize a screenshot-state name from env/file text (trimmed, non-empty).
fn screenshot_state_name(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

impl PersistentRoot {
    /// The workspace directory persistent state lives in (`None` on builds
    /// without persistent settings).
    fn dir(&self) -> Option<std::path::PathBuf> {
        #[cfg(feature = "backend-sqlite")]
        {
            Some(self.dir.clone())
        }
        #[cfg(not(feature = "backend-sqlite"))]
        {
            None
        }
    }

    /// The last-opened note uid from the overlaid settings (`None` on
    /// builds without persistent settings, where nothing survives a launch).
    fn last_opened(&self) -> Option<String> {
        #[cfg(feature = "backend-sqlite")]
        {
            self.settings.notes.last_opened.clone()
        }
        #[cfg(not(feature = "backend-sqlite"))]
        {
            None
        }
    }

    /// The configured note store kind.
    fn note_store_kind(&self) -> frontend::NoteStoreKind {
        #[cfg(feature = "backend-sqlite")]
        {
            self.settings.notes.store
        }
        #[cfg(not(feature = "backend-sqlite"))]
        {
            frontend::NoteStoreKind::File
        }
    }

    /// Screenshot state for the capture harness (`scripts/capture-parallax-
    /// screenshot.sh`): the `SHEETAH_SCREENSHOT_STATE` env var wins, else a
    /// one-shot `screenshot-state` file in the workspace dir (consumed on
    /// read, so a killed capture cannot strobe later launches).
    fn screenshot_state(&self) -> Option<String> {
        if let Ok(state) = std::env::var("SHEETAH_SCREENSHOT_STATE")
            && let Some(state) = screenshot_state_name(&state)
        {
            return Some(state);
        }
        #[cfg(feature = "backend-sqlite")]
        if let Ok(text) = std::fs::read_to_string(self.dir.join("screenshot-state")) {
            let _ = std::fs::remove_file(self.dir.join("screenshot-state"));
            if let Some(state) = screenshot_state_name(&text) {
                return Some(state);
            }
        }
        None
    }

    /// The file-picker preference from the overlaid settings (system picker
    /// on builds without persistent settings).
    fn file_picker(&self) -> FilePickerMode {
        #[cfg(feature = "backend-sqlite")]
        {
            self.settings.files.file_picker
        }
        #[cfg(not(feature = "backend-sqlite"))]
        {
            FilePickerMode::System
        }
    }

    /// The appearance mode from the overlaid settings (the Auto default
    /// on builds without persistent settings).
    fn appearance_mode(&self) -> ColorMode {
        #[cfg(feature = "backend-sqlite")]
        {
            self.settings.appearance.color_mode
        }
        #[cfg(not(feature = "backend-sqlite"))]
        {
            DEFAULT_APPEARANCE_MODE
        }
    }

    /// The named theme from the overlaid settings, if a persistent build
    /// recorded one (`None` on builds without settings, and whenever the
    /// user last chose a plain Auto/Light/Dark mode).
    fn theme(&self) -> Option<String> {
        #[cfg(feature = "backend-sqlite")]
        {
            self.settings.appearance.theme.clone()
        }
        #[cfg(not(feature = "backend-sqlite"))]
        {
            None
        }
    }
}

/// Startup handles, built synchronously so `Demo::new` never blocks; [`startup`]
/// opens them on the session worker. Paths resolve after the workspace
/// settings overlay, as the previous synchronous open did.
#[cfg(all(feature = "backend-sqlite", not(target_os = "android")))]
fn session_handles(
    _android_dir: Option<std::path::PathBuf>,
) -> (NotesHandle, SpreadsheetSession, PersistentRoot) {
    let mut settings = Settings::load().unwrap_or_default();
    let dir = settings.workspace_dir();
    if let Err(error) = settings.overlay_workspace_config(&dir) {
        log::warn!("ignoring workspace settings overlay: {error}");
    }
    let (notes, session) = persistent_handles(&dir, &settings);
    (notes, session, PersistentRoot { dir, settings })
}

/// Android with the SQLite feature: persist into the app-private files
/// directory when the platform resolves one. The JNI lookup failing is
/// unexpected (the system always provides a files dir); fall back to a
/// temp-dir workspace rather than losing the session types.
#[cfg(all(feature = "backend-sqlite", target_os = "android"))]
fn session_handles(
    android_dir: Option<std::path::PathBuf>,
) -> (NotesHandle, SpreadsheetSession, PersistentRoot) {
    let mut settings = Settings::load().unwrap_or_default();
    let dir = match android_dir {
        Some(dir) => dir,
        None => {
            log::warn!("no Android files dir resolved; using a temp workspace");
            std::env::temp_dir().join("sheetah")
        }
    };
    if let Err(error) = settings.overlay_workspace_config(&dir) {
        log::warn!("ignoring workspace settings overlay: {error}");
    }
    let (notes, session) = persistent_handles(&dir, &settings);
    (notes, session, PersistentRoot { dir, settings })
}

/// In-memory handles for builds without the SQLite feature.
#[cfg(not(feature = "backend-sqlite"))]
fn session_handles(
    _android_dir: Option<std::path::PathBuf>,
) -> (NotesHandle, SpreadsheetSession, PersistentRoot) {
    (
        frontend::shared_memory_notes(),
        frontend::memory(),
        PersistentRoot {},
    )
}

/// Build persistent handles rooted at `dir`; absolute settings paths stay
/// absolute.
#[cfg(feature = "backend-sqlite")]
fn persistent_handles(
    dir: &std::path::Path,
    settings: &Settings,
) -> (NotesHandle, SpreadsheetSession) {
    let resolve = |path: &std::path::PathBuf| {
        if path.is_absolute() {
            path.clone()
        } else {
            dir.join(path)
        }
    };
    let session = frontend::local_at(resolve(&settings.database.path));
    let vault_text = settings.notes.vault_path.to_string_lossy().into_owned();
    let notes = if vault_text.starts_with("content://") {
        // A persisted SAF tree binding: rebuild the SAF-backed store.
        build_notes_handle(
            frontend::NoteStoreKind::File,
            &session,
            std::path::PathBuf::from(&vault_text),
        )
    } else {
        match settings.notes.store {
            frontend::NoteStoreKind::Backend => {
                frontend::backend_notes(session.active_backend_sync())
            }
            frontend::NoteStoreKind::File => {
                frontend::shared_local_notes(resolve(&settings.notes.vault_path))
            }
        }
    };
    (notes, session)
}

/// Open the persistent sessions: the spreadsheet session on the settings
/// backend inside the workspace (attached, so backend switching works) and
/// notes from the workspace vault. Attach failures fall back to the settings
/// backend alone, mirroring the GPUI/TUI startup pattern.
#[cfg(feature = "backend-sqlite")]
async fn open_sessions<S: sheetah_model::frontend::NoteStore + Send + Sync>(
    notes: &NotesSession<S>,
    session: SpreadsheetSession,
    root: PersistentRoot,
) -> SpreadsheetSession {
    let first = BackendConfig {
        name: "local".to_string(),
        kind: "sqlite".to_string(),
        version: "0".to_string(),
        relative_path: root.settings.database.path.clone(),
        connection: None,
        sync: None,
        cache: None,
    };
    if let Err(error) = frontend::attach_local_workspace(&session, &root.dir, first).await {
        log::warn!("attach workspace {:?} failed: {error}", root.dir);
    }
    if let Err(error) = session.open().await {
        log::error!("open the persistent session failed: {error}");
    }
    if let Err(error) = Settings::record_workspace_in_global(&root.dir) {
        log::warn!("record workspace failed: {error}");
    }
    if let Err(error) = notes.open().await {
        log::error!("open the notes session failed: {error}");
    }
    notes.load_preferences_from_settings(&root.settings.notes);
    session
}

/// Open the in-memory sessions (builds without the SQLite feature): a
/// workspace-backed memory session when available, plain in-memory otherwise.
/// Nothing persists across launches.
#[cfg(not(feature = "backend-sqlite"))]
async fn open_sessions<S: sheetah_model::frontend::NoteStore + Send + Sync>(
    notes: &NotesSession<S>,
    session: SpreadsheetSession,
    _root: PersistentRoot,
) -> SpreadsheetSession {
    if let Err(error) = notes.open().await {
        log::error!("open the notes session failed: {error}");
    }
    match frontend::memory_workspace().await {
        Ok(session) => session,
        Err(error) => {
            log::error!("open the memory workspace failed: {error}");
            if let Err(error) = session.open().await {
                log::error!("open the in-memory session failed: {error}");
            }
            session
        }
    }
}
/// Notes seeded on a fresh vault (first run or an empty store).
const SAMPLE_NOTES: [(&str, &str); 3] = [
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

- type in the cell field to autosave the selected cell
- the arrow pad moves the selection
- tap a column header to edit its schema

## Storage

| Layer | Crate |
|---|---|
| model | sheetah-model |
| shell | sheetah-parallax |

> Everything is stored locally.

```rust
let session = frontend::local_workspace_at(workspace_dir)?;
```

## Notes

Notes are Markdown, so headings, **bold**, *italic*, `code`,
[links](https://example.com) and lists all render.

1. open a note from the side menu
2. tap a line to edit it as raw Markdown
3. drag to scroll
",
    ),
];

/// Everything the shell needs once the startup worker finishes.
struct Startup {
    session: SpreadsheetSession,
    files: Vec<TreeFile>,
    first_note: String,
    first_sheet: Option<TableId>,
    workspace_tree: WorkspaceTree,
}

/// Seed a fresh vault, select the first note, then load the tree. Runs after
/// [`open_sessions`] on the worker, in submission order.
async fn finish_startup<S: sheetah_model::frontend::NoteStore + Send + Sync>(
    notes: NotesSession<S>,
    session: SpreadsheetSession,
    last_opened: Option<String>,
) -> Startup {
    // Reload from disk on open so external edits are picked up.
    if let Err(error) = notes.refresh().await {
        log::warn!("refresh notes on startup failed: {error}");
    }
    session.refresh_backend_state().await;
    if notes.with_state(|state| state.notes.is_empty()) {
        for (id, source) in SAMPLE_NOTES {
            if let Err(error) = notes.create_note(id, source).await {
                log::error!("seed note {id} failed: {error}");
            }
        }
        if let Err(error) = notes.select_note_by_name("inbox").await {
            log::error!("select the first note failed: {error}");
        }
    }
    if let Some(uid) = &last_opened
        && let Err(error) = notes.restore_by_uid(uid).await
    {
        log::error!("restore the last-opened note failed: {error}");
    }
    let files = load_tree_files(&notes, &session).await;
    let note_count = notes.with_state(|s| s.notes.len());
    log::info!("sheetah: startup loaded {note_count} notes");
    let first_note = notes
        .with_state(|state| {
            state
                .selected
                .as_ref()
                .map(|id| id.as_str().to_string())
                .or_else(|| {
                    state
                        .notes
                        .first()
                        .map(|summary| summary.id.as_str().to_string())
                })
        })
        .unwrap_or_else(|| "inbox".to_string());
    let first_sheet = session.table_id();
    let mut workspace_tree = WorkspaceTree::new();
    let store = sheetah_model::frontend::TreePersistence::new(session.active_backend_sync());
    match store.load(&mut workspace_tree).await {
        Ok(warnings) => {
            for warning in warnings {
                log::warn!("workspace tree load: {warning}");
            }
        }
        Err(error) => {
            log::error!("open the workspace tree failed: {error}");
        }
    }
    Startup {
        session,
        files,
        first_note,
        first_sheet,
        workspace_tree,
    }
}

/// Open the sessions, then finish startup — all on the session worker.
async fn startup<S: sheetah_model::frontend::NoteStore + Send + Sync>(
    notes: NotesSession<S>,
    session: SpreadsheetSession,
    root: PersistentRoot,
) -> Startup {
    let last_opened = root.last_opened();
    let session = open_sessions(&notes, session, root).await;
    finish_startup(notes, session, last_opened).await
}

impl Demo {
    /// UI bridge to the [`SessionWorker`]: `work` runs on the worker thread
    /// (serially, in submission order); `cx.spawn` only awaits its result
    /// over a channel and applies `on_done` to the entity. Order-sensitive
    /// sequences belong entirely inside one `work` future.
    fn run_on_worker<T, Work, Done>(&self, cx: &mut Context<Self>, work: Work, on_done: Done)
    where
        Work: Future<Output = T> + Send + 'static,
        T: Send + 'static,
        Done: FnOnce(&mut Self, &mut Context<Self>, T) + Send + 'static,
    {
        // Snapshot only the two fields the completion handlers compare,
        // under one brief borrow — this runs on every worker submission
        // (per IME change/keystroke on Android).
        let (prompt_before, step_before) = self
            .workspace
            .spreadsheet()
            .with_state(|state| (state.path_prompt, command_step_signature(state)));
        let (sender, receiver) = tokio::sync::oneshot::channel::<T>();
        let job = async move {
            let value = work.await;
            // The receiver is dropped when the entity is gone; nothing to do.
            let _ = sender.send(value);
        };
        if let Err(error) = self.worker.spawn(job) {
            log::error!("session worker spawn failed: {error}");
            return;
        }
        cx.spawn(async move |this, cx| {
            if let Ok(value) = receiver.await {
                this.update(cx, move |this, cx| {
                    on_done(this, cx, value);
                    // The `appearance.theme` flow records its choice on the
                    // session; apply it here so every worker completion
                    // (palette runs included) lands it exactly once.
                    if let Some(stem) = this.workspace.spreadsheet().take_theme_request() {
                        this.set_theme(stem, cx);
                    }
                    // A dispatch may have opened a CSV path prompt or a
                    // workspace-directory step inside the session.
                    this.open_path_prompt_dialog(prompt_before, cx);
                    this.sync_fs_browser(step_before);
                })
                .ok();
            }
        })
        .detach();
    }

    fn apply_notes_vault_choice(&mut self, vault: String, cx: &mut Context<Self>) {
        let vault = vault.trim().to_string();
        log::info!("sheetah: applying notes vault choice: {vault}");
        if vault.is_empty() {
            return;
        }
        // Persist the vault binding (filesystem path or SAF tree URI) so
        // relaunch reopens the same vault.
        #[cfg(feature = "backend-sqlite")]
        if let Some(dir) = self.workspace.spreadsheet().workspace_dir() {
            persist_notes_vault_path(&dir, &vault);
        }
        self.workspace
            .spreadsheet()
            .set_notes_vault_path(Some(std::path::PathBuf::from(&vault)));
        if vault.starts_with("content://") {
            self.note_store_kind = frontend::NoteStoreKind::File;
        }
        let notes = build_notes_handle(
            self.note_store_kind,
            self.workspace.spreadsheet(),
            std::path::PathBuf::from(&vault),
        );
        let notes_for_open = notes.clone();
        self.workspace.replace_notes(notes);
        let backend = self.workspace.spreadsheet().active_backend_sync();
        let store = sheetah_model::frontend::TreePersistence::new(backend.clone());
        self.workspace.set_persistence(backend);
        self.workspace
            .spreadsheet()
            .set_status("Indexing notes vault…".to_string());
        let prefs_dir = self.persistent_dir.clone();
        self.run_on_worker(
            cx,
            async move {
                let _ = notes_for_open.open().await;
                #[cfg(feature = "backend-sqlite")]
                if let Some(dir) = prefs_dir {
                    let mut settings =
                        sheetah_model::frontend::Settings::load().unwrap_or_default();
                    let _ = settings.overlay_workspace_config(&dir);
                    notes_for_open.load_preferences_from_settings(&settings.notes);
                }
                if notes_for_open.with_state(|s| s.selected.is_none() && !s.notes.is_empty()) {
                    let _ = notes_for_open
                        .select_note_by_name(
                            &notes_for_open.with_state(|s| s.notes[0].id.as_str().to_string()),
                        )
                        .await;
                }
                let mut loaded = WorkspaceTree::new();
                let _ = store.load(&mut loaded).await;
                loaded
            },
            |this, cx, loaded| {
                *this.workspace.tree_mut() = loaded;
                let st = this.workspace.spreadsheet().state();
                let backend_name = st
                    .selected_backend
                    .clone()
                    .unwrap_or_else(|| "local".to_string());
                let _ = this.workspace.sync_tables(&backend_name, &st.tables);
                this.tree_view = TreeView::new(this.workspace.tree());
                this.refresh_tree(cx);
                this.sync_notes_workspace(cx);
                this.sync_note_tab_to_selection(cx);
                let note_count = this.workspace.notes().with_state(|s| s.notes.len());
                log::info!("sheetah: notes vault opened, {note_count} notes loaded");
                // Background index pass: read bodies once so search and link
                // opens are index-only afterwards. Progress reports to the
                // status line while it runs.
                let notes = this.workspace.notes().clone();
                let session = this.workspace.spreadsheet().clone();
                let session_done = this.workspace.spreadsheet().clone();
                let cache = this.search_cache_path();
                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(2)
                        .enable_all()
                        .build();
                    let Ok(rt) = rt else { return; };
                    rt.block_on(async move {
                        let progress = move |done: usize, total: usize| {
                            session.set_status(format!("Indexing notes… {done}/{total}"));
                        };
                        let _ = notes.warm_search_index_with_disk_cache(&progress, cache).await;
                        session_done.set_status(format!("notes vault updated ({note_count} notes)"));
                    });
                });
                cx.notify();
            },
        );
    }

    fn choose_notes_vault(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "android")]
        {
            let _ = crate::android_saf::take_picked_tree_uri();
            match crate::android_saf::launch_open_document_tree(window) {
                Ok(()) => {
                    log::info!("sheetah: launched SAF tree picker, polling for result");
                    self.poll_picked_tree_uri(cx);
                    return;
                }
                Err(error) => {
                    log::warn!("native tree picker unavailable: {error}");
                }
            }
        }
        let _ = window;
        self.dispatch_command(
            Command::BeginMultiStep("notes.choose_vault"),
            cx,
            |_, cx| cx.notify(),
        );
    }

    /// Poll for a tree URI delivered by the Android runtime document-tree picker.
    #[cfg(target_os = "android")]
    fn poll_picked_tree_uri(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..240 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let uri = crate::android_saf::take_picked_tree_uri();
                if let Some(uri) = uri {
                    log::info!("sheetah: received SAF tree uri: {uri}");
                    let _ = this.update(cx, |this, cx| {
                        this.apply_notes_vault_choice(uri, cx);
                    });
                    return;
                }
            }
        })
        .detach();
    }

    /// Dispatch one command on the worker, then apply `on_done` on its
    /// completion (see [`Demo::run_on_worker`]).
    fn dispatch_command<Done>(&self, command: Command, cx: &mut Context<Self>, on_done: Done)
    where
        Done: FnOnce(&mut Self, &mut Context<Self>) + Send + 'static,
    {
        if command == Command::RefreshFromDisk {
            self.refresh_from_disk(cx);
            cx.notify();
            return;
        }
        if command == Command::DeleteTable
            && matches!(self.tabs.get(self.active_tab), Some(Pane::Note(_)))
        {
            let notes = self.workspace.notes().clone();
            let current = self
                .workspace
                .notes()
                .state()
                .selected
                .as_ref()
                .map(|id| id.as_str().to_owned());
            self.run_on_worker(
                cx,
                async move {
                    if let Err(e) = notes.delete_note().await {
                        log::error!("delete note failed: {e}");
                    }
                },
                move |this, cx, ()| {
                    if let Some(name) = current {
                        let mut ix = 0;
                        while ix < this.tabs.len() {
                            if matches!(&this.tabs[ix], Pane::Note(n) if *n == name) {
                                this.close_tab_at(ix, cx);
                            } else {
                                ix += 1;
                            }
                        }
                    }
                    this.refresh_tree(cx);
                    cx.notify();
                },
            );
            return;
        }
        let opens_tag_filter = command == Command::BeginTagFilter;
        let session = self.workspace.spreadsheet().clone();
        let notes = self.workspace.notes().clone();
        let vault = self
            .workspace
            .spreadsheet()
            .with_state(|s| s.notes_vault_path.clone())
            .or_else(|| self.persistent_dir.clone().map(|d| d.join("notes")))
            .unwrap_or_else(|| std::path::PathBuf::from("notes"));
        self.run_on_worker(
            cx,
            async move {
                dispatch(&session, command).await;
                if let Some((mode, target_kind)) = session.take_notes_migrate_request() {
                    let target = build_any_note_store(target_kind, &session, vault);
                    let result = notes
                        .migrate_into(target, mode)
                        .await
                        .map_err(|e| e.to_string());
                    Some((target_kind, result))
                } else {
                    None
                }
            },
            move |this, cx, migration_result| {
                if let Some((target_kind, result)) = migration_result {
                    this.note_store_kind = target_kind;
                    #[cfg(feature = "backend-sqlite")]
                    if let Some(dir) = this.workspace.spreadsheet().workspace_dir() {
                        persist_note_store_kind(&dir, target_kind);
                    }
                    match result {
                        Ok(report) => {
                            this.workspace.spreadsheet().set_status(format!(
                                "notes migrated: {} (skipped {}, removed {})",
                                report.migrated, report.skipped, report.removed
                            ));
                            this.refresh_tree(cx);
                        }
                        Err(error) => {
                            this.workspace
                                .spreadsheet()
                                .set_status(format!("error: {error}"));
                        }
                    }
                }
                if let Some(vault) = this.workspace.spreadsheet().take_notes_vault_request() {
                    this.apply_notes_vault_choice(vault, cx);
                }
                if opens_tag_filter {
                    this.seed_palette_for_tag_filter = true;
                }
                on_done(this, cx)
            },
        );
    }

    /// When a dispatch opens a CSV path prompt (palette entries, or any
    /// future direct command), answer it from the platform dialog — or,
    /// when the file-picker setting is `InApp`, leave the prompt open and
    /// let the filesystem browser panel (`fs_browser_panel`) answer it.
    /// On Android the runtime's SAF picker copies picks to the cache
    /// directory, so the returned path is a real file the session can
    /// import; for export, the save dialog answers a cache file that
    /// `commit_saved_file` copies to the chosen document after the commit
    /// writes it. Cancelling leaves the typed prompt (the sheet view has
    /// no path field, so this is the usable path on touch).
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
        self.dialog_notice = None;
        if self.file_picker_mode == FilePickerMode::InApp {
            self.ensure_fs_browser();
            return;
        }
        match kind {
            PathPrompt::ImportCsv => {
                let receiver = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Import CSV".into()),
                });
                cx.spawn(async move |this, cx| {
                    let picked = match receiver.await {
                        Ok(Ok(Some(mut paths))) if !paths.is_empty() => Some(paths.remove(0)),
                        Ok(Err(error)) => {
                            log::warn!("import dialog failed: {error}");
                            None
                        }
                        _ => None,
                    };
                    let Some(path) = picked else {
                        return;
                    };
                    this.update(cx, |this, cx| {
                        this.apply_prompt_pick(PathPrompt::ImportCsv, path, true, cx)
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
                    .unwrap_or_else(|| std::path::PathBuf::from("."));
                let suggested =
                    csv_file_name_for_table(&self.workspace.spreadsheet().active_table_name());
                let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
                cx.spawn(async move |this, cx| {
                    let picked = match receiver.await {
                        Ok(Ok(Some(path))) => Some(path),
                        Ok(Err(error)) => {
                            log::warn!("export dialog failed: {error}");
                            None
                        }
                        _ => None,
                    };
                    let Some(path) = picked else {
                        return;
                    };
                    this.update(cx, |this, cx| {
                        this.apply_prompt_pick(PathPrompt::ExportCsv, path, true, cx)
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Answer the open CSV path prompt with `path`: sync the draft, commit
    /// on the worker, and surface the outcome beside the status line. On
    /// Android an export pick is a cache file; after the commit writes it,
    /// `commit_saved_file` copies it to the chosen document.
    fn apply_prompt_pick(
        &mut self,
        kind: PathPrompt,
        path: std::path::PathBuf,
        _via_document_picker: bool,
        cx: &mut Context<Self>,
    ) {
        let session = self.workspace.spreadsheet().clone();
        match kind {
            PathPrompt::ImportCsv => {
                let picked_name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                self.run_on_worker(
                    cx,
                    async move {
                        session.set_path_draft(path.to_string_lossy().into_owned());
                        session.dispatch(Command::Commit).await
                    },
                    move |this, cx, result| {
                        this.dialog_notice = Some(match result {
                            Ok(_) => format!("Imported {picked_name}"),
                            Err(error) => format!("Import failed: {error}"),
                        });
                        cx.notify();
                    },
                );
            }
            PathPrompt::ExportCsv => {
                self.run_on_worker(
                    cx,
                    async move {
                        session.set_path_draft(path.to_string_lossy().into_owned());
                        let result = session.dispatch(Command::Commit).await;
                        (path, result)
                    },
                    move |this, cx, (path, result)| {
                        let _succeeded = result.is_ok();
                        let notice = match result {
                            Ok(_) => format!("Exported to {}", path.display()),
                            Err(error) => format!("Export failed: {error}"),
                        };
                        #[cfg(target_os = "android")]
                        let notice = if _succeeded && _via_document_picker {
                            let copy_error = this.window_handle.and_then(|handle| {
                                cx.update_window(handle, |_view, window, _cx| {
                                    parallax::android::commit_saved_file(window, &path)
                                        .map_err(|error| error.to_string())
                                })
                                .ok()
                                .and_then(|copied| copied.err())
                            });
                            match copy_error {
                                None => "Exported".to_string(),
                                Some(error) => format!("Export failed: {error}"),
                            }
                        } else {
                            notice
                        };
                        this.dialog_notice = Some(notice);
                        cx.notify();
                    },
                );
            }
        }
    }

    /// Start the filesystem browser at the current workspace (or temp dir)
    /// if it is not already browsing, and (re)list that directory.
    fn ensure_fs_browser(&mut self) {
        if self.fs_browser_dir.is_none() {
            self.fs_browser_dir = Some(
                self.workspace
                    .spreadsheet()
                    .clone()
                    .workspace_dir()
                    .unwrap_or_else(std::env::temp_dir),
            );
        }
        self.load_fs_browser();
    }

    /// Rows of the filesystem browser for `action`: current folder, read
    /// errors, parent/directory navigation, entries (files tappable only
    /// for import), and the confirm row where the action takes a folder.
    fn fs_browser_rows(&self, cx: &mut Context<Self>, action: FsBrowserAction) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = Vec::new();
        let Some(dir) = self.fs_browser_dir.clone() else {
            return rows;
        };
        let colors = cx.theme().colors;
        rows.push(
            div()
                .text_sm()
                .px_2()
                .py_1()
                .text_color(colors.muted_foreground)
                .child(format!("Folder: {}", dir.display()))
                .into_any_element(),
        );
        if let Some(error) = &self.fs_browser_error {
            rows.push(
                div()
                    .text_sm()
                    .px_2()
                    .py_1()
                    .text_color(colors.danger)
                    .child(error.clone())
                    .into_any_element(),
            );
        }
        let nav_row = |ix: usize, label: String, target: std::path::PathBuf| {
            div()
                .text_sm()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .child(label)
                .id(ElementId::named_usize("fs-browser-entry", ix))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.fs_browser_dir = Some(target.clone());
                    this.load_fs_browser();
                    cx.notify();
                }))
                .into_any_element()
        };
        if let Some(parent) = dir.parent().map(|parent| parent.to_path_buf()) {
            rows.push(nav_row(0, "↑ ..".to_string(), parent));
        }
        for (ix, entry) in self.fs_browser_entries.iter().enumerate() {
            if entry.is_dir {
                rows.push(nav_row(
                    ix + 1,
                    format!("{} /", entry.name),
                    entry.path.clone(),
                ));
            } else if action == FsBrowserAction::Import {
                let path = entry.path.clone();
                rows.push(
                    div()
                        .text_sm()
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .child(entry.name.clone())
                        .id(ElementId::named_usize("fs-browser-file", ix + 1))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.apply_prompt_pick(PathPrompt::ImportCsv, path.clone(), false, cx);
                        }))
                        .into_any_element(),
                );
            } else {
                rows.push(
                    div()
                        .text_sm()
                        .px_2()
                        .py_1()
                        .text_color(colors.muted_foreground)
                        .child(entry.name.clone())
                        .into_any_element(),
                );
            }
        }
        if action != FsBrowserAction::Import {
            rows.push(
                div()
                    .text_sm()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(colors.primary)
                    .text_color(colors.primary_foreground)
                    .cursor_pointer()
                    .child("Use this folder")
                    .id("fs-browser-use")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        match action {
                            FsBrowserAction::Workspace => this.use_fs_browser_dir(cx),
                            FsBrowserAction::Export => {
                                let Some(dir) = this.fs_browser_dir.clone() else {
                                    return;
                                };
                                let suggested = csv_file_name_for_table(
                                    &this.workspace.spreadsheet().active_table_name(),
                                );
                                this.apply_prompt_pick(
                                    PathPrompt::ExportCsv,
                                    dir.join(suggested),
                                    false,
                                    cx,
                                );
                            }
                            FsBrowserAction::Import => {}
                        }
                    }))
                    .into_any_element(),
            );
        }
        rows
    }

    /// Standalone filesystem-browser panel answering an open CSV path
    /// prompt (the `InApp` file-picker mode).
    fn fs_browser_panel(&mut self, kind: PathPrompt, cx: &mut Context<Self>) -> AnyElement {
        let (title, action) = match kind {
            PathPrompt::ImportCsv => ("Import CSV: choose a file", FsBrowserAction::Import),
            PathPrompt::ExportCsv => ("Export CSV: choose a folder", FsBrowserAction::Export),
        };
        let colors = cx.theme().colors;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .border_1()
            .rounded_md()
            .bg(colors.background)
            .border_color(colors.border)
            .text_sm()
            .max_h(px(320.))
            .child(div().text_sm().px_2().py_1().child(title))
            .child(
                div()
                    .id("fs-browser-scroll")
                    .h(px(190.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(self.fs_browser_rows(cx, action)),
            )
            .into_any_element()
    }

    /// Keep the workspace-step filesystem browser in sync: when a dispatch
    /// advances into the `workspace.switch` directory step, start browsing
    /// at the current workspace (or temp dir) and list it. Closing the step
    /// resets the browser for the next open.
    fn sync_fs_browser(&mut self, step_before: Option<(String, usize, String)>) {
        // No step open: leave the browser where it was — a CSV path prompt
        // may be browsing right now, and the next workspace step resumes
        // from the same folder.
        let sync = self.workspace.spreadsheet().with_state(|state| {
            state.command_step.as_ref().map(|step| {
                (
                    (step.flow_id == "workspace.switch" || step.flow_id == "workspace.create")
                        && step.free_text,
                    command_step_signature(state),
                )
            })
        });
        let Some((is_workspace_step, signature)) = sync else {
            return;
        };
        if !is_workspace_step || signature == step_before {
            return;
        }
        self.ensure_fs_browser();
    }

    /// (Re)list the directory the filesystem browser is showing.
    fn load_fs_browser(&mut self) {
        let Some(dir) = self.fs_browser_dir.clone() else {
            return;
        };
        match list_fs_entries(&dir) {
            Ok(entries) => {
                self.fs_browser_entries = entries;
                self.fs_browser_error = None;
            }
            Err(error) => {
                self.fs_browser_entries.clear();
                self.fs_browser_error = Some(error);
            }
        }
    }

    /// Answer the open workspace step with the directory being browsed.
    fn use_fs_browser_dir(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.fs_browser_dir.clone() else {
            return;
        };
        self.workspace
            .spreadsheet()
            .clone()
            .set_command_step_draft(dir.to_string_lossy().into_owned());
        let session = self.workspace.spreadsheet().clone();
        let picked = dir.clone();
        self.run_on_worker(
            cx,
            async move { session.dispatch(Command::Commit).await },
            move |this, cx, result| {
                this.dialog_notice = Some(match result {
                    Ok(_) => format!("Workspace {}", picked.display()),
                    Err(error) => format!("Workspace switch failed: {error}"),
                });
                this.pending_palette_clear = true;
                this.finish_palette_run(cx);
            },
        );
    }

    fn new_with_workspace(cx: &mut Context<Self>, android_dir: Option<std::path::PathBuf>) -> Self {
        let line_field = cx.new(|cx| {
            TextField::new("note-line", cx)
                .configuration(ime_configuration(FieldKind::Note))
                .multi_line(1, None, None)
                // Lose the input box border/fill/padding for in-place editing.
                .part(TextFieldPart::Field, |s| {
                    s.border_0()
                        .bg(transparent_black())
                        .px(px(0.))
                        .min_h(px(0.))
                })
        });
        let cell_field = cx
            .new(|cx| TextField::new("cell", cx).configuration(ime_configuration(FieldKind::Cell)));
        let rename_field = cx.new(|cx| {
            TextField::new("rename", cx).configuration(ime_configuration(FieldKind::Rename))
        });
        let filter_field = cx.new(|cx| {
            TextField::new("filter", cx).configuration(ime_configuration(FieldKind::Rename))
        });
        let column_field = cx.new(|cx| {
            TextField::new("column", cx).configuration(ime_configuration(FieldKind::Column))
        });
        let palette_field = cx.new(|cx| {
            TextField::new("palette", cx).configuration(ime_configuration(FieldKind::Palette))
        });
        let tag_filter_field = cx.new(|cx| {
            TextField::new("tag-filter", cx).configuration(ime_configuration(FieldKind::Palette))
        });
        let new_folder_field = cx.new(|cx| {
            TextField::new("new-folder", cx).configuration(ime_configuration(FieldKind::NewFolder))
        });
        let tree_rename_field = cx.new(|cx| {
            TextField::new("tree-rename", cx)
                .configuration(ime_configuration(FieldKind::TreeRename))
        });
        // Build the handles now; `start_startup` opens them on the worker and
        // fills tabs/tree on completion (the first frames show the loading
        // pane rather than blocking the UI thread).
        let (notes, session, root) = session_handles(android_dir);
        let file_picker_mode = root.file_picker();
        let note_store_kind = root.note_store_kind();
        let theme_stem = root.theme();
        let appearance_mode = root.appearance_mode();
        let workspace = frontend::WorkspaceSession::new(session, notes);
        let mut demo = Self {
            tabs: vec![Pane::Note("inbox".to_string())],
            active_tab: 0,
            show_menu: false,
            editing_line: None,
            line_field_sentinel: false,
            pending_line_field: None,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            suppress_next_note_line_click: false,
            note_window_start: 0,
            show_frontmatter: false,
            pending_begin_file_move: false,
            pending_begin_new_folder: false,
            pending_begin_file_rename: false,
            pending_begin_delete_folder: false,
            line_field,
            cell_field,
            rename_field,
            filter_field,
            column_field,
            palette_field,
            tag_filter_field,
            new_folder_field,
            files: Vec::new(),
            extra_dirs: Vec::new(),
            moved_files: Vec::new(),
            show_new_folder: false,
            move_from: None,
            tree_rename_field,
            show_rename_form: false,
            rename_target: None,
            selected_entry: None,
            palette_flow: None,
            conversions: Vec::new(),
            next_conversion_id: 0,
            conversion_error_cursor: 0,
            pending_palette_clear: false,
            pending_tag_filter_clear: false,
            seed_palette_for_note_search: false,
            seed_palette_for_tag_filter: false,
            seed_rename_field: false,
            seed_filter_field: false,
            pending_filter_clear: false,
            seed_column_field: false,
            seed_tag_filter_field: false,
            pending_cell_sync: false,
            starting: false,
            dialog_notice: None,
            last_recorded_note: None,
            persistent_dir: None,
            file_picker_mode,
            note_store_kind,
            fs_browser_dir: None,
            fs_browser_entries: Vec::new(),
            fs_browser_error: None,
            window_handle: None,
            worker: SessionWorker::new(),
            recent_commands: Vec::new(),
            pinned_commands: Vec::new(),
            tree: Vec::new(),
            selected: None,
            tree_view: TreeView::new(&WorkspaceTree::new()),
            workspace,
            behaviour: None,
            appearance_mode,
            theme_stem,
            _appearance: None,
            _subs: Vec::new(),
        };

        let note_sub = cx.subscribe(
            &demo.line_field,
            |this, field, event: &TextFieldEvent, cx| {
                if !matches!(event, TextFieldEvent::Change) {
                    return;
                }
                let Some(line_index) = this.editing_line else {
                    return;
                };
                let text = field.read(cx).text().to_string();
                let caret = field.read(cx).selection().extent;
                let sentinel = this.line_field_sentinel;
                let sentinel_gone = sentinel && !text.starts_with(LINE_SENTINEL);
                let content: &str = if sentinel {
                    text.strip_prefix(LINE_SENTINEL).unwrap_or(&text)
                } else {
                    &text
                };
                let content_caret = if sentinel {
                    caret.saturating_sub(LINE_SENTINEL.len())
                } else {
                    caret
                };
                let notes = this.workspace.notes().clone();
                let current = this.workspace.notes().draft_line(line_index);
                // Backspace over the sentinel (caret 0, line text unchanged)
                // joins onto the previous line; the reseed restores it.
                if sentinel_gone && caret == 0 && line_index > 0 && content == current {
                    this.line_field_sentinel = false;
                    this.run_on_worker(
                        cx,
                        async move { join_note_line(&notes, line_index).await },
                        |this, cx, reseed| {
                            this.apply_line_reseed(reseed);
                            cx.notify();
                        },
                    );
                } else {
                    let content = content.to_string();
                    this.run_on_worker(
                        cx,
                        async move {
                            autosave_note_line(&notes, line_index, &content, content_caret).await
                        },
                        |this, cx, reseed| {
                            this.apply_line_reseed(reseed);
                            cx.notify();
                        },
                    );
                }
            },
        );
        let cell_sub = cx.subscribe(
            &demo.cell_field,
            |this, field, event: &TextFieldEvent, cx| {
                if matches!(event, TextFieldEvent::Change | TextFieldEvent::Submit) {
                    let text = field.read(cx).text().to_string();
                    let session = this.workspace.spreadsheet().clone();
                    this.run_on_worker(
                        cx,
                        async move { autosave_cell(&session, &text).await },
                        |this, cx, ()| {
                            this.rescan_conversions();
                            cx.notify();
                        },
                    );
                }
            },
        );
        let rename_sub = cx.subscribe(&demo.rename_field, |this, _, event: &TextFieldEvent, cx| {
            if matches!(event, TextFieldEvent::Submit) {
                this.commit_table_rename(cx);
            }
        });
        let filter_sub = cx.subscribe(
            &demo.filter_field,
            |this, field, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Change => {
                    let text = field.read(cx).text().to_string();
                    this.workspace.spreadsheet().set_filter_draft(text);
                    cx.notify();
                }
                TextFieldEvent::Submit => {
                    this.dispatch_command(Command::Commit, cx, |this, cx| {
                        this.pending_filter_clear = true;
                        this.seed_filter_field = false;
                        cx.notify();
                    });
                }
                _ => {}
            },
        );
        let column_sub = cx.subscribe(&demo.column_field, |this, _, event: &TextFieldEvent, cx| {
            if matches!(event, TextFieldEvent::Submit) {
                this.commit_column_editor(cx);
            }
        });
        let palette_sub = cx.subscribe(
            &demo.palette_field,
            |this, field, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Change => {
                    let text = field.read(cx).text().to_string();
                    this.dialog_notice = None;
                    if this
                        .workspace
                        .spreadsheet()
                        .with_state(|s| s.tag_filter_editing)
                    {
                        this.workspace.spreadsheet().set_tag_filter_draft(text);
                        cx.notify();
                    } else if this
                        .workspace
                        .notes()
                        .with_state(|state| state.search_mode.is_some())
                    {
                        let notes = this.workspace.notes().clone();
                        this.workspace.notes().set_search_query(text);
                        this.run_on_worker(
                            cx,
                            async move {
                                if let Err(error) = notes.run_search().await {
                                    log::error!("note search failed: {error}");
                                }
                            },
                            |_, cx, ()| cx.notify(),
                        );
                    } else if let Some(flow) = this.palette_flow.as_mut() {
                        flow.query = text;
                        flow.selected = 0;
                        cx.notify();
                    } else if this.workspace.spreadsheet().has_command_step() {
                        // No set-draft command: the field delivers the whole
                        // text on every change (see the draft adapters).
                        this.workspace.spreadsheet().set_command_step_draft(text);
                        cx.notify();
                    } else {
                        this.workspace.spreadsheet().set_palette_query(text);
                        cx.notify();
                    }
                }
                TextFieldEvent::Submit => {
                    if this
                        .workspace
                        .spreadsheet()
                        .with_state(|s| s.tag_filter_editing)
                    {
                        this.dispatch_command(Command::Commit, cx, |this, cx| {
                            this.pending_palette_clear = true;
                            cx.notify();
                        });
                    } else if this
                        .workspace
                        .notes()
                        .with_state(|state| state.search_mode.is_some())
                    {
                        let notes = this.workspace.notes().clone();
                        this.run_on_worker(
                            cx,
                            async move {
                                if let Err(error) = notes.open_selected_search_result().await {
                                    log::error!("open note search result failed: {error}");
                                }
                            },
                            |this, cx, ()| {
                                this.sync_note_tab_to_selection(cx);
                                this.pending_palette_clear = true;
                                cx.notify();
                            },
                        );
                    } else if this.palette_flow.is_some() {
                        this.submit_palette_flow(cx);
                    } else if this.workspace.spreadsheet().has_command_step() {
                        this.dispatch_command(Command::Commit, cx, |this, cx| {
                            this.pending_palette_clear = true;
                            this.finish_palette_run(cx);
                        });
                    } else {
                        let selected = this.workspace.spreadsheet().with_state(|state| {
                            state
                                .command_palette
                                .as_ref()
                                .map(|palette| palette.selected)
                                .unwrap_or(0)
                        });
                        this.run_palette_ix(selected, cx);
                    }
                }
                _ => {}
            },
        );
        let folder_sub = cx.subscribe(
            &demo.new_folder_field,
            |this, _, event: &TextFieldEvent, cx| {
                if matches!(event, TextFieldEvent::Submit) {
                    this.create_folder_from_field(cx);
                }
            },
        );
        let tree_rename_sub = cx.subscribe(
            &demo.tree_rename_field,
            |this, _, event: &TextFieldEvent, cx| {
                if matches!(event, TextFieldEvent::Submit) {
                    this.apply_tree_rename(cx);
                }
            },
        );
        demo._subs = vec![
            note_sub,
            cell_sub,
            rename_sub,
            filter_sub,
            column_sub,
            palette_sub,
            folder_sub,
            tree_rename_sub,
        ];
        demo.start_startup(cx, root);
        demo
    }

    /// Open the sessions and build the initial workspace on the worker: seed a
    /// fresh vault, select the first note, load the tree, then fill the tabs.
    /// `render` shows [`Demo::loading_view`] until the completion runs.
    fn start_startup(&mut self, cx: &mut Context<Self>, root: PersistentRoot) {
        self.persistent_dir = root.dir();
        let notes = self.workspace.notes().clone();
        let session = self.workspace.spreadsheet().clone();
        let screenshot_state = root.screenshot_state();
        self.run_on_worker(
            cx,
            async move { startup(notes, session, root).await },
            |this, cx, startup| {
                // startup now carries the session handle; rebuild workspace entry point
                this.workspace = frontend::WorkspaceSession::new(
                    startup.session,
                    this.workspace.notes().clone(),
                );
                let backend = this.workspace.spreadsheet().active_backend_sync();
                this.workspace.set_persistence(backend);
                this.files = startup.files;
                this.rebuild_tree();
                *this.workspace.tree_mut() = startup.workspace_tree;
                let st = this.workspace.spreadsheet().state();
                let backend_name = st
                    .selected_backend
                    .clone()
                    .unwrap_or_else(|| "local".to_string());
                let _ = this.workspace.sync_tables(&backend_name, &st.tables);
                this.tree_view = TreeView::new(this.workspace.tree());
                if let Some(id) = st.table_id {
                    this.tree_view.select(&TreeNodeId::Table(id));
                }
                this.tabs = vec![Pane::Note(startup.first_note)];
                if let Some(sheet) = startup.first_sheet {
                    this.tabs.push(Pane::Sheet(sheet));
                }
                this.active_tab = 0;
                this.starting = false;
                this.pending_cell_sync = true;
                if let Some(state) = screenshot_state {
                    this.apply_screenshot_state(&state, cx);
                }
                // Lazy indexing: don't block startup; index builds on demand/background.
                cx.notify();
            },
        );
    }

    /// Apply a capture-harness state (`scripts/capture-parallax-screenshot.sh`)
    /// once startup has filled the default tabs: activate the sheet, open
    /// the drawer/palette/settings, or set up the rename shots. Session
    /// work runs on the worker; the script's settle sleep covers it.
    fn apply_screenshot_state(&mut self, state: &str, cx: &mut Context<Self>) {
        let sheet_ix = self
            .tabs
            .iter()
            .position(|tab| matches!(tab, Pane::Sheet(_)));
        match state {
            "sheet" => {
                if let Some(ix) = sheet_ix {
                    self.activate_tab(ix, cx);
                }
            }
            "files" => self.show_menu = true,
            "settings" => self.open_tab(Pane::Settings, cx),
            "palette" => {
                if let Some(ix) = sheet_ix {
                    self.activate_tab(ix, cx);
                }
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(
                    cx,
                    async move { open_palette(&session).await },
                    |_, cx, ()| cx.notify(),
                );
            }
            "theme-picker" => {
                if let Some(ix) = sheet_ix {
                    self.activate_tab(ix, cx);
                }
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(
                    cx,
                    async move {
                        dispatch(&session, Command::BeginMultiStep("appearance.theme")).await
                    },
                    |_, cx, ()| cx.notify(),
                );
            }
            "column-editor" => {
                if let Some(ix) = sheet_ix {
                    self.activate_tab(ix, cx);
                }
                open_column_editor(&self.workspace.spreadsheet().clone(), 1);
                self.seed_column_field = true;
                cx.notify();
            }
            "notes-guide" | "renamed" => {
                let renamed_active = state == "renamed";
                let session = self.workspace.spreadsheet().clone();
                let notes = self.workspace.notes().clone();
                self.run_on_worker(
                    cx,
                    async move {
                        session.set_rename_draft("Budget");
                        let _ = session.commit_rename().await;
                        let _ = notes.select_note_by_name("guide").await;
                    },
                    move |this, cx, ()| {
                        let sheet = this.tabs.iter().find_map(|tab| match tab {
                            Pane::Sheet(id) => Some(*id),
                            _ => None,
                        });
                        if let Some(sheet) = sheet {
                            this.tabs = vec![Pane::Note("guide".to_owned()), Pane::Sheet(sheet)];
                            this.active_tab = usize::from(renamed_active);
                        }
                        cx.notify();
                    },
                );
            }
            "rename" => {
                let session = self.workspace.spreadsheet().clone();
                let notes = self.workspace.notes().clone();
                self.run_on_worker(
                    cx,
                    async move {
                        let _ = notes.select_note_by_name("guide").await;
                    },
                    move |this, cx, ()| {
                        let sheet = this.tabs.iter().find_map(|tab| match tab {
                            Pane::Sheet(id) => Some(*id),
                            _ => None,
                        });
                        if let Some(sheet) = sheet {
                            this.tabs = vec![Pane::Note("guide".to_owned()), Pane::Sheet(sheet)];
                            this.active_tab = 1;
                        }
                        session.begin_rename();
                        this.seed_rename_field = true;
                        cx.notify();
                    },
                );
            }
            _ => {}
        }
    }

    /// First frame(s) while the startup worker opens the sessions.
    fn loading_view(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let colors = cx.theme().colors;
        div()
            .id("app-root")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(colors.background)
            .text_color(colors.foreground)
            .child(rising_bars(72.))
            .child(
                div()
                    .text_sm()
                    .text_color(colors.muted_foreground)
                    .child("Opening workspace…"),
            )
    }

    /// Seed the text fields; needs a window, so it runs after the view exists.
    fn init(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.window_handle = Some(window.window_handle());
        self.sync_cell_field(window, cx);
        match parallax::platform::behaviour::current_behaviour() {
            Ok(row) => {
                self.behaviour = Some(row);
                self.apply_appearance_mode(window, cx);
            }
            Err(error) => log::error!("no behaviour row: {error}"),
        }
    }

    /// A packed model token (`0xRRGGBBAA`) as a Parallax color.
    fn packed_color(packed: u32) -> parallax::gpui::Hsla {
        if packed & 0xff == 0xff {
            parallax::gpui::rgb(packed >> 8).into()
        } else {
            parallax::gpui::rgba(packed).into()
        }
    }

    /// Apply the named shipped theme (when `theme_stem` resolves): start
    /// from the framework's neutral tokens for the theme's mode, then map
    /// the shared palette onto the color tokens this shell draws with.
    /// The Auto/Light/Dark neutral path is untouched, so the default
    /// (no named theme) renders exactly as before.
    fn apply_named_theme(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.behaviour else {
            return;
        };
        let Some(stem) = self.theme_stem.clone() else {
            return;
        };
        let Some(palette) = ThemePalette::embedded_for_name(&stem) else {
            return;
        };
        self.appearance_mode = palette.mode;
        let appearance = match palette.mode {
            ColorMode::Light => Appearance::Light,
            _ => Appearance::Dark,
        };
        let mut theme = Theme::neutral(appearance, &row);
        let colors = &mut theme.colors;
        colors.background = Self::packed_color(palette.background);
        colors.foreground = Self::packed_color(palette.foreground);
        colors.surface = Self::packed_color(palette.surface);
        colors.surface_foreground = Self::packed_color(palette.foreground);
        colors.primary = Self::packed_color(palette.accent);
        colors.primary_foreground = Self::packed_color(palette.accent_foreground);
        colors.primary_hover = Self::packed_color(palette.accent);
        colors.primary_active = Self::packed_color(palette.accent);
        colors.secondary = Self::packed_color(palette.surface);
        colors.secondary_foreground = Self::packed_color(palette.foreground);
        colors.secondary_hover = Self::packed_color(palette.surface_hover);
        colors.secondary_active = Self::packed_color(palette.surface_hover);
        colors.muted = Self::packed_color(palette.surface);
        colors.muted_foreground = Self::packed_color(palette.muted_foreground);
        colors.accent = Self::packed_color(palette.accent);
        colors.accent_foreground = Self::packed_color(palette.accent_foreground);
        colors.danger = Self::packed_color(palette.danger);
        colors.danger_foreground = Self::packed_color(palette.accent_foreground);
        colors.danger_hover = Self::packed_color(palette.danger);
        colors.danger_active = Self::packed_color(palette.danger);
        colors.border = Self::packed_color(palette.border);
        colors.input = Self::packed_color(palette.surface_hover);
        colors.ring = Self::packed_color(palette.accent);
        colors.overlay = Self::packed_color((palette.background & 0xffff_ff00) | 0x80);
        colors.selection = Self::packed_color(palette.selected);
        theme.set(cx);
    }

    /// Apply the current appearance: a named theme (when one is active)
    /// wins outright; otherwise Auto (re)subscribes to OS appearance
    /// changes and Light/Dark force the neutral palette.
    fn apply_appearance_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.behaviour else {
            return;
        };
        self._appearance = None;
        let named_active = self
            .theme_stem
            .as_deref()
            .is_some_and(|stem| ThemePalette::embedded_for_name(stem).is_some());
        if named_active {
            self.apply_named_theme(cx);
            return;
        }
        // The shared palette's `accent` token (Tokyo Night blue in Dark,
        // Latte orange in Light) replaces the neutral primary, so selection,
        // focus, and primary actions render in accent — the same semantics as
        // the GPUI/TUI shells.
        fn with_accent(mut theme: Theme, appearance: Appearance) -> Theme {
            let (accent, on_accent) = match appearance {
                Appearance::Light => (0xfe640b_u32, 0x1e1e2e_u32),
                Appearance::Dark => (0x7aa2f7_u32, 0x1a1b26_u32),
            };
            theme.colors.primary = parallax::gpui::rgb(accent).into();
            theme.colors.primary_foreground = parallax::gpui::rgb(on_accent).into();
            theme
        }
        match self.appearance_mode {
            ColorMode::Auto => {
                self._appearance = Some(Theme::sync_system_appearance(
                    window,
                    cx,
                    move |appearance| with_accent(Theme::neutral(appearance, &row), appearance),
                ));
            }
            ColorMode::Light => {
                with_accent(Theme::neutral(Appearance::Light, &row), Appearance::Light).set(cx)
            }
            ColorMode::Dark => {
                with_accent(Theme::neutral(Appearance::Dark, &row), Appearance::Dark).set(cx)
            }
        }
    }

    /// Activate the tab at `ix`, applying its document's selection side
    /// effects (note refresh + select, or table select) and field syncs.
    fn activate_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.active_tab = ix;
        match self.tabs.get(ix).cloned() {
            Some(Pane::Note(name)) => {
                self.editing_line = None;
                self.note_window_start = 0;
                let notes = self.workspace.notes().clone();
                self.run_on_worker(
                    cx,
                    async move {
                        if let Err(error) = notes.select_note_by_name(&name).await {
                            log::error!("select note {name} failed: {error}");
                        }
                    },
                    |_, cx, ()| cx.notify(),
                );
            }
            Some(Pane::Sheet(id)) => {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(
                    cx,
                    async move {
                        dispatch(&session, Command::SelectTable(id)).await;
                    },
                    |this, cx, ()| {
                        this.pending_cell_sync = true;
                        cx.notify();
                    },
                );
            }
            _ => {}
        }
        cx.notify();
    }

    /// Follow a Links-row/link-span tap on the session worker (see
    /// `follow_link_to`). The target note loads fresh, so any inline cursor
    /// line from the previous note is dropped.
    fn follow_note_link(&mut self, target: String, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.run_on_worker(
            cx,
            async move { follow_link_to(&notes, &target).await },
            |this, cx, ()| {
                this.editing_line = None;
                cx.notify();
            },
        );
    }

    /// Open a Backlinks-row tap on the session worker (see `open_note_by_id`).
    /// Select a note by its tree label (name or relative path), then open it.
    fn select_and_open_note(&mut self, name: String, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        let want = name.trim_end_matches(".md").to_string();
        self.run_on_worker(
            cx,
            async move {
                let id = notes.with_state(|s| {
                    s.notes
                        .iter()
                        .find(|n| {
                            let title = n.title.trim_end_matches(".md");
                            n.id.as_str() == want
                                || title == want
                                || title.rsplit('/').next() == Some(want.as_str())
                        })
                        .map(|n| n.id.clone())
                });
                if let Some(id) = id {
                    open_note_by_id(&notes, &id).await;
                    Some(id.as_str().to_string())
                } else {
                    None
                }
            },
            |this, cx, selected| {
                if let Some(name) = selected {
                    this.editing_line = None;
                    this.open_tab(Pane::Note(name), cx);
                }
            },
        );
    }

    fn open_note(&mut self, id: NoteId, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        self.run_on_worker(
            cx,
            async move { open_note_by_id(&notes, &id).await },
            |this, cx, ()| {
                this.editing_line = None;
                cx.notify();
            },
        );
    }

    fn sync_note_tab_to_selection(&mut self, cx: &mut Context<Self>) {
        let name = self
            .workspace
            .notes()
            .with_state(|state| state.selected.as_ref().map(|id| id.as_str().to_owned()));
        if let Some(name) = name {
            self.open_tab(Pane::Note(name), cx);
        }
    }

    fn open_note_search(&mut self, cx: &mut Context<Self>) {
        self.workspace.notes().begin_search();
        self.seed_palette_for_note_search = true;
        // Show metadata results immediately.
        let notes = self.workspace.notes().clone();
        self.run_on_worker(
            cx,
            async move {
                if let Err(error) = notes.run_search().await {
                    log::error!("note search failed: {error}");
                }
            },
            |_, cx, ()| cx.notify(),
        );
        // Warm index in background (off the serial worker), then rerun search.
        let notes = self.workspace.notes().clone();
        let notes_for_search = self.workspace.notes().clone();
        let session = self.workspace.spreadsheet().clone();
        let session_done = self.workspace.spreadsheet().clone();
        let cache = self.search_cache_path();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build();
            let Ok(rt) = rt else { return; };
            rt.block_on(async move {
                let progress = move |done: usize, total: usize| {
                    session.set_status(format!("Indexing notes… {done}/{total}"));
                };
                let _ = notes.warm_search_index_with_disk_cache(&progress, cache).await;
                session_done.set_status(String::new());
                let _ = notes_for_search.run_search().await;
            });
        });
    }

    fn close_note_search(&mut self, cx: &mut Context<Self>) {
        self.workspace.notes().cancel_search();
        self.pending_palette_clear = true;
        cx.notify();
    }

    fn push_nav_history(&mut self) {
        if let Some(current) = self.tabs.get(self.active_tab).cloned() {
            if self.nav_back.last() != Some(&current) {
                self.nav_back.push(current);
                if self.nav_back.len() > 100 {
                    let drain = self.nav_back.len() - 100;
                    self.nav_back.drain(0..drain);
                }
            }
        }
        self.nav_forward.clear();
    }

    fn open_tab(&mut self, pane: Pane, cx: &mut Context<Self>) {
        if self.tabs.get(self.active_tab) != Some(&pane) {
            self.push_nav_history();
        }
        let ix = open_or_activate_tab(&mut self.tabs, &mut self.active_tab, pane);
        self.activate_tab(ix, cx);
    }

    fn navigate_back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pane) = self.nav_back.pop() else {
            return false;
        };
        if let Some(current) = self.tabs.get(self.active_tab).cloned() {
            self.nav_forward.push(current);
        }
        let ix = open_or_activate_tab(&mut self.tabs, &mut self.active_tab, pane);
        self.activate_tab(ix, cx);
        true
    }

    fn navigate_forward(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pane) = self.nav_forward.pop() else {
            return false;
        };
        if let Some(current) = self.tabs.get(self.active_tab).cloned() {
            self.nav_back.push(current);
        }
        let ix = open_or_activate_tab(&mut self.tabs, &mut self.active_tab, pane);
        self.activate_tab(ix, cx);
        true
    }

    fn close_tab_at(&mut self, ix: usize, cx: &mut Context<Self>) {
        close_tab(&mut self.tabs, &mut self.active_tab, ix);
        if self.tabs.is_empty() {
            // Keep one pane on screen: reopen the first note.
            let first = self
                .workspace
                .notes()
                .with_state(|state| {
                    state
                        .notes
                        .first()
                        .map(|summary| summary.id.as_str().to_string())
                })
                .unwrap_or_else(|| "inbox".to_string());
            self.tabs.push(Pane::Note(first));
            self.active_tab = 0;
        }
        let active = self.active_tab;
        self.activate_tab(active, cx);
    }

    fn set_appearance_mode(
        &mut self,
        mode: ColorMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.appearance_mode = mode;
        // A mode pick clears any named theme (same rule as the GPUI shell).
        self.theme_stem = None;
        #[cfg(feature = "backend-sqlite")]
        if let Some(dir) = self.workspace.spreadsheet().workspace_dir() {
            persist_appearance_mode(&dir, mode, None);
        }
        self.apply_appearance_mode(window, cx);
        cx.notify();
    }

    /// Apply a named shipped theme by stem (Settings picker, or the
    /// command palette's `appearance.theme` flow picked up in
    /// `run_on_worker`): swap the palette now, sync the mode to the
    /// theme's own, and persist both on persistent builds.
    fn set_theme(&mut self, stem: String, cx: &mut Context<Self>) {
        let Some(palette) = ThemePalette::embedded_for_name(&stem) else {
            return;
        };
        self.theme_stem = Some(stem.clone());
        self.appearance_mode = palette.mode;
        self._appearance = None;
        #[cfg(feature = "backend-sqlite")]
        if let Some(dir) = self.workspace.spreadsheet().workspace_dir() {
            persist_appearance_mode(&dir, palette.mode, Some(stem.clone()));
        }
        self.apply_named_theme(cx);
        cx.notify();
    }

    /// Choose how file paths are picked (settings tab); persists to the
    /// workspace config on persistent builds.
    fn set_file_picker_mode(&mut self, mode: FilePickerMode, cx: &mut Context<Self>) {
        self.file_picker_mode = mode;
        #[cfg(feature = "backend-sqlite")]
        if let Some(dir) = self.workspace.spreadsheet().workspace_dir() {
            persist_file_picker_mode(&dir, mode);
        }
        cx.notify();
    }

    /// Choose where notes are stored (file vault or backend table).
    fn set_note_store_kind(&mut self, kind: frontend::NoteStoreKind, cx: &mut Context<Self>) {
        if self.note_store_kind == kind {
            return;
        }
        self.note_store_kind = kind;
        #[cfg(feature = "backend-sqlite")]
        if let Some(dir) = self.workspace.spreadsheet().workspace_dir() {
            persist_note_store_kind(&dir, kind);
        }
        let notes = match kind {
            frontend::NoteStoreKind::Backend => {
                frontend::backend_notes(self.workspace.spreadsheet().active_backend_sync())
            }
            frontend::NoteStoreKind::File => {
                let vault = self
                    .workspace
                    .spreadsheet()
                    .with_state(|state| state.notes_vault_path.clone())
                    .or_else(|| self.persistent_dir.as_ref().map(|d| d.join("notes")))
                    .unwrap_or_else(|| std::path::PathBuf::from("notes"));
                frontend::shared_local_notes(vault)
            }
        };
        let notes_for_open = notes.clone();
        self.workspace.replace_notes(notes);
        let last_opened = self.last_recorded_note.clone();
        let prefs_dir = self.persistent_dir.clone();
        self.run_on_worker(
            cx,
            async move {
                let _ = notes_for_open.open().await;
                #[cfg(feature = "backend-sqlite")]
                if let Some(dir) = prefs_dir {
                    let mut settings =
                        sheetah_model::frontend::Settings::load().unwrap_or_default();
                    let _ = settings.overlay_workspace_config(&dir);
                    notes_for_open.load_preferences_from_settings(&settings.notes);
                }
                if notes_for_open.with_state(|state| state.notes.is_empty()) {
                    for (id, source) in SAMPLE_NOTES {
                        let _ = notes_for_open.create_note(id, source).await;
                    }
                    let _ = notes_for_open.select_note_by_name("inbox").await;
                }
                if let Some(uid) = last_opened.as_deref() {
                    let _ = notes_for_open.restore_by_uid(uid).await;
                }
            },
            |this, cx, ()| {
                this.refresh_tree(cx);
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Run palette entry `ix`, remembering it in the recent-commands LRU.
    fn persist_palette_history(&self) {
        let pinned = self.pinned_commands.clone();
        let recent = self.recent_commands.clone();
        let workspace = self.persistent_dir.clone();
        std::thread::spawn(move || {
            if let Some(dir) = workspace {
                let _ = sheetah_model::frontend::WorkspaceConfig::update_at(&dir, |s| {
                    s.command_palette.pinned = pinned.clone();
                    s.command_palette.recent = recent.clone();
                });
            } else {
                sheetah_model::Settings::update_global(|s| {
                    s.command_palette.pinned = pinned;
                    s.command_palette.recent = recent;
                });
            }
        });
    }

    fn run_palette_ix(&mut self, ix: usize, cx: &mut Context<Self>) {
        let id = self.workspace.spreadsheet().with_state(|state| {
            state
                .command_palette
                .as_ref()
                .and_then(|palette| palette.entries.get(ix))
                .map(|entry| entry.id)
        });
        if let Some(id) = id {
            record_recent(&mut self.recent_commands, id);
            if id == "workspace.refresh" {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(
                    cx,
                    async move { dispatch(&session, Command::Cancel).await },
                    |this, cx, ()| {
                        this.refresh_from_disk(cx);
                        cx.notify();
                    },
                );
                return;
            }
            if id == "notes.search" {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(cx, async move { dispatch(&session, Command::Cancel).await; }, |this,cx,()| { this.open_note_search(cx); cx.notify(); });
                return;
            }
            if id == "file.move" {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(cx, async move { dispatch(&session, Command::Cancel).await; }, |this,cx,()| { this.pending_begin_file_move = true; cx.notify(); });
                return;
            }
            if id == "file.new_folder" {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(cx, async move { dispatch(&session, Command::Cancel).await; }, |this,cx,()| { this.pending_begin_new_folder = true; cx.notify(); });
                return;
            }
            if id == "file.rename" {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(cx, async move { dispatch(&session, Command::Cancel).await; }, |this,cx,()| { this.pending_begin_file_rename = true; cx.notify(); });
                return;
            }
            if id == "file.duplicate" {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(cx, async move { dispatch(&session, Command::Cancel).await; }, |this,cx,()| { this.duplicate_active_file(cx); cx.notify(); });
                return;
            }
            if id == "file.delete_folder" {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(cx, async move { dispatch(&session, Command::Cancel).await; }, |this,cx,()| { this.pending_begin_delete_folder = true; cx.notify(); });
                return;
            }
            if id == "file.collapse_all" {
                let session = self.workspace.spreadsheet().clone();
                self.run_on_worker(cx, async move { dispatch(&session, Command::Cancel).await; }, |this,cx,()| { collapse_all_dirs(&mut this.tree); cx.notify(); });
                return;
            }
            if id == "table.delete" && matches!(self.tabs.get(self.active_tab), Some(Pane::Note(_))) {
                let session = self.workspace.spreadsheet().clone();
                let notes = self.workspace.notes().clone();
                let current = self.workspace.notes().state().selected.as_ref().map(|id| id.as_str().to_owned());
                self.run_on_worker(
                    cx,
                    async move {
                        let _ = dispatch(&session, Command::Cancel).await;
                        if let Err(e) = notes.delete_note().await {
                            log::error!("delete note failed: {e}");
                        }
                    },
                    move |this, cx, ()| {
                        if let Some(name) = current {
                            let mut ix = 0;
                            while ix < this.tabs.len() {
                                if matches!(&this.tabs[ix], Pane::Note(n) if *n == name) {
                                    this.close_tab_at(ix, cx);
                                } else {
                                    ix += 1;
                                }
                            }
                        }
                        this.refresh_tree(cx);
                        cx.notify();
                    },
                );
                return;
            }
        }
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { run_palette_entry(&session, ix).await },
            |this, cx, ()| this.finish_palette_run(cx),
        );
    }

    /// Rebuild the visible tree from the loaded files plus user directories.
    fn rebuild_tree(&mut self) {
        let mut all = self.files.clone();
        for dir in &self.extra_dirs {
            all.push(TreeFile {
                path: dir.clone(),
                content: None,
            });
        }
        self.tree = tree_from_files(&all);
    }

    fn render_workspace_tree(&mut self, cx: &mut Context<Self>) -> parallax::gpui::AnyElement {
        use parallax::gpui::{InteractiveElement, IntoElement, ParentElement, Styled, div, px};
        let rows = self.tree_view.rows().to_vec();
        let mut out = div().flex().flex_col().gap_1();
        for (ix, row) in rows.iter().enumerate() {
            let Some(node) = self.workspace.tree().node(&row.id).cloned() else {
                continue;
            };
            let has_children = !node.children.is_empty();
            let expanded = self.tree_view.is_expanded(&row.id);
            let icon = match node.kind {
                sheetah_model::frontend::NodeKind::Backend => "▣",
                sheetah_model::frontend::NodeKind::Vault => "▣",
                sheetah_model::frontend::NodeKind::Directory => {
                    if expanded {
                        "▾"
                    } else {
                        "▸"
                    }
                }
                sheetah_model::frontend::NodeKind::Table => "▦",
                sheetah_model::frontend::NodeKind::Note => "▤",
                sheetah_model::frontend::NodeKind::File(_) => "▥",
            };
            let label = format!("{icon} {}", node.name);
            let id = row.id.clone();
            let is_selected = self.tree_view.selected() == Some(&id);
            let mut line = div()
                .id(("ws-tree-row", ix))
                .pl(px(8.0 * row.depth as f32))
                .py(px(2.))
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .child(label);
            if is_selected {
                line = line.bg(cx.theme().colors.surface);
            }
            line = line.on_click(cx.listener(move |this, _, _window, cx| {
                this.tree_view.select(&id);
                let node = this.workspace.tree().node(&id).cloned();
                if let Some(node) = node {
                    match node.id {
                        TreeNodeId::Table(table_id) => {
                            this.open_tab(Pane::Sheet(table_id), cx);
                        }
                        TreeNodeId::Note(_) => {
                            // note opening follows existing note tab flow; selection is enough for now
                        }
                        _ => {
                            this.tree_view.toggle(this.workspace.tree(), id.clone());
                        }
                    }
                }
                cx.notify();
            }));
            // suppress unused var
            let _ = has_children;
            out = out.child(line);
        }
        out.into_any_element()
    }

    /// Sync the shared WorkspaceTree (backends/tables/notes) from the session.
    fn sync_shared_tree(&mut self) {
        let st = self.workspace.spreadsheet().state();
        let backend_name = st
            .selected_backend
            .clone()
            .unwrap_or_else(|| "local".to_string());
        let _ = self.workspace.sync_tables(&backend_name, &st.tables);
        let selected = self.tree_view.selected().cloned();
        self.tree_view = TreeView::new(self.workspace.tree());
        if let Some(sel) = selected {
            self.tree_view.select(&sel);
        } else if let Some(id) = st.table_id {
            self.tree_view.select(&TreeNodeId::Table(id));
        }
    }

    fn search_cache_path(&self) -> Option<std::path::PathBuf> {
        self.persistent_dir
            .as_ref()
            .map(|d| d.join("search-index-cache.json"))
    }

    fn duplicate_active_file(&mut self, cx: &mut Context<Self>) {
        let note = self.workspace.notes().state().selected.clone();
        if let Some(id) = note {
            let notes = self.workspace.notes().clone();
            let source = self.workspace.notes().state().displayed_source().to_string();
            let name = format!("{}-copy", id.as_str());
            self.run_on_worker(
                cx,
                async move {
                    if let Err(error) = notes.create_note(&name, &source).await {
                        log::error!("duplicate note failed: {error}");
                    }
                },
                |this, cx, ()| {
                    this.refresh_tree(cx);
                    cx.notify();
                },
            );
        }
    }

    /// Reload notes/tables from disk and rebuild the index (manual refresh / resume fallback).
    fn refresh_from_disk(&self, cx: &mut Context<Self>) {
        // Disk is source of truth: drop in-memory note edits before reloading.
        self.workspace.notes().cancel_edit();
        self.workspace.notes().cancel_property_edit();
        if let Some(path) = self.search_cache_path() {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(path.with_extension("index.json"));
        }
        let notes = self.workspace.notes().clone();
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move {
                if let Err(error) = notes.refresh().await {
                    log::warn!("refresh notes failed: {error}");
                }
                session.refresh_backend_state().await;
            },
            |this, cx, ()| {
                this.refresh_tree(cx);
                this.sync_notes_workspace(cx);
                this.sync_note_tab_to_selection(cx);
                let note_count = this.workspace.notes().with_state(|s| s.notes.len());
                let notes = this.workspace.notes().clone();
                let session = this.workspace.spreadsheet().clone();
                let session_done = this.workspace.spreadsheet().clone();
                let cache = this.search_cache_path();
                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(2)
                        .enable_all()
                        .build();
                    let Ok(rt) = rt else { return; };
                    rt.block_on(async move {
                        let progress = move |done: usize, total: usize| {
                            session.set_status(format!("Indexing notes… {done}/{total}"));
                        };
                        let _ = notes.warm_search_index_with_disk_cache(&progress, cache).await;
                        session_done.set_status(format!("notes vault updated ({note_count} notes)"));
                    });
                });
                cx.notify();
            },
        );
    }

    /// Reload tree entries from the live sessions (new notes/tables appear),
    /// reapplying presentation moves for files that still exist. The load
    /// runs on the worker; the completion caches the files in `self.files`
    /// and rebuilds the tree from them (never during render).
    fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { load_tree_files(&notes, &session).await },
            |this, cx, mut files| {
                for (from, to) in &this.moved_files {
                    rewrite_path_prefix(&mut files, from, to);
                }
                this.files = files;
                this.rebuild_tree();
                this.sync_shared_tree();
                // Keep the open file preview in sync with disk (disk is source of truth).
                if let Some(path) = this.selected.as_ref().map(|s| s.path.clone()) {
                    if let Some(content) = node_content_by_path(&this.tree, &path) {
                        this.selected = Some(SelectedFile { path, content });
                    }
                }
                cx.notify();
            },
        );
    }

    /// Apply the drawer rename form to its target: notes and sheets rename
    /// through their sessions (identity preserved); directories and other
    /// files rewrite loaded paths (remembered across refreshes).
    fn apply_tree_rename(&mut self, cx: &mut Context<Self>) {
        let text = self.tree_rename_field.read(cx).text().to_string();
        let Some(target) = self.rename_target.take() else {
            return;
        };
        self.show_rename_form = false;
        self.apply_rename_target(target, &text, cx);
    }

    /// Rename `target` to `text` (shared drawer rename + palette rename).
    fn apply_rename_target(&mut self, target: RenameTarget, text: &str, cx: &mut Context<Self>) {
        match target {
            RenameTarget::Note(old) => {
                // Select-then-rename is one worker sequence (order matters).
                let notes = self.workspace.notes().clone();
                let work_old = old.clone();
                let new_slug = sanitized_file_name(text);
                self.run_on_worker(
                    cx,
                    async move {
                        if let Err(error) = notes.select_note_by_name(&work_old).await {
                            log::error!("rename note: select {work_old} failed: {error}");
                        }
                        match new_slug.as_deref() {
                            Some(new_slug) => rename_note_to(&notes, new_slug).await,
                            None => None,
                        }
                    },
                    move |this, cx, slug| {
                        if let Some(slug) = slug {
                            for pane in this.tabs.iter_mut() {
                                if let Pane::Note(name) = pane
                                    && *name == old
                                {
                                    *name = slug.clone();
                                }
                            }
                        }
                        this.refresh_tree(cx);
                        cx.notify();
                    },
                );
                return;
            }
            RenameTarget::Sheet(old) => {
                let id = self.workspace.spreadsheet().with_state(|state| {
                    state
                        .tables
                        .iter()
                        .find(|table| table.name == old)
                        .map(|table| table.id)
                });
                if let (Some(id), Some(new_name)) = (id, sanitized_file_name(text)) {
                    let session = self.workspace.spreadsheet().clone();
                    self.run_on_worker(
                        cx,
                        async move { rename_sheet_to(&session, id, &new_name).await },
                        |this, cx, ()| {
                            this.refresh_tree(cx);
                            cx.notify();
                        },
                    );
                } else {
                    self.refresh_tree(cx);
                }
                return;
            }
            RenameTarget::Directory(path) | RenameTarget::File(path) => {
                if let Some(new_name) = sanitized_file_name(text) {
                    let new_path = path
                        .parent()
                        .map(|parent| parent.join(&new_name))
                        .unwrap_or_else(|| std::path::PathBuf::from(&new_name));
                    if rename_path_prefix(&mut self.files, &path, &new_path) {
                        self.moved_files.push((path.clone(), new_path.clone()));
                    }
                    for dir in self.extra_dirs.iter_mut() {
                        if dir.as_path() == path {
                            *dir = new_path.clone();
                        } else if let Ok(suffix) = dir.strip_prefix(&path) {
                            *dir = new_path.join(suffix);
                        }
                    }
                    self.rebuild_tree();
                }
            }
        }
        cx.notify();
    }

    fn create_folder_from_field(&mut self, cx: &mut Context<Self>) {
        let text = self.new_folder_field.read(cx).text().to_string();
        match sanitized_dir_path(&text) {
            Some(path) => {
                if !self.extra_dirs.contains(&path) {
                    self.extra_dirs.push(path);
                }
                self.show_new_folder = false;
                self.rebuild_tree();
            }
            None => log::error!("invalid folder path: {text:?}"),
        }
        cx.notify();
    }

    /// After a palette entry ran: if it opened a form (rename, column
    /// editor), switch to that table's tab and flag the field for seeding
    /// in render; otherwise resync the cell field on the next render.
    fn finish_palette_run(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "backend-sqlite")]
        self.sync_notes_workspace(cx);
        self.refresh_tree(cx);
        let (renaming, has_column_editor, active_table) =
            self.workspace.spreadsheet().with_state(|state| {
                (
                    state.renaming,
                    state.column_editor.is_some(),
                    state.table_id,
                )
            });
        if renaming {
            self.seed_rename_field = true;
        }
        if has_column_editor {
            self.seed_column_field = true;
        }
        if (renaming || has_column_editor)
            && let Some(id) = active_table
            && let Some(ix) = self
                .tabs
                .iter()
                .position(|p| matches!(p, Pane::Sheet(t) if *t == id))
        {
            self.active_tab = ix;
        }
        cx.notify();
    }

    /// When the spreadsheet session switched workspace (palette flow), point
    /// the notes session at the new workspace's vault and record the switch.
    #[cfg(feature = "backend-sqlite")]
    fn sync_notes_workspace(&mut self, cx: &mut Context<Self>) {
        let (workspace_dir, notes_vault_path) = self
            .workspace
            .spreadsheet()
            .with_state(|state| (state.workspace_dir.clone(), state.notes_vault_path.clone()));
        if workspace_dir == self.persistent_dir {
            return;
        }
        self.persistent_dir = workspace_dir.clone();
        if let Some(dir) = &workspace_dir {
            let _ = Settings::record_workspace_in_global(dir);
        }
        let notes = match self.note_store_kind {
            frontend::NoteStoreKind::Backend => build_notes_handle(
                frontend::NoteStoreKind::Backend,
                self.workspace.spreadsheet(),
                std::path::PathBuf::new(),
            ),
            frontend::NoteStoreKind::File => {
                let Some(vault) = notes_vault_path else {
                    return;
                };
                build_notes_handle(
                    frontend::NoteStoreKind::File,
                    self.workspace.spreadsheet(),
                    vault,
                )
            }
        };
        let notes_for_open = notes.clone();
        self.workspace.replace_notes(notes);
        self.workspace.reset_tree();
        let backend = self.workspace.spreadsheet().active_backend_sync();
        let store = sheetah_model::frontend::TreePersistence::new(backend.clone());
        self.workspace.set_persistence(backend);
        let dir_for_prefs = workspace_dir.clone();
        self.run_on_worker(
            cx,
            async move {
                let _ = notes_for_open.open().await;
                if let Some(dir) = dir_for_prefs {
                    let mut settings = Settings::load().unwrap_or_default();
                    let _ = settings.overlay_workspace_config(&dir);
                    notes_for_open.load_preferences_from_settings(&settings.notes);
                }
                let mut loaded = WorkspaceTree::new();
                let _ = store.load(&mut loaded).await;
                loaded
            },
            |this, cx, loaded| {
                *this.workspace.tree_mut() = loaded;
                let st = this.workspace.spreadsheet().state();
                let backend_name = st
                    .selected_backend
                    .clone()
                    .unwrap_or_else(|| "local".to_string());
                let _ = this.workspace.sync_tables(&backend_name, &st.tables);
                this.tree_view = TreeView::new(this.workspace.tree());
                if let Some(id) = st.table_id {
                    this.tree_view
                        .select(&sheetah_model::frontend::NodeId::Table(id));
                }
                this.refresh_tree(cx);
                cx.notify();
            },
        );
    }

    /// Show the selected cell's value in the editing field.
    fn sync_cell_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.workspace.spreadsheet().with_state(|state| {
            state
                .displayed_cell(state.selected_column(), state.selected_row())
                .to_string()
        });
        self.cell_field
            .update(cx, |field, cx| field.set_text(&text, window, cx));
    }

    /// Start renaming the active table and show its name in the rename field.
    /// Push the field's text into the rename draft, then commit it.
    fn commit_table_rename(&mut self, cx: &mut Context<Self>) {
        let text = self.rename_field.read(cx).text().to_string();
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move {
                session.set_rename_draft(text);
                match session.commit_rename().await {
                    Ok(()) => log::info!("table renamed"),
                    Err(error) => log::error!("table rename failed: {error}"),
                }
            },
            |this, cx, ()| {
                this.refresh_tree(cx);
                cx.notify();
            },
        );
    }

    fn cancel_table_rename(&mut self, cx: &mut Context<Self>) {
        self.dispatch_command(Command::Cancel, cx, |_, cx| cx.notify());
    }

    fn cycle_sort_at(&mut self, column: u32, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_cycle_sort_at(&session, column).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    fn begin_filter_at(&mut self, column: u32, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_begin_filter_at(&session, column).await },
            |this, cx, ()| {
                this.seed_filter_field = true;
                this.pending_filter_clear = false;
                this.after_table_command(cx);
            },
        );
    }

    fn cancel_filter(&mut self, cx: &mut Context<Self>) {
        self.dispatch_command(Command::Cancel, cx, |this, cx| {
            this.pending_filter_clear = true;
            this.seed_filter_field = false;
            cx.notify();
        });
    }

    fn commit_filter(&mut self, cx: &mut Context<Self>) {
        self.dispatch_command(Command::Commit, cx, |this, cx| {
            this.pending_filter_clear = true;
            this.seed_filter_field = false;
            cx.notify();
        });
    }

    /// Open the column editor for `column` and seed its name field.
    fn begin_column_editor(&mut self, column: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(name) = open_column_editor(&self.workspace.spreadsheet().clone(), column) {
            self.column_field
                .update(cx, |field, cx| field.set_text(&name, window, cx));
        }
        cx.notify();
    }

    /// Write the field's name into the column editor, then commit it.
    fn commit_column_editor(&mut self, cx: &mut Context<Self>) {
        let text = self.column_field.read(cx).text().to_string();
        // Capture requested kind + column before commit clears the editor.
        let requested = self.workspace.spreadsheet().column_editor();
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { commit_column_editor_text(&session, &text).await },
            move |this, cx, ()| {
                if let Some(editor) = requested {
                    let kind_label = editor.kind().label().to_string();
                    let kind_index = editor.kind_index;
                    let column = editor.column as usize;
                    let session_applied = this.workspace.spreadsheet().column_editor().is_none();
                    let invalid = invalid_cells_for_kind(
                        &this.workspace.spreadsheet().cells(),
                        column,
                        editor.kind(),
                    );
                    if session_applied && !invalid.is_empty() {
                        this.register_conversion_if_invalid(column, kind_index, &kind_label);
                    }
                }
                this.rescan_conversions();
                cx.notify();
            },
        );
    }

    /// Create the next free `ViewN` on the active table and switch to it.
    fn create_view(&mut self, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { create_next_view(&session).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    /// Switch the active table to the named view `id`.
    fn select_view(&mut self, id: ViewId, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { select_view_by_id(&session, id).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    /// Delete the named view (the session refuses the last remaining view).
    fn delete_view(&mut self, id: ViewId, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { delete_view_by_id(&session, id).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    /// Start renaming the active view and seed the rename field with its name.
    fn begin_view_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.spreadsheet().begin_view_rename();
        let draft = self
            .workspace
            .spreadsheet()
            .with_state(|state| state.view_rename_draft.clone());
        self.rename_field
            .update(cx, |field, cx| field.set_text(&draft, window, cx));
        cx.notify();
    }

    /// Push the rename field's text into the view rename draft, then commit it.
    fn commit_view_rename(&mut self, cx: &mut Context<Self>) {
        let text = self.rename_field.read(cx).text().to_string();
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { commit_view_rename_text(&session, &text).await },
            |_, cx, ()| cx.notify(),
        );
    }

    fn cancel_view_rename(&mut self, cx: &mut Context<Self>) {
        self.dispatch_command(Command::Cancel, cx, |_, cx| cx.notify());
    }

    fn cancel_column_editor(&mut self, cx: &mut Context<Self>) {
        self.dispatch_command(Command::Cancel, cx, |_, cx| cx.notify());
    }

    fn cycle_column_kind(&mut self, delta: i32, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { cycle_column_kind(&session, delta).await },
            |_, cx, ()| cx.notify(),
        );
    }

    /// Move the grid selection by a delta through the command layer, then
    /// resync the cell field on completion.
    fn move_selection(&mut self, columns: i32, rows: i32, cx: &mut Context<Self>) {
        self.dispatch_command(Command::MoveSelection { columns, rows }, cx, |this, cx| {
            this.pending_cell_sync = true;
            cx.notify();
        });
    }

    /// After a table command completes on the worker, resync the edit field
    /// (selection/table may have changed underneath us) and repaint.
    fn after_table_command(&mut self, cx: &mut Context<Self>) {
        self.pending_cell_sync = true;
        cx.notify();
    }

    fn add_row(&mut self, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_add_row(&session).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    fn add_column(&mut self, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_add_column(&session).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    fn delete_row(&mut self, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_delete_row(&session).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    fn insert_row_at(&mut self, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_insert_row_at(&session).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    fn insert_column_at(&mut self, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_insert_column_at(&session).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    fn delete_column(&mut self, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_delete_column(&session).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    fn move_column(&mut self, delta: i32, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move { dispatch_move_column(&session, delta).await },
            |this, cx, ()| this.after_table_command(cx),
        );
    }

    /// Open a multi-step palette flow: pick what to move, then where.
    fn open_folder_move_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // If an item in the file system was last tapped, it's the thing to
        // move; we only ask for a destination. With no picked source, ask
        // which item to move first (Q&A fallback).
        let last_selected = self
            .selected_entry
            .as_ref()
            .map(|entry| path_label(&self.tree, entry).replace(" / ", "/"));
        let (prompt, options, answers) = match last_selected {
            Some(source) => (
                "Move to which folder?".to_string(),
                self.folder_destination_options(),
                vec![source],
            ),
            None => (
                "Move which file or folder?".to_string(),
                self.folder_source_options(),
                Vec::new(),
            ),
        };
        self.palette_flow = Some(PaletteFlow {
            id: "folder-move".to_string(),
            title: "Move".to_string(),
            prompt,
            options,
            answers,
            selected: 0,
            query: String::new(),
            free_text: false,
        });
        self.palette_field
            .update(cx, |field, cx| field.set_text("", window, cx));
        // Don't close the file manager; the Q&A panel sits on top.
        cx.notify();
    }

    /// Rename `source_path` in the palette: which name to type.
    fn open_rename_palette(
        &mut self,
        source_path: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = path_label(&self.tree, &source_path).replace(" / ", "/");
        let target = rename_target_for_label(&source);
        let seed = match &target {
            RenameTarget::Note(name) | RenameTarget::Sheet(name) => name.clone(),
            RenameTarget::Directory(p) | RenameTarget::File(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        self.palette_flow = Some(PaletteFlow {
            id: "rename-entry".to_string(),
            title: "Rename".to_string(),
            prompt: "Rename to".to_string(),
            options: Vec::new(),
            answers: vec![source],
            selected: 0,
            query: seed.clone(),
            free_text: true,
        });
        self.palette_field
            .update(cx, |field, cx| field.set_text(&seed, window, cx));
        cx.notify();
    }

    /// Pick a folder to delete (then confirm).
    fn open_delete_folder_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = self
            .folder_destination_options()
            .into_iter()
            .filter(|o| !o.value.is_empty())
            .collect();
        self.palette_flow = Some(PaletteFlow {
            id: "folder-delete".to_string(),
            title: "Delete folder".to_string(),
            prompt: "Delete which folder?".to_string(),
            options,
            answers: Vec::new(),
            selected: 0,
            query: String::new(),
            free_text: false,
        });
        self.palette_field
            .update(cx, |field, cx| field.set_text("", window, cx));
        self.show_menu = true;
        cx.notify();
    }

    /// Create a new folder, asking for its name in the palette.
    fn open_create_folder_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_flow = Some(PaletteFlow {
            id: "folder-create".to_string(),
            title: "New folder".to_string(),
            prompt: "New folder name".to_string(),
            options: Vec::new(),
            answers: Vec::new(),
            selected: 0,
            query: String::new(),
            free_text: true,
        });
        self.palette_field
            .update(cx, |field, cx| field.set_text("", window, cx));
        self.show_menu = true;
        cx.notify();
    }

    /// Every file + folder in the drawer (collapsed included).
    fn folder_source_options(&self) -> Vec<PaletteOption> {
        let mut entries = Vec::new();
        collect_all_names(&self.tree, &mut Vec::new(), &mut entries);
        entries
            .into_iter()
            .map(|(path, _is_dir)| PaletteOption {
                label: path.clone(),
                value: path,
            })
            .collect()
    }

    /// Root + every directory in the drawer (collapsed included).
    fn folder_destination_options(&self) -> Vec<PaletteOption> {
        let mut entries = Vec::new();
        collect_all_names(&self.tree, &mut Vec::new(), &mut entries);
        let mut options = vec![PaletteOption {
            label: "(root)".to_string(),
            value: String::new(),
        }];
        for (path, is_dir) in entries {
            if is_dir {
                options.push(PaletteOption {
                    label: path.clone(),
                    value: path,
                });
            }
        }
        options
    }

    /// Answer the current step of the active `PaletteFlow`.
    fn submit_palette_flow(&mut self, cx: &mut Context<Self>) {
        let Some(flow_snapshot) = self.palette_flow.clone() else {
            return;
        };
        let filtered = filtered_options(
            &flow_snapshot.options,
            &flow_snapshot.query,
            |o| &o.label,
            |o| &o.value,
        );
        let chosen = if let Some(option) =
            filtered.get(flow_snapshot.selected.min(filtered.len().saturating_sub(1)))
        {
            Some(option.value.clone())
        } else if filtered.is_empty()
            && (flow_snapshot.free_text || flow_snapshot.options.is_empty())
        {
            let answer = flow_snapshot.query.trim();
            if answer.is_empty() {
                None
            } else {
                Some(answer.to_string())
            }
        } else {
            None
        };
        let Some(chosen) = chosen else {
            return;
        };
        if flow_snapshot.id == "folder-delete" {
            if flow_snapshot.answers.is_empty() {
                if let Some(flow) = self.palette_flow.as_mut() {
                    flow.answers.push(chosen.clone());
                    flow.prompt = format!("Delete folder \"{}\"?", chosen);
                    flow.options = vec![
                        PaletteOption { label: "Delete".to_string(), value: "delete".to_string() },
                        PaletteOption { label: "Cancel".to_string(), value: "cancel".to_string() },
                    ];
                    flow.query = String::new();
                    flow.selected = 1;
                    flow.free_text = false;
                }
                self.pending_palette_clear = true;
            } else {
                let target = flow_snapshot.answers[0].clone();
                self.palette_flow = None;
                if chosen == "delete" {
                    let path = std::path::PathBuf::from(target);
                    self.delete_target(RenameTarget::Directory(path), cx);
                }
            }
        } else if flow_snapshot.id == "folder-move" {
            if flow_snapshot.answers.is_empty() {
                let options = self.folder_destination_options();
                if let Some(flow) = self.palette_flow.as_mut() {
                    flow.answers.push(chosen);
                    flow.prompt = "Move to which folder?".to_string();
                    flow.options = options;
                    flow.query = String::new();
                    flow.selected = 0;
                }
                self.pending_palette_clear = true;
            } else {
                let from = std::path::PathBuf::from(&flow_snapshot.answers[0]);
                let dest_dir = std::path::PathBuf::from(chosen);
                self.palette_flow = None;
                self.move_from = Some(from);
                self.move_entry_under(dest_dir, cx);
            }
        } else if flow_snapshot.id == "folder-create" {
            self.palette_flow = None;
            if let Some(dir) = sanitized_dir_path(&chosen)
                && !self.extra_dirs.contains(&dir)
            {
                self.extra_dirs.push(dir);
                self.rebuild_tree();
            }
        } else if flow_snapshot.id == "rename-entry"
            && let Some(source) = flow_snapshot.answers.first()
        {
            let target = rename_target_for_label(source);
            self.palette_flow = None;
            self.apply_rename_target(target, &chosen, cx);
        }
    }

    /// Render an active `PaletteFlow`.
    fn render_palette_flow(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(flow) = self.palette_flow.clone() else {
            return div().into_any_element();
        };
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let filtered = filtered_options(&flow.options, &flow.query, |o| &o.label, |o| &o.value);
        let mut rows: Vec<AnyElement> = Vec::new();
        if filtered.is_empty() {
            rows.push(
                div()
                    .text_sm()
                    .child(if flow.options.is_empty() {
                        "Type your answer"
                    } else {
                        "No matching choices"
                    })
                    .into_any_element(),
            );
        }
        for (ix, option) in filtered.iter().enumerate() {
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .py_1()
                    .rounded_sm()
                    .when(ix == flow.selected, |row| {
                        row.bg(primary).text_color(primary_foreground)
                    })
                    .child(div().flex_1().text_sm().child(option.label.clone()))
                    .id(ElementId::named_usize("palette-option", ix))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        if let Some(flow) = this.palette_flow.as_mut() {
                            flow.selected = ix;
                            flow.query = String::new();
                        }
                        this.submit_palette_flow(cx);
                    }))
                    .into_any_element(),
            );
        }
        let progress = format!("{} - step {}", flow.title, flow.answers.len() + 1);
        let prompt = flow.prompt.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .border_1()
            .rounded_md()
            .bg(cx.theme().colors.background)
            .border_color(cx.theme().colors.border)
            .text_sm()
            .max_h(px(320.))
            .child(div().text_sm().text_color(primary).child(progress))
            .child(div().text_sm().child(prompt))
            .child(
                div()
                    .id("palette-scroll")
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
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(self.palette_field.clone())),
            )
            .into_any_element()
    }

    /// Move the `move_from` source under `dest_dir` (a folder path);
    /// shared by in-tree drops + the folder picker; remembers the repath
    /// across refreshes.
    fn move_entry_under(&mut self, dest_dir: std::path::PathBuf, cx: &mut Context<Self>) {
        let Some(from) = self.move_from.take() else {
            return;
        };
        let label = from.to_string_lossy().to_string();
        match activation_for_label(&label.replace("\\", "/")) {
            TreeActivation::Note(name) => {
                let old = name.trim_end_matches(".md").to_string();
                let file_name = std::path::PathBuf::from(&old)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or(old.clone());
                let new_name = if dest_dir.as_os_str().is_empty() {
                    file_name
                } else {
                    dest_dir.join(file_name).to_string_lossy().into_owned()
                };
                let notes = self.workspace.notes().clone();
                let old_name = old.clone();
                self.run_on_worker(
                    cx,
                    async move {
                        if let Err(error) = notes.select_note_by_name(&old_name).await {
                            log::error!("move note select failed: {error}");
                            return;
                        }
                        if let Err(error) = notes.rename_note(&new_name).await {
                            log::error!("move note rename failed: {error}");
                        }
                    },
                    move |this, cx, ()| {
                        this.refresh_tree(cx);
                        cx.notify();
                    },
                );
            }
            _ => {
                let result = move_path_under_dir(&mut self.files, &mut self.extra_dirs, &from, &dest_dir);
                if result {
                    if let Some(name) = from.file_name() {
                        let to = dest_dir.join(&name);
                        // Best-effort persist for real filesystem paths.
                        let from_abs = self.workspace.spreadsheet().workspace_dir().map(|d| d.join(&from)).unwrap_or(from.clone());
                        let to_abs = self.workspace.spreadsheet().workspace_dir().map(|d| d.join(&to)).unwrap_or(to.clone());
                        if from_abs.exists() {
                            if let Some(parent) = to_abs.parent() { let _ = std::fs::create_dir_all(parent); }
                            let _ = std::fs::rename(&from_abs, &to_abs);
                        }
                        self.moved_files.push((from.clone(), to));
                    }
                    self.rebuild_tree();
                }
                cx.notify();
            }
        }
    }

    /// Delete a drawer target, shared across kinds (notes/sheets/dirs/
    /// files); one click, no separate confirmation panel.
    fn delete_target(&mut self, target: RenameTarget, cx: &mut Context<Self>) {
        match target {
            RenameTarget::Note(name) => {
                // Select → delete is one worker sequence (undoable).
                let notes = self.workspace.notes().clone();
                let work_name = name.clone();
                self.run_on_worker(
                    cx,
                    async move {
                        if let Err(error) = notes.select_note_by_name(&work_name).await {
                            log::error!("delete note: select {work_name} failed: {error}");
                        }
                        if let Err(error) = notes.delete_note().await {
                            log::error!("delete note {work_name} failed: {error}");
                        }
                    },
                    move |this, cx, ()| {
                        let mut ix = 0;
                        while ix < this.tabs.len() {
                            if matches!(&this.tabs[ix], Pane::Note(n) if *n == name) {
                                this.close_tab_at(ix, cx);
                            } else {
                                ix += 1;
                            }
                        }
                        this.refresh_tree(cx);
                        cx.notify();
                    },
                );
                return;
            }
            RenameTarget::Sheet(name) => {
                let id = self.workspace.spreadsheet().with_state(|state| {
                    state
                        .tables
                        .iter()
                        .find(|table| table.name == name)
                        .map(|table| table.id)
                });
                if let Some(id) = id {
                    // Select → delete is one worker sequence (undoable), so
                    // the dispatch helper never blocks the UI.
                    let session = self.workspace.spreadsheet().clone();
                    self.run_on_worker(
                        cx,
                        async move {
                            dispatch(&session, Command::SelectTable(id)).await;
                            dispatch(&session, Command::DeleteTable).await;
                        },
                        move |this, cx, ()| {
                            let mut ix = 0;
                            while ix < this.tabs.len() {
                                if matches!(&this.tabs[ix], Pane::Sheet(sheet_id) if *sheet_id == id)
                                {
                                    this.close_tab_at(ix, cx);
                                } else {
                                    ix += 1;
                                }
                            }
                            this.pending_cell_sync = true;
                            this.refresh_tree(cx);
                            cx.notify();
                        },
                    );
                } else {
                    self.pending_cell_sync = true;
                    self.refresh_tree(cx);
                }
                return;
            }
            RenameTarget::Directory(path) | RenameTarget::File(path) => {
                let path = &path;
                self.files
                    .retain(|entry| !entry.path.strip_prefix(path).is_ok());
                // A deleted file itself (not just children):
                self.files.retain(|entry| entry.path != *path);
                self.extra_dirs
                    .retain(|dir| !dir.strip_prefix(path).is_ok());
                self.moved_files.retain(|(from, to)| {
                    !from.strip_prefix(path).is_ok() && !to.strip_prefix(path).is_ok()
                });
                self.rebuild_tree();
            }
        }
        self.refresh_tree(cx);
        cx.notify();
    }

    /// Renders `source` with sheetah-model's Markdown document. Note-link
    /// spans are tappable (following the link); the surrounding line tap
    /// (placed by `notes_tab`) still places the cursor.
    fn markdown_view(&self, source: &str, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        // Normalize leading tabs to spaces so nested list indentation renders consistently
        // (a tab can be interpreted as a code block in markdown).
        let owned;
        let source = {
            let leading_len = source.chars().take_while(|c| *c == '\t' || *c == ' ').count();
            if leading_len > 0 && source[..leading_len].contains('\t') {
                let mut lead = String::new();
                for c in source[..leading_len].chars() {
                    if c == '\t' { lead.push_str("  "); } else { lead.push(c); }
                }
                owned = format!("{}{}", lead, &source[leading_len..]);
                owned.as_str()
            } else {
                source
            }
        };
        let document = render_markdown_cached(source);
        let mut rendered_lines: Vec<Div> = Vec::new();
        for (line_index, mut line) in document.lines.iter().cloned().enumerate() {
            // Render markdown structure first (checkbox/link/style spans), then let the
            // row wrap by words between/within spans.
            let mut row = div().flex().flex_wrap().items_start().w_full();
            if !line.prefix.is_empty() {
                let color = match line.kind {
                    MarkdownLineKind::Heading(_) => colors.foreground,
                    _ => colors.muted_foreground,
                };
                row = row.child(div().text_color(color).child(line.prefix.clone()));
            }
            if let Some(task) = line.task {
                let task_index = task.index;
                let (glyph_text, marker_color, filled) = match task.state {
                    sheetah_model::frontend::TaskState::Done => ("✓", colors.primary, false),
                    sheetah_model::frontend::TaskState::Todo => ("", colors.muted_foreground, false),
                    sheetah_model::frontend::TaskState::Cancelled => ("×", colors.muted_foreground, false),
                    sheetah_model::frontend::TaskState::InProgress => ("◐", colors.primary, false),
                    sheetah_model::frontend::TaskState::Warning => ("!", colors.primary, false),
                };
                let mut box_el = div()
                    .id(ElementId::named_usize("note-task", task_index))
                    .mr(px(6.))
                    .w(px(18.))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(marker_color)
                    .rounded_sm()
                    .text_xs()
                    .text_color(marker_color)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.suppress_next_note_line_click = true;
                        let notes = this.workspace.notes().clone();
                        this.run_on_worker(
                            cx,
                            async move {
                                if let Err(error) = notes.toggle_task(task_index).await {
                                    log::error!("toggle task failed: {error}");
                                }
                            },
                            |_, cx, ()| cx.notify(),
                        );
                    }));
                if !glyph_text.is_empty() {
                    box_el = box_el.child(glyph_text);
                }
                if filled {
                    box_el = box_el.bg(marker_color);
                }
                row = row.child(box_el);
                sheetah_model::frontend::strip_task_marker(&mut line);
            }
            for (span_index, span) in line.spans.into_iter().enumerate() {
                // Images render as pictures when the span carries a destination.
                if let Some(image) = span.image.clone() {
                    let source: std::path::PathBuf = std::path::PathBuf::from(&image);
                    let el = if image.starts_with("http://") || image.starts_with("https://") {
                        parallax::gpui::img(image).max_w(px(280.)).max_h(px(280.))
                    } else if source.exists() {
                        parallax::gpui::img(source).max_w(px(280.)).max_h(px(280.))
                    } else {
                        // Fall back to an embedded asset name; keep it small.
                        parallax::gpui::img(image).max_w(px(280.)).max_h(px(280.))
                    };
                    row = row.child(el);
                    continue;
                }
                let mut el = div()
                    .id(ElementId::named_usize(
                        "note-span",
                        line_index * 1024 + span_index,
                    ))
                    .child(span.text.clone())
                    .whitespace_normal()
                    .max_w_full();
                let mut text_color = None;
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
                    text_color = Some(colors.primary);
                }
                if let Some(task) = line.task {
                    if matches!(
                        task.state,
                        sheetah_model::frontend::TaskState::Done
                            | sheetah_model::frontend::TaskState::Cancelled
                    ) && text_color.is_none()
                    {
                        el = el.text_color(colors.muted_foreground);
                        if matches!(task.state, sheetah_model::frontend::TaskState::Cancelled) {
                            el = el.line_through();
                        }
                    }
                }
                if let Some(dest) = span.link.as_deref() {
                    // Chip-style padding + tint: glyph-only bounds are a
                    // ~15dp touch target and taps landing on the row place
                    // the cursor instead of activating the link. The tint
                    // also makes the tappable spans visible as such.
                    if dest.starts_with("http://") || dest.starts_with("https://") {
                        let url = dest.to_string();
                        el = el
                            .text_color(colors.primary)
                            .underline()
                            .on_click(cx.listener(move |_this, _, window, cx| {
                                cx.stop_propagation();
                                open_external_url(window, cx, &url);
                            }));
                    } else if followable_note_link_dest(dest) {
                        let target = dest.to_string();
                        el = el
                            .text_color(colors.primary)
                            .underline()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.follow_note_link(target.clone(), cx);
                            }));
                    }
                }
                row = row.child(el);
            }
            let row = match line.kind {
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
            };
            rendered_lines.push(row);
        }
        div().flex().flex_col().gap_1().children(rendered_lines)
    }

    /// One notes line in the live surface: the inline field on the cursor
    /// line, pretty Markdown (tap to place the cursor) everywhere else.
    fn note_line_row(
        &self,
        ix: usize,
        line: &str,
        cursor_line: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if cursor_line == Some(ix) {
            // Tinted field row with an accent edge: the borderless field is
            // otherwise indistinguishable from a pretty line, so source
            // mode was invisible (and link taps landing here just edit).
            let colors = cx.theme().colors;
            return div()
                .id(ElementId::named_usize("note-line", ix))
                .min_h(px(line_row_height(line)))
                .flex()
                .items_center()
                .bg(colors.muted)
                .border_l_2()
                .border_color(colors.primary)
                .px_2()
                .py_1()
                .child(self.line_field.clone())
                .into_any_element();
        }
        div()
            .min_h(px(line_row_height(line)))
            .flex()
            .items_center()
            .child(self.markdown_view(line, cx))
            .id(ElementId::named_usize("note-line", ix))
            .on_click(
                cx.listener(move |this, _, window, cx| this.place_note_cursor(ix, window, cx)),
            )
            .into_any_element()
    }

    fn notes_trash_section(
        &self,
        state: &sheetah_model::frontend::NotesState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use sheetah_model::notes_command::NotesCommand;
        let colors = cx.theme().colors;
        let mut section = div().flex().flex_col();
        let marker = if state.show_trash { "▾" } else { "▸" };
        section = section.child(
            div()
                .id("notes-trash-dir")
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .pl(px(4.))
                .rounded_sm()
                .cursor_pointer()
                .child(div().text_sm().child(marker))
                .child(div().flex_1().text_sm().child("Trash"))
                .on_click(cx.listener(|this, _, _, cx| {
                    let notes = this.workspace.notes().clone();
                    let show = !this.workspace.notes().state().show_trash;
                    this.run_on_worker(
                        cx,
                        async move {
                            let _ = notes
                                .dispatch(if show {
                                    NotesCommand::ShowTrash
                                } else {
                                    NotesCommand::HideTrash
                                })
                                .await;
                        },
                        |_this, cx, _| cx.notify(),
                    );
                })),
        );
        if state.show_trash {
            if state.trash.is_empty() {
                section = section.child(
                    div()
                        .pl(px(20.))
                        .py_1()
                        .text_sm()
                        .text_color(colors.muted_foreground)
                        .child("(empty)"),
                );
            } else {
                for (ix, entry) in state.trash.iter().enumerate() {
                    let selected = ix == state.trash_selected;
                    let label = entry
                        .title
                        .clone()
                        .or_else(|| entry.note_name.clone())
                        .unwrap_or_else(|| entry.trash_name.clone());
                    let mut row = div()
                        .id(ElementId::named_usize("trash-note", ix))
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .pl(px(20.))
                        .rounded_sm()
                        .cursor_pointer()
                        .child(div().text_sm().child("·"))
                        .child(div().flex_1().text_sm().child(label));
                    if selected {
                        row = row.bg(colors.muted);
                    }
                    row = row.on_click(cx.listener(move |this, _, _, cx| {
                        let notes = this.workspace.notes().clone();
                        this.run_on_worker(
                            cx,
                            async move {
                                let _ = notes.dispatch(NotesCommand::SelectTrash(ix)).await;
                            },
                            |_this, cx, _| cx.notify(),
                        );
                    }));
                    section = section.child(row);
                }
                section = section.child(
                    div()
                        .flex()
                        .gap_1()
                        .pl(px(20.))
                        .py_1()
                        .child(
                            Button::new("trash-restore")
                                .size(ControlSize::Small)
                                .variant(ButtonVariant::Ghost)
                                .child("Restore")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let notes = this.workspace.notes().clone();
                                    this.run_on_worker(
                                        cx,
                                        async move {
                                            let _ = notes
                                                .dispatch(NotesCommand::RestoreSelectedTrash)
                                                .await;
                                            let _ = notes.dispatch(NotesCommand::ShowTrash).await;
                                        },
                                        |this, cx, _| {
                                            this.refresh_tree(cx);
                                            cx.notify();
                                        },
                                    );
                                })),
                        )
                        .child(
                            Button::new("trash-purge")
                                .size(ControlSize::Small)
                                .variant(ButtonVariant::Ghost)
                                .child("Delete")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.notes().set_trash_confirm(1);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("trash-purge-all")
                                .size(ControlSize::Small)
                                .variant(ButtonVariant::Ghost)
                                .child("Empty")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace.notes().set_trash_confirm(2);
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        if state.trash_confirm == 1 || state.trash_confirm == 2 {
            let msg = if state.trash_confirm == 1 {
                "Permanently delete the selected trashed note? This cannot be undone."
            } else {
                "Permanently delete ALL trashed notes? This cannot be undone."
            };
            let confirm = state.trash_confirm;
            section = section.child(
                div()
                    .mt_1()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(colors.accent)
                    .bg(colors.surface)
                    .child(div().text_sm().child(msg))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .mt_2()
                            .child(
                                Button::new("trash-cancel")
                                    .size(ControlSize::Small)
                                    .child("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.workspace.notes().set_trash_confirm(0);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("trash-confirm")
                                    .size(ControlSize::Small)
                                    .child("Delete permanently")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let notes = this.workspace.notes().clone();
                                        this.workspace.notes().set_trash_confirm(0);
                                        let cmd = if confirm == 1 {
                                            NotesCommand::PurgeSelectedTrash
                                        } else {
                                            NotesCommand::PurgeAllTrash
                                        };
                                        this.run_on_worker(
                                            cx,
                                            async move {
                                                let _ = notes.dispatch(cmd).await;
                                                let _ =
                                                    notes.dispatch(NotesCommand::ShowTrash).await;
                                            },
                                            |_this, cx, _| cx.notify(),
                                        );
                                    })),
                            ),
                    ),
            );
        }
        section.into_any_element()
    }

    fn notes_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Apply a queued line reseed (split/join) now that a window is at
        // hand for `set_text`.
        if let Some((ix, text, caret)) = self.pending_line_field.take() {
            self.seed_line_field(ix, &text, caret, window, cx);
        }
        let state = self.workspace.notes().state();
        let raw = if state.editing { state.draft.clone() } else { state.source.clone() };
        let body_offset = state.body_line_offset();
        let body_only = if raw.starts_with("---\n") {
            if let Some(end) = raw[4..].find("\n---\n").map(|i| i + 4 + 5).or_else(|| raw[4..].find("\n---").map(|i| i + 4 + 4)) {
                raw[end..].trim_start_matches('\n').to_string()
            } else {
                raw.clone()
            }
        } else {
            raw.clone()
        };
        let show_frontmatter = self.show_frontmatter;
        let source = if show_frontmatter { raw.clone() } else { body_only.clone() };
        let line_offset = if show_frontmatter { 0 } else { body_offset };
        let frontmatter = state.frontmatter.clone();
        // One live surface: pretty-rendered lines everywhere except the
        // cursor line, which renders as an inline single-line field seeded
        // with that line's source (changes splice back into the draft and
        // autosave). Tapping a line places the cursor there; tapping a link
        // span follows it. The field's `Field` part is restyled borderless
        // and unfilled; no offset hack is needed.
        let cursor_line = self.editing_line;
        let mut rows: Vec<AnyElement> = Vec::new();
        let has_frontmatter = frontmatter.title.is_some()
            || !frontmatter.tags.is_empty()
            || !frontmatter.aliases.is_empty()
            || raw.trim_start().starts_with("---");
        if has_frontmatter {
            let marker = if self.show_frontmatter { "▾" } else { "▸" };
            rows.push(
                div()
                    .id("frontmatter-toggle")
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(cx.theme().colors.muted_foreground)
                    .cursor_pointer()
                    .child(format!("{marker} Properties"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_frontmatter = !this.show_frontmatter;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let source_lines: Vec<&str> = source.lines().collect();
        let total_lines = source_lines.len();
        const NOTE_WINDOW: usize = 180;
        if let Some(cursor) = cursor_line {
            if cursor < self.note_window_start {
                self.note_window_start = cursor.saturating_sub(20);
            } else if cursor >= self.note_window_start + NOTE_WINDOW {
                self.note_window_start = cursor + 20 - NOTE_WINDOW;
            }
        }
        if self.note_window_start > total_lines.saturating_sub(1) {
            self.note_window_start = total_lines.saturating_sub(NOTE_WINDOW.min(total_lines));
        }
        let window_start = self.note_window_start.min(total_lines);
        let window_end = (window_start + NOTE_WINDOW).min(total_lines);
        if window_start > 0 {
            let show_start = window_start.saturating_sub(NOTE_WINDOW);
            rows.push(
                div()
                    .id("note-window-prev")
                    .px_2()
                    .py_2()
                    .text_sm()
                    .text_color(cx.theme().colors.muted_foreground)
                    .cursor_pointer()
                    .child(format!("↑ Show previous lines ({} hidden)", window_start))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.note_window_start = show_start;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let mut ix = 0;
        while ix < source_lines.len() {
            let line = source_lines[ix];
            let actual_ix = ix + line_offset;
            // GFM table: header + divider + body rows; render as a real
            // table grid unless the cursor is inside it (then raw lines,
            // cursor line as the inline field). Tap places the cursor.
            if ix + 1 < source_lines.len()
                && line.contains('|')
                && is_table_divider(source_lines[ix + 1])
            {
                let mut end = ix + 2;
                while end < source_lines.len()
                    && source_lines[end].contains('|')
                    && !source_lines[end].trim().is_empty()
                {
                    end += 1;
                }
                let actual_end = end + line_offset;
                if end <= window_start || ix >= window_end {
                    ix = end;
                    continue;
                }
                if cursor_line.is_some_and(|cursor| (actual_ix..actual_end).contains(&cursor)) {
                    for (table_ix, table_line) in source_lines.iter().enumerate().take(end).skip(ix)
                    {
                        if table_ix < window_start || table_ix >= window_end {
                            continue;
                        }
                        let actual_table_ix = table_ix + line_offset;
                        rows.push(self.note_line_row(actual_table_ix, table_line, cursor_line, cx));
                    }
                } else {
                    let block = source_lines[ix..end].join("\n");
                    rows.push(
                        render_markdown_table(&block, actual_ix, cx)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.place_note_cursor(actual_ix, window, cx)
                            }))
                            .into_any_element(),
                    );
                }
                ix = end;
                continue;
            }
            if ix >= window_start && ix < window_end {
                rows.push(self.note_line_row(actual_ix, line, cursor_line, cx));
            }
            ix += 1;
        }
        if window_end < total_lines {
            let next_start = window_end;
            rows.push(
                div()
                    .id("note-window-next")
                    .px_2()
                    .py_2()
                    .text_sm()
                    .text_color(cx.theme().colors.muted_foreground)
                    .cursor_pointer()
                    .child(format!("↓ Show next lines ({} more)", total_lines - window_end))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.note_window_start = next_start;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        // Links and backlinks at the foot of the note: backlinks first, then links.
        let colors = cx.theme().colors;
        if !state.backlinks.is_empty() {
            rows.push(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child("Backlinks")
                    .into_any_element(),
            );
            for (backlink_ix, backlink) in state.backlinks.iter().enumerate() {
                let id = backlink.id.clone();
                rows.push(
                    div()
                        .id(ElementId::named_usize("note-backlink", backlink_ix))
                        .px_2()
                        .py_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_note(id.clone(), cx);
                        }))
                        .child(div().child(backlink.title.clone()))
                        .into_any_element(),
                );
            }
        }
        if !state.links.is_empty() {
            rows.push(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child("Links")
                    .into_any_element(),
            );
            for (link_ix, link) in state.links.iter().enumerate() {
                let label = link.label.clone().unwrap_or_else(|| link.target.clone());
                let marker = if link.embed { "!" } else { "→" };
                let text_color = if link.kind == LinkKind::Note {
                    colors.primary
                } else {
                    colors.muted_foreground
                };
                let mut row = div()
                    .id(ElementId::named_usize("note-link", link_ix))
                    .px_2()
                    .py_1()
                    .child(
                        div()
                            .text_color(text_color)
                            .child(format!("{marker} {label}")),
                    );
                if link.kind == LinkKind::Note {
                    let target = link.target.clone();
                    row = row.on_click(cx.listener(move |this, _, _, cx| {
                        this.follow_note_link(target.clone(), cx);
                    }));
                }
                rows.push(row.into_any_element());
            }
        }
        if !state.backlinks.is_empty() {
            rows.push(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child("Backlinks")
                    .into_any_element(),
            );
            for (backlink_ix, backlink) in state.backlinks.iter().enumerate() {
                let id = backlink.id.clone();
                rows.push(
                    div()
                        .id(ElementId::named_usize("note-backlink", backlink_ix))
                        .px_2()
                        .py_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_note(id.clone(), cx);
                        }))
                        .child(div().child(backlink.title.clone()))
                        .into_any_element(),
                );
            }
        }
        if !state.unlinked_mentions.is_empty() {
            rows.push(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child("Unlinked mentions")
                    .into_any_element(),
            );
            for (mention_ix, mention) in state.unlinked_mentions.iter().enumerate() {
                let id = mention.id.clone();
                rows.push(
                    div()
                        .id(ElementId::named_usize("note-mention", mention_ix))
                        .px_2()
                        .py_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_note(id.clone(), cx);
                        }))
                        .child(div().child(mention.title.clone()))
                        .into_any_element(),
                );
            }
        }
        if !state.headings.is_empty() {
            rows.push(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child("Outline")
                    .into_any_element(),
            );
            for (heading_ix, heading) in state.headings.iter().enumerate() {
                let line = heading.line;
                let indent = "  ".repeat(heading.level.saturating_sub(1) as usize);
                rows.push(
                    div()
                        .id(ElementId::named_usize("note-heading", heading_ix))
                        .px_2()
                        .py_1()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.place_note_cursor(line, window, cx);
                        }))
                        .child(div().child(format!("{indent}{}", heading.text)))
                        .into_any_element(),
                );
            }
        }
        if source.is_empty() {
            if cursor_line == Some(0) {
                let colors = cx.theme().colors;
                rows.push(
                    div()
                        .min_h(px(line_row_height("")))
                        .flex()
                        .items_center()
                        .bg(colors.muted)
                        .border_l_2()
                        .border_color(colors.primary)
                        .px_2()
                        .py_1()
                        .child(self.line_field.clone())
                        .into_any_element(),
                );
            } else {
                rows.push(
                    div()
                        .min_h(px(line_row_height("")))
                        .child(div().text_sm().child("Tap to start writing."))
                        .id(ElementId::named_usize("note-line", 0))
                        .on_click(
                            cx.listener(|this, _, window, cx| {
                                this.place_note_cursor(0, window, cx)
                            }),
                        )
                        .into_any_element(),
                );
            }
        }
        div()
            .id("notes-pane")
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                ScrollView::new("note-scroll")
                    .flex_1()
                    .min_h_0()
                    .child(div().flex().flex_col().gap_1().children(rows)),
            )
            .into_any_element()
    }

    /// Queue a worker-computed reseed (line split/join): the field is
    /// reseeded next render, where a window is available for `set_text`.
    fn apply_line_reseed(&mut self, reseed: Option<(usize, String, usize)>) {
        if let Some((ix, text, caret)) = reseed {
            self.editing_line = Some(ix);
            self.pending_line_field = Some((ix, text, caret));
        }
    }

    /// Seed the inline field with one line's source (sentinel-prefixed, see
    /// `LINE_SENTINEL`) and caret at `caret` within the line.
    fn seed_line_field(
        &mut self,
        ix: usize,
        text: &str,
        caret_in_line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_line = Some(ix);
        self.line_field_sentinel = true;
        let seeded = format!("{LINE_SENTINEL}{text}");
        let caret = LINE_SENTINEL.len() + caret_in_line.min(text.len());
        self.line_field.update(cx, |field, cx| {
            field.set_text(&seeded, window, cx);
            set_caret(field, caret, window, cx);
            field.focus(window, cx);
        });
    }

    /// Place the cursor on source line `ix` (tap a rendered line): the line
    /// becomes the inline field. Changes splice back via `autosave_note_line`.
    fn place_note_cursor(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.suppress_next_note_line_click {
            self.suppress_next_note_line_click = false;
            return;
        }
        self.workspace.notes().ensure_editing();
        self.workspace.notes().cursor_to_line(ix);
        let text = self.workspace.notes().draft_line(ix);
        let caret = text.len();
        self.seed_line_field(ix, &text, caret, window, cx);
        cx.notify();
    }

    /// Re-scan invalid cells for all in-flight conversions.
    fn rescan_conversions(&mut self) {
        // Called on every cell-field completion; with nothing in flight the
        // whole-grid clone below is pure waste.
        if self.conversions.is_empty() {
            return;
        }
        let cells = self.workspace.spreadsheet().cells();
        for conversion in self.conversions.iter_mut() {
            conversion.invalid =
                invalid_cells_for_kind(&cells, conversion.column, conversion.kind());
        }
        // Conversion done once no invalid cells remain; clear completed.
        self.conversions.retain(|c| !c.invalid.is_empty());
    }

    /// Register an in-flight conversion when invalid cells remain.
    fn register_conversion_if_invalid(
        &mut self,
        column: usize,
        kind_index: usize,
        kind_label: &str,
    ) {
        let options = sheetah_model::frontend::ColumnKind::OPTIONS;
        let kind = options[kind_index % options.len()];
        let (cells, table_name, column_name) = self.workspace.spreadsheet().with_state(|state| {
            (
                state.cells.clone(),
                state.active_table_name().to_string(),
                state.column_names.get(column).cloned().unwrap_or_default(),
            )
        });
        let invalid = invalid_cells_for_kind(&cells, column, kind);
        if invalid.is_empty() {
            return;
        }
        let id = self.next_conversion_id;
        self.next_conversion_id += 1;
        self.conversions.push(ConversionInFlight {
            id,
            table_name,
            column_name,
            column,
            kind_index,
            kind_label: kind_label.to_string(),
            invalid,
        });
    }

    /// Combined error list across all in-flight conversions.
    fn conversion_errors(&self) -> Vec<ConversionError> {
        let mut out = Vec::new();
        for conversion in &self.conversions {
            let title = format!(
                "{} / {} -> {}",
                conversion.table_name, conversion.column_name, conversion.kind_label
            );
            for (error_index, (row, value)) in conversion.invalid.iter().enumerate() {
                out.push(ConversionError {
                    conversion_id: conversion.id,
                    conversion_title: title.clone(),
                    row: *row,
                    column: conversion.column,
                    value: value.clone(),
                    error_index,
                });
            }
        }
        out
    }

    /// Cells highlighted as invalid conversion cells `(row, column)`.
    /// A set: the grid renderer probes membership per cell, so a Vec scan
    /// made highlighting O(rows × cols × invalid).
    fn conversion_invalid_cells(&self) -> std::collections::HashSet<(usize, usize)> {
        let mut out = std::collections::HashSet::new();
        for conversion in &self.conversions {
            for (row, _) in &conversion.invalid {
                out.insert((*row, conversion.column));
            }
        }
        out
    }

    /// `ConversionCancel`: cancel one in-flight conversion.
    fn conversion_cancel(&mut self, conversion_id: usize, cx: &mut Context<Self>) {
        self.conversions.retain(|c| c.id != conversion_id);
        cx.notify();
    }

    /// `ConversionClear`: clear all in-flight conversions.
    fn conversion_clear(&mut self, cx: &mut Context<Self>) {
        self.conversions.clear();
        cx.notify();
    }

    /// `ConversionRetry` / rescan.
    fn conversion_retry(&mut self, cx: &mut Context<Self>) {
        self.rescan_conversions();
        self.conversions.retain(|c| !c.invalid.is_empty());
        cx.notify();
    }

    /// `ConversionGoTo`: jump to `error_index` in conversion `id`.
    fn conversion_go_to(
        &mut self,
        conversion_id: usize,
        error_index: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conversion) = self.conversions.iter().find(|c| c.id == conversion_id) else {
            return;
        };
        let Some((row, _)) = conversion.invalid.get(error_index).cloned() else {
            return;
        };
        let column = conversion.column;
        self.dispatch_command(
            Command::SelectCell {
                column: column as u32,
                row: row as u32,
            },
            cx,
            |this, cx| {
                this.pending_cell_sync = true;
                cx.notify();
            },
        );
    }

    /// `ConversionNext` / `ConversionPrev`: walk combined errors.
    fn conversion_step(&mut self, direction: i32, window: &mut Window, cx: &mut Context<Self>) {
        let errors = self.conversion_errors();
        if errors.is_empty() {
            return;
        }
        let len = errors.len() as i32;
        let current = self.conversion_error_cursor as i32;
        let next = (current + direction).rem_euclid(len);
        self.conversion_error_cursor = next as usize;
        let error = &errors[self.conversion_error_cursor];
        self.conversion_go_to(error.conversion_id, error.error_index, window, cx);
    }

    /// `ConversionList`: combined list (rendered in drawer; return count).
    fn conversion_list(&self) -> Vec<ConversionError> {
        self.conversion_errors()
    }

    /// Create a table and show it in a sheet tab.
    fn create_table_now(&mut self, cx: &mut Context<Self>) {
        self.dispatch_command(Command::CreateTable, cx, |this, cx| {
            this.pending_cell_sync = true;
            this.refresh_tree(cx);
            if let Some(id) = this.workspace.spreadsheet().table_id() {
                this.open_tab(Pane::Sheet(id), cx);
            }
            cx.notify();
        });
    }

    /// Open external Markdown `content` as a note named `name` (file
    /// launching scaffold; intent routing + write-back pending).
    #[expect(dead_code, reason = "file-launching intent routing pending")]
    pub fn open_external_markdown(
        &mut self,
        name: &str,
        content: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stem = name
            .trim_end_matches(".md")
            .trim_end_matches(".markdown")
            .trim_end_matches(".txt");
        let slug = sanitized_file_name(stem).unwrap_or_else(|| "imported".to_string());
        let notes = self.workspace.notes().clone();
        let content = content.to_string();
        let work_slug = slug.clone();
        self.run_on_worker(
            cx,
            async move {
                if let Err(error) = notes.create_note(&work_slug, &content).await {
                    log::error!("open external markdown: create note failed: {error}");
                }
            },
            move |this, cx, ()| {
                this.refresh_tree(cx);
                this.open_tab(Pane::Note(slug), cx);
            },
        );
    }

    /// Open external CSV `content` as a table named `name`, filling cells
    /// (file launching scaffold; intent routing + write-back pending).
    #[expect(dead_code, reason = "file-launching intent routing pending")]
    pub fn open_external_csv(
        &mut self,
        name: &str,
        content: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = match frontend::csv::parse(content) {
            Ok(rows) => rows,
            Err(error) => {
                log::error!("open external csv: {error}");
                return;
            }
        };
        if rows.is_empty() {
            return;
        }
        let table_name = name.trim_end_matches(".csv").trim_end_matches(".tsv");
        let table_name = sanitized_file_name(table_name).unwrap_or_else(|| "Imported".to_string());
        // Create → rename → size → fill is one order-sensitive worker job.
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move {
                if let Err(error) = session.create_table().await {
                    log::error!("open external csv: create table failed: {error}");
                }
                let id = session.table_id();
                if let Some(id) = id {
                    rename_sheet_to(&session, id, &table_name).await;
                }
                let need_cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                let need_rows = rows.len().max(1);
                let (have_cols, have_rows) =
                    session.with_state(|state| (state.column_names.len(), state.cells.len()));
                for _ in have_cols..need_cols {
                    dispatch_add_column(&session).await;
                }
                for _ in have_rows..need_rows {
                    dispatch_add_row(&session).await;
                }
                for (r, row) in rows.iter().enumerate() {
                    for (c, value) in row.iter().enumerate() {
                        dispatch(
                            &session,
                            Command::SelectCell {
                                column: c as u32,
                                row: r as u32,
                            },
                        )
                        .await;
                        session.start_edit();
                        session.set_edit_draft(value);
                        if let Err(error) = session.commit_edit().await {
                            log::error!("csv cell commit failed: {error}");
                        }
                    }
                }
                session.table_id()
            },
            |this, cx, id| {
                this.pending_cell_sync = true;
                this.refresh_tree(cx);
                if let Some(id) = id {
                    this.open_tab(Pane::Sheet(id), cx);
                } else {
                    cx.notify();
                }
            },
        );
    }

    fn random_note(&mut self, cx: &mut Context<Self>) {
        let notes = self.workspace.notes().clone();
        let exclude_names = open_note_names(&self.tabs);
        self.run_on_worker(
            cx,
            async move {
                let exclude = notes.with_state(|state| {
                    exclude_names
                        .iter()
                        .filter_map(|name| {
                            state
                                .notes
                                .iter()
                                .find(|note| note.id.as_str() == name)
                                .map(|note| note.id.uid)
                        })
                        .collect::<Vec<_>>()
                });
                let _ = notes
                    .dispatch(sheetah_model::notes_command::NotesCommand::RandomNote { exclude })
                    .await;
            },
            |this, cx, ()| {
                this.editing_line = None;
                this.sync_note_tab_to_selection(cx);
                cx.notify();
            },
        );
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

    #[cfg(feature = "backend-sqlite")]
    fn persist_note_preferences(&self) {
        let Some(dir) = self.persistent_dir.clone() else {
            return;
        };
        let state = self.workspace.notes().note_user_state();
        std::thread::spawn(move || {
            let _ = sheetah_model::frontend::WorkspaceConfig::update_at(&dir, |settings| {
                let user = sheetah_model::frontend::NotesSettings::local_user_key();
                settings.notes.set_note_user_state(user, state);
            });
        });
    }

    #[cfg(not(feature = "backend-sqlite"))]
    fn persist_note_preferences(&self) {}

    /// Create a note and show it in the editor.
    fn new_note(&mut self, cx: &mut Context<Self>) {
        let name = self.workspace.notes().next_note_name();
        let notes = self.workspace.notes().clone();
        let work_name = name.clone();
        self.run_on_worker(
            cx,
            async move {
                if let Err(error) = notes.create_note(&work_name, "# New note\n\n").await {
                    log::error!("new note failed: {error}");
                }
            },
            move |this, cx, ()| {
                this.refresh_tree(cx);
                this.open_tab(Pane::Note(name), cx);
            },
        );
    }

    /// Command palette panel: query field plus the ranked entries. Tapping
    /// an entry selects and runs it; typing filters via the session.
    /// Render one step of a model multi-step command (`table.export`, ...):
    /// the prompt, any choices (tappable), and the shared palette field.
    fn render_command_step(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(step) = self.workspace.spreadsheet().state().command_step.clone() else {
            return div().into_any_element();
        };
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let mut rows: Vec<AnyElement> = Vec::new();
        if !step.free_text {
            let options = step.filtered_options();
            if options.is_empty() {
                rows.push(
                    div()
                        .text_sm()
                        .child("No matching choices")
                        .into_any_element(),
                );
            }
            for (ix, option) in options.iter().enumerate() {
                // Theme answers carry a live preview chip (Aa swatch in the
                // candidate's own colors + accent dot) in the normal
                // answer-selection rows, like the GPUI/TUI dropdowns.
                let preview = if step.flow_id == "appearance.theme" {
                    ThemePalette::embedded_for_name(&option.value)
                } else {
                    None
                };
                let mut row = div().text_sm().px_2().py_1().rounded_sm();
                row = match &preview {
                    Some(candidate) => row
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(28.))
                                        .h(px(18.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(Self::packed_color(candidate.border))
                                        .bg(Self::packed_color(candidate.background))
                                        .text_color(Self::packed_color(candidate.foreground))
                                        .text_sm()
                                        .child("Aa"),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(6.))
                                        .h(px(6.))
                                        .rounded_sm()
                                        .bg(Self::packed_color(candidate.accent)),
                                ),
                        )
                        .child(div().flex_1().text_sm().child(option.label.clone())),
                    None => row.child(option.label.clone()),
                };
                rows.push(
                    row.when(ix == step.selected, |row| {
                        row.bg(primary).text_color(primary_foreground)
                    })
                    .id(ElementId::named_usize("command-step-option", ix))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        this.dispatch_command(
                            Command::RunCommandStepOptionAt(ix),
                            cx,
                            |this, cx| {
                                this.pending_palette_clear = true;
                                this.finish_palette_run(cx);
                            },
                        );
                    }))
                    .into_any_element(),
                );
            }
        }
        // The workspace-directory step browses the real filesystem (the
        // folders this build can actually read/write) instead of relying on
        // a typed path, with read errors shown inline.
        let browser_rows = if (step.flow_id == "workspace.switch"
            || step.flow_id == "workspace.create")
            && step.free_text
        {
            self.fs_browser_rows(cx, FsBrowserAction::Workspace)
        } else {
            Vec::new()
        };
        // The theme dropdown lists every shipped palette, so its rows
        // scroll inside a capped height (the phone panel is only 320 tall);
        // other flows keep their plain stacked rows. Sized so title +
        // rows + field fit the 320 cap without flex compression.
        let rows_container = if step.flow_id == "appearance.theme" {
            div()
                .id("command-step-scroll")
                .h(px(224.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .children(rows)
        } else {
            div()
                .id("command-step-rows")
                .flex()
                .flex_col()
                .gap_1()
                .children(rows)
        };
        // The filesystem browser only belongs to the workspace-directory
        // steps; rendering its (empty) 150px scroll box for every other
        // flow ate panel height and compressed the rows above it.
        let browser_panel: AnyElement = if browser_rows.is_empty() {
            div().into_any_element()
        } else {
            div()
                .id("fs-browser-scroll")
                .h(px(150.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .children(browser_rows)
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .border_1()
            .rounded_md()
            .bg(cx.theme().colors.background)
            .border_color(cx.theme().colors.border)
            .text_sm()
            .max_h(px(320.))
            .child(
                div()
                    .text_sm()
                    .px_2()
                    .py_1()
                    .child(format!("{}: {}", step.title, step.prompt)),
            )
            .child(rows_container)
            .child(browser_panel)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(self.palette_field.clone())),
            )
            .into_any_element()
    }

    fn render_note_search_panel(
        &mut self,
        _query: String,
        results: Vec<sheetah_model::frontend::SearchHit>,
        selected: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let mut rows: Vec<AnyElement> = Vec::new();
        if results.is_empty() {
            rows.push(
                div()
                    .text_sm()
                    .child("No matching notes")
                    .into_any_element(),
            );
        }
        for (ix, hit) in results.iter().enumerate() {
            let title = hit.title.clone();
            let detail = hit.detail.clone();
            let id = hit.id.clone();
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .when(ix == selected, |row| {
                        row.bg(primary).text_color(primary_foreground)
                    })
                    .child(div().text_sm().child(title))
                    .when(!detail.is_empty(), |row| {
                        row.child(div().text_xs().child(detail))
                    })
                    .id(ElementId::named_usize("note-search-hit", ix))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        let notes = this.workspace.notes().clone();
                        let id = id.clone();
                        this.run_on_worker(
                            cx,
                            async move {
                                let _ = notes.select_note(id).await;
                            },
                            |this, cx, ()| {
                                this.workspace.notes().cancel_search();
                                this.sync_note_tab_to_selection(cx);
                                this.pending_palette_clear = true;
                                this.show_menu = false;
                                cx.notify();
                            },
                        );
                    }))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(cx.theme().colors.surface)
            .border_1()
            .border_color(cx.theme().colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_sm().child("Search notes"))
                    .child(
                        Button::new("note-search-close")
                            .size(ControlSize::Small)
                            .child("Close")
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.close_note_search(cx);
                            })),
                    ),
            )
            .child(div().flex_1().child(self.palette_field.clone()))
            .child(
                ScrollView::new("note-search-results")
                    .max_h(px(220.))
                    .child(div().flex().flex_col().gap_1().children(rows)),
            )
            .into_any_element()
    }

    fn palette_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self
            .workspace
            .spreadsheet()
            .with_state(|s| s.tag_filter_editing)
        {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .rounded_md()
                .bg(cx.theme().colors.surface)
                .border_1()
                .border_color(cx.theme().colors.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_sm().child("Filter tables by tag"))
                        .child(
                            Button::new("tag-filter-apply")
                                .size(ControlSize::Small)
                                .child("Apply")
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.dispatch_command(Command::Commit, cx, |this, cx| {
                                        this.pending_palette_clear = true;
                                        cx.notify();
                                    });
                                })),
                        )
                        .child(
                            Button::new("tag-filter-cancel")
                                .size(ControlSize::Small)
                                .child("Cancel")
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.dispatch_command(Command::Cancel, cx, |this, cx| {
                                        this.pending_palette_clear = true;
                                        cx.notify();
                                    });
                                })),
                        ),
                )
                .child(div().flex_1().child(self.palette_field.clone()))
                .into_any_element();
        }
        let (note_search_active, note_search_results, note_search_selected, note_search_query) =
            self.workspace.notes().with_state(|state| {
                (
                    state.search_mode.is_some(),
                    state.search_results.clone(),
                    state.search_selected,
                    state.search_query.clone(),
                )
            });
        if note_search_active {
            return self.render_note_search_panel(
                note_search_query,
                note_search_results,
                note_search_selected,
                cx,
            );
        }
        if self.file_picker_mode == FilePickerMode::InApp
            && let Some(kind) = self.workspace.spreadsheet().state().path_prompt
        {
            return self.fs_browser_panel(kind, cx);
        }
        if self.palette_flow.is_some() {
            return self.render_palette_flow(cx);
        }
        if self.workspace.spreadsheet().state().command_step.is_some() {
            return self.render_command_step(cx);
        }
        let Some(palette) = self.workspace.spreadsheet().state().command_palette else {
            return div().into_any_element();
        };
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let mut rows: Vec<AnyElement> = Vec::new();
        let title = match palette.view {
            sheetah_model::PaletteView::Commands => "Commands",
            sheetah_model::PaletteView::Shortcuts => "Keyboard shortcuts",
        };
        match palette.view {
            sheetah_model::PaletteView::Commands => {
                // With an empty query, pinned then recent commands lead the list;
                // a typed query uses the session's match ranking as-is.
                let ordered: Vec<usize> = if palette.query.is_empty() {
                    ordered_entry_indexes(
                        &palette.entries,
                        &self.pinned_commands,
                        &self.recent_commands,
                    )
                } else {
                    (0..palette.entries.len()).collect()
                };
                if palette.entries.is_empty() {
                    rows.push(
                        div()
                            .text_sm()
                            .child("No matching commands")
                            .into_any_element(),
                    );
                }
                for ix in ordered {
                    let entry = &palette.entries[ix];
                    let label = entry.label;
                    let id = entry.id;
                    let is_pinned = self.pinned_commands.iter().any(|p| p == id);
                    rows.push(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .when(ix == palette.selected, |row| {
                                row.bg(primary).text_color(primary_foreground)
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .child(label)
                                    .id(ElementId::named_usize("palette-entry", ix))
                                    .on_click(cx.listener(move |this, _, _window, cx| {
                                        this.run_palette_ix(ix, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .child(if is_pinned { "★" } else { "☆" })
                                    .id(ElementId::named_usize("palette-pin", ix))
                                    .on_click(cx.listener(move |this, _, _window, cx| {
                                        toggle_pin(&mut this.pinned_commands, id);
                                        this.persist_palette_history();
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    );
                }
            }
            sheetah_model::PaletteView::Shortcuts => {
                if palette.shortcuts.is_empty() {
                    rows.push(
                        div()
                            .text_sm()
                            .child("No matching shortcuts")
                            .into_any_element(),
                    );
                }
                for (ix, shortcut) in palette.shortcuts.iter().enumerate() {
                    rows.push(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .when(ix == palette.selected, |row| {
                                row.bg(primary).text_color(primary_foreground)
                            })
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(div().text_xs().child(format!("[{}]", shortcut.scope)))
                                    .child(div().text_sm().child(shortcut.action.clone())),
                            )
                            .child(div().text_sm().child(shortcut.chord.clone()))
                            .into_any_element(),
                    );
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .border_1()
            .rounded_md()
            .bg(cx.theme().colors.background)
            .border_color(cx.theme().colors.border)
            .text_sm()
            // Candidates (options) first, scrolling; the input field sits
            // below them and stays visible; then status bar + keyboard.
            .max_h(px(320.))
            .child(div().text_xs().px_2().child(title))
            .child(
                div()
                    .id("palette-scroll")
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
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(self.palette_field.clone())),
            )
            .into_any_element()
    }

    /// Document tab strip: one chip per open note/table/file plus Settings.
    /// The title half activates the tab; the ✕ close button shows on the
    /// current file only.
    fn tab_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let tables = self.workspace.spreadsheet().tables();
        let active = self.active_tab;
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let mut chips: Vec<AnyElement> = Vec::new();
        for (ix, pane) in self.tabs.iter().enumerate() {
            let title = div()
                .flex()
                .items_center()
                .gap_1()
                .child(match pane_icon(pane) {
                    "note" | "table" | "settings" => lucide_icon(
                        icon_source(pane_icon(pane)),
                        tab_icon_color_hex(cx, ix == active),
                        18.,
                    )
                    .into_any_element(),
                    file_glyph => glyph(file_glyph).into_any_element(),
                })
                .child(div().text_sm().child(pane_title(pane, &tables)))
                .id(ElementId::named_usize("tab", ix))
                .on_click(cx.listener(move |this, _, _window, cx| this.activate_tab(ix, cx)));
            let close = div()
                .text_sm()
                .child("✕")
                .id(ElementId::named_usize("tab-close", ix))
                .on_click(cx.listener(move |this, _, _window, cx| this.close_tab_at(ix, cx)));
            chips.push(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .when(ix == active, |chip| {
                        chip.bg(primary).text_color(primary_foreground)
                    })
                    .child(title)
                    // Close button only on the current file.
                    .when(ix == active, |chip| chip.child(close))
                    .into_any_element(),
            );
        }
        // Horizontally scrollable: swipe the strip sideways to reach tabs
        // that overflow the window width.
        div()
            .id("tab-strip")
            .overflow_x_scroll()
            .flex()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().colors.border)
            .children(chips)
            .into_any_element()
    }

    /// The autohide side menu: the file/table switcher. Picking a note or a
    /// table switches to it and closes the menu; the gear button opens the
    /// Settings page.
    fn side_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = Vec::new();
        flatten_tree(&self.tree, 0, &mut Vec::new(), &mut rows);
        let selected_path = self.selected.as_ref().map(|file| file.path.clone());
        let selected_entry_path = self.selected_entry.clone();
        let conversion_errors = self.conversion_errors();
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let (tag_filter_editing, _tag_filter_draft, tag_filter_active, tag_results) =
            self.workspace.spreadsheet().with_state(|state| {
                (
                    state.tag_filter_editing,
                    state.tag_filter_draft.clone(),
                    state.tag_filter.clone(),
                    state.tag_results.clone(),
                )
            });

        let note_search_active = self
            .workspace
            .notes()
            .with_state(|state| state.search_mode.is_some());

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
                let is_entry_selected = selected_entry_path.as_deref() == Some(&row.path[..]);
                let path = row.path;
                let rename_path = path.clone();
                let delete_path = path.clone();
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
                    .child(div().flex_1().text_sm().child(row.name.clone()))
                    // Rename + delete only on the last-tapped (focused) entry.
                    .when(is_entry_selected, |line| {
                        line.child(
                            div()
                                .text_sm()
                                .px_2()
                                .py_1()
                                .child("✎")
                                .id(ElementId::named_usize("tree-rename", ix))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_rename_palette(rename_path.clone(), window, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_sm()
                                .px_2()
                                .py_1()
                                .child(glyph("✕"))
                                .id(ElementId::named_usize("tree-delete", ix))
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    cx.stop_propagation();
                                    let label = path_label(&this.tree, &delete_path);
                                    let target = rename_target_for_label(&label);
                                    this.delete_target(target, cx);
                                })),
                        )
                    })
                    .id(ElementId::named_usize("tree", ix))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        this.selected_entry = Some(path.clone());
                        let was_dir = node_mut(&mut this.tree, &path).content.is_none();
                        if was_dir && this.move_from.is_some() {
                            let label = path_label(&this.tree, &path).replace(" / ", "/");
                            let dest_dir = std::path::PathBuf::from(label);
                            this.move_entry_under(dest_dir, cx);
                            return;
                        }
                        if let Some((_, content)) = activate_node(node_mut(&mut this.tree, &path)) {
                            let label = path_label(&this.tree, &path);
                            this.selected = Some(SelectedFile {
                                path: path.clone(),
                                content,
                            });
                            match activation_for_label(&label) {
                                TreeActivation::Note(name) => this.select_and_open_note(name, cx),
                                TreeActivation::Sheet(name) => {
                                    let id = this
                                        .workspace
                                        .spreadsheet()
                                        .state()
                                        .tables
                                        .iter()
                                        .find(|table| table.name == name)
                                        .map(|table| table.id);
                                    if let Some(id) = id {
                                        this.open_tab(Pane::Sheet(id), cx);
                                    }
                                }
                                TreeActivation::File => this.open_tab(Pane::File(path.clone()), cx),
                                TreeActivation::Folder => {}
                            }
                            // Keep the file manager open for managing files.
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        let move_picker: Vec<AnyElement> = if self.move_from.is_some() {
            let mut rendered_rows = Vec::new();
            flatten_tree(&self.tree, 0, &mut Vec::new(), &mut rendered_rows);
            let mut targets: Vec<(String, std::path::PathBuf)> = Vec::new();
            // Root of the vault, then every directory (sorted as rendered).
            targets.push(("(root)".to_string(), std::path::PathBuf::new()));
            for row in rendered_rows.iter().filter(|row| row.is_dir) {
                let label = path_label(&self.tree, &row.path);
                let dest = std::path::PathBuf::from(label.replace(" / ", "/"));
                targets.push((label, dest));
            }
            targets
                .into_iter()
                .enumerate()
                .map(|(pick_ix, (label, dest))| {
                    div()
                        .text_sm()
                        .px_1()
                        .py_1()
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(icon("folder-arrow", cx))
                        .child(label.clone())
                        .id(ElementId::named_usize("move-pick", pick_ix))
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            cx.stop_propagation();
                            let dest = dest.clone();
                            this.move_entry_under(dest, cx);
                        }))
                        .into_any_element()
                })
                .collect()
        } else {
            Vec::new()
        };

        let workspace_label = self.workspace.spreadsheet().workspace_dir().map_or_else(
            || "No workspace".to_string(),
            |dir| {
                dir.file_name()
                    .and_then(|name| name.to_str())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| dir.display().to_string())
            },
        );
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
                    .child(rising_bars(28.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().child(workspace_label))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().colors.muted_foreground)
                                    .child("Workspace"),
                            ),
                    )
                    .child(
                        Button::new("workspace-switch")
                            .size(ControlSize::Small)
                            .child("Switch")
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.dispatch_command(
                                    Command::BeginMultiStep("workspace.switch"),
                                    cx,
                                    |this, cx| {
                                        this.show_menu = false;
                                        cx.notify();
                                    },
                                );
                            })),
                    )
                    .child(
                        Button::new("choose-notes-vault")
                            .size(ControlSize::Small)
                            .child("New")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choose_notes_vault(window, cx);
                            })),
                    ),
            )
            .when(
                matches!(self.tabs.get(self.active_tab), Some(Pane::Note(_))),
                |panel| {
                    let (bookmarked, pinned) = self.workspace.notes().with_state(|state| {
                        state
                            .selected
                            .as_ref()
                            .map(|id| (state.is_bookmarked(&id.uid), state.is_pinned(&id.uid)))
                            .unwrap_or((false, false))
                    });
                    panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("random-note")
                                    .size(ControlSize::Small)
                                    .variant(ButtonVariant::Ghost)
                                    .child(icon("dice", cx))
                                    .on_click(
                                        cx.listener(|this, _, _window, cx| this.random_note(cx)),
                                    ),
                            )
                            .child(
                                Button::new("toggle-bookmark")
                                    .size(ControlSize::Small)
                                    .variant(if bookmarked {
                                        ButtonVariant::Primary
                                    } else {
                                        ButtonVariant::Ghost
                                    })
                                    .child(icon("bookmark", cx))
                                    .on_click(
                                        cx.listener(|this, _, _window, cx| {
                                            this.toggle_bookmark(cx)
                                        }),
                                    ),
                            )
                            .child(
                                Button::new("toggle-pin")
                                    .size(ControlSize::Small)
                                    .variant(if pinned {
                                        ButtonVariant::Primary
                                    } else {
                                        ButtonVariant::Ghost
                                    })
                                    .child(icon("pin", cx))
                                    .on_click(
                                        cx.listener(|this, _, _window, cx| this.toggle_pin(cx)),
                                    ),
                            ),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().text_sm().child("Table tags"))
                            .child(
                                Button::new("tag-filter-open")
                                    .size(ControlSize::Small)
                                    .child("Filter")
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.dispatch_command(
                                            Command::BeginTagFilter,
                                            cx,
                                            |this, cx| {
                                                this.show_menu = true;
                                                cx.notify();
                                            },
                                        );
                                    })),
                            )
                            .when(tag_filter_active.is_some(), |row| {
                                row.child(
                                    Button::new("tag-filter-clear")
                                        .size(ControlSize::Small)
                                        .child("Clear")
                                        .on_click(cx.listener(|this, _, _window, cx| {
                                            this.dispatch_command(
                                                Command::ClearTagFilter,
                                                cx,
                                                |_, cx| {
                                                    cx.notify();
                                                },
                                            );
                                        })),
                                )
                            }),
                    )
                    .when(tag_filter_editing, |block| {
                        block.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().flex_1().child(self.tag_filter_field.clone()))
                                .child(
                                    Button::new("tag-filter-apply")
                                        .variant(ButtonVariant::Primary)
                                        .size(ControlSize::Small)
                                        .child("Apply")
                                        .on_click(cx.listener(|this, _, _window, cx| {
                                            this.dispatch_command(
                                                Command::Commit,
                                                cx,
                                                |this, cx| {
                                                    this.pending_tag_filter_clear = true;
                                                    this.seed_tag_filter_field = false;
                                                    cx.notify();
                                                },
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("tag-filter-cancel")
                                        .size(ControlSize::Small)
                                        .child(glyph("✕"))
                                        .on_click(cx.listener(|this, _, _window, cx| {
                                            this.dispatch_command(
                                                Command::Cancel,
                                                cx,
                                                |this, cx| {
                                                    this.pending_tag_filter_clear = true;
                                                    this.seed_tag_filter_field = false;
                                                    cx.notify();
                                                },
                                            );
                                        })),
                                ),
                        )
                    })
                    .when(tag_filter_active.is_some(), |block| {
                        let label = tag_filter_active
                            .as_ref()
                            .map(|tag| format!("Active: #{tag}"))
                            .unwrap_or_default();
                        block.child(div().text_sm().child(label))
                    })
                    .children(tag_results.iter().enumerate().map(|(ix, table)| {
                        let id = table.id;
                        let name = table.name.clone();
                        div()
                            .text_sm()
                            .px_1()
                            .py_1()
                            .rounded_sm()
                            .child(format!("# {name}"))
                            .id(ElementId::named_usize("tag-result", ix))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                cx.stop_propagation();
                                this.open_tab(Pane::Sheet(id), cx);
                                this.show_menu = false;
                                cx.notify();
                            }))
                            .into_any_element()
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_sm().child("Search"))
                    .child(
                        Button::new("note-search-open")
                            .size(ControlSize::Small)
                            .child(if note_search_active { "Close" } else { "Open" })
                            .on_click(cx.listener(|this, _, _window, cx| {
                                if this
                                    .workspace
                                    .notes()
                                    .with_state(|state| state.search_mode.is_some())
                                {
                                    this.close_note_search(cx);
                                } else {
                                    this.open_note_search(cx);
                                }
                            })),
                    ),
            )
            .child(
                ScrollView::new("sidebar-tree").flex_1().min_h_0().child(
                    div()
                        .flex()
                        .flex_col()
                        .child(self.render_workspace_tree(cx))
                        .children(tree)
                        .when(
                            matches!(self.tabs.get(self.active_tab), Some(Pane::Note(_))),
                            |panel| {
                                let state = self.workspace.notes().state();
                                panel.child(self.notes_trash_section(&state, cx))
                            },
                        ),
                ),
            )
            .child(div().h(px(1.)).bg(cx.theme().colors.border))
            .when(!conversion_errors.is_empty(), |menu| {
                let count = conversion_errors.len();
                let mut block = menu.child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child(format!("Conversion errors ({count})")),
                );
                let mut conversion_ids: Vec<(usize, String)> = Vec::new();
                for error in conversion_errors.iter() {
                    if !conversion_ids
                        .iter()
                        .any(|(id, _)| *id == error.conversion_id)
                    {
                        conversion_ids.push((error.conversion_id, error.conversion_title.clone()));
                    }
                }
                for (error_ix, error) in conversion_errors.iter().enumerate() {
                    let conversion_id = error.conversion_id;
                    let error_index = error.error_index;
                    let row = error.row + 1;
                    let column = error.column + 1;
                    let value = error.value.clone();
                    let title = error.conversion_title.clone();
                    block = block.child(
                        div()
                            .text_sm()
                            .px_1()
                            .py_1()
                            .rounded_sm()
                            .child(format!("{title} r{row}c{column} {value:?}"))
                            .id(ElementId::named_usize("conversion-error", error_ix))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.conversion_go_to(conversion_id, error_index, window, cx);
                            })),
                    );
                }
                for (cancel_ix, (conversion_id, title)) in conversion_ids.into_iter().enumerate() {
                    block = block.child(
                        Button::new(ElementId::named_usize("conversion-cancel", cancel_ix))
                            .size(ControlSize::Small)
                            .child(format!("ConversionCancel: {title}"))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.conversion_cancel(conversion_id, cx);
                            })),
                    );
                }
                block
                    .child(
                        Button::new("conversion-retry")
                            .size(ControlSize::Small)
                            .child("ConversionRetry")
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.conversion_retry(cx);
                            })),
                    )
                    .child(
                        Button::new("conversion-next")
                            .size(ControlSize::Small)
                            .child("ConversionNext")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.conversion_step(1, window, cx);
                            })),
                    )
                    .child(
                        Button::new("conversion-prev")
                            .size(ControlSize::Small)
                            .child("ConversionPrev")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.conversion_step(-1, window, cx);
                            })),
                    )
                    .child(
                        Button::new("conversion-clear")
                            .size(ControlSize::Small)
                            .child("ConversionClear")
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.conversion_clear(cx);
                            })),
                    )
            })
            .when(self.move_from.is_some(), |menu| {
                let source_name = self
                    .move_from
                    .as_ref()
                    .and_then(|from| from.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "(root)".to_string());
                menu.child(
                    div()
                        .text_sm()
                        .child(format!("Moving {source_name} - pick a destination:")),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .max_h(px(200.))
                        .id("move-picker")
                        .overflow_y_scroll()
                        .children(move_picker),
                )
                .child(
                    Button::new("move-cancel-pick")
                        .size(ControlSize::Small)
                        .child("Cancel move")
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.move_from = None;
                            cx.notify();
                        })),
                )
            })
            .when(self.show_rename_form, |menu| {
                let heading = match &self.rename_target {
                    Some(RenameTarget::Note(_)) => "Rename note",
                    Some(RenameTarget::Sheet(_)) => "Rename sheet",
                    Some(RenameTarget::Directory(_)) => "Rename folder",
                    Some(RenameTarget::File(_)) => "Rename file",
                    None => "Rename",
                };
                menu.child(div().text_sm().child(heading)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(self.tree_rename_field.clone()))
                        .child(
                            Button::new("tree-rename-save")
                                .variant(ButtonVariant::Primary)
                                .child("Save")
                                .on_click(
                                    cx.listener(|this, _, _window, cx| this.apply_tree_rename(cx)),
                                ),
                        )
                        .child(
                            Button::new("tree-rename-cancel")
                                .child(glyph("✕"))
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.show_rename_form = false;
                                    this.rename_target = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("new-folder")
                            .size(ControlSize::Small)
                            .child(icon("folder-plus", cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_create_folder_palette(window, cx);
                            })),
                    )
                    .child(
                        Button::new("move-file")
                            .size(ControlSize::Small)
                            .child(if self.move_from.is_some() {
                                glyph("✕").into_any_element()
                            } else {
                                icon("folder-arrow", cx).into_any_element()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_folder_move_palette(window, cx);
                            })),
                    )
                    .child(
                        Button::new("menu-settings")
                            .size(ControlSize::Small)
                            .child(icon("settings", cx))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.open_tab(Pane::Settings, cx);
                                this.show_menu = false;
                                cx.notify();
                            })),
                    ),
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
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .py_8()
                .child(rising_bars(72.))
                .child(div().text_xl().child("Sheetah"))
                .child(
                    div()
                        .text_sm()
                        .child("A fast, local-first sheet for notes and data."),
                )
                .child(
                    div()
                        .text_sm()
                        .child("Select a file from the side menu (top left)."),
                )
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
        // Theme picker rows: every shipped palette, active one checked.
        // The list scrolls inside a capped height so the File picker and
        // Storage sections stay reachable on short screens.
        let mut theme_rows: Vec<AnyElement> = Vec::new();
        for (ix, (stem, palette)) in ThemePalette::embedded_themes().into_iter().enumerate() {
            let active = self.theme_stem.as_deref() == Some(stem.as_str());
            let row_stem = stem.clone();
            let mut row =
                div()
                    .id(ElementId::named_usize("theme-option", ix))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_theme(row_stem.clone(), cx);
                    }))
                    .child(div().flex_1().text_sm().child(palette.name.clone()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().colors.muted_foreground)
                            .child(palette.mode.label()),
                    )
                    .child(div().text_sm().w_full().min_w_0().child(if active {
                        "✓"
                    } else {
                        ""
                    }));
            if active {
                row = row
                    .bg(cx.theme().colors.primary)
                    .text_color(cx.theme().colors.primary_foreground);
            }
            theme_rows.push(row.into_any_element());
        }
        let theme_picker = ScrollView::new("theme-picker")
            .max_h(px(220.))
            .child(div().flex().flex_col().gap_1().children(theme_rows));

        let column = div()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(rising_bars(44.))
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
            .child(div().text_sm().w_full().min_w_0().child("Appearance"))
            .child(
                SegmentedControl::new("appearance-mode").w_full().min_w_0()
                    .segments(ColorMode::ALL.map(|mode| SegmentItem::new(mode.label())))
                    .selected(
                        ColorMode::ALL
                            .iter()
                            .position(|mode| *mode == self.appearance_mode)
                            .unwrap_or(0),
                    )
                    .on_change({
                        let demo = cx.entity().downgrade();
                        move |ix, window, cx| {
                            demo.update(cx, |this, cx| {
                                this.set_appearance_mode(ColorMode::ALL[ix], window, cx)
                            })
                            .ok();
                        }
                    }),
            )
            .child(
                div()
                    .text_sm().w_full().min_w_0()
                    .child("Auto follows the OS light/dark setting."),
            )
            .child(div().text_sm().w_full().min_w_0().child("Theme"))
            .child(div().w_full().min_w_0().child(theme_picker))
            .child(
                div()
                    .text_sm().w_full().min_w_0()
                    .text_color(cx.theme().colors.muted_foreground)
                    .child(
                        "A named theme wins over Auto/Light/Dark; picking a mode above clears it.",
                    ),
            )
            .child(div().text_sm().w_full().min_w_0().child("File picker"))
            .child(
                SegmentedControl::new("file-picker-mode").w_full().min_w_0()
                    .segments(FilePickerMode::ALL.map(|mode| SegmentItem::new(mode.label())))
                    .selected(match self.file_picker_mode {
                        FilePickerMode::System => 0,
                        FilePickerMode::InApp => 1,
                    })
                    .on_change({
                        let demo = cx.entity().downgrade();
                        move |ix, _window, cx| {
                            demo.update(cx, |this, cx| {
                                this.set_file_picker_mode(FilePickerMode::ALL[ix], cx)
                            })
                            .ok();
                        }
                    }),
            )
            .child(
                div().text_sm().w_full().min_w_0().child(
                    "System uses the OS document picker; In-app browses folders in Sheetah.",
                ),
            )
            .child(div().h(px(1.)).bg(cx.theme().colors.border))
            .child(div().text_sm().w_full().min_w_0().child("Keybindings"))
            .child(
                div().text_sm().w_full().min_w_0().text_color(cx.theme().colors.muted_foreground).child(
                    "Look up or change hotkeys. Changes can be saved to device (global) or workspace settings.",
                ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(Button::new("kb-lookup").size(ControlSize::Small).child("Look up…").on_click(cx.listener(|this, _, _window, cx| {
                        this.run_command(Command::BeginMultiStep("keybindings.lookup"), cx);
                    })))
                    .child(Button::new("kb-set").size(ControlSize::Small).child("Set…").on_click(cx.listener(|this, _, _window, cx| {
                        this.run_command(Command::BeginMultiStep("keybindings.set"), cx);
                    })))
                    .child(Button::new("kb-conflicts").size(ControlSize::Small).child("Conflicts").on_click(cx.listener(|this, _, _window, cx| {
                        this.run_command(Command::ShowKeybindingConflicts, cx);
                    }))),
            )
            .child({
                let settings = sheetah_model::frontend::Settings::load().unwrap_or_default();
                let conflicts = settings.keybindings.conflicts();
                let conflict_text = if conflicts.is_empty() {
                    "No keybinding conflicts.".to_string()
                } else {
                    conflicts.iter().map(|c| format!("{}:{} -> {}", c.scope, c.chord, c.actions.join(", "))).collect::<Vec<_>>().join("; ")
                };
                let mut rows: Vec<AnyElement> = Vec::new();
                rows.push(div().text_sm().text_color(cx.theme().colors.muted_foreground).child(conflict_text).into_any_element());
                for entry in settings.keybindings.entries() {
                    rows.push(div().text_sm().child(format!("{}.{} = {}", entry.scope, entry.action, entry.chord)).into_any_element());
                }
                ScrollView::new("keybindings-list").max_h(px(180.)).child(div().flex().flex_col().gap_1().children(rows))
            })
            .child(div().h(px(1.)).bg(cx.theme().colors.border))
            .child(div().text_sm().w_full().min_w_0().child("Storage"))
            .child(
                div().text_sm().w_full().min_w_0().child(
                    "Persistent builds store the workspace on disk; others keep it in memory.",
                ),
            )
            .child(div().text_sm().w_full().min_w_0().child("Notes storage"))
            .child(
                SegmentedControl::new("note-store-kind")
                    .w_full()
                    .min_w_0()
                    .segments(
                        [
                            frontend::NoteStoreKind::File,
                            frontend::NoteStoreKind::Backend,
                        ]
                        .map(|kind| SegmentItem::new(kind.label())),
                    )
                    .selected(match self.note_store_kind {
                        frontend::NoteStoreKind::File => 0,
                        frontend::NoteStoreKind::Backend => 1,
                    })
                    .on_change({
                        let demo = cx.entity().downgrade();
                        move |ix, _window, cx| {
                            let kind = [
                                frontend::NoteStoreKind::File,
                                frontend::NoteStoreKind::Backend,
                            ][ix];
                            demo.update(cx, |this, cx| this.set_note_store_kind(kind, cx))
                                .ok();
                        }
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .w_full()
                    .min_w_0()
                    .text_color(cx.theme().colors.muted_foreground)
                    .child(
                        "File vault keeps notes as Markdown files; Database stores notes in the workspace backend (cross-surface).",
                    ),
            )
            ;
        // The whole page scrolls: with the theme picker at its capped
        // height, the lower sections (Notes storage, Storage) can fall
        // below the fold on shorter screens.
        ScrollView::new("settings-scroll")
            .size_full()
            .child(column)
            .into_any_element()
    }

    fn sheet_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.workspace.spreadsheet().state();
        let selected_col = state.selected_column();
        let border = cx.theme().colors.border;
        let danger = cx.theme().colors.danger;
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let muted = cx.theme().colors.muted;
        let muted_foreground = cx.theme().colors.muted_foreground;
        let columns = state.column_names.len();
        let conversion_invalid = self.conversion_invalid_cells();

        // Named views: a horizontally scrollable chip strip above the grid.
        // Tapping a chip switches to that view; the active chip also carries
        // rename (✎) and delete (✕) affordances, and `+ View` creates the
        // next `ViewN`.
        let mut view_chips: Vec<AnyElement> = state
            .views
            .iter()
            .enumerate()
            .map(|(ix, view)| {
                let view_id = view.id;
                let active = view.id == state.active_view;
                let mut chip = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .when(active, |chip| {
                        chip.bg(primary).text_color(primary_foreground)
                    })
                    .child(
                        div()
                            .text_sm()
                            .child(view.name.clone())
                            .id(ElementId::named_usize("view", ix))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.select_view(view_id, cx)
                            })),
                    );
                if active {
                    chip = chip
                        .child(
                            div()
                                .text_sm()
                                .px_1()
                                .child(glyph("✎"))
                                .id(ElementId::named_usize("view-rename", ix))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.begin_view_rename(window, cx)
                                })),
                        )
                        .child(
                            div()
                                .text_sm()
                                .px_1()
                                .child(glyph("✕"))
                                .id(ElementId::named_usize("view-delete", ix))
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    cx.stop_propagation();
                                    this.delete_view(view_id, cx)
                                })),
                        );
                }
                chip.into_any_element()
            })
            .collect();
        view_chips.push(
            Button::new("view-new")
                .child("+ View")
                .on_click(cx.listener(|this, _, _window, cx| this.create_view(cx)))
                .into_any_element(),
        );
        let views_row = div()
            .id("views-strip")
            .w_full()
            .overflow_x_scroll()
            .flex()
            .gap_1()
            .children(view_chips);

        let filter_row = state.filter_draft.as_ref().map(|draft| {
            let heading = state.column_heading(draft.column);
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().text_sm().child(format!("Filter {heading}:")))
                .child(div().flex_1().child(self.filter_field.clone()))
                .child(
                    Button::new("filter-apply")
                        .child("Apply")
                        .on_click(cx.listener(|this, _, _window, cx| this.commit_filter(cx))),
                )
                .child(
                    Button::new("filter-cancel")
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, _window, cx| this.cancel_filter(cx))),
                )
        });

        let editor_column = state.column_editor.as_ref().map(|editor| editor.column);
        let all_widths: Vec<u16> = state
            .desired_column_widths()
            .into_iter()
            .map(|w| w as u16)
            .collect();
        let (start_col, end_col) = {
            let selected = selected_col as usize;
            let total = all_widths.len();
            if total == 0 {
                (0, 0)
            } else {
                let selected = selected.min(total - 1);
                let mut start = selected;
                let mut used = all_widths[selected];
                let available: u16 = 140;
                while start > 0 {
                    let next = all_widths[start - 1];
                    if used.saturating_add(next) > available {
                        break;
                    }
                    start -= 1;
                    used = used.saturating_add(next);
                }
                let mut end = selected + 1;
                while end < total {
                    let next = all_widths[end];
                    if used.saturating_add(next) > available {
                        break;
                    }
                    end += 1;
                    used = used.saturating_add(next);
                }
                (start, end)
            }
        };
        let total_rows = state.row_order.len();
        let selected_row = state.selected_row() as usize;
        let row_window: usize = 200;
        let row_start = selected_row
            .saturating_sub(row_window / 2)
            .min(total_rows.saturating_sub(row_window));
        let row_end = (row_start + row_window).min(total_rows);
        let header = div()
            .flex()
            .child(div().w_8())
            .children((start_col..end_col).map(|c| {
                div()
                    .flex_1()
                    .text_center()
                    .text_sm()
                    .when(c as u32 == selected_col, |cell| cell.bg(muted))
                    .when(editor_column == Some(c as u32), |cell| {
                        cell.bg(primary).text_color(primary_foreground)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(state.column_heading(c as u32))
                    // Sort/filter/edit chrome shows on the selected column; the
                    // header itself stays tappable for every column.
                    .when(c as u32 == selected_col, |cell| {
                        cell.child(
                            div()
                                .text_sm()
                                .px_1()
                                .py_1()
                                .child(glyph("⇅"))
                                .id(ElementId::named_usize("column-sort", c))
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    cx.stop_propagation();
                                    this.cycle_sort_at(c as u32, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_sm()
                                .px_1()
                                .py_1()
                                .child(glyph("⚲"))
                                .id(ElementId::named_usize("column-filter", c))
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    cx.stop_propagation();
                                    this.begin_filter_at(c as u32, cx);
                                })),
                        )
                        .child(
                            div()
                                .text_sm()
                                .px_1()
                                .py_1()
                                .child(glyph("✎"))
                                .id(ElementId::named_usize("column-edit", c))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.begin_column_editor(c as u32, window, cx);
                                })),
                        )
                    })
                    .id(ElementId::named_usize("column", c))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_column_editor(c as u32, window, cx)
                    }))
            }));

        let editor_row = state.column_editor.clone().map(|editor| {
            let heading = column_editor_heading(&state, &editor);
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

        let rows: Vec<AnyElement> = (row_start..row_end)
            .map(|r| {
                div()
                    .flex()
                    .child(
                        div()
                            .w_8()
                            .text_sm()
                            .text_color(muted_foreground)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(r as u32 == state.selected_row(), |gutter| {
                                gutter.text_color(primary)
                            })
                            .child(format!("{}", r + 1)),
                    )
                    .children((start_col..end_col).map(|c| {
                        let text = state.displayed_cell(c as u32, r as u32).to_owned();
                        let mut cell = div()
                            .flex_1()
                            .h_10()
                            .px_2()
                            .border_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .when(state.is_selected(c as u32, r as u32), |cell| {
                                cell.bg(primary).text_color(primary_foreground)
                            })
                            .when(conversion_invalid.contains(&(r, c)), |cell| {
                                cell.border_color(danger)
                            })
                            .child(text);
                        // Align by column kind, as on GPUI: numbers/dates right,
                        // booleans centred, everything else left. Flex justification
                        // (not text alignment) moves the cell's text item.
                        cell = match state.column_schema(c as u32).map(|schema| schema.kind) {
                            Some(
                                sheetah_model::frontend::ColumnKind::Number(_)
                                | sheetah_model::frontend::ColumnKind::Date,
                            ) => cell.justify_end(),
                            Some(sheetah_model::frontend::ColumnKind::Bool) => {
                                cell.justify_center()
                            }
                            _ => cell.justify_start(),
                        };
                        cell.id(ElementId::named_usize("cell", r * columns + c))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.dispatch_command(
                                    Command::SelectCell {
                                        column: c as u32,
                                        row: r as u32,
                                    },
                                    cx,
                                    |this, cx| {
                                        this.pending_cell_sync = true;
                                        cx.notify();
                                    },
                                );
                            }))
                    }))
                    .into_any_element()
            })
            .collect();

        let nav_row = {
            let nav = |label: &'static str, id: &'static str, dx: i32, dy: i32| {
                Button::new(id)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.move_selection(dx, dy, cx);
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

        let address = selected_cell_address(&state);
        let status = match &self.dialog_notice {
            Some(notice) => format!("{} — {notice}", state.status),
            None => state.status.clone(),
        };
        let renaming = state.renaming;
        // Rename + delete live in the shared drawer; render the rename
        // form here only when session rename mode is open (e.g. palette).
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
        } else {
            div()
        };

        let view_rename_row = if state.renaming_view {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(self.rename_field.clone()))
                .child(
                    Button::new("view-rename-save")
                        .variant(ButtonVariant::Primary)
                        .child("Save")
                        .on_click(cx.listener(|this, _, _window, cx| this.commit_view_rename(cx))),
                )
                .child(
                    Button::new("view-rename-cancel")
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, _window, cx| this.cancel_view_rename(cx))),
                )
        } else {
            div()
        };

        // Reachability: the grid fills the screen; every control sits in a
        // bottom stack (rename/delete form, structure commands, selection
        // pad, cell field, status) so thumbs never travel to the top.
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(views_row)
            .children(filter_row)
            .child(header)
            .children(editor_row)
            .child(
                // Wide sheets scroll horizontally; the scroll view keeps
                // vertical scrolling; inner width grows with column count.
                div()
                    .id("grid-x-scroll")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_x_scroll()
                    .child(
                        ScrollView::new("grid-scroll")
                            .flex_1()
                            .min_h_0()
                            .w(px((columns as f32) * 96.))
                            .child(div().w(px((columns as f32) * 96.)).children(rows)),
                    ),
            )
            // Table identity and its actions.
            .child(rename_row)
            .child(view_rename_row)
            // Table structure commands, dispatched through the session.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("add-row")
                            .child("+ Row")
                            .on_click(cx.listener(|this, _, _window, cx| this.add_row(cx))),
                    )
                    .child(
                        Button::new("insert-row")
                            .child("Ins Row")
                            .on_click(cx.listener(|this, _, _window, cx| this.insert_row_at(cx))),
                    )
                    .child(
                        Button::new("delete-row")
                            .child("Del Row")
                            .on_click(cx.listener(|this, _, _window, cx| this.delete_row(cx))),
                    )
                    .child(
                        Button::new("add-column")
                            .child("+ Column")
                            .on_click(cx.listener(|this, _, _window, cx| this.add_column(cx))),
                    )
                    .child(
                        Button::new("insert-column").child("Ins Col").on_click(
                            cx.listener(|this, _, _window, cx| this.insert_column_at(cx)),
                        ),
                    )
                    .child(
                        Button::new("delete-column")
                            .child("Del Col")
                            .on_click(cx.listener(|this, _, _window, cx| this.delete_column(cx))),
                    )
                    .child(
                        Button::new("move-column-left")
                            .child("◀ Col")
                            .on_click(cx.listener(|this, _, _window, cx| this.move_column(-1, cx))),
                    )
                    .child(
                        Button::new("move-column-right")
                            .child("Col ▶")
                            .on_click(cx.listener(|this, _, _window, cx| this.move_column(1, cx))),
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
            // Editing the selected cell (autosaves on change; no Save button).
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(self.cell_field.clone())),
            )
            .child(div().text_sm().text_color(muted_foreground).child(status))
            .into_any_element()
    }
}

impl Demo {
    fn run_command(&mut self, command: Command, cx: &mut Context<Self>) {
        let session = self.workspace.spreadsheet().clone();
        self.run_on_worker(
            cx,
            async move {
                let _ = session.dispatch(command).await;
            },
            |this, cx, ()| {
                this.pending_cell_sync = true;
                cx.notify();
            },
        );
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let key_char = event.keystroke.key_char.as_deref();
        let modifiers = event.keystroke.modifiers;
        let ctrl = modifiers.control || modifiers.platform;
        let blocked = modifiers.alt || modifiers.function;
        if blocked {
            return;
        }
        match key.to_ascii_lowercase().as_str() {
            "browserback" | "mouseback" | "back" => {
                if self.navigate_back(cx) {
                    cx.stop_propagation();
                    return;
                }
            }
            "browserforward" | "mouseforward" | "forward" => {
                if self.navigate_forward(cx) {
                    cx.stop_propagation();
                    return;
                }
            }
            _ => {}
        }
        let palette_open = self
            .workspace
            .spreadsheet()
            .state()
            .command_palette
            .is_some()
            || self.workspace.spreadsheet().state().command_step.is_some()
            || self.palette_flow.is_some()
            || self
                .workspace
                .notes()
                .with_state(|s| s.search_mode.is_some())
            || self
                .workspace
                .spreadsheet()
                .with_state(|s| s.tag_filter_editing);
        let grid_editing = self.workspace.spreadsheet().state().input_mode()
            != sheetah_model::frontend::InputMode::Grid;
        let note_active = matches!(self.tabs.get(self.active_tab), Some(Pane::Note(_)));
        let sheet_active = matches!(self.tabs.get(self.active_tab), Some(Pane::Sheet(_)));

        // Ctrl/cmd shortcuts (keyboard support for Parallax).
        if ctrl {
            if note_active {
                let notes_state = self.workspace.notes().state();
                let settings = sheetah_model::frontend::Settings::load().unwrap_or_default();
                let action = sheetah_model::notes_command::notes_key_action(
                    &notes_state,
                    false,
                    true,
                    modifiers.shift,
                    &key.to_ascii_lowercase(),
                    key_char,
                    &settings.keybindings,
                );
                match action {
                    sheetah_model::notes_command::NotesKeyAction::Command(command) => {
                        use sheetah_model::notes_command::NotesCommand as MC;
                        match command {
                            MC::BeginFullTextSearch => {
                                self.open_note_search(cx);
                                return;
                            }
                            MC::Save | MC::CommitEdit => {
                                let notes = self.workspace.notes().clone();
                                self.run_on_worker(
                                    cx,
                                    async move {
                                        let _ = notes.dispatch(MC::CommitEdit).await;
                                    },
                                    |_, cx, ()| cx.notify(),
                                );
                                return;
                            }
                            MC::Undo => {
                                let notes = self.workspace.notes().clone();
                                self.run_on_worker(
                                    cx,
                                    async move {
                                        let _ = notes.dispatch(MC::Undo).await;
                                    },
                                    |_, cx, ()| cx.notify(),
                                );
                                return;
                            }
                            MC::Redo => {
                                let notes = self.workspace.notes().clone();
                                self.run_on_worker(
                                    cx,
                                    async move {
                                        let _ = notes.dispatch(MC::Redo).await;
                                    },
                                    |_, cx, ()| cx.notify(),
                                );
                                return;
                            }
                            // Other model-resolved note commands: fall through so
                            // spreadsheet/global handling is unchanged for now.
                            _ => {}
                        }
                    }
                    sheetah_model::notes_command::NotesKeyAction::Ignore
                    | sheetah_model::notes_command::NotesKeyAction::Notify
                    | sheetah_model::notes_command::NotesKeyAction::Paste => {}
                }
            }
            if sheet_active || palette_open {
                let Some(k) = translate_ctrl_key(key, key_char) else {
                    return;
                };
                let mods = sheetah_model::frontend::KeyModifiers {
                    ctrl: true,
                    ..Default::default()
                };
                let state = self.workspace.spreadsheet().state();
                let settings = sheetah_model::frontend::Settings::load().unwrap_or_default();
                if let Some(cmd) = settings.keybindings.command_for(&state, &k, mods) {
                    self.run_command(cmd, cx);
                    return;
                }
            }
            return;
        }

        // Non-ctrl keys: palette navigation, or grid command-mode keys.
        if palette_open {
            match key.to_ascii_lowercase().as_str() {
                "escape" => {
                    self.run_command(Command::Cancel, cx);
                }
                "enter" => {
                    self.run_command(Command::Commit, cx);
                }
                "up" => {
                    self.run_command(
                        Command::MoveSelection {
                            columns: 0,
                            rows: -1,
                        },
                        cx,
                    );
                }
                "down" => {
                    self.run_command(
                        Command::MoveSelection {
                            columns: 0,
                            rows: 1,
                        },
                        cx,
                    );
                }
                "tab" => { /* no palette preview toggle in this shell */ }
                _ => {}
            }
            return;
        }

        if sheet_active
            && !grid_editing
            && let Some(mapped) = translate_grid_key(key, key_char)
        {
            let state = self.workspace.spreadsheet().state();
            if let Some(cmd) = sheetah_model::frontend::command_for_key(&state, &mapped) {
                self.run_command(cmd, cx);
            }
        }
    }
}

impl Render for Demo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.starting {
            return self.loading_view(cx);
        }
        // Persist selection changes as the last-opened note (restored on
        // the next launch); the diff keeps this to one write per change.
        let selected_uid = self
            .workspace
            .notes()
            .state()
            .selected
            .as_ref()
            .map(|id| id.uid.to_string());
        if selected_uid != self.last_recorded_note {
            if let Some(uid) = selected_uid.clone() {
                // Record off the render path. The workspace config write is
                // what makes restore work on Android, whose global settings
                // file may not exist (no config dir in the sandbox); the
                // global write keeps desktop builds in step with GPUI/TUI.
                // Qualified: the `Settings` import is gated on the sqlite
                // feature, but recording works in memory builds too.
                let dir = self.persistent_dir.clone();
                self.run_on_worker(
                    cx,
                    async move {
                        if let Some(dir) = &dir
                            && let Err(error) = sheetah_model::frontend::WorkspaceConfig::update_at(
                                dir,
                                |settings| settings.notes.last_opened = Some(uid.clone()),
                            )
                        {
                            log::warn!("cannot persist last-opened note: {error}");
                        }
                        let _ =
                            sheetah_model::frontend::Settings::record_last_opened_in_global(&uid);
                    },
                    // No notify: nothing changed in the view, and notifying
                    // here forced a second full render per selection change.
                    |_, _, ()| {},
                );
            }
            self.last_recorded_note = selected_uid;
        }
        if self.pending_palette_clear {
            self.pending_palette_clear = false;
            self.palette_field
                .update(cx, |field, cx| field.set_text("", window, cx));
        }
        if self.seed_palette_for_note_search {
            self.seed_palette_for_note_search = false;
            let draft = self
                .workspace
                .notes()
                .with_state(|state| state.search_query.clone());
            self.palette_field
                .update(cx, |field, cx| field.set_text(&draft, window, cx));
        }
        if self.seed_palette_for_tag_filter {
            self.seed_palette_for_tag_filter = false;
            let draft = self
                .workspace
                .spreadsheet()
                .with_state(|state| state.tag_filter_draft.clone());
            self.palette_field
                .update(cx, |field, cx| field.set_text(&draft, window, cx));
        }
        if self.pending_filter_clear {
            self.pending_filter_clear = false;
            let draft = self.workspace.spreadsheet().with_state(|state| {
                state
                    .filter_draft
                    .as_ref()
                    .map(|d| d.text.clone())
                    .unwrap_or_default()
            });
            self.filter_field
                .update(cx, |field, cx| field.set_text(&draft, window, cx));
        }
        if self.seed_rename_field {
            self.seed_rename_field = false;
            let draft = self.workspace.spreadsheet().state().rename_draft;
            self.rename_field
                .update(cx, |field, cx| field.set_text(&draft, window, cx));
        }
        if self.seed_column_field {
            self.seed_column_field = false;
            if let Some(editor) = self.workspace.spreadsheet().state().column_editor {
                self.column_field
                    .update(cx, |field, cx| field.set_text(&editor.name, window, cx));
            }
        }
        if self.seed_filter_field {
            self.seed_filter_field = false;
            let draft = self.workspace.spreadsheet().with_state(|state| {
                state
                    .filter_draft
                    .as_ref()
                    .map(|d| d.text.clone())
                    .unwrap_or_default()
            });
            self.filter_field
                .update(cx, |field, cx| field.set_text(&draft, window, cx));
        }
        if self.seed_tag_filter_field {
            self.seed_tag_filter_field = false;
            let draft = self
                .workspace
                .spreadsheet()
                .with_state(|state| state.tag_filter_draft.clone());
            self.tag_filter_field
                .update(cx, |field, cx| field.set_text(&draft, window, cx));
        }
        if self.pending_cell_sync {
            self.pending_cell_sync = false;
            self.sync_cell_field(window, cx);
        }
        if self.pending_begin_file_move {
            self.pending_begin_file_move = false;
            self.open_folder_move_palette(window, cx);
        }
        if self.pending_begin_new_folder {
            self.pending_begin_new_folder = false;
            self.open_create_folder_palette(window, cx);
        }
        if self.pending_begin_file_rename {
            self.pending_begin_file_rename = false;
            if let Some(path) = self.selected_entry.clone() {
                self.open_rename_palette(path, window, cx);
            }
        }
        if self.pending_begin_delete_folder {
            self.pending_begin_delete_folder = false;
            self.open_delete_folder_palette(window, cx);
        }
        let colors = cx.theme().colors;
        let insets = window.insets().effective();
        let note_active = matches!(self.tabs.get(self.active_tab), Some(Pane::Note(_)));
        let note_search_active = self
            .workspace
            .notes()
            .with_state(|state| state.search_mode.is_some());
        let tag_filter_editing = self
            .workspace
            .spreadsheet()
            .with_state(|s| s.tag_filter_editing);
        let palette_open = self
            .workspace
            .spreadsheet()
            .state()
            .command_palette
            .is_some()
            || self.workspace.spreadsheet().state().command_step.is_some()
            || self.palette_flow.is_some()
            || note_search_active
            || tag_filter_editing;
        let content = match self.tabs.get(self.active_tab) {
            Some(Pane::Note(_)) => self.notes_tab(window, cx),
            Some(Pane::Sheet(_)) => self.sheet_tab(cx),
            Some(Pane::Settings) => self.settings_tab(cx),
            _ => self.files_tab(cx),
        };
        let tab_strip = self.tab_strip(cx);
        let drawer = if self.show_menu {
            vec![self.side_menu(cx)]
        } else {
            Vec::new()
        };

        div()
            .id("app-root")
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .bg(colors.background)
            .text_color(colors.foreground)
            // Keep content clear of system UI / keyboard / edges; more
            // space at the top, bottom bar pushed above the keyboard.
            .pt(insets.top + px(4.))
            .pb(insets.bottom + px(4.))
            .pl(insets.left)
            .pr(insets.right)
            // Tapping anywhere other than a tree entry clears the last
            // focused file-system element (move source / rename+delete
            // affordances); tree entries stop propagation.
            .on_click(cx.listener(|this, _, _, cx| {
                this.selected_entry = None;
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_action(cx.listener(|this, _a: &ConversionCancel, _window, cx| {
                if let Some(id) = this.conversions.first().map(|c| c.id) {
                    this.conversion_cancel(id, cx);
                }
            }))
            .on_action(cx.listener(|this, _a: &ConversionClear, _window, cx| {
                this.conversion_clear(cx);
            }))
            .on_action(cx.listener(|this, _a: &ConversionRetry, _window, cx| {
                this.conversion_retry(cx);
            }))
            .on_action(cx.listener(|this, _a: &ConversionNext, window, cx| {
                this.conversion_step(1, window, cx);
            }))
            .on_action(cx.listener(|this, _a: &ConversionPrev, window, cx| {
                this.conversion_step(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _a: &ConversionList, _window, cx| {
                this.rescan_conversions();
                let _listed = this.conversion_list();
                this.show_menu = true;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _a: &ConversionGoTo, window, cx| {
                if let Some(error) = this.conversion_errors().first() {
                    let (id, eix) = (error.conversion_id, error.error_index);
                    this.conversion_go_to(id, eix, window, cx);
                }
            }))
            .child(tab_strip)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .children(drawer)
                    .child(div().flex_1().min_w_0().min_h_0().child(content)),
            )
            .child(
                div()
                    .id("commands-panel")
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(insets.bottom + px(56.))
                    .max_h(px(320.))
                    .child(self.palette_panel(cx)),
            )
            // One shared bottom line; everything fits, nothing overlaps.
            .child(
                div()
                    .id("bottom-bar")
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(colors.border)
                    .bg(colors.background)
                    // Left: sidebar + word/char count.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Button::new("menu")
                                    .size(ControlSize::Small)
                                    .variant(ButtonVariant::Ghost)
                                    .child(if self.show_menu {
                                        glyph("✕").into_any_element()
                                    } else {
                                        glyph("☰").into_any_element()
                                    })
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        if !this.show_menu {
                                            this.refresh_tree(cx);
                                        }
                                        this.show_menu = !this.show_menu;
                                        cx.notify();
                                    })),
                            )
                            .child({
                                let sheet_status = self.workspace.spreadsheet().state().status.clone();
                                let note_status = self.workspace.notes().state().status.clone();
                                let status = if sheet_status.starts_with("Indexing") || sheet_status.starts_with("Refreshing") {
                                    sheet_status
                                } else if note_active && !note_status.is_empty() && note_status != "ready" {
                                    note_status
                                } else if !sheet_status.is_empty() {
                                    sheet_status
                                } else {
                                    note_status
                                };
                                let indexing = status.starts_with("Indexing");
                                let label = if status.is_empty() || status == "ready" {
                                    if note_active {
                                        let source = self
                                            .workspace
                                            .notes()
                                            .state()
                                            .displayed_source()
                                            .to_string();
                                        let (chars, line_count) = note_counts(&source);
                                        format!("{chars} chars · {line_count} lines")
                                    } else {
                                        String::new()
                                    }
                                } else {
                                    status
                                };
                                div()
                                    .id("status-line")
                                    .text_sm()
                                    .text_color(colors.muted_foreground)
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.workspace.spreadsheet().set_status(String::new());
                                        cx.notify();
                                    }))
                                    .when(indexing, |row| {
                                        row.child(
                                            div().flex().items_center().gap_1().child(
                                                div()
                                                    .w(px(80.))
                                                    .h(px(4.))
                                                    .rounded_full()
                                                    .bg(colors.muted)
                                                    .child(
                                                        div()
                                                            .w(px(32.))
                                                            .h(px(4.))
                                                            .rounded_full()
                                                            .bg(colors.primary),
                                                    ),
                                            ),
                                        )
                                    })
                                    .child(label)
                            }),
                    )
                    // Right: new + commands.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_none()
                            // New note + new table always available.
                            .child(
                                Button::new("new-note")
                                    .size(ControlSize::Small)
                                    .child(icon("file-plus", cx))
                                    .on_click(
                                        cx.listener(|this, _, _window, cx| this.new_note(cx)),
                                    ),
                            )
                            .child(
                                Button::new("new-table")
                                    .size(ControlSize::Small)
                                    .child(icon("table", cx))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.create_table_now(cx)
                                    })),
                            )
                            .child(
                                Button::new("palette")
                                    .size(ControlSize::Small)
                                    .variant(ButtonVariant::Ghost)
                                    .child(if palette_open {
                                        glyph("✕").into_any_element()
                                    } else {
                                        // The commands button carries the app
                                        // logo (Rising Bars), not a ⌘ glyph.
                                        rising_bars(18.).into_any_element()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this
                                            .workspace
                                            .spreadsheet()
                                            .state()
                                            .command_palette
                                            .is_some()
                                            || this
                                                .workspace
                                                .spreadsheet()
                                                .state()
                                                .command_step
                                                .is_some()
                                            || this.palette_flow.is_some()
                                        {
                                            this.palette_flow = None;
                                            this.dispatch_command(Command::Cancel, cx, |_, cx| {
                                                cx.notify()
                                            });
                                        } else {
                                            let session = this.workspace.spreadsheet().clone();
                                            this.run_on_worker(
                                                cx,
                                                async move { open_palette(&session).await },
                                                |_, cx, ()| cx.notify(),
                                            );
                                            this.palette_field.update(cx, |field, cx| {
                                                field.set_text("", window, cx)
                                            });
                                        }
                                    })),
                            ),
                    ),
            )
    }
}

parallax::gpui::actions!(
    sheetah_parallax,
    [
        ConversionCancel,
        ConversionClear,
        ConversionRetry,
        ConversionNext,
        ConversionPrev,
        ConversionList,
        ConversionGoTo
    ]
);

pub fn launch(cx: &mut App) {
    parallax::widgets::init(cx);
}

/// The Android app-private files directory via the Activity JNI object, when
/// the platform resolves one. Desktop builds ignore this (their workspace
/// comes from settings).
#[cfg(target_os = "android")]
fn android_workspace_dir(window: &Window) -> Option<std::path::PathBuf> {
    parallax::android::with_activity(window, |env, activity| {
        let file = env
            .call_method(activity, "getFilesDir", "()Ljava/io/File;", &[])
            .ok()?
            .l()
            .ok()?;
        let path = env
            .call_method(&file, "getAbsolutePath", "()Ljava/lang/String;", &[])
            .ok()?;
        let path: parallax::android::jni::objects::JString = path.l().ok()?.into();
        let text = env.get_string(&path).ok()?;
        Some(std::path::PathBuf::from(
            text.to_string_lossy().into_owned(),
        ))
    })
    .ok()
    .flatten()
}

#[cfg(not(target_os = "android"))]
fn android_workspace_dir(_window: &Window) -> Option<std::path::PathBuf> {
    None
}

pub fn open_window(cx: &mut App) {
    let opened = cx.open_window(WindowOptions::default(), |window, cx| {
        let workspace_dir = android_workspace_dir(window);
        let demo = cx.new(move |cx| Demo::new_with_workspace(cx, workspace_dir));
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

    fn session() -> SpreadsheetSession {
        let session = frontend::memory();
        pollster::block_on(session.open()).expect("open the in-memory session");
        session
    }

    #[test]
    fn replacing_the_draft_keeps_only_the_new_text() {
        let session = session();
        session.select_cell(0, 0);
        session.start_edit();
        session.set_edit_draft("123");
        assert_eq!(session.state().draft, "123");
    }

    #[test]
    fn committing_a_cell_writes_it_through_the_session() {
        let session = session();
        session.select_cell(0, 0);
        session.start_edit();
        session.set_edit_draft("42");
        pollster::block_on(session.commit_edit()).expect("commit the edit");
        assert_eq!(session.state().displayed_cell(0, 0), "42");
    }

    #[test]
    fn renaming_a_table_writes_it_through_the_session() {
        let session = session();
        session.begin_rename();
        session.set_rename_draft("Renamed");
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
        pollster::block_on(commit_column_editor_text(&session, "Amount"));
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
        pollster::block_on(cycle_column_kind(&session, 1));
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
        assert!(tree[0].expanded, "a folder toggles open");
        // Children sort by name: "README.md" sorts before "notes".
        let opened = activate_node(node_mut(&mut tree, &[0, 1, 0]));
        assert_eq!(opened.map(|(name, _)| name), Some("inbox.md".to_string()));
    }

    #[test]
    fn deleting_a_table_through_the_session_leaves_a_table() {
        let session = session();
        pollster::block_on(session.delete_table()).expect("delete the table");
        let state = session.state();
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
        let collapsed = rows.len();
        tree[0].expanded = true;
        rows.clear();
        flatten_tree(&tree, 0, &mut Vec::new(), &mut rows);
        assert!(rows.len() > collapsed);
    }

    #[test]
    fn editing_a_note_commits_through_the_session() {
        let notes = frontend::shared_memory_notes();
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
            content: Some(content.to_string()),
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
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("inbox", "# Real inbox\n\nLoaded.")).expect("create");
        let sheet = session();
        let files = pollster::block_on(load_tree_files(&notes, &sheet));
        let inbox = files
            .iter()
            .find(|f| f.path == std::path::Path::new("notes/inbox.md"))
            .expect("inbox listed by the loader");
        // Lazy load: tree lists notes without reading bodies at startup.
        assert_eq!(inbox.content.as_deref(), Some(""));
        assert!(
            files
                .iter()
                .any(|f| f.path == std::path::Path::new("sheets/Sheet1.csv")),
            "active sheet exposed as csv under its table name, got: {:?}",
            files.iter().map(|f| &f.path).collect::<Vec<_>>()
        );
    }

    #[test]
    fn startup_restores_the_last_opened_note_by_uid() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("inbox", "# Inbox\n")).expect("create inbox");
        pollster::block_on(notes.create_note("guide", "# Guide\n")).expect("create guide");
        let guide_uid = notes
            .state()
            .notes
            .iter()
            .find(|note| note.title == "guide")
            .expect("guide listed")
            .id
            .uid
            .to_string();
        let sheet = frontend::memory();
        pollster::block_on(sheet.open()).expect("open the in-memory session");
        let startup = pollster::block_on(finish_startup(notes, sheet, Some(guide_uid)));
        assert_eq!(startup.first_note, "guide", "the restored note is selected");
    }

    #[test]
    fn startup_seeds_a_fresh_vault_and_lists_the_tree() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        let sheet = frontend::memory();
        pollster::block_on(sheet.open()).expect("open the in-memory session");
        let startup = pollster::block_on(finish_startup(notes, sheet, None));
        assert_eq!(startup.first_note, "inbox", "the seeded note is selected");
        assert!(
            startup.first_sheet.is_some(),
            "the session seeds a table for the first tab"
        );
        assert!(
            startup
                .files
                .iter()
                .any(|f| f.path == std::path::Path::new("notes/inbox.md")),
            "the tree lists the seeded note"
        );
        assert!(
            startup
                .files
                .iter()
                .any(|f| f.path == std::path::Path::new("sheets/Sheet1.csv")),
            "the tree lists the seeded table"
        );
    }

    #[test]
    fn load_tree_files_lists_every_table_and_restores_the_active_one() {
        let notes = frontend::shared_memory_notes();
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

        let files = pollster::block_on(load_tree_files(&notes, &sheet));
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
    fn rising_bars_match_the_brand_icon_geometry() {
        assert_eq!(RISING_BAR_COLORS.len(), RISING_BAR_HEIGHTS.len());
        assert!(
            RISING_BAR_HEIGHTS.windows(2).all(|pair| pair[0] < pair[1]),
            "bars strictly ascend: {RISING_BAR_HEIGHTS:?}"
        );
        assert_eq!(
            *RISING_BAR_COLORS.last().expect("five bars"),
            0xF07F24,
            "final bar is cheetah orange"
        );
        let _ = rising_bars(48.);
    }

    #[test]
    fn screenshot_state_names_trim_and_reject_empty() {
        assert_eq!(screenshot_state_name("notes\n").as_deref(), Some("notes"));
        assert_eq!(screenshot_state_name(""), None);
        assert_eq!(screenshot_state_name("  \n"), None);
    }

    #[test]
    fn pane_titles_and_icons_name_the_document_not_a_mode() {
        assert_eq!(pane_title(&Pane::Note("inbox".to_string()), &[]), "inbox");
        assert_eq!(pane_title(&Pane::Settings, &[]), "Settings");
        assert_ne!(
            pane_icon(&Pane::Note("inbox".to_string())),
            pane_icon(&Pane::Settings)
        );
        // The lined document and the square grid must read differently in
        // the tab strip; the old ▤/▦ glyph pair did not.
        assert_ne!(
            pane_icon(&Pane::Note("inbox".to_string())),
            pane_icon(&Pane::Sheet(TableId::new(1)))
        );
        assert_ne!(pane_icon(&Pane::Settings), pane_icon(&Pane::File(vec![0])));
        assert_ne!(
            pane_icon(&Pane::Sheet(TableId::new(1))),
            pane_icon(&Pane::File(vec![0]))
        );
    }

    #[test]
    fn active_tab_icons_invert_the_appearance_tint() {
        use parallax::widgets::Appearance;
        // Inactive chips sit on the app background; active chips invert to
        // the primary background, so their SVG icons must flip tint too.
        assert_eq!(tab_icon_color_hex_for(Appearance::Dark, false), "#FFFFFF");
        assert_eq!(tab_icon_color_hex_for(Appearance::Dark, true), "#000000");
        assert_eq!(tab_icon_color_hex_for(Appearance::Light, false), "#000000");
        assert_eq!(tab_icon_color_hex_for(Appearance::Light, true), "#FFFFFF");
    }

    #[test]
    fn unicode_text_from_an_ime_commits_through_the_draft_api() {
        // Swipe typing, speech-to-text and non-English IMEs deliver composed
        // Unicode text; the draft API is char-based, never byte-based.
        let session = session();
        session.select_cell(0, 0);
        session.start_edit();
        session.set_edit_draft("héllo 🌍");
        pollster::block_on(session.commit_edit()).expect("commit unicode");
        assert_eq!(session.state().displayed_cell(0, 0), "héllo 🌍");
    }

    #[test]
    fn shell_add_row_dispatch_grows_the_grid() {
        let session = session();
        let before = session.state().cells.len();
        pollster::block_on(dispatch_add_row(&session));
        assert_eq!(session.state().cells.len(), before + 1);
    }

    #[test]
    fn shell_add_column_dispatch_grows_the_columns() {
        let session = session();
        let before = session.state().column_names.len();
        pollster::block_on(dispatch_add_column(&session));
        assert_eq!(session.state().column_names.len(), before + 1);
    }

    #[test]
    fn structural_edit_dispatches_delete_insert_and_move() {
        let session = session();

        let before_rows = session.state().cells.len();
        pollster::block_on(dispatch_insert_row_at(&session));
        assert_eq!(session.state().cells.len(), before_rows + 1);
        pollster::block_on(dispatch_delete_row(&session));
        assert_eq!(session.state().cells.len(), before_rows);

        let before_cols = session.state().column_names.len();
        pollster::block_on(dispatch_insert_column_at(&session));
        assert_eq!(session.state().column_names.len(), before_cols + 1);
        pollster::block_on(dispatch_delete_column(&session));
        assert_eq!(session.state().column_names.len(), before_cols);
    }

    #[test]
    fn structural_edit_dispatches_move_column() {
        let session = session();
        let before_cols = session.state().column_names.len();
        pollster::block_on(dispatch_move_column(&session, 1));
        let state = session.state();
        assert_eq!(state.column_names.len(), before_cols);
        // Move dispatch ran through the command layer; selection follows.
        assert_eq!(state.selected_column(), 1);
    }

    #[test]
    fn sort_and_filter_dispatches_update_state() {
        let session = session();
        let before = session.state().column_heading(0);
        pollster::block_on(dispatch_cycle_sort_at(&session, 0));
        let after = session.state().column_heading(0);
        assert_ne!(before, after, "sort should change the column heading");

        pollster::block_on(dispatch_begin_filter_at(&session, 0));
        let state = session.state();
        let draft = state.filter_draft.as_ref().expect("filter draft opened");
        assert_eq!(draft.column, 0);
    }

    #[test]
    fn shell_create_next_view_switches_to_it() {
        let session = session();
        pollster::block_on(create_next_view(&session));
        let state = session.state();
        assert_eq!(state.views.len(), 2);
        assert_eq!(state.active_view_name(), "View1");
    }

    #[test]
    fn shell_delete_view_refuses_the_last_view_and_falls_back() {
        let session = session();
        let only = session.state().active_view;
        pollster::block_on(delete_view_by_id(&session, only));
        assert_eq!(session.state().views.len(), 1, "last view refused");
        pollster::block_on(create_next_view(&session));
        let created = session.state().active_view;
        assert_ne!(created, only);
        pollster::block_on(delete_view_by_id(&session, created));
        let state = session.state();
        assert_eq!(state.views.len(), 1);
        assert_eq!(state.active_view, only, "falls back to the remaining view");
    }

    #[test]
    fn shell_commit_view_rename_text_renames_the_active_view() {
        let session = session();
        session.begin_view_rename();
        pollster::block_on(commit_view_rename_text(&session, "Mine"));
        assert_eq!(session.state().active_view_name(), "Mine");
    }

    #[test]
    fn shell_table_switch_dispatch_cycles_tables() {
        let session = session();
        pollster::block_on(session.create_table()).expect("create a second table");
        let first = session.state().active_table_name().to_owned();
        pollster::block_on(dispatch(&session, Command::SelectAdjacentTable(1)));
        let second = session.state().active_table_name().to_owned();
        assert_ne!(first, second, "next table selects the other table");
        pollster::block_on(dispatch(&session, Command::SelectAdjacentTable(-1)));
        assert_eq!(session.state().active_table_name(), first);
    }

    #[test]
    fn shell_navigation_moves_the_selection_through_the_move_command() {
        let session = session();
        session.select_cell(0, 0);
        pollster::block_on(dispatch(
            &session,
            Command::MoveSelection {
                columns: 1,
                rows: 0,
            },
        ));
        assert_eq!(session.state().selected_column(), 1);
        // The session clamps at the grid edge, as the nav pad relies on.
        pollster::block_on(dispatch(
            &session,
            Command::MoveSelection {
                columns: -1,
                rows: 0,
            },
        ));
        assert_eq!(session.state().selected_column(), 0);
        assert!(
            !session.state().can_undo,
            "navigation is not recorded in undo history"
        );
    }

    #[test]
    fn shell_cell_taps_select_through_the_select_cell_command() {
        let session = session();
        pollster::block_on(dispatch(
            &session,
            Command::SelectCell { column: 2, row: 1 },
        ));
        let state = session.state();
        assert!(state.is_selected(2, 1));
        assert!(
            !state.can_undo,
            "selecting a cell is not recorded in undo history"
        );
    }

    #[test]
    fn fs_browser_lists_directories_first_and_reports_errors() {
        let root =
            std::env::temp_dir().join(format!("sheetah-fs-browser-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("zeta")).expect("make dir");
        std::fs::create_dir_all(root.join("alpha")).expect("make dir");
        std::fs::write(root.join("file.txt"), "x").expect("make file");

        let entries = list_fs_entries(&root).expect("list the temp dir");
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "zeta", "file.txt"],
            "directories first, then files, each name-sorted"
        );
        assert!(entries[0].is_dir && !entries[2].is_dir);
        assert!(
            list_fs_entries(&root.join("missing")).is_err(),
            "an unreadable directory reports an error instead of an empty list"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn autosaving_a_cell_commits_without_a_save_step() {
        let session = session();
        session.select_cell(0, 0);
        pollster::block_on(autosave_cell(&session, "42"));
        assert_eq!(session.state().displayed_cell(0, 0), "42");
    }

    #[test]
    fn autosaving_a_note_commits_without_a_save_step() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("n1", "hello")).expect("create");
        pollster::block_on(notes.select_note_by_name("n1")).expect("select");
        pollster::block_on(autosave_note(&notes, "hello world"));
        assert_eq!(notes.state().source, "hello world");
    }

    #[test]
    fn autosaving_a_note_line_replaces_only_that_line() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("n1", "one\ntwo\nthree")).expect("create");
        pollster::block_on(notes.select_note_by_name("n1")).expect("select");

        let reseed = pollster::block_on(autosave_note_line(&notes, 1, "TWO", 3));
        assert_eq!(reseed, None);
        assert_eq!(notes.state().source, "one\nTWO\nthree");
        assert!(notes.state().draft.contains("TWO"));

        // Echo guard: splicing the current text again changes nothing.
        let reseed = pollster::block_on(autosave_note_line(&notes, 1, "TWO", 3));
        assert_eq!(reseed, None);
        assert_eq!(notes.state().source, "one\nTWO\nthree");
    }

    #[test]
    fn autosaving_a_split_line_reseeds_the_new_line() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("n1", "alpha\nbeta")).expect("create");
        pollster::block_on(notes.select_note_by_name("n1")).expect("select");

        // Enter after "alpha": field text gains a break, caret past it.
        let reseed =
            pollster::block_on(autosave_note_line(&notes, 0, "alpha\n", 6)).expect("split reseeds");
        assert_eq!(notes.state().source, "alpha\n\nbeta");
        assert_eq!(reseed, (1, String::new(), 0));
    }

    #[test]
    fn joining_a_note_line_merges_it_upward() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("n1", "one\ntwo")).expect("create");
        pollster::block_on(notes.select_note_by_name("n1")).expect("select");

        let reseed = pollster::block_on(join_note_line(&notes, 1)).expect("join reseeds");
        assert_eq!(notes.state().source, "onetwo");
        assert_eq!(reseed, (0, "onetwo".to_string(), 3));
        assert_eq!(pollster::block_on(join_note_line(&notes, 0)), None);
    }

    #[test]
    fn running_a_palette_entry_executes_its_command() {
        let session = session();
        pollster::block_on(open_palette(&session));
        let before = session.state().cells.len();
        let ix = session
            .state()
            .command_palette
            .as_ref()
            .expect("palette open")
            .entries
            .iter()
            .position(|entry| entry.id == "row.add")
            .expect("add-row entry listed");
        pollster::block_on(run_palette_entry(&session, ix));
        assert_eq!(session.state().cells.len(), before + 1);
        assert!(
            session.state().command_palette.is_none(),
            "palette closes after running"
        );
    }

    #[test]
    fn palette_rename_entry_opens_the_rename_form_state() {
        let session = session();
        pollster::block_on(open_palette(&session));
        let ix = session
            .state()
            .command_palette
            .as_ref()
            .expect("palette open")
            .entries
            .iter()
            .position(|entry| entry.id == "table.rename")
            .expect("rename entry listed");
        pollster::block_on(run_palette_entry(&session, ix));
        assert!(session.state().renaming, "rename form state is open");
    }

    #[test]
    fn every_field_enables_ime_assistance() {
        // The widget default disables all text assistance, which also kills
        // Gboard glide typing and word suggestions. Every shell field must
        // opt back in explicitly.
        for kind in [
            FieldKind::Note,
            FieldKind::Cell,
            FieldKind::Rename,
            FieldKind::Column,
            FieldKind::Palette,
        ] {
            let config = ime_configuration(kind);
            assert!(config.autocorrect, "{kind:?} autocorrect");
            assert!(config.suggestions, "{kind:?} suggestions");
            assert!(!config.secure, "{kind:?} not secure");
        }
        assert_eq!(
            ime_configuration(FieldKind::Note).autocapitalize,
            Autocapitalize::Sentences
        );
    }

    #[test]
    fn tree_includes_empty_directories_from_the_loader() {
        let tree = tree_from_files(&[
            loaded_file("notes/inbox.md", "# Inbox"),
            TreeFile {
                path: std::path::PathBuf::from("archive/2026"),
                content: None,
            },
        ]);
        let archive = tree
            .iter()
            .find(|n| n.name == "archive")
            .expect("archive dir");
        let y2026 = archive
            .children
            .iter()
            .find(|n| n.name == "2026")
            .expect("empty nested dir listed");
        assert!(y2026.content.is_none() && y2026.children.is_empty());
    }

    #[test]
    fn new_folder_paths_are_sanitised() {
        assert_eq!(
            sanitized_dir_path("  archive/2026  "),
            Some(std::path::PathBuf::from("archive/2026"))
        );
        assert_eq!(sanitized_dir_path(""), None);
        assert_eq!(sanitized_dir_path("/absolute"), None);
        assert_eq!(sanitized_dir_path("../escape"), None);
        assert_eq!(sanitized_dir_path("a//b"), None);
    }

    #[test]
    fn moving_a_file_repaths_it_under_the_target_folder() {
        let mut files = vec![
            loaded_file("notes/inbox.md", "# Inbox"),
            loaded_file("archive/old.md", "# Old"),
        ];
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        assert!(move_path_under_dir(
            &mut files,
            &mut dirs,
            std::path::Path::new("notes/inbox.md"),
            std::path::Path::new("archive")
        ));
        assert!(
            files
                .iter()
                .any(|f| f.path == std::path::Path::new("archive/inbox.md"))
        );
        assert!(
            !move_path_under_dir(
                &mut files,
                &mut dirs,
                std::path::Path::new("archive/inbox.md"),
                std::path::Path::new("archive")
            ),
            "moving onto itself is rejected"
        );
    }

    #[test]
    fn tree_reload_picks_up_notes_created_after_startup() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        let sheet = session();
        assert!(
            !pollster::block_on(load_tree_files(&notes, &sheet))
                .iter()
                .any(|f| f.path == std::path::Path::new("notes/later.md"))
        );
        pollster::block_on(notes.create_note("later", "# Later")).expect("create");
        assert!(
            pollster::block_on(load_tree_files(&notes, &sheet))
                .iter()
                .any(|f| f.path == std::path::Path::new("notes/later.md")),
            "reload sees the new note"
        );
    }

    #[test]
    fn renaming_a_directory_rewrites_every_path_under_it() {
        let mut files = vec![
            loaded_file("notes/inbox.md", "# Inbox"),
            loaded_file("archive/2025/q4.md", "# Q4"),
            loaded_file("archive/2025/q3.md", "# Q3"),
        ];
        assert!(rename_path_prefix(
            &mut files,
            std::path::Path::new("archive/2025"),
            std::path::Path::new("archive/twenty-twenty-five")
        ));
        assert!(
            files
                .iter()
                .any(|f| f.path == std::path::Path::new("archive/twenty-twenty-five/q4.md"))
        );
        assert!(
            files
                .iter()
                .any(|f| f.path == std::path::Path::new("notes/inbox.md"))
        );
    }

    #[test]
    fn moving_a_directory_repaths_its_contents() {
        let mut files = vec![
            loaded_file("notes/sub/a.md", "a"),
            loaded_file("notes/sub/deep/b.md", "b"),
            loaded_file("notes/inbox.md", "i"),
        ];
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        assert!(move_path_under_dir(
            &mut files,
            &mut dirs,
            std::path::Path::new("notes/sub"),
            std::path::Path::new("archive")
        ));
        assert!(
            files
                .iter()
                .any(|f| f.path == std::path::Path::new("archive/sub/a.md"))
        );
        assert!(
            files
                .iter()
                .any(|f| f.path == std::path::Path::new("archive/sub/deep/b.md"))
        );
        assert!(
            !move_path_under_dir(
                &mut files,
                &mut dirs,
                std::path::Path::new("archive/sub"),
                std::path::Path::new("archive/sub/inner")
            ),
            "a directory cannot move into itself"
        );
    }

    #[test]
    fn moving_an_empty_created_directory_repaths_it_under_the_target_folder() {
        let mut files: Vec<TreeFile> = Vec::new();
        let mut dirs = vec![
            std::path::PathBuf::from("notes/sub"),
            std::path::PathBuf::from("archive"),
        ];
        assert!(move_path_under_dir(
            &mut files,
            &mut dirs,
            std::path::Path::new("notes/sub"),
            std::path::Path::new("archive")
        ));
        assert!(
            dirs.iter()
                .any(|d| d == std::path::Path::new("archive/sub"))
        );
        assert!(!dirs.iter().any(|d| d == std::path::Path::new("notes/sub")));
        assert!(dirs.iter().any(|d| d == std::path::Path::new("archive")));
    }

    #[test]
    fn moving_a_directory_repaths_created_dirs_under_it() {
        let mut files = vec![loaded_file("notes/sub/a.md", "a")];
        let mut dirs = vec![std::path::PathBuf::from("notes/sub/inner")];
        assert!(move_path_under_dir(
            &mut files,
            &mut dirs,
            std::path::Path::new("notes/sub"),
            std::path::Path::new("archive")
        ));
        assert!(
            dirs.iter()
                .any(|d| d == std::path::Path::new("archive/sub/inner"))
        );
        assert!(
            files
                .iter()
                .any(|f| f.path == std::path::Path::new("archive/sub/a.md"))
        );
    }

    #[test]
    fn rename_targets_classify_notes_sheets_dirs_and_files() {
        assert_eq!(
            rename_target_for_label("notes/inbox.md"),
            RenameTarget::Note("inbox".to_string())
        );
        assert_eq!(
            rename_target_for_label("sheets/Budget.csv"),
            RenameTarget::Sheet("Budget".to_string())
        );
        assert_eq!(
            rename_target_for_label("archive"),
            RenameTarget::Directory(std::path::PathBuf::from("archive"))
        );
        assert_eq!(
            rename_target_for_label("archive/README.md"),
            RenameTarget::File(std::path::PathBuf::from("archive/README.md"))
        );
        assert_eq!(
            sanitized_file_name("  My Note  "),
            Some("My Note".to_string())
        );
        assert_eq!(sanitized_file_name("../x"), None);
        assert_eq!(sanitized_file_name("a/b"), None);
        assert_eq!(sanitized_file_name("   "), None);
    }

    #[test]
    fn renaming_a_note_through_the_shell_keeps_its_identity() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("inbox", "# Inbox")).expect("create");
        pollster::block_on(notes.select_note_by_name("inbox")).expect("select");
        let uid_before = notes.state().selected.expect("selected").uid;
        let new_slug = pollster::block_on(rename_note_to(&notes, "groceries")).expect("rename");
        assert_eq!(new_slug, "groceries");
        let state = notes.state();
        assert_eq!(state.selected.expect("still selected").uid, uid_before);
        assert!(state.notes.iter().any(|n| n.id.as_str() == "groceries"));
    }

    #[test]
    fn following_a_link_and_opening_a_backlink_moves_the_selection() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("n1", "# One")).expect("create n1");
        pollster::block_on(notes.create_note("inbox", "# Inbox\n\nSee [[n1]]."))
            .expect("create inbox");
        pollster::block_on(notes.select_note_by_name("inbox")).expect("select inbox");

        pollster::block_on(follow_link_to(&notes, "n1"));
        let state = notes.state();
        assert_eq!(state.selected.expect("selected").as_str(), "n1");
        assert!(
            state
                .backlinks
                .iter()
                .any(|backlink| backlink.id.as_str() == "inbox"),
            "inbox links to n1, so it is n1's backlink"
        );
        let inbox_id = state
            .notes
            .iter()
            .find(|summary| summary.id.as_str() == "inbox")
            .expect("inbox summary")
            .id
            .clone();

        pollster::block_on(open_note_by_id(&notes, &inbox_id));
        assert_eq!(notes.state().selected.expect("selected").as_str(), "inbox");

        // Following an unresolved link creates the target note.
        pollster::block_on(follow_link_to(&notes, "Fresh"));
        assert_eq!(notes.state().selected.expect("selected").as_str(), "fresh");
    }

    #[test]
    fn renaming_a_sheet_through_the_shell_keeps_its_identity() {
        let sheet = session();
        let id_before = sheet.state().table_id.expect("seeded table");
        pollster::block_on(rename_sheet_to(&sheet, id_before, "Budget"));
        let state = sheet.state();
        assert_eq!(state.table_id, Some(id_before));
        assert_eq!(state.active_table_name(), "Budget");
    }

    #[test]
    fn table_blocks_produce_structured_rows() {
        let block = "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |";
        let doc = render_markdown_cached(block);
        let rows: Vec<_> = doc
            .lines
            .iter()
            .filter(|l| matches!(l.kind, MarkdownLineKind::TableRow))
            .collect();
        let header = rows.first().expect("header");
        let table = header.table.clone().expect("structured");
        assert!(table.header);
        assert_eq!(table.cells[0][0].text, "a");
        assert_eq!(table.cells[1][0].text, "b");
    }

    #[test]
    fn vendored_lucide_icons_render_to_non_empty_pixmaps() {
        use parallax::gpui::SvgRenderer;
        let renderer = SvgRenderer::new(std::sync::Arc::new(()));
        let source = include_str!("../icons/settings.svg").replace("currentColor", "#000000");
        let rendered = renderer
            .render_single_frame(source.as_bytes(), 1.0)
            .expect("render svg");
        let size = rendered.size(0);
        let bytes = rendered.as_bytes(0).expect("frame bytes");
        let non_zero = bytes.iter().filter(|b| **b != 0).count();
        assert!(
            size.width.0 > 0 && size.height.0 > 0,
            "non-zero size, got {size:?}"
        );
        assert!(non_zero > 0, "non-transparent pixels rendered");
    }

    #[test]
    fn conversion_in_flight_kind_and_error_listing() {
        let _in_flight = ConversionInFlight {
            id: 0,
            table_name: "Sheet1".to_string(),
            column_name: "Amount".to_string(),
            column: 2,
            kind_index: 0,
            kind_label: "Number".to_string(),
            invalid: vec![(1, "x".to_string()), (3, "nope".to_string())],
        };
        let conv = ConversionInFlight {
            invalid: vec![(1, "x".to_string()), (3, "nope".to_string())],
            .._in_flight.clone()
        };
        assert!(!conv.kind_label.is_empty());
        // combined error listing is built per conversion + per invalid
        let mut errors = Vec::new();
        for (error_index, (row, value)) in conv.invalid.iter().enumerate() {
            errors.push(ConversionError {
                conversion_id: conv.id,
                conversion_title: conv.column_name.clone(),
                row: *row,
                column: conv.column,
                value: value.clone(),
                error_index,
            });
        }
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[1].row, 3);
    }

    #[test]
    fn palette_flow_options_filter_and_list_collapsed() {
        let tree = tree_from_files(&[
            loaded_file("notes/sub/a.md", "a"),
            loaded_file("archive/x.md", "x"),
        ]);
        let mut entries = Vec::new();
        collect_all_names(&tree, &mut Vec::new(), &mut entries);
        let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
        assert!(paths.contains(&"notes"), "root dirs");
        assert!(paths.contains(&"notes/sub"), "collapsed nested dirs");
        assert!(paths.contains(&"archive"));
        assert!(
            entries
                .iter()
                .any(|(p, is_dir)| p == "notes/sub/a.md" && !*is_dir)
        );
        let dirs = entries
            .iter()
            .filter(|(_, is_dir)| *is_dir)
            .map(|(p, _)| p.as_str())
            .collect::<Vec<_>>();
        assert!(dirs.contains(&"notes/sub"));

        let options = vec![
            PaletteOption {
                label: "notes/sub".to_string(),
                value: "notes/sub".to_string(),
            },
            PaletteOption {
                label: "archive".to_string(),
                value: "archive".to_string(),
            },
        ];
        assert_eq!(
            filtered_options(&options, "SUB", |o| &o.label, |o| &o.value).len(),
            1
        );
        assert_eq!(
            filtered_options(&options, "", |o| &o.label, |o| &o.value).len(),
            2
        );
        assert!(filtered_options(&options, "zzz", |o| &o.label, |o| &o.value).is_empty());
    }

    #[test]
    fn table_tag_filter_dispatches_begin_commit_and_clear() {
        let session = session();
        pollster::block_on(async {
            dispatch(&session, Command::BeginTagFilter).await;
            assert!(session.state().tag_filter_editing);
            session.set_tag_filter_draft("#sales");
            dispatch(&session, Command::Commit).await;
            assert_eq!(session.state().tag_filter.as_deref(), Some("sales"));

            dispatch(&session, Command::ClearTagFilter).await;
            let state = session.state();
            assert_eq!(state.tag_filter, None);
            assert!(state.tag_results.is_empty());
            assert!(!state.tag_filter_editing);
            assert!(state.tag_filter_draft.is_empty());
        });
    }

    #[test]
    fn note_search_opens_the_selected_result() {
        let notes = frontend::shared_memory_notes();
        pollster::block_on(async {
            notes.refresh().await.unwrap();
            notes.create_note("Alpha", "first").await.unwrap();
            notes.create_note("Beta", "second").await.unwrap();
            notes.begin_search();
            notes.set_search_query("Beta");
            notes.run_search().await.unwrap();
            notes.open_selected_search_result().await.unwrap();
            let state = notes.state();
            assert_eq!(state.selected.as_ref().map(|id| id.as_str()), Some("beta"));
            assert!(state.search_mode.is_none());
            assert!(state.search_results.is_empty());
        });
    }

    #[cfg(not(feature = "backend-sqlite"))]
    #[test]
    fn appearance_defaults_to_auto_and_follows_the_os() {
        assert_eq!(DEFAULT_APPEARANCE_MODE, ColorMode::Auto);
        assert_eq!(DEFAULT_APPEARANCE_MODE.resolved(true), ColorMode::Dark);
        assert_eq!(DEFAULT_APPEARANCE_MODE.resolved(false), ColorMode::Light);
    }

    #[test]
    fn notes_key_script_trace_matches_shared_conformance() {
        let session = sheetah_model::frontend::memory_notes();
        pollster::block_on(async {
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
                |k| k.clone(),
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
    fn ctrl_key_paths_match_shared_spreadsheet_resolution() {
        let dir =
            std::env::temp_dir().join(format!("sheetah-parallax-ctrl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let session =
            pollster::block_on(sheetah_model::frontend::local_workspace_at(&dir)).expect("open");
        let settings = sheetah_model::frontend::Settings::default();
        // native ctrl+z as Parallax does
        let key = super::translate_ctrl_key("z", Some("z")).expect("ctrl key");
        let cmd = session.with_state(|state| {
            settings.keybindings.command_for(
                state,
                &key,
                sheetah_model::frontend::KeyModifiers {
                    ctrl: true,
                    shift: false,
                    alt: false,
                },
            )
        });
        assert_eq!(cmd, Some(sheetah_model::frontend::Command::Undo));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ctrl_notes_key_paths_match_shared_notes_resolution() {
        let notes = sheetah_model::frontend::memory_notes();
        pollster::block_on(async {
            notes.open().await.expect("open");
            notes
                .dispatch(sheetah_model::notes_command::NotesCommand::CreateNote {
                    name: "Alpha".to_owned(),
                    source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
                })
                .await
                .expect("create");
            let settings = sheetah_model::frontend::Settings::default();
            let state = notes.state();
            let action = sheetah_model::notes_command::notes_key_action(
                &state,
                false,
                true,
                false,
                "f",
                None,
                &settings.keybindings,
            );
            assert_eq!(
                action,
                sheetah_model::notes_command::NotesKeyAction::Command(
                    sheetah_model::notes_command::NotesCommand::BeginFullTextSearch
                )
            );
            let action = sheetah_model::notes_command::notes_key_action(
                &state,
                false,
                true,
                false,
                "p",
                None,
                &settings.keybindings,
            );
            assert_eq!(
                action,
                sheetah_model::notes_command::NotesKeyAction::Command(
                    sheetah_model::notes_command::NotesCommand::BeginQuickSwitch
                )
            );
        });
    }

    #[test]
    fn undo_redo_key_script_trace_matches_shared_conformance() {
        let dir =
            std::env::temp_dir().join(format!("sheetah-parallax-undo-redo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let session = pollster::block_on(sheetah_model::frontend::local_workspace_at(&dir))
            .expect("open workspace");
        let settings = sheetah_model::frontend::Settings::default();
        let steps = sheetah_conformance::key_script::undo_redo_script_steps();
        let trace = pollster::block_on(
            sheetah_conformance::key_script::run_translated_modifier_key_script(
                &session,
                &settings,
                &steps,
                |expected| {
                    let (key, key_char): (&str, Option<&str>) = match expected {
                        sheetah_model::frontend::Key::Text(text) => (text.as_str(), None),
                        _ => panic!("unexpected key in undo/redo script"),
                    };
                    super::translate_grid_key(key, key_char).expect("script key translates")
                },
            ),
        );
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

    fn note_marker(bookmarked: bool, pinned: bool) -> &'static str {
        match (bookmarked, pinned) {
            (true, true) => "★ ",
            (true, false) => "☆ ",
            (false, true) => "↑ ",
            (false, false) => "",
        }
    }

    #[test]
    fn note_marker_reflects_bookmark_and_pin_state() {
        assert_eq!(note_marker(true, true), "★ ");
        assert_eq!(note_marker(true, false), "☆ ");
        assert_eq!(note_marker(false, true), "↑ ");
        assert_eq!(note_marker(false, false), "");
    }

    #[test]
    fn open_note_names_collects_only_note_panes() {
        let panes = vec![
            Pane::Note("inbox".to_owned()),
            Pane::Settings,
            Pane::Note("guide".to_owned()),
            Pane::File(vec![0, 1]),
        ];
        assert_eq!(open_note_names(&panes), vec!["inbox", "guide"]);
    }

    #[test]
    fn key_script_translation_matches_shared_script_keys() {
        // Same canonical key scripts as sheetah-conformance: Parallax native key names/chars must
        // translate to the same platform-neutral Keys.
        for script in sheetah_conformance::key_script::canonical_scripts() {
            for expected in &script.keys {
                let (key, key_char): (&str, Option<&str>) = match expected {
                    sheetah_model::frontend::Key::Text(text) if text == " " => ("space", Some(" ")),
                    sheetah_model::frontend::Key::Text(text) => (text.as_str(), None),
                    sheetah_model::frontend::Key::Enter => ("enter", None),
                    sheetah_model::frontend::Key::Escape => ("escape", None),
                    sheetah_model::frontend::Key::Backspace => ("backspace", None),
                    sheetah_model::frontend::Key::Delete => ("delete", None),
                    sheetah_model::frontend::Key::Up => ("up", None),
                    sheetah_model::frontend::Key::Down => ("down", None),
                    sheetah_model::frontend::Key::Left => ("left", None),
                    sheetah_model::frontend::Key::Right => ("right", None),
                    sheetah_model::frontend::Key::Home => ("home", None),
                    sheetah_model::frontend::Key::End => ("end", None),
                    sheetah_model::frontend::Key::Tab => ("tab", None),
                };
                assert_eq!(
                    super::translate_grid_key(key, key_char),
                    Some(expected.clone()),
                    "script {} key translation mismatch for native {key:?}",
                    script.name
                );
            }
        }
    }

    #[test]
    fn key_script_traces_match_shared_conformance() {
        for script in sheetah_conformance::key_script::canonical_scripts() {
            let dir = std::env::temp_dir().join(format!(
                "sheetah-parallax-key-script-{}-{}",
                std::process::id(),
                script.name
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            let session = pollster::block_on(sheetah_model::frontend::local_workspace_at(&dir))
                .expect("open workspace");
            let settings = sheetah_model::frontend::Settings::default();
            let mut trace = Vec::new();
            for expected in &script.keys {
                let (key, key_char): (&str, Option<&str>) = match expected {
                    sheetah_model::frontend::Key::Text(text) if text == " " => ("space", Some(" ")),
                    sheetah_model::frontend::Key::Text(text) => (text.as_str(), None),
                    sheetah_model::frontend::Key::Enter => ("enter", None),
                    sheetah_model::frontend::Key::Escape => ("escape", None),
                    sheetah_model::frontend::Key::Backspace => ("backspace", None),
                    sheetah_model::frontend::Key::Delete => ("delete", None),
                    sheetah_model::frontend::Key::Up => ("up", None),
                    sheetah_model::frontend::Key::Down => ("down", None),
                    sheetah_model::frontend::Key::Left => ("left", None),
                    sheetah_model::frontend::Key::Right => ("right", None),
                    sheetah_model::frontend::Key::Home => ("home", None),
                    sheetah_model::frontend::Key::End => ("end", None),
                    sheetah_model::frontend::Key::Tab => ("tab", None),
                };
                let translated =
                    super::translate_grid_key(key, key_char).expect("script key translates");
                assert_eq!(&translated, expected);
                let command = session.with_state(|state| {
                    settings.keybindings.command_for(
                        state,
                        &translated,
                        sheetah_model::frontend::KeyModifiers::default(),
                    )
                });
                let outcome = command.as_ref().map(|command| {
                    pollster::block_on(session.dispatch(command.clone())).expect("dispatch")
                });
                trace.push(sheetah_conformance::key_script::KeyStepTrace {
                    key: translated,
                    command,
                    outcome,
                    state: session.state(),
                });
            }
            let commands: Vec<Option<_>> = trace.iter().map(|step| step.command.clone()).collect();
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
            let expected_trace = std::fs::read_to_string(&conformance_golden).unwrap_or_else(|e| {
                panic!(
                    "missing conformance golden {} ({e})",
                    conformance_golden.display()
                )
            });
            assert_eq!(
                actual, expected_trace,
                "Parallax trace diverged from shared conformance golden for {}",
                script.name
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
