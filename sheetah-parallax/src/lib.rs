//! Sheetah's Parallax shell: notes, a spreadsheet grid and a vault tree backed
//! by the shared [`sheetah_model`] sessions.
//!
//! The spreadsheet grid renders `SpreadsheetSession` state and drives cell
//! selection, editing, movement and table rename through the session, so the
//! same domain model powers this shell and the GPUI desktop shell. Notes run on
//! `NotesSession`; the vault tree is loaded from the sessions (see
//! `load_tree_files`) until the workspace filesystem backends land.

use parallax::gpui::{
    Autocapitalize, FontWeight, InteractiveElement, Subscription, TextInputAction,
    TextInputConfiguration,
};
use parallax::prelude::*;
use parallax::widgets::text_field::{TextField, TextFieldEvent};
use parallax::widgets::{AppBar, ScrollView, SegmentItem, SegmentedControl};
use sheetah_model::frontend::{
    self, ColorMode, Command, InlineStyle, InputMode, MarkdownLineKind, MemoryNotesSession,
    MemorySession, PaletteEntry, TableId, TableSummary, looks_like_markdown,
    render_markdown_cached, spreadsheet_column_name,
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

/// Maximum remembered recently-run palette commands (the LRU cache size).
const RECENT_LIMIT: usize = 5;

/// Record a palette entry id as most-recently used, evicting beyond the cap.
fn record_recent(recent: &mut Vec<&'static str>, id: &'static str) {
    recent.retain(|existing| *existing != id);
    recent.insert(0, id);
    recent.truncate(RECENT_LIMIT);
}

/// Pin or unpin a palette entry id (pinned order is first-pinned first).
fn toggle_pin(pinned: &mut Vec<&'static str>, id: &'static str) {
    if let Some(ix) = pinned.iter().position(|existing| *existing == id) {
        pinned.remove(ix);
    } else {
        pinned.push(id);
    }
}

/// Order palette entries for display with an empty query: pinned first (in
/// pin order), then recent (MRU first), then the rest in session order.
fn ordered_entry_indexes(entries: &[PaletteEntry], pinned: &[&str], recent: &[&str]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut seen = vec![false; entries.len()];
    for id in pinned.iter().chain(recent.iter()) {
        if let Some(ix) = entries.iter().position(|entry| entry.id == *id)
            && !seen[ix]
        {
            seen[ix] = true;
            out.push(ix);
        }
    }
    for (ix, is_seen) in seen.iter().enumerate() {
        if !is_seen {
            out.push(ix);
        }
    }
    out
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

/// Autosave one cell-field change: replace the draft and commit it through
/// the session in one step (no Save button). A programmatic echo of the
/// already-displayed value is skipped.
fn autosave_cell(session: &MemorySession, text: &str) {
    let state = session.state();
    let displayed = state.displayed_cell(state.selected_column(), state.selected_row());
    if displayed == text && state.input_mode() != InputMode::Editing {
        return;
    }
    replace_draft(session, text);
    if let Err(error) = pollster::block_on(session.commit_edit()) {
        log::error!("cell autosave failed: {error}");
    }
}

/// Autosave one note-field change: start editing if needed, replace the
/// draft, and commit it. Echoes of the displayed source are skipped.
fn autosave_note(notes: &MemoryNotesSession, text: &str) {
    let state = notes.state();
    if text == state.displayed_source() {
        return;
    }
    if !state.editing {
        notes.start_edit();
    }
    notes.set_draft(text.to_string());
    if let Err(error) = pollster::block_on(notes.commit_edit()) {
        log::error!("note autosave failed: {error}");
    }
}

/// Open the session command palette (the Android entry point: the app-bar
/// Commands button, since there is no keyboard shortcut harness here).
fn open_palette(session: &MemorySession) {
    dispatch(session, Command::BeginCommandPalette);
}

/// Replace the palette query with the field's text via its char-level API.
fn sync_palette_query(session: &MemorySession, text: &str) {
    let Some(palette) = session.state().command_palette else {
        return;
    };
    for _ in palette.query.chars() {
        session.pop_palette_char();
    }
    for ch in text.chars() {
        session.push_palette_char(ch);
    }
}

/// Choose palette entry `ix` and run it (`Commit` executes the selection).
fn run_palette_entry(session: &MemorySession, ix: usize) {
    session.select_palette_entry(ix);
    dispatch(session, Command::Commit);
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

/// Replace one line (0-based) of `source`, preserving a trailing newline.
/// Out-of-range indexes return the source unchanged.
fn replace_line(source: &str, ix: usize, text: &str) -> String {
    let mut lines: Vec<&str> = source.lines().collect();
    if ix >= lines.len() {
        return source.to_string();
    }
    lines[ix] = text;
    let mut out = lines.join("\n");
    if source.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Split line `ix` at byte caret `caret`, returning the new source and the
/// new line's index. The trailing-newline shape of the source is preserved.
fn split_at_caret(source: &str, ix: usize, caret: usize) -> Option<(String, usize)> {
    let mut lines: Vec<String> = source.lines().map(|l| l.to_string()).collect();
    let line = lines.get(ix)?;
    let caret = caret.min(line.len());
    let caret = line.floor_char_boundary(caret);
    let second = line[caret..].to_string();
    lines[ix] = line[..caret].to_string();
    lines.insert(ix + 1, second);
    let mut out = lines.join("\n");
    if source.ends_with('\n') {
        out.push('\n');
    }
    Some((out, ix + 1))
}

/// Merge line `ix` into the previous line (backspace at column 0), returning
/// the new source and the caret byte offset at the junction.
fn merge_previous_line(source: &str, ix: usize) -> Option<(String, usize)> {
    if ix == 0 {
        return None;
    }
    let mut lines: Vec<String> = source.lines().map(|l| l.to_string()).collect();
    let current = lines.get(ix)?.clone();
    let caret = lines[ix - 1].len();
    lines[ix - 1].push_str(&current);
    lines.remove(ix);
    let mut out = lines.join("\n");
    if source.ends_with('\n') {
        out.push('\n');
    }
    Some((out, caret))
}

/// Collapse a field's selection to a caret at byte offset `caret`. (The
/// `Selection` type itself lives in `parallax_ext` and is not re-exported
/// at the gpui root, so mutate a copy of the field's current selection.)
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

/// Delete the selection, or the character before the caret, in `field`.
/// (Delegation target for fields whose backspace our action intercepted.)
fn delete_before_caret(field: &Entity<TextField>, window: &mut Window, cx: &mut Context<Demo>) {
    field.update(cx, |field, cx| {
        let text = field.text().to_string();
        let selection = field.selection();
        let (start, end) = if selection.base != selection.extent {
            (
                selection.base.min(selection.extent),
                selection.base.max(selection.extent),
            )
        } else {
            let caret = selection.extent;
            if caret == 0 {
                return;
            }
            let prev = text[..caret]
                .char_indices()
                .last()
                .map(|(byte_ix, _)| byte_ix)
                .unwrap_or(0);
            (prev, caret)
        };
        let mut new_text = text.clone();
        new_text.replace_range(start..end, "");
        field.set_text(&new_text, window, cx);
        set_caret(field, start, window, cx);
    });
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

/// Character and line counts for the notes footer (not bytes).
fn note_counts(text: &str) -> (usize, usize) {
    (text.chars().count(), text.lines().count())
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
/// Returns false for missing sources, existing targets, or moving a
/// directory into itself.
fn move_path_under_dir(
    files: &mut [TreeFile],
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
    if files.iter().any(|f| f.path == target) {
        return false;
    }
    rename_path_prefix(files, from, &target)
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
fn rename_note_to(notes: &MemoryNotesSession, new_name: &str) -> Option<String> {
    if pollster::block_on(notes.rename_note(new_name)).is_err() {
        return None;
    }
    notes.state().selected.map(|id| id.as_str().to_string())
}

/// Rename a table (identity preserved) through the session rename form API.
fn rename_sheet_to(session: &MemorySession, id: TableId, new_name: &str) {
    if pollster::block_on(session.select_table(id)).is_err() {
        return;
    }
    session.begin_rename();
    replace_rename_draft(session, new_name);
    if let Err(error) = pollster::block_on(session.commit_rename()) {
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
                content: Some(source),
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
            content: Some(sheet_csv(session)),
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
        Pane::Sheet(id) => tables
            .iter()
            .find(|t| t.id == *id)
            .map(|t| t.name.clone())
            .unwrap_or_else(|| "Sheet".to_string()),
        Pane::File(_) => "File".to_string(),
        Pane::Settings => "Settings".to_string(),
    }
}

fn pane_icon(pane: &Pane) -> &'static str {
    match pane {
        Pane::Note(_) => "▤",
        Pane::Sheet(_) => "▦",
        Pane::File(_) => "▥",
        Pane::Settings => "⚙",
    }
}

/// Open `pane` as a tab, or activate its existing tab if it is already open.
/// Returns the activated index.
fn open_or_activate_tab(tabs: &mut Vec<Pane>, active: &mut usize, pane: Pane) -> usize {
    if let Some(ix) = tabs.iter().position(|p| p == &pane) {
        *active = ix;
    } else {
        tabs.push(pane);
        *active = tabs.len() - 1;
    }
    *active
}

/// Close the tab at `ix`, keeping `active` pointing at a sensible tab.
fn close_tab(tabs: &mut Vec<Pane>, active: &mut usize, ix: usize) {
    if ix >= tabs.len() {
        return;
    }
    tabs.remove(ix);
    if tabs.is_empty() {
        *active = 0;
    } else if ix < *active {
        *active -= 1;
    } else if ix == *active {
        *active = ix.min(tabs.len() - 1);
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
    /// Open documents (notes, tables, files) plus the Settings pane. Tabs
    /// are documents, not modes.
    tabs: Vec<Pane>,
    active_tab: usize,
    /// The autohide side menu (file/table switcher) is open.
    show_menu: bool,
    /// The note line currently being edited as raw Markdown; every other
    /// line renders. `None` = fully rendered, scrollable note.
    editing_line: Option<usize>,
    line_field: Entity<TextField>,
    /// (text, caret byte offset) to seed into the line field at next render.
    pending_line_seed: Option<(String, usize)>,
    cell_field: Entity<TextField>,
    rename_field: Entity<TextField>,
    column_field: Entity<TextField>,
    palette_field: Entity<TextField>,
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
    /// Which text field currently has IME focus (for key-action delegation).
    focused_field: Option<FieldKind>,
    /// Set when a palette run opened the rename/column form; consumed in
    /// `render` (which has the window needed to seed the field).
    seed_rename_field: bool,
    seed_column_field: bool,
    /// Palette LRU: recently run entry ids, most-recent first (capped).
    recent_commands: Vec<&'static str>,
    /// Palette pins, in pin order; always listed before recent entries.
    pinned_commands: Vec<&'static str>,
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
        let line_field = cx.new(|cx| {
            TextField::new("note-line", cx).configuration(ime_configuration(FieldKind::Note))
        });
        let cell_field = cx
            .new(|cx| TextField::new("cell", cx).configuration(ime_configuration(FieldKind::Cell)));
        let rename_field = cx.new(|cx| {
            TextField::new("rename", cx).configuration(ime_configuration(FieldKind::Rename))
        });
        let column_field = cx.new(|cx| {
            TextField::new("column", cx).configuration(ime_configuration(FieldKind::Column))
        });
        let palette_field = cx.new(|cx| {
            TextField::new("palette", cx).configuration(ime_configuration(FieldKind::Palette))
        });
        let new_folder_field = cx.new(|cx| {
            TextField::new("new-folder", cx).configuration(ime_configuration(FieldKind::NewFolder))
        });
        let tree_rename_field = cx.new(|cx| {
            TextField::new("tree-rename", cx)
                .configuration(ime_configuration(FieldKind::TreeRename))
        });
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
let session = frontend::memory();
```

## Notes

Notes are Markdown, so headings, **bold**, *italic*, `code`,
[links](https://example.com) and lists all render.

1. open a note from the side menu
2. tap a line to edit it as raw Markdown
3. drag to scroll
",
            ),
        ] {
            pollster::block_on(notes.create_note(id, source)).expect("seed a note");
        }
        pollster::block_on(notes.select_note_by_name("inbox")).expect("select the first note");
        let session = frontend::memory();
        pollster::block_on(session.open()).expect("open the in-memory session");
        let files = load_tree_files(&notes, &session);
        let tree = tree_from_files(&files);

        let notes_state = notes.state();
        let first_note = notes_state
            .selected
            .as_ref()
            .map(|id| id.as_str().to_string())
            .or_else(|| {
                notes_state
                    .notes
                    .first()
                    .map(|summary| summary.id.as_str().to_string())
            })
            .unwrap_or_else(|| "inbox".to_string());
        let first_sheet = session
            .state()
            .table_id
            .expect("the memory session seeds a first table");
        let mut demo = Self {
            tabs: vec![Pane::Note(first_note), Pane::Sheet(first_sheet)],
            active_tab: 0,
            show_menu: false,
            editing_line: None,
            line_field,
            pending_line_seed: None,
            cell_field,
            rename_field,
            column_field,
            palette_field,
            new_folder_field,
            files,
            extra_dirs: Vec::new(),
            moved_files: Vec::new(),
            show_new_folder: false,
            move_from: None,
            tree_rename_field,
            show_rename_form: false,
            rename_target: None,
            selected_entry: None,
            focused_field: None,
            seed_rename_field: false,
            seed_column_field: false,
            recent_commands: Vec::new(),
            pinned_commands: Vec::new(),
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
            &demo.line_field,
            |this, field, event: &TextFieldEvent, cx| {
                // The tapped line edits as raw Markdown and autosaves on
                // every change; submitting the line returns it to rendered.
                match event {
                    TextFieldEvent::Change => {
                        this.focused_field = Some(FieldKind::Note);
                        let text = field.read(cx).text().to_string();
                        if let Some(ix) = this.editing_line {
                            let source = this.notes.state().displayed_source().to_string();
                            autosave_note(&this.notes, &replace_line(&source, ix, &text));
                        }
                        cx.notify();
                    }
                    TextFieldEvent::Focus => this.focused_field = Some(FieldKind::Note),
                    TextFieldEvent::Blur => {
                        if this.focused_field == Some(FieldKind::Note) {
                            this.focused_field = None;
                        }
                    }
                    TextFieldEvent::Submit => {
                        // Enter splits the line at the caret and edits the new line.
                        if let Some(ix) = this.editing_line {
                            let caret = this.line_field.read(cx).selection().extent;
                            let source = this.notes.state().displayed_source().to_string();
                            if let Some((new_source, new_ix)) = split_at_caret(&source, ix, caret) {
                                autosave_note(&this.notes, &new_source);
                                let new_line =
                                    new_source.lines().nth(new_ix).unwrap_or("").to_string();
                                this.editing_line = Some(new_ix);
                                this.pending_line_seed = Some((new_line, 0));
                            }
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        );
        let cell_sub = cx.subscribe(
            &demo.cell_field,
            |this, field, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Focus => this.focused_field = Some(FieldKind::Cell),
                TextFieldEvent::Blur => {
                    if this.focused_field == Some(FieldKind::Cell) {
                        this.focused_field = None;
                    }
                }
                TextFieldEvent::Change | TextFieldEvent::Submit => {
                    let text = field.read(cx).text().to_string();
                    autosave_cell(&this.session, &text);
                    cx.notify();
                }
                _ => {}
            },
        );
        let rename_sub =
            cx.subscribe(
                &demo.rename_field,
                |this, _, event: &TextFieldEvent, cx| match event {
                    TextFieldEvent::Focus => this.focused_field = Some(FieldKind::Rename),
                    TextFieldEvent::Blur => {
                        if this.focused_field == Some(FieldKind::Rename) {
                            this.focused_field = None;
                        }
                    }
                    TextFieldEvent::Submit => this.commit_table_rename(cx),
                    _ => {}
                },
            );
        let column_sub =
            cx.subscribe(
                &demo.column_field,
                |this, _, event: &TextFieldEvent, cx| match event {
                    TextFieldEvent::Focus => this.focused_field = Some(FieldKind::Column),
                    TextFieldEvent::Blur => {
                        if this.focused_field == Some(FieldKind::Column) {
                            this.focused_field = None;
                        }
                    }
                    TextFieldEvent::Submit => this.commit_column_editor(cx),
                    _ => {}
                },
            );
        let palette_sub = cx.subscribe(
            &demo.palette_field,
            |this, field, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Change => {
                    this.focused_field = Some(FieldKind::Palette);
                    this.focused_field = Some(FieldKind::Palette);
                    let text = field.read(cx).text().to_string();
                    sync_palette_query(&this.session, &text);
                    cx.notify();
                }
                TextFieldEvent::Submit => {
                    let selected = this
                        .session
                        .state()
                        .command_palette
                        .as_ref()
                        .map(|palette| palette.selected)
                        .unwrap_or(0);
                    this.run_palette_ix(selected, cx);
                }
                TextFieldEvent::Focus => this.focused_field = Some(FieldKind::Palette),
                TextFieldEvent::Blur => {
                    if this.focused_field == Some(FieldKind::Palette) {
                        this.focused_field = None;
                    }
                }
                _ => {}
            },
        );
        let folder_sub = cx.subscribe(
            &demo.new_folder_field,
            |this, _, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Focus => this.focused_field = Some(FieldKind::NewFolder),
                TextFieldEvent::Blur => {
                    if this.focused_field == Some(FieldKind::NewFolder) {
                        this.focused_field = None;
                    }
                }
                TextFieldEvent::Submit => this.create_folder_from_field(cx),
                _ => {}
            },
        );
        let tree_rename_sub = cx.subscribe(
            &demo.tree_rename_field,
            |this, _, event: &TextFieldEvent, cx| match event {
                TextFieldEvent::Focus => this.focused_field = Some(FieldKind::TreeRename),
                TextFieldEvent::Blur => {
                    if this.focused_field == Some(FieldKind::TreeRename) {
                        this.focused_field = None;
                    }
                }
                TextFieldEvent::Submit => this.apply_tree_rename(cx),
                _ => {}
            },
        );
        demo._subs = vec![
            note_sub,
            cell_sub,
            rename_sub,
            column_sub,
            palette_sub,
            folder_sub,
            tree_rename_sub,
        ];
        demo
    }

    /// Seed the text fields; needs a window, so it runs after the view exists.
    fn init(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Activate the tab at `ix`, applying its document's selection side
    /// effects (note refresh + select, or table select) and field syncs.
    fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = ix;
        match self.tabs.get(ix).cloned() {
            Some(Pane::Note(name)) => {
                let _ = pollster::block_on(self.notes.refresh());
                if let Err(error) = pollster::block_on(self.notes.select_note_by_name(&name)) {
                    log::error!("select note {name} failed: {error}");
                }
                self.editing_line = None;
            }
            Some(Pane::Sheet(id)) => {
                if let Err(error) = pollster::block_on(self.session.select_table(id)) {
                    log::error!("select table failed: {error}");
                }
                self.sync_cell_field(window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn open_tab(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        let ix = open_or_activate_tab(&mut self.tabs, &mut self.active_tab, pane);
        self.activate_tab(ix, window, cx);
    }

    fn close_tab_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        close_tab(&mut self.tabs, &mut self.active_tab, ix);
        if self.tabs.is_empty() {
            // Keep one pane on screen: reopen the first note.
            let first = self
                .notes
                .state()
                .notes
                .first()
                .map(|summary| summary.id.as_str().to_string())
                .unwrap_or_else(|| "inbox".to_string());
            self.tabs.push(Pane::Note(first));
            self.active_tab = 0;
        }
        let active = self.active_tab;
        self.activate_tab(active, window, cx);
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

    /// Run palette entry `ix`, remembering it in the recent-commands LRU.
    fn run_palette_ix(&mut self, ix: usize, cx: &mut Context<Self>) {
        let id = self
            .session
            .state()
            .command_palette
            .as_ref()
            .and_then(|palette| palette.entries.get(ix))
            .map(|entry| entry.id);
        run_palette_entry(&self.session, ix);
        if let Some(id) = id {
            record_recent(&mut self.recent_commands, id);
        }
        self.finish_palette_run(cx);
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

    /// Reload tree entries from the live sessions (new notes/tables appear),
    /// reapplying presentation moves for files that still exist.
    fn refresh_tree(&mut self) {
        let mut files = load_tree_files(&self.notes, &self.session);
        for (from, to) in &self.moved_files {
            rewrite_path_prefix(&mut files, from, to);
        }
        self.files = files;
        self.rebuild_tree();
    }

    /// The workspace path of the currently selected tree entry, if any.
    fn selected_entry_path(&self) -> Option<std::path::PathBuf> {
        let entry = self.selected_entry.as_ref()?;
        Some(std::path::PathBuf::from(
            path_label(&self.tree, entry).replace(" / ", "/"),
        ))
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
        match target {
            RenameTarget::Note(old) => {
                let _ = pollster::block_on(self.notes.select_note_by_name(&old));
                if let Some(new_slug) = sanitized_file_name(&text)
                    && let Some(slug) = rename_note_to(&self.notes, &new_slug)
                {
                    for pane in self.tabs.iter_mut() {
                        if let Pane::Note(name) = pane
                            && *name == old
                        {
                            *name = slug.clone();
                        }
                    }
                }
                self.refresh_tree();
            }
            RenameTarget::Sheet(old) => {
                let id = self
                    .session
                    .state()
                    .tables
                    .iter()
                    .find(|table| table.name == old)
                    .map(|table| table.id);
                if let (Some(id), Some(new_name)) = (id, sanitized_file_name(&text)) {
                    rename_sheet_to(&self.session, id, &new_name);
                }
                self.refresh_tree();
            }
            RenameTarget::Directory(path) | RenameTarget::File(path) => {
                if let Some(new_name) = sanitized_file_name(&text) {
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
        self.refresh_tree();
        let state = self.session.state();
        if state.renaming {
            self.seed_rename_field = true;
        }
        if state.column_editor.is_some() {
            self.seed_column_field = true;
        }
        if (state.renaming || state.column_editor.is_some())
            && let Some(id) = state.table_id
            && let Some(ix) = self
                .tabs
                .iter()
                .position(|p| matches!(p, Pane::Sheet(t) if *t == id))
        {
            self.active_tab = ix;
        }
        cx.notify();
    }

    /// Show the selected cell's value in the editing field.
    fn sync_cell_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.session.state();
        let text = state.displayed_cell(state.selected_column(), state.selected_row());
        self.cell_field
            .update(cx, |field, cx| field.set_text(text, window, cx));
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
        self.refresh_tree();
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
        self.refresh_tree();
        cx.notify();
    }

    /// Renders the selected note with sheetah-model's Markdown document.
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
        let source = state.displayed_source().to_string();
        let (chars, line_count) = note_counts(&source);
        // Inline rendering: every line renders as Markdown filling the pane;
        // the tapped line (the cursor's line) edits as raw source instead.
        // No separate edit/preview modes.
        let editing = self.editing_line;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (ix, line) in source.lines().enumerate() {
            let height = px(line_row_height(line));
            if editing == Some(ix) {
                // Same height as the rendered row, field centred in it with
                // a small negative left margin cancelling the field box's
                // border+padding so text does not jump sideways.
                rows.push(
                    div()
                        .h(height)
                        .flex()
                        .items_center()
                        .child(div().flex_1().ml(px(-16.)).child(self.line_field.clone()))
                        .into_any_element(),
                );
            } else {
                let raw = line.to_string();
                rows.push(
                    div()
                        .min_h(height)
                        .flex()
                        .items_center()
                        .child(self.markdown_view(line, cx))
                        .id(ElementId::named_usize("note-line", ix))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.begin_line_edit(ix, &raw, window, cx)
                        }))
                        .into_any_element(),
                );
            }
        }
        if source.is_empty() {
            rows.push(
                div()
                    .min_h(px(line_row_height("")))
                    .child(div().text_sm().child("Tap to start writing."))
                    .id(ElementId::named_usize("note-line", 0))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.begin_line_edit(0, "", window, cx)),
                    )
                    .into_any_element(),
            );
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .child(format!("{chars} chars · {line_count} lines")),
                    )
                    .child(
                        Button::new("new-note")
                            .child("New")
                            .on_click(cx.listener(|this, _, window, cx| this.new_note(window, cx))),
                    ),
            )
            .into_any_element()
    }

    /// Start editing note line `ix` as raw Markdown (tap a rendered line).
    fn begin_line_edit(
        &mut self,
        ix: usize,
        line: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_line = Some(ix);
        // The Focus event may not fire for a field focused before its first
        // render, so record focus explicitly here.
        self.focused_field = Some(FieldKind::Note);
        self.line_field.update(cx, |field, cx| {
            field.set_text(line, window, cx);
            field.focus(window, cx);
        });
        cx.notify();
    }

    /// Move raw-line editing to another line, keeping the caret column.
    fn move_line_edit(
        &mut self,
        to_ix: usize,
        caret: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.notes.state().displayed_source().to_string();
        let Some(line) = source.lines().nth(to_ix).map(|l| l.to_string()) else {
            return;
        };
        self.editing_line = Some(to_ix);
        self.line_field.update(cx, |field, cx| {
            field.set_text(&line, window, cx);
            set_caret(field, caret.min(line.len()), window, cx);
            field.focus(window, cx);
        });
        cx.notify();
    }

    /// Key handling while a line is being edited: backspace at column 0
    /// merges into the previous line; Up/Down move between lines.
    /// The entity for the currently focused field kind, if any.
    fn focused_field_entity(&self) -> Option<Entity<TextField>> {
        match self.focused_field? {
            FieldKind::Note => Some(self.line_field.clone()),
            FieldKind::Cell => Some(self.cell_field.clone()),
            FieldKind::Rename => Some(self.rename_field.clone()),
            FieldKind::Column => Some(self.column_field.clone()),
            FieldKind::Palette => Some(self.palette_field.clone()),
            FieldKind::NewFolder => Some(self.new_folder_field.clone()),
            FieldKind::TreeRename => Some(self.tree_rename_field.clone()),
        }
    }

    /// Backspace action (bound in the TextField context by `launch`): at a
    /// note line's start with no selection, merge into the previous line;
    /// everywhere else, delete before the caret in the focused field.
    fn handle_line_backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focused_field == Some(FieldKind::Note)
            && let Some(ix) = self.editing_line
        {
            let selection = self.line_field.read(cx).selection();
            if selection.base == selection.extent && selection.extent == 0 && ix > 0 {
                let source = self.notes.state().displayed_source().to_string();
                if let Some((new_source, junction)) = merge_previous_line(&source, ix) {
                    autosave_note(&self.notes, &new_source);
                    self.editing_line = Some(ix - 1);
                    let merged = new_source.lines().nth(ix - 1).unwrap_or("").to_string();
                    self.line_field.update(cx, |field, cx| {
                        field.set_text(&merged, window, cx);
                        set_caret(field, junction, window, cx);
                        field.focus(window, cx);
                    });
                    cx.notify();
                    return;
                }
            }
        }
        if let Some(field) = self.focused_field_entity() {
            delete_before_caret(&field, window, cx);
            cx.notify();
        }
    }

    /// Up/Down actions: move between note lines while editing one;
    /// otherwise caret to field start/end on the focused field.
    fn handle_line_vertical(
        &mut self,
        direction: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focused_field == Some(FieldKind::Note)
            && let Some(ix) = self.editing_line
        {
            let caret = self.line_field.read(cx).selection().extent;
            let target = ix as i32 + direction;
            let count = self.notes.state().displayed_source().lines().count();
            if target >= 0 && (target as usize) < count {
                self.move_line_edit(target as usize, caret, window, cx);
            }
            return;
        }
        if let Some(field) = self.focused_field_entity() {
            field.update(cx, |field, cx| {
                let caret = if direction < 0 { 0 } else { field.text().len() };
                set_caret(field, caret, window, cx);
            });
            cx.notify();
        }
    }

    /// Create a note and show it in the editor.
    fn new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.notes.state().notes.len();
        let name = format!("note-{}", count + 1);
        if let Err(error) = pollster::block_on(self.notes.create_note(&name, "# New note\n\n")) {
            log::error!("new note failed: {error}");
        }
        self.refresh_tree();
        self.open_tab(Pane::Note(name), window, cx);
    }

    /// Command palette panel: query field plus the ranked entries. Tapping
    /// an entry selects and runs it; typing filters via the session.
    fn palette_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(palette) = self.session.state().command_palette else {
            return div().into_any_element();
        };
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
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
        let mut rows: Vec<AnyElement> = Vec::new();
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
            let is_pinned = self.pinned_commands.contains(&id);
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
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_b_1()
            .border_color(cx.theme().colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(self.palette_field.clone()))
                    .child(
                        Button::new("palette-close")
                            .child(glyph("✕"))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                dispatch(&this.session, Command::Cancel);
                                cx.notify();
                            })),
                    ),
            )
            .children(rows)
            .into_any_element()
    }

    /// Document tab strip: one chip per open note/table/file plus Settings.
    /// The title half activates the tab; the ✕ half closes it.
    fn tab_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let tables = self.session.state().tables.clone();
        let active = self.active_tab;
        let primary = cx.theme().colors.primary;
        let primary_foreground = cx.theme().colors.primary_foreground;
        let mut chips: Vec<AnyElement> = Vec::new();
        for (ix, pane) in self.tabs.iter().enumerate() {
            let title = div()
                .flex()
                .items_center()
                .gap_1()
                .child(glyph(pane_icon(pane)))
                .child(div().text_sm().child(pane_title(pane, &tables)))
                .id(ElementId::named_usize("tab", ix))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.activate_tab(ix, window, cx)),
                );
            let close = div()
                .text_sm()
                .child("✕")
                .id(ElementId::named_usize("tab-close", ix))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.close_tab_at(ix, window, cx)),
                );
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
                    .child(close)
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
                let rename_path = path.clone();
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
                    .child(
                        div()
                            .text_sm()
                            .px_2()
                            .py_1()
                            .child("✎")
                            .id(ElementId::named_usize("tree-rename", ix))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                let label = path_label(&this.tree, &rename_path);
                                let target = rename_target_for_label(&label);
                                let seed = match &target {
                                    RenameTarget::Note(name) | RenameTarget::Sheet(name) => {
                                        name.clone()
                                    }
                                    RenameTarget::Directory(p) | RenameTarget::File(p) => p
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_default(),
                                };
                                this.rename_target = Some(target);
                                this.show_rename_form = true;
                                this.tree_rename_field
                                    .update(cx, |field, cx| field.set_text(&seed, window, cx));
                                cx.notify();
                            })),
                    )
                    .id(ElementId::named_usize("tree", ix))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected_entry = Some(path.clone());
                        let was_dir = node_mut(&mut this.tree, &path).content.is_none();
                        if was_dir && this.move_from.is_some() {
                            let from = this.move_from.take().expect("move source checked");
                            let label = path_label(&this.tree, &path).replace(" / ", "/");
                            let dest_dir = std::path::PathBuf::from(label);
                            if move_path_under_dir(&mut this.files, &from, &dest_dir) {
                                if let Some(name) = from.file_name() {
                                    this.moved_files.push((from.clone(), dest_dir.join(name)));
                                }
                                this.rebuild_tree();
                            }
                            cx.notify();
                            return;
                        }
                        if let Some((_, content)) = activate_node(node_mut(&mut this.tree, &path)) {
                            let label = path_label(&this.tree, &path);
                            this.selected = Some(SelectedFile {
                                path: path.clone(),
                                content,
                            });
                            match activation_for_label(&label) {
                                TreeActivation::Note(name) => {
                                    this.open_tab(Pane::Note(name), window, cx)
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
                                        this.open_tab(Pane::Sheet(id), window, cx);
                                    }
                                }
                                TreeActivation::File => {
                                    this.open_tab(Pane::File(path.clone()), window, cx)
                                }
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
                            .child(div().text_sm().child("Settings"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_tab(Pane::Settings, window, cx);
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
            .child(div().h(px(1.)).bg(cx.theme().colors.border))
            .when(self.move_from.is_some(), |menu| {
                menu.child(
                    div()
                        .text_sm()
                        .child("Tap a folder to move the file there."),
                )
            })
            .when(self.show_new_folder, |menu| {
                menu.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().child(self.new_folder_field.clone()))
                        .child(
                            Button::new("folder-create")
                                .variant(ButtonVariant::Primary)
                                .child("Create")
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.create_folder_from_field(cx)
                                })),
                        )
                        .child(Button::new("folder-cancel").child(glyph("✕")).on_click(
                            cx.listener(|this, _, _window, cx| {
                                this.show_new_folder = false;
                                cx.notify();
                            }),
                        )),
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
                            .child("+ Folder")
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.show_new_folder = !this.show_new_folder;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("move-file")
                            .child(if self.move_from.is_some() {
                                "Cancel move"
                            } else {
                                "Move"
                            })
                            .on_click(cx.listener(|this, _, _window, cx| {
                                if this.move_from.is_some() {
                                    this.move_from = None;
                                } else if let Some(path) = this.selected_entry_path() {
                                    this.move_from = Some(path);
                                }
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

        // Reachability: the grid fills the screen; every control sits in a
        // bottom stack (rename/delete form, structure commands, selection
        // pad, cell field, status) so thumbs never travel to the top.
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(header)
            .children(editor_row)
            .child(
                ScrollView::new("grid-scroll")
                    .flex_1()
                    .min_h_0()
                    .child(div().children(rows)),
            )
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

impl Render for Demo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.seed_rename_field {
            self.seed_rename_field = false;
            let draft = self.session.state().rename_draft;
            self.rename_field
                .update(cx, |field, cx| field.set_text(&draft, window, cx));
        }
        if self.seed_column_field {
            self.seed_column_field = false;
            if let Some(editor) = self.session.state().column_editor {
                self.column_field
                    .update(cx, |field, cx| field.set_text(&editor.name, window, cx));
            }
        }
        if let Some((text, caret)) = self.pending_line_seed.take() {
            self.line_field.update(cx, |field, cx| {
                field.set_text(&text, window, cx);
                set_caret(field, caret, window, cx);
                field.focus(window, cx);
            });
        }
        let colors = cx.theme().colors;
        let content = match self.tabs.get(self.active_tab) {
            Some(Pane::Note(_)) => self.notes_tab(cx),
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
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.background)
            .text_color(colors.foreground)
            .on_action(
                cx.listener(|this: &mut Self, _action: &LineBackspace, window, cx| {
                    this.handle_line_backspace(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _action: &LineUp, window, cx| {
                    this.handle_line_vertical(-1, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this: &mut Self, _action: &LineDown, window, cx| {
                    this.handle_line_vertical(1, window, cx);
                }),
            )
            .child(
                AppBar::new("app-bar")
                    .title("Sheetah")
                    .safe_area(true)
                    .leading(Button::new("menu").child(glyph("☰")).on_click(cx.listener(
                        |this, _, _window, cx| {
                            if !this.show_menu {
                                this.refresh_tree();
                            }
                            this.show_menu = !this.show_menu;
                            cx.notify();
                        },
                    )))
                    .action(
                        Button::new("palette")
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(glyph("⌘"))
                                    .child(div().text_sm().child("Commands")),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                open_palette(&this.session);
                                this.palette_field
                                    .update(cx, |field, cx| field.set_text("", window, cx));
                                cx.notify();
                            })),
                    ),
            )
            .child(self.palette_panel(cx))
            .child(tab_strip)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .children(drawer)
                    .child(div().flex_1().min_h_0().child(content)),
            )
    }
}

parallax::gpui::actions!(sheetah_parallax, [LineBackspace, LineUp, LineDown]);

pub fn launch(cx: &mut App) {
    parallax::widgets::init(cx);
    // The widgets bind backspace/up/down for their fields in the TextField
    // context; binding the same keys again afterwards wins dispatch within
    // that context (verified on device). The Demo view's action handlers
    // then decide: at a note line's start, backspace merges into the
    // previous line and Up/Down move between lines; everywhere else the
    // handlers delegate to plain caret deletion / home/end movement.
    cx.bind_keys([
        parallax::gpui::KeyBinding::new("backspace", LineBackspace, Some("TextField")),
        parallax::gpui::KeyBinding::new("up", LineUp, Some("TextField")),
        parallax::gpui::KeyBinding::new("down", LineDown, Some("TextField")),
    ]);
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
        let notes = frontend::memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("inbox", "# Real inbox\n\nLoaded.")).expect("create");
        let sheet = session();
        let files = load_tree_files(&notes, &sheet);
        let inbox = files
            .iter()
            .find(|f| f.path == std::path::Path::new("notes/inbox.md"))
            .expect("inbox listed by the loader");
        assert_eq!(inbox.content.as_deref(), Some("# Real inbox\n\nLoaded."));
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
    fn opening_a_document_twice_activates_its_existing_tab() {
        let mut tabs = vec![Pane::Note("inbox".to_string())];
        let mut active = 0;
        assert_eq!(
            open_or_activate_tab(&mut tabs, &mut active, Pane::Settings),
            1
        );
        assert_eq!(
            open_or_activate_tab(&mut tabs, &mut active, Pane::Note("inbox".to_string())),
            0
        );
        assert_eq!(tabs.len(), 2, "no duplicate tab for an open document");
        assert_eq!(active, 0);
    }

    #[test]
    fn closing_the_active_tab_activates_its_neighbour() {
        let mut tabs = vec![
            Pane::Note("inbox".to_string()),
            Pane::Settings,
            Pane::Note("ideas".to_string()),
        ];
        let mut active = 1;
        close_tab(&mut tabs, &mut active, 1);
        assert_eq!(tabs.len(), 2);
        assert_eq!(active, 1, "the next tab slides into the active slot");
        close_tab(&mut tabs, &mut active, 0);
        assert_eq!(active, 0);
    }

    #[test]
    fn pane_titles_and_icons_name_the_document_not_a_mode() {
        assert_eq!(pane_title(&Pane::Note("inbox".to_string()), &[]), "inbox");
        assert_eq!(pane_title(&Pane::Settings, &[]), "Settings");
        assert_ne!(
            pane_icon(&Pane::Note("inbox".to_string())),
            pane_icon(&Pane::Settings)
        );
        assert_ne!(pane_icon(&Pane::Settings), pane_icon(&Pane::File(vec![0])));
    }

    #[test]
    fn unicode_text_from_an_ime_commits_through_the_draft_api() {
        // Swipe typing, speech-to-text and non-English IMEs deliver composed
        // Unicode text; the draft API is char-based, never byte-based.
        let session = session();
        session.select_cell(0, 0);
        replace_draft(&session, "héllo 🌍");
        pollster::block_on(session.commit_edit()).expect("commit unicode");
        assert_eq!(session.state().displayed_cell(0, 0), "héllo 🌍");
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
    fn autosaving_a_cell_commits_without_a_save_step() {
        let session = session();
        session.select_cell(0, 0);
        autosave_cell(&session, "42");
        assert_eq!(session.state().displayed_cell(0, 0), "42");
    }

    #[test]
    fn autosaving_a_note_commits_without_a_save_step() {
        let notes = frontend::memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("n1", "hello")).expect("create");
        pollster::block_on(notes.select_note_by_name("n1")).expect("select");
        autosave_note(&notes, "hello world");
        assert_eq!(notes.state().source, "hello world");
    }

    #[test]
    fn running_a_palette_entry_executes_its_command() {
        let session = session();
        open_palette(&session);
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
        run_palette_entry(&session, ix);
        assert_eq!(session.state().cells.len(), before + 1);
        assert!(
            session.state().command_palette.is_none(),
            "palette closes after running"
        );
    }

    #[test]
    fn palette_rename_entry_opens_the_rename_form_state() {
        let session = session();
        open_palette(&session);
        let ix = session
            .state()
            .command_palette
            .as_ref()
            .expect("palette open")
            .entries
            .iter()
            .position(|entry| entry.id == "table.rename")
            .expect("rename entry listed");
        run_palette_entry(&session, ix);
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
    fn palette_ordering_puts_pinned_then_recent_first() {
        let entries = vec![
            PaletteEntry {
                id: "table.new",
                label: "New table",
                command: Command::CreateTable,
            },
            PaletteEntry {
                id: "row.add",
                label: "Add row",
                command: Command::AddRow,
            },
            PaletteEntry {
                id: "table.save",
                label: "Save",
                command: Command::Save,
            },
            PaletteEntry {
                id: "table.rename",
                label: "Rename table",
                command: Command::BeginRename,
            },
        ];
        let ordered = ordered_entry_indexes(&entries, &["table.save"], &["row.add", "table.new"]);
        assert_eq!(
            ordered,
            [2, 1, 0, 3],
            "pinned, then recent MRU, then the rest"
        );
    }

    #[test]
    fn recent_commands_are_lru_capped_and_pinning_toggles() {
        let mut recent: Vec<&'static str> = Vec::new();
        for id in ["a", "b", "c", "d", "e", "f"] {
            record_recent(&mut recent, id);
        }
        assert_eq!(
            recent,
            ["f", "e", "d", "c", "b"],
            "oldest evicted at the cap"
        );
        record_recent(&mut recent, "c");
        assert_eq!(recent.first(), Some(&"c"), "reused command moves to front");

        let mut pinned: Vec<&'static str> = Vec::new();
        toggle_pin(&mut pinned, "row.add");
        toggle_pin(&mut pinned, "table.new");
        assert_eq!(pinned, ["row.add", "table.new"]);
        toggle_pin(&mut pinned, "row.add");
        assert_eq!(pinned, ["table.new"], "toggling a pinned command unpins it");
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
        assert!(move_path_under_dir(
            &mut files,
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
                std::path::Path::new("archive/inbox.md"),
                std::path::Path::new("archive")
            ),
            "moving onto itself is rejected"
        );
    }

    #[test]
    fn tree_reload_picks_up_notes_created_after_startup() {
        let notes = frontend::memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        let sheet = session();
        assert!(
            !load_tree_files(&notes, &sheet)
                .iter()
                .any(|f| f.path == std::path::Path::new("notes/later.md"))
        );
        pollster::block_on(notes.create_note("later", "# Later")).expect("create");
        assert!(
            load_tree_files(&notes, &sheet)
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
        assert!(move_path_under_dir(
            &mut files,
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
                std::path::Path::new("archive/sub"),
                std::path::Path::new("archive/sub/inner")
            ),
            "a directory cannot move into itself"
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
        let notes = frontend::memory_notes();
        pollster::block_on(notes.open()).expect("open the notes session");
        pollster::block_on(notes.create_note("inbox", "# Inbox")).expect("create");
        pollster::block_on(notes.select_note_by_name("inbox")).expect("select");
        let uid_before = notes.state().selected.expect("selected").uid;
        let new_slug = rename_note_to(&notes, "groceries").expect("rename");
        assert_eq!(new_slug, "groceries");
        let state = notes.state();
        assert_eq!(state.selected.expect("still selected").uid, uid_before);
        assert!(state.notes.iter().any(|n| n.id.as_str() == "groceries"));
    }

    #[test]
    fn renaming_a_sheet_through_the_shell_keeps_its_identity() {
        let sheet = session();
        let id_before = sheet.state().table_id.expect("seeded table");
        rename_sheet_to(&sheet, id_before, "Budget");
        let state = sheet.state();
        assert_eq!(state.table_id, Some(id_before));
        assert_eq!(state.active_table_name(), "Budget");
    }

    #[test]
    fn replacing_one_line_keeps_the_rest_of_the_note() {
        let source = "# Title\n\nBuy **milk**\nReply to Ellie";
        assert_eq!(
            replace_line(source, 2, "Buy oat milk"),
            "# Title\n\nBuy oat milk\nReply to Ellie"
        );
        assert_eq!(
            replace_line(source, 0, "# New"),
            "# New\n\nBuy **milk**\nReply to Ellie"
        );
        assert_eq!(
            replace_line(source, 99, "nope"),
            source,
            "out of range is unchanged"
        );
        assert_eq!(
            replace_line("a\nb\n", 1, "c"),
            "a\nc\n",
            "trailing newline preserved"
        );
    }

    #[test]
    fn splitting_a_line_at_the_caret_creates_the_next_line() {
        let (source, ix) = split_at_caret("Buy milk\nFix the build", 0, 4).expect("split");
        assert_eq!(source, "Buy \nmilk\nFix the build");
        assert_eq!(ix, 1);
        let (source, ix) = split_at_caret("abc", 0, 3).expect("split at end");
        assert_eq!(source, "abc\n");
        assert_eq!(ix, 1);
        assert_eq!(split_at_caret("abc", 9, 0), None);
    }

    #[test]
    fn merging_deletes_back_into_the_previous_line() {
        let (source, caret) = merge_previous_line("Buy milk\nFix the build", 1).expect("merge");
        assert_eq!(source, "Buy milkFix the build");
        assert_eq!(caret, 8, "caret lands at the junction");
        assert_eq!(merge_previous_line("only line", 0), None);
        let (source, caret) = merge_previous_line("a\n\nb", 1).expect("merge into empty line");
        assert_eq!(source, "a\nb");
        assert_eq!(caret, 1);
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
