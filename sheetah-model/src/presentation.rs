//! Presentation helpers shared by the graphical shells.
//!
//! The desktop (GPUI) and Android (Parallax) shells maintain the same shell
//! state — open document tabs, palette pin/recent ordering, option filtering,
//! note size counts — and render it differently. The pure logic lives here so
//! the shells cannot drift apart implementing it twice (see
//! `docs/parallax_alignment.md`); each shell supplies only its own tab/opaque
//! types and rendering.

use crate::backend::TableSummary;
use crate::command::PaletteEntry;
use crate::note::{Frontmatter, FrontmatterKey, NoteId, NoteLink, NoteSummary, normalize_note_id};
use crate::note_search::SearchHit;
use crate::notes_session::{NotesSearchMode, NotesState};
use crate::session::{ColumnEditor, SpreadsheetState, spreadsheet_column_name};
use crate::table::TableId;
use std::collections::BTreeSet;

/// Maximum remembered recently-run palette commands (the LRU cache size).
const RECENT_LIMIT: usize = 5;

/// Character and line counts for a note's displayed source (not bytes).
pub fn note_counts(text: &str) -> (usize, usize) {
    (text.chars().count(), text.lines().count())
}

/// Open tab list state rendered by frontends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tabs<T> {
    pub items: Vec<T>,
    pub active: usize,
}

impl<T> Default for Tabs<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            active: 0,
        }
    }
}

/// Command for tab-list state updates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TabCommand<T> {
    Activate(usize),
    OpenOrActivate(T),
    Close(usize),
}

impl<T: PartialEq> Tabs<T> {
    pub fn active(&self) -> Option<&T> {
        self.items.get(self.active)
    }

    pub fn dispatch(&mut self, command: TabCommand<T>) -> usize {
        match command {
            TabCommand::Activate(ix) => {
                if ix < self.items.len() {
                    self.active = ix;
                }
            }
            TabCommand::OpenOrActivate(tab) => {
                if let Some(ix) = self.items.iter().position(|p| p == &tab) {
                    self.active = ix;
                } else {
                    self.items.push(tab);
                    self.active = self.items.len() - 1;
                }
            }
            TabCommand::Close(ix) => {
                close_tab(&mut self.items, &mut self.active, ix);
            }
        }
        self.active
    }
}

/// Open `tab` in the tab list, or activate its existing tab if it is already
/// open. Returns the activated index.
pub fn open_or_activate_tab<T: PartialEq>(tabs: &mut Vec<T>, active: &mut usize, tab: T) -> usize {
    if let Some(ix) = tabs.iter().position(|p| p == &tab) {
        *active = ix;
    } else {
        tabs.push(tab);
        *active = tabs.len() - 1;
    }
    *active
}

/// Close the tab at `ix`, keeping `active` pointing at a sensible tab.
pub fn close_tab<T>(tabs: &mut Vec<T>, active: &mut usize, ix: usize) {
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

/// The tab-strip title for a table tab: the table's current name, or a generic
/// label while the session has not loaded it (or it was deleted).
pub fn table_title(tables: &[TableSummary], id: TableId) -> String {
    tables
        .iter()
        .find(|table| table.id == id)
        .map(|table| table.name.clone())
        .unwrap_or_else(|| "Sheet".to_string())
}

/// Record a palette entry id as most-recently used, evicting beyond the cap.
pub fn record_recent(recent: &mut Vec<&'static str>, id: &'static str) {
    recent.retain(|existing| *existing != id);
    recent.insert(0, id);
    recent.truncate(RECENT_LIMIT);
}

/// Pin or unpin a palette entry id (pinned order is first-pinned first).
pub fn toggle_pin(pinned: &mut Vec<&'static str>, id: &'static str) {
    if let Some(ix) = pinned.iter().position(|existing| *existing == id) {
        pinned.remove(ix);
    } else {
        pinned.push(id);
    }
}

/// Order palette entries for display with an empty query: pinned first (in
/// pin order), then recent (MRU first), then the rest in session order. Every
/// entry index appears exactly once.
pub fn ordered_entry_indexes(
    entries: &[PaletteEntry],
    pinned: &[&str],
    recent: &[&str],
) -> Vec<usize> {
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

/// Filter `options` by `query` (case-insensitive substring on the label or the
/// value), preserving order. An empty query returns every option.
pub fn filtered_options<T: Clone>(
    options: &[T],
    query: &str,
    label: impl for<'a> Fn(&'a T) -> &'a str,
    value: impl for<'a> Fn(&'a T) -> &'a str,
) -> Vec<T> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return options.to_vec();
    }
    options
        .iter()
        .filter(|option| {
            label(option).to_lowercase().contains(&q) || value(option).to_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

/// Identity of the active command step (flow, answers so far, prompt), used by
/// shells to notice when a dispatch advances a flow into a new step.
pub fn command_step_signature(state: &SpreadsheetState) -> Option<(String, usize, String)> {
    state.command_step.as_ref().map(|step| {
        (
            step.flow_id.to_string(),
            step.answers.len(),
            step.prompt.clone(),
        )
    })
}

/// Heading for the column editor panel.
pub fn column_editor_heading(state: &SpreadsheetState, editor: &ColumnEditor) -> String {
    format!("Edit column {}", state.column_name(editor.column))
}

/// Label for the column-type dropdown control: the selected kind plus the
/// open/closed caret.
pub fn column_type_dropdown_label(editor: &ColumnEditor, open: bool) -> String {
    let caret = if open { "▴" } else { "▾" };
    format!("{}  {caret}", editor.kind().label())
}

/// The selected cell's address (`A1` style) shown beside the navigation pad.
pub fn selected_cell_address(state: &SpreadsheetState) -> String {
    format!(
        "{}{}",
        spreadsheet_column_name(state.selected_column() as usize),
        state.selected_row() + 1
    )
}

/// Suggested CSV file name for exporting a table: the table name (path
/// separators flattened) plus the `.csv` suffix.
pub fn csv_file_name_for_table(name: &str) -> String {
    format!("{}.csv", name.replace('/', "-"))
}

/// The spreadsheet status line: table name and session status, plus the tag
/// filter when active and an optional caller-supplied notice (e.g. a file
/// dialog outcome) joined after an em dash.
pub fn spreadsheet_status_line(state: &SpreadsheetState, notice: Option<&str>) -> String {
    let mut line = format!("{} — {}", state.active_table_name(), state.status);
    if let Some(tag) = &state.tag_filter {
        line.push_str(&format!(" — #{tag}"));
    }
    if let Some(notice) = notice {
        line.push_str(&format!(" — {notice}"));
    }
    line
}

/// The notes status shown in the bottom bar: character/line counts of the
/// displayed source, plus the edited marker and active tag filter when present.
pub fn notes_status_line(state: &NotesState) -> String {
    let (chars, lines) = note_counts(state.displayed_source());
    let mut line = format!("{chars} chars · {lines} lines");
    if state.is_dirty() {
        line.push_str(" · edited");
    }
    if let Some(tag) = &state.tag_filter {
        line.push_str(&format!(" · #{tag}"));
    }
    line
}

/// The one-line filter draft prompt, shown while a column filter is being
/// typed. `None` when no draft is open.
pub fn filter_draft_line(state: &SpreadsheetState) -> Option<String> {
    let draft = state.filter_draft.as_ref()?;
    Some(format!(
        "Filter {} — {} (Enter apply, Esc cancel, empty clears)",
        state.column_name(draft.column),
        draft.text
    ))
}

/// The tab-strip title for a note tab: the note's title, falling back to its
/// id slug while the session has not loaded it.
pub fn note_title(notes: &[NoteSummary], id: &NoteId) -> String {
    notes
        .iter()
        .find(|note| &note.id == id)
        .map(|note| note.title.clone())
        .unwrap_or_else(|| id.as_str().to_owned())
}

/// Sidebar text for one parsed link: the label when present, otherwise the
/// target, with `!` marking embeds.
pub fn note_link_label(link: &NoteLink) -> String {
    let text = link.display_text();
    if link.embed {
        format!("! {text}")
    } else {
        text
    }
}

/// Frontmatter display value for a properties panel row: the stored value, or
/// the literal `"empty"` when unset. (The underlying `display_value` keeps its
/// empty-string semantics, which parse/remove logic depends on.)
pub fn frontmatter_panel_value(key: FrontmatterKey, frontmatter: &Frontmatter) -> String {
    let value = key.display_value(frontmatter);
    if value.is_empty() {
        "empty".to_string()
    } else {
        value
    }
}

/// Placeholder text for the unified notes search field.
pub fn search_placeholder(state: &NotesState) -> &'static str {
    match state.search_mode {
        Some(NotesSearchMode::Search) => "Search notes by title, tag, or body…",
        None => "",
    }
}

/// One search hit's detail line: the line number prefix for body matches.
pub fn search_hit_detail(hit: &SearchHit) -> String {
    if hit.line > 0 {
        format!("L{} · {}", hit.line, hit.detail)
    } else {
        hit.detail.clone()
    }
}

/// The message shown when a notes search has no results to list.
pub fn search_empty_message(state: &NotesState) -> &'static str {
    if state.search_query.trim().is_empty() {
        "Type to search titles, tags, and bodies"
    } else {
        "No matches"
    }
}

/// Name for the next note created from a shell, avoiding ids that already
/// exist (`"Note"`, then `"Note 2"`, …).
pub fn next_note_name(notes: &[NoteSummary]) -> String {
    let taken: BTreeSet<String> = notes
        .iter()
        .map(|note| note.id.as_str().to_owned())
        .collect();
    let mut index = 1u32;
    loop {
        let name = if index == 1 {
            "Note".to_string()
        } else {
            format!("Note {index}")
        };
        if let Some(slug) = normalize_note_id(&name)
            && !taken.contains(&slug)
        {
            return name;
        }
        index += 1;
    }
}

/// Resolve a user-supplied table needle (CLI argument) to a table: numeric id
/// first, then exact display name.
pub fn resolve_table_id(tables: &[TableSummary], needle: &str) -> Option<TableId> {
    needle
        .parse::<u128>()
        .ok()
        .and_then(|id| {
            tables
                .iter()
                .find(|table| table.id.raw() == id)
                .map(|table| table.id)
        })
        .or_else(|| {
            tables
                .iter()
                .find(|table| table.name == needle)
                .map(|table| table.id)
        })
}

#[cfg(test)]
mod tests {
    use super::{TabCommand, Tabs};

    #[test]
    fn tab_dispatch_open_activate_and_close() {
        let mut tabs: Tabs<&str> = Tabs::default();
        tabs.dispatch(TabCommand::OpenOrActivate("a"));
        tabs.dispatch(TabCommand::OpenOrActivate("b"));
        assert_eq!(tabs.items, vec!["a", "b"]);
        assert_eq!(tabs.active, 1);

        tabs.dispatch(TabCommand::Activate(0));
        assert_eq!(tabs.active, 0);

        tabs.dispatch(TabCommand::OpenOrActivate("a"));
        assert_eq!(tabs.items, vec!["a", "b"]);
        assert_eq!(tabs.active, 0);

        tabs.dispatch(TabCommand::Close(0));
        assert_eq!(tabs.items, vec!["b"]);
        assert_eq!(tabs.active, 0);
    }
}
