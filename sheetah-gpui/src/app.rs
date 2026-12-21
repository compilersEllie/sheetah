use sheetah_model::frontend::{table_title, NoteId, NoteSummary, TableId};

/// Which top-level view the window shows. All views share the window chrome and focus handling.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AppView {
    Tables,
    Notes,
    Settings,
    Keybindings,
}

/// One open document (or the Settings page), mirroring the Parallax shell's tabs: tabs are
/// documents, not modes — opening a note or table activates its tab instead of just switching
/// the pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OpenTab {
    Table(TableId),
    Note(NoteId),
    Settings,
}

/// The tab-strip label for one tab: the table or note title, falling back to a generic name
/// while the session has not loaded it yet.
pub(crate) fn tab_title(
    tab: &OpenTab,
    tables: &[sheetah_model::frontend::TableSummary],
    notes: &[NoteSummary],
) -> String {
    match tab {
        OpenTab::Table(id) => table_title(tables, *id),
        OpenTab::Note(id) => notes
            .iter()
            .find(|note| &note.id == id)
            .map(|note| note.title.clone())
            .unwrap_or_else(|| id.as_str().to_owned()),
        OpenTab::Settings => "Settings".to_string(),
    }
}
