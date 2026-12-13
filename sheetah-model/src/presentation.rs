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
use crate::table::TableId;

/// Maximum remembered recently-run palette commands (the LRU cache size).
const RECENT_LIMIT: usize = 5;

/// Character and line counts for a note's displayed source (not bytes).
pub fn note_counts(text: &str) -> (usize, usize) {
    (text.chars().count(), text.lines().count())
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
