//! Tests for the platform-neutral command layer.

use crate::backend::BackendOptions;
use crate::backends::in_memory::InMemoryBackend;
use crate::command::{
    Command, CommandOutcome, Key, command_for_key, matching_palette_entries, palette_entries,
};
use crate::error::Result;
use crate::session::{InputMode, SpreadsheetSession};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

fn backend() -> Arc<RwLock<InMemoryBackend>> {
    Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
        name: "command-test".to_string(),
        version: "1".to_string(),
        relative_path: PathBuf::from("memory"),
    })))
}

async fn opened_session() -> Result<SpreadsheetSession<InMemoryBackend>> {
    SpreadsheetSession::opened(backend()).await
}

#[test]
fn grid_keys_map_to_semantic_commands() {
    let state = crate::session::SpreadsheetState::default();
    assert_eq!(
        command_for_key(&state, &Key::Up),
        Some(Command::MoveSelection {
            columns: 0,
            rows: -1
        })
    );
    assert_eq!(
        command_for_key(&state, &Key::Right),
        Some(Command::MoveSelection {
            columns: 1,
            rows: 0
        })
    );
    assert_eq!(
        command_for_key(&state, &Key::Down),
        Some(Command::MoveSelection {
            columns: 0,
            rows: 1
        })
    );
    assert_eq!(
        command_for_key(&state, &Key::Left),
        Some(Command::MoveSelection {
            columns: -1,
            rows: 0
        })
    );
    assert_eq!(
        command_for_key(&state, &Key::Enter),
        Some(Command::StartEdit)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('e')),
        Some(Command::BeginColumnEditor)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('o')),
        Some(Command::CycleSort)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('/')),
        Some(Command::BeginFilter)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('t')),
        Some(Command::BeginTagFilter)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('n')),
        Some(Command::CreateTable)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('r')),
        Some(Command::BeginRename)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('i')),
        Some(Command::BeginImportCsv)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('w')),
        Some(Command::BeginExportCsv)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('d')),
        Some(Command::RequestDelete)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('a')),
        Some(Command::AddRow)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('c')),
        Some(Command::AddColumn)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('s')),
        Some(Command::Save)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('[')),
        Some(Command::SelectAdjacentTable(-1))
    );
    assert_eq!(
        command_for_key(&state, &Key::char(']')),
        Some(Command::SelectAdjacentTable(1))
    );
    assert_eq!(
        command_for_key(&state, &Key::char(':')),
        Some(Command::BeginCommandPalette)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('q')),
        Some(Command::Quit)
    );
    assert_eq!(command_for_key(&state, &Key::char('?')), None);
    assert_eq!(command_for_key(&state, &Key::Tab), None);
}

#[test]
fn confirm_delete_keys_confirm_cancel_or_quit() {
    let mut state = crate::session::SpreadsheetState {
        pending_delete: Some(crate::table::TableId::new(1)),
        ..Default::default()
    };
    assert_eq!(
        command_for_key(&state, &Key::char('y')),
        Some(Command::ConfirmDelete)
    );
    assert_eq!(
        command_for_key(&state, &Key::Enter),
        Some(Command::ConfirmDelete)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('N')),
        Some(Command::Cancel)
    );
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
    assert_eq!(
        command_for_key(&state, &Key::char('q')),
        Some(Command::Quit)
    );
    assert_eq!(command_for_key(&state, &Key::Tab), None);

    // The confirmation outranks every other mode, so a pending delete owns the keymap.
    state.editing = true;
    state.renaming = true;
    assert_eq!(
        command_for_key(&state, &Key::char('y')),
        Some(Command::ConfirmDelete)
    );
}

#[test]
fn draft_modes_route_text_backspace_and_commit() {
    let mut state = crate::session::SpreadsheetState {
        editing: true,
        ..Default::default()
    };

    assert_eq!(
        command_for_key(&state, &Key::text("7")),
        Some(Command::InsertText("7".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
    // Arrows do nothing while a cell draft is open.
    assert_eq!(command_for_key(&state, &Key::Up), None);

    state.editing = false;
    state.renaming = true;
    assert_eq!(
        command_for_key(&state, &Key::text("x")),
        Some(Command::InsertText("x".to_string()))
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));

    state.renaming = false;
    state.column_editor = Some(crate::session::ColumnEditor {
        column: 0,
        name: "A".to_string(),
        kind_index: 0,
    });
    assert_eq!(
        command_for_key(&state, &Key::Up),
        Some(Command::CycleColumnKind(-1))
    );
    assert_eq!(
        command_for_key(&state, &Key::Down),
        Some(Command::CycleColumnKind(1))
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(
        command_for_key(&state, &Key::text("z")),
        Some(Command::InsertText("z".to_string()))
    );
    assert_eq!(command_for_key(&state, &Key::Left), None);

    state.column_editor = None;
    state.path_prompt = Some(crate::session::PathPrompt::ImportCsv);
    assert_eq!(
        command_for_key(&state, &Key::text("/tmp/a.csv")),
        Some(Command::InsertText("/tmp/a.csv".to_string()))
    );
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
}

#[test]
fn grid_drafts_own_text_keys_until_committed() {
    let mut state = crate::session::SpreadsheetState {
        filter_draft: Some(crate::session::ColumnFilterDraft {
            column: 0,
            text: String::new(),
        }),
        ..Default::default()
    };
    assert_eq!(
        command_for_key(&state, &Key::text("9")),
        Some(Command::InsertText("9".to_string()))
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Left), None);

    state.filter_draft = None;
    state.tag_filter_editing = true;
    assert_eq!(
        command_for_key(&state, &Key::text("#sales")),
        Some(Command::InsertText("#sales".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
}

#[test]
fn palette_entries_follow_the_active_table() {
    let empty = crate::session::SpreadsheetState::default();
    let ids: Vec<_> = palette_entries(&empty)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(ids, vec!["table.new", "tag.filter"]);

    let state = crate::session::SpreadsheetState {
        table_id: Some(crate::table::TableId::new(1)),
        tables: vec![crate::backend::TableSummary {
            id: crate::table::TableId::new(1),
            name: "Sheet1".to_string(),
        }],
        ..empty
    };
    let ids: Vec<_> = palette_entries(&state)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(ids.contains(&"table.rename"));
    assert!(ids.contains(&"table.delete"));
    assert!(ids.contains(&"row.add"));
    assert!(ids.contains(&"column.edit"));
    assert!(ids.contains(&"table.next"));
    assert!(ids.contains(&"table.previous"));
}

#[test]
fn palette_query_filters_and_ranks_entries() {
    let state = crate::session::SpreadsheetState {
        table_id: Some(crate::table::TableId::new(1)),
        ..Default::default()
    };

    let all = matching_palette_entries("", &state);
    assert_eq!(all, palette_entries(&state));

    let csv: Vec<_> = matching_palette_entries("csv", &state)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(csv, vec!["table.import-csv", "table.export-csv"]);

    assert!(matching_palette_entries("zzz", &state).is_empty());
}

#[test]
fn palette_selection_wraps_and_clamps() {
    let state = crate::session::SpreadsheetState::default();
    let mut palette = crate::command::CommandPalette::open(&state);
    assert_eq!(palette.selected, 0);

    palette.move_selection(-1);
    assert_eq!(palette.selected, palette.entries.len() - 1);
    palette.move_selection(1);
    assert_eq!(palette.selected, 0);

    palette.set_query("tag".to_string(), &state);
    assert_eq!(palette.selected, 0);
    assert_eq!(
        palette.selected_entry().map(|entry| entry.id),
        Some("tag.filter")
    );

    palette.set_query("zzz".to_string(), &state);
    assert!(palette.entries.is_empty());
    assert_eq!(palette.selected_entry().map(|entry| entry.id), None);
    palette.move_selection(1);
    assert_eq!(palette.selected, 0);
}

#[tokio::test]
async fn dispatch_types_edits_and_commits_a_cell() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::StartEdit).await?;
    assert!(session.state().editing);
    session.dispatch(Command::Backspace).await?;
    session
        .dispatch(Command::InsertText("42".to_string()))
        .await?;
    assert_eq!(session.state().draft, "42");
    session.dispatch(Command::Commit).await?;

    let state = session.state();
    assert!(!state.editing);
    assert_eq!(state.cells[0][0], "42");
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn dispatch_moves_the_selection_and_quits() -> Result<()> {
    let session = opened_session().await?;
    session
        .dispatch(Command::MoveSelection {
            columns: 1,
            rows: 1,
        })
        .await?;
    assert!(session.state().is_selected(1, 1));

    assert_eq!(session.dispatch(Command::Quit).await?, CommandOutcome::Quit);
    Ok(())
}

#[tokio::test]
async fn dispatch_runs_the_selected_palette_command() -> Result<()> {
    let session = opened_session().await?;
    let rows = session.state().cells.len();

    session.dispatch(Command::BeginCommandPalette).await?;
    assert_eq!(session.state().input_mode(), InputMode::CommandPalette);
    session
        .dispatch(Command::InsertText("add row".to_string()))
        .await?;
    let state = session.state();
    let palette = state.command_palette.expect("palette open");
    assert_eq!(
        palette.selected_entry().map(|entry| entry.id),
        Some("row.add")
    );

    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert_eq!(state.cells.len(), rows + 1);
    Ok(())
}

#[tokio::test]
async fn dispatch_cancels_the_palette_without_running_anything() -> Result<()> {
    let session = opened_session().await?;
    let tables = session.state().tables.len();

    session.dispatch(Command::BeginCommandPalette).await?;
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().command_palette.is_none());
    assert_eq!(session.state().tables.len(), tables);
    Ok(())
}

#[tokio::test]
async fn dispatch_routes_cancel_by_mode() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::BeginRename).await?;
    assert!(session.state().renaming);
    session.dispatch(Command::Cancel).await?;
    assert!(!session.state().renaming);

    session.dispatch(Command::BeginImportCsv).await?;
    assert!(session.state().path_prompt.is_some());
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().path_prompt.is_none());

    session.dispatch(Command::StartEdit).await?;
    assert!(session.state().editing);
    session.dispatch(Command::Cancel).await?;
    assert!(!session.state().editing);
    Ok(())
}

#[tokio::test]
async fn dispatch_confirms_and_cancels_delete() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::CreateTable).await?;
    assert_eq!(session.state().tables.len(), 2);

    session.dispatch(Command::RequestDelete).await?;
    assert!(session.state().pending_delete.is_some());
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().pending_delete.is_none());

    session.dispatch(Command::RequestDelete).await?;
    session.dispatch(Command::ConfirmDelete).await?;
    assert_eq!(session.state().tables.len(), 1);
    Ok(())
}

#[test]
fn key_helpers_expose_typed_text() {
    assert_eq!(Key::char('a'), Key::Text("a".to_string()));
    assert_eq!(Key::text("ab").typed(), Some("ab"));
    assert_eq!(Key::Enter.typed(), None);
}

#[test]
fn palette_mode_maps_navigation_text_and_commit() {
    let state = crate::session::SpreadsheetState {
        command_palette: Some(crate::command::CommandPalette::open(
            &crate::session::SpreadsheetState::default(),
        )),
        ..Default::default()
    };

    assert_eq!(
        command_for_key(&state, &Key::Up),
        Some(Command::MovePaletteSelection(-1))
    );
    assert_eq!(
        command_for_key(&state, &Key::Down),
        Some(Command::MovePaletteSelection(1))
    );
    assert_eq!(
        command_for_key(&state, &Key::text("csv")),
        Some(Command::InsertText("csv".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
    // Navigation keys that are not palette bindings stay inert.
    assert_eq!(command_for_key(&state, &Key::Left), None);
    assert_eq!(command_for_key(&state, &Key::Tab), None);
}

#[tokio::test]
async fn dispatch_edits_the_palette_query_and_selection() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::BeginCommandPalette).await?;

    session
        .dispatch(Command::InsertText("csv".to_string()))
        .await?;
    session
        .dispatch(Command::InsertText("x".to_string()))
        .await?;
    session.dispatch(Command::Backspace).await?;
    let palette = session.state().command_palette.expect("palette open");
    assert_eq!(palette.query, "csv");
    assert_eq!(
        palette.selected_entry().map(|entry| entry.id),
        Some("table.import-csv")
    );

    session.dispatch(Command::MovePaletteSelection(1)).await?;
    assert_eq!(
        session
            .state()
            .command_palette
            .expect("palette open")
            .selected_entry()
            .map(|entry| entry.id),
        Some("table.export-csv")
    );
    session.dispatch(Command::MovePaletteSelection(-1)).await?;
    assert_eq!(
        session
            .state()
            .command_palette
            .expect("palette open")
            .selected_entry()
            .map(|entry| entry.id),
        Some("table.import-csv")
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_routes_text_into_every_draft_mode() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::BeginRename).await?;
    session
        .dispatch(Command::InsertText("X".to_string()))
        .await?;
    assert!(session.state().rename_draft.ends_with('X'));
    session.dispatch(Command::Backspace).await?;
    assert!(!session.state().rename_draft.ends_with('X'));
    session.dispatch(Command::Cancel).await?;

    session.dispatch(Command::BeginImportCsv).await?;
    session
        .dispatch(Command::InsertText("a.csv".to_string()))
        .await?;
    assert_eq!(session.state().path_draft, "a.csv");
    session.dispatch(Command::Backspace).await?;
    assert_eq!(session.state().path_draft, "a.cs");
    session.dispatch(Command::Cancel).await?;

    session.dispatch(Command::BeginColumnEditor).await?;
    session
        .dispatch(Command::InsertText("Z".to_string()))
        .await?;
    assert!(
        session
            .state()
            .column_editor
            .expect("column editor")
            .name
            .ends_with('Z')
    );
    session.dispatch(Command::CycleColumnKind(1)).await?;
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().column_editor.is_none());

    session.dispatch(Command::BeginFilter).await?;
    session
        .dispatch(Command::InsertText("9".to_string()))
        .await?;
    assert_eq!(
        session.state().filter_draft.expect("filter draft").text,
        "9"
    );
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().filter_draft.is_none());

    session.dispatch(Command::BeginTagFilter).await?;
    session
        .dispatch(Command::InsertText("#sales".to_string()))
        .await?;
    assert_eq!(session.state().tag_filter_draft, "#sales");
    session.dispatch(Command::Cancel).await?;
    assert!(!session.state().tag_filter_editing);
    Ok(())
}

#[tokio::test]
async fn dispatch_switches_tables_adds_a_column_and_saves() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::CreateTable).await?;
    let second = session.state().table_id.expect("second table");

    session.dispatch(Command::SelectAdjacentTable(-1)).await?;
    assert_ne!(session.state().table_id, Some(second));
    session.dispatch(Command::SelectAdjacentTable(1)).await?;
    assert_eq!(session.state().table_id, Some(second));

    let columns = session.state().cells[0].len();
    session.dispatch(Command::AddColumn).await?;
    assert_eq!(session.state().cells[0].len(), columns + 1);

    session.dispatch(Command::Save).await?;
    assert_eq!(session.state().status, "saved");
    Ok(())
}

#[tokio::test]
async fn dispatch_commits_filter_and_tag_filter_drafts() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::BeginFilter).await?;
    session
        .dispatch(Command::InsertText("9".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert_eq!(state.filters.len(), 1);
    assert!(state.row_order.is_empty());

    session.dispatch(Command::BeginTagFilter).await?;
    session
        .dispatch(Command::InsertText("#sales".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    assert_eq!(session.state().tag_filter, Some("sales".to_string()));
    Ok(())
}

#[tokio::test]
async fn dispatch_opens_the_palette_only_from_the_grid() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::StartEdit).await?;
    session.dispatch(Command::BeginCommandPalette).await?;
    assert!(session.state().command_palette.is_none());
    session.dispatch(Command::Cancel).await?;

    session.dispatch(Command::BeginCommandPalette).await?;
    assert!(session.state().command_palette.is_some());
    Ok(())
}

#[tokio::test]
async fn dispatch_commits_the_delete_confirmation() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::CreateTable).await?;

    session.dispatch(Command::RequestDelete).await?;
    // Enter in the confirmation maps to ConfirmDelete; Commit runs it too.
    session.dispatch(Command::Commit).await?;
    assert_eq!(session.state().tables.len(), 1);
    Ok(())
}

#[tokio::test]
async fn dispatch_commit_with_no_palette_match_just_closes_it() -> Result<()> {
    let session = opened_session().await?;
    let tables = session.state().tables.len();

    session.dispatch(Command::BeginCommandPalette).await?;
    session
        .dispatch(Command::InsertText("zzz".to_string()))
        .await?;
    assert!(
        session
            .state()
            .command_palette
            .expect("palette open")
            .entries
            .is_empty()
    );

    session.dispatch(Command::Commit).await?;
    assert!(session.state().command_palette.is_none());
    assert_eq!(session.state().tables.len(), tables);
    Ok(())
}

#[tokio::test]
async fn select_palette_entry_ignores_out_of_range_indices() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::BeginCommandPalette).await?;

    session.select_palette_entry(1);
    assert_eq!(
        session.state().command_palette.expect("palette").selected,
        1
    );
    session.select_palette_entry(999);
    assert_eq!(
        session.state().command_palette.expect("palette").selected,
        1
    );
    Ok(())
}
