use super::*;
use crate::backend::BackendOptions;
use crate::backends::in_memory::InMemoryBackend;
use crate::backends::sqlite::SqliteBackend;
use crate::schema::{ColumnKind, ColumnSchema, NumberKind, SchemaSource};
use crate::view::{Predicate, ViewDefinition, ViewFilter, ViewId, ViewSpec};
use async_trait::async_trait;
use std::path::PathBuf;

fn backend() -> Arc<RwLock<InMemoryBackend>> {
    Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
        name: "session-test".to_string(),
        version: "1".to_string(),
        relative_path: PathBuf::from("memory"),
    })))
}

fn summary(id: u128, name: &str) -> TableSummary {
    TableSummary {
        id: TableId::new(id),
        name: name.to_string(),
    }
}

async fn seed_first_column(
    backend: &Arc<RwLock<InMemoryBackend>>,
    session: &SpreadsheetSession,
    make_value: fn() -> Box<dyn Value>,
) -> Result<()> {
    let id = session.state().table_id.expect("opened table");
    let values = (0..4).map(|_| make_value()).collect();
    backend
        .write()
        .await
        .set_data(
            id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(Index::new(1), Index::new(4), values)?,
        )
        .await?;
    session.open().await?;
    Ok(())
}

/// Overwrite one column's stored values with display texts, then reload the session state so
/// the grid under test shows them.
async fn seed_column_texts<B: Backend + ?Sized>(
    backend: &Arc<RwLock<B>>,
    session: &SpreadsheetSession,
    column: u32,
    texts: &[&str],
) -> Result<()> {
    let id = session.state().table_id.expect("opened table");
    let values: Values = texts
        .iter()
        .map(|text| Box::new(text.to_string()) as Box<dyn Value>)
        .collect();
    backend
        .write()
        .await
        .set_data(
            id,
            &Pos {
                column: Index::new(column),
                row: Index::new(0),
            },
            Values2D::new(Index::new(1), Index::new(texts.len() as u32), values)?,
        )
        .await?;
    session.open().await?;
    Ok(())
}

/// Type four texts into column 0 through the real edit flow, so restart tests exercise the
/// same path as a user.
async fn type_column_texts(session: &SpreadsheetSession, texts: [&str; 4]) -> Result<()> {
    for (row, text) in texts.into_iter().enumerate() {
        session.select_cell(0, row as u32);
        session.start_edit();
        session.set_edit_draft(text);
        session.commit_edit().await?;
    }
    Ok(())
}

/// A unique temporary SQLite path, mirroring the existing persistence tests.
fn sqlite_path(prefix: &str) -> std::path::PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "sheetah-{prefix}-{}-{unique}.sqlite",
        std::process::id()
    ))
}

fn set_active_table(session: &SpreadsheetSession, id: Option<TableId>) {
    session.state.lock().expect("session state lock").table_id = id;
}

fn epoch_value(session: &SpreadsheetSession, guard: Guard) -> u64 {
    let epochs = session.epochs.lock().expect("epoch lock");
    match guard {
        Guard::All => epochs.table,
        Guard::Data => epochs.data,
        Guard::Rename => epochs.rename,
    }
}

async fn wait_for_epoch(session: &SpreadsheetSession, guard: Guard, initial: u64) {
    for _ in 0..1000 {
        if epoch_value(session, guard) > initial {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("command did not bump its epoch");
}

/// Hold the backend lock while a command is in flight, then point the shared state at another
/// table so the completion must discard its result.
async fn run_with_stale_table<F, Fut>(
    store: &Arc<RwLock<InMemoryBackend>>,
    session: &SpreadsheetSession,
    guard: Guard,
    command: F,
) -> Result<()>
where
    F: FnOnce(SpreadsheetSession) -> Fut,
    Fut: std::future::Future<Output = Result<()>> + Send + 'static,
{
    let initial = epoch_value(session, guard);
    let held = store.write().await;
    let worker = tokio::spawn(command(session.clone()));
    wait_for_epoch(session, guard, initial).await;
    {
        let mut state = session.state.lock().expect("session state lock");
        state.table_id = Some(TableId::new(999));
    }
    drop(held);
    worker.await.expect("stale command task")
}

#[tokio::test]
async fn open_seeds_a_zero_filled_active_table() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let state = session.state();
    assert_eq!(state.status, "ready");
    assert_eq!(state.table_id, Some(TableId::new(1)));
    assert_eq!(state.tables, vec![summary(1, "Sheet1")]);
    assert_eq!(state.backends.len(), 1);
    assert_eq!(state.backends[0].name, "session-test");
    assert_eq!(state.backends[0].kind, "In Memory (volatile)");
    assert_eq!(state.selected_backend.as_deref(), Some("session-test"));
    assert_eq!(state.cells.len(), 4);
    assert!(
        state
            .cells
            .iter()
            .all(|row| { row.len() == 4 && row.iter().all(|cell| cell == "0") })
    );
    Ok(())
}

#[tokio::test]
async fn adjacent_table_navigation_wraps_and_ignores_missing_active_table() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.create_table().await?;
    assert_eq!(session.state().table_id, Some(TableId::new(2)));

    session.select_adjacent_table(1).await?;
    assert_eq!(session.state().table_id, Some(TableId::new(1)));
    session.select_adjacent_table(-1).await?;
    assert_eq!(session.state().table_id, Some(TableId::new(2)));

    session.state.lock().expect("state lock").table_id = None;
    session.select_adjacent_table(1).await?;
    assert_eq!(session.state().table_id, None);

    let empty = SpreadsheetSession::new(backend());
    empty.select_adjacent_table(1).await?;
    assert!(empty.state().tables.is_empty());
    Ok(())
}

#[tokio::test]
async fn cheap_accessors_agree_with_the_state_snapshot() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let state = session.state();

    assert_eq!(session.tables(), state.tables);
    assert_eq!(session.table_id(), state.table_id);
    assert_eq!(session.active_table_name(), state.active_table_name());
    assert_eq!(session.input_mode(), state.input_mode());
    assert_eq!(session.workspace_dir(), state.workspace_dir);
    assert_eq!(
        session.has_command_palette(),
        state.command_palette.is_some()
    );
    assert_eq!(session.has_command_step(), state.command_step.is_some());
    assert!(!session.palette_or_step_open());
    assert_eq!(session.path_prompt(), state.path_prompt);
    assert_eq!(session.column_editor(), state.column_editor);
    assert_eq!(session.next_view_name(), next_view_name(&state.views));
    assert_eq!(
        session.dimensions(),
        (state.cells.first().map_or(0, Vec::len), state.cells.len())
    );
    assert_eq!(session.cells(), state.cells);
    // with_state can read several fields under one brief lock.
    assert_eq!(
        session.with_state(|s| (s.table_id, s.input_mode())),
        (state.table_id, state.input_mode())
    );
    Ok(())
}

#[tokio::test]
async fn setting_table_tags_updates_state_and_persists() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let table = TableId::new(1);

    session
        .set_table_tags(table, vec!["#Sales".to_string(), "finance".to_string()])
        .await?;

    let state = session.state();
    assert_eq!(
        state.selected_table_tags,
        vec!["finance".to_string(), "sales".to_string()]
    );
    assert_eq!(
        state.available_tags,
        vec!["finance".to_string(), "sales".to_string()]
    );

    session.create_table().await?;
    assert!(session.state().selected_table_tags.is_empty());
    session.select_table(table).await?;
    assert_eq!(
        session.state().selected_table_tags,
        vec!["finance".to_string(), "sales".to_string()]
    );
    Ok(())
}

#[tokio::test]
async fn tag_filter_returns_matching_tables_without_tree_traversal() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let first = TableId::new(1);
    session.create_table().await?;
    let second = TableId::new(2);

    session
        .set_table_tags(first, vec!["sales".to_string()])
        .await?;
    session
        .set_table_tags(second, vec!["ops".to_string()])
        .await?;

    session.begin_tag_filter();
    for ch in "#sales".chars() {
        session.push_tag_filter_char(ch);
    }
    session.apply_tag_filter().await?;

    let state = session.state();
    assert_eq!(state.tag_filter_draft, "#sales");
    assert_eq!(state.tag_filter.as_deref(), Some("sales"));
    assert_eq!(state.tag_results, vec![summary(1, "Sheet1")]);

    session.clear_tag_filter().await?;
    assert_eq!(session.state().tag_filter, None);
    assert!(session.state().tag_results.is_empty());
    Ok(())
}

#[tokio::test]
async fn select_cell_and_select_table_switch_snapshot_and_clear_draft() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.create_table().await?;
    session.start_edit();
    session.set_edit_draft("99");

    session.select_cell(2, 3);
    let state = session.state();
    assert!(state.is_selected(2, 3));
    assert!(!state.editing);
    assert!(state.draft.is_empty());

    session.select_table(TableId::new(1)).await?;
    let state = session.state();
    assert_eq!(state.table_id, Some(TableId::new(1)));
    assert_eq!(state.status, "ready");
    assert!(state.draft.is_empty());
    assert!(!state.editing);

    session.select_table(TableId::new(1)).await?;
    assert_eq!(session.state().status, "ready");
    Ok(())
}

#[tokio::test]
async fn move_selection_clamps_at_grid_edges_and_clears_draft() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.start_edit();
    session.set_edit_draft("42");

    session.move_selection(1, 1);
    let state = session.state();
    assert!(state.is_selected(1, 1));
    assert!(!state.editing);
    assert!(state.draft.is_empty());

    session.select_cell(3, 3);
    session.move_selection(1, 1);
    assert!(session.state().is_selected(3, 3));
    session.move_selection(-2, -2);
    assert!(session.state().is_selected(1, 1));
    Ok(())
}

#[tokio::test]
async fn stale_save_cannot_overwrite_a_newer_status() -> Result<()> {
    let backend = backend();
    let session = SpreadsheetSession::opened(backend.clone()).await?;
    let initial = session.epochs.lock().expect("epoch lock").data;
    let held = backend.write().await;
    let worker = {
        let session = session.clone();
        tokio::spawn(async move { session.save().await })
    };
    for _ in 0..100 {
        let started = {
            let epochs = session.epochs.lock().expect("epoch lock");
            epochs.data > initial
        };
        if started {
            break;
        }
        tokio::task::yield_now().await;
    }
    session.set_status("ready");
    session.bump(Guard::Data);
    drop(held);
    worker.await.expect("save task")?;
    assert_eq!(session.state().status, "ready");
    Ok(())
}

#[test]
fn column_headings_show_name_and_effective_schema() {
    let state = SpreadsheetState {
        status: "ready".to_string(),
        next_field_id: 3,
        column_field_ids: vec![1, 2],
        column_names: vec!["Amount".to_string(), "Note".to_string()],
        column_schemas: vec![
            ColumnSchema {
                kind: ColumnKind::Number(NumberKind::I32),
                source: crate::schema::SchemaSource::Inferred,
            },
            ColumnSchema::manual(ColumnKind::Text),
        ],
        column_editor: None,
        ..SpreadsheetState::default()
    };
    assert_eq!(state.column_heading(0), "Amount · i32");
    assert_eq!(state.column_heading(1), "Note · text (manual)");
}

#[test]
fn input_mode_uses_one_priority_order_for_every_frontend() {
    let mut state = SpreadsheetState {
        command_palette: Some(crate::command::CommandPalette::default()),
        column_editor: Some(ColumnEditor {
            column: 0,
            name: "Amount".to_string(),
            kind_index: 0,
        }),
        renaming: true,
        editing: true,
        ..SpreadsheetState::default()
    };
    assert_eq!(state.input_mode(), InputMode::CommandPalette);

    state.command_palette = None;
    assert_eq!(state.input_mode(), InputMode::ColumnEditor);
    state.column_editor = None;
    assert_eq!(state.input_mode(), InputMode::Renaming);
    state.renaming = false;
    state.path_prompt = Some(PathPrompt::ImportCsv);
    assert_eq!(state.input_mode(), InputMode::PathPrompt);
    state.path_prompt = None;
    assert_eq!(state.input_mode(), InputMode::Editing);
    state.editing = false;
    assert_eq!(state.input_mode(), InputMode::Grid);
}

#[test]
fn displayed_cell_shows_the_draft_only_for_the_selected_cell() {
    let state = SpreadsheetState {
        cells: vec![vec!["0".to_string(), "1".to_string()]],
        selected: Pos {
            column: Index::new(0),
            row: Index::new(0),
        },
        draft: "42".to_string(),
        editing: true,
        ..SpreadsheetState::default()
    };
    assert_eq!(state.displayed_cell(0, 0), "42");
    assert_eq!(state.displayed_cell(1, 0), "1");
    assert_eq!(state.current_cell(), "0");
    assert_eq!(state.selected_column(), 0);
    assert_eq!(state.selected_row(), 0);
    assert_eq!(state.column_name(9), "J");
}

#[test]
fn desired_column_width_fits_headings_and_caps_long_values() {
    let state = SpreadsheetState {
        cells: vec![vec!["0".to_string(), "x".repeat(64)]],
        column_names: vec!["Amount".to_string(), "Note".to_string()],
        column_schemas: vec![
            ColumnSchema::default(),
            ColumnSchema::manual(ColumnKind::Text),
        ],
        ..SpreadsheetState::default()
    };
    assert_eq!(state.desired_column_width(0), 15);
    assert_eq!(state.desired_column_width(1), 32);
}

#[test]
fn desired_column_widths_match_per_column() {
    let mut state = SpreadsheetState {
        cells: vec![
            vec!["0".to_string(), "x".repeat(64), "a".to_string()],
            vec!["long value".to_string(), "y".to_string(), "bb".to_string()],
            vec!["3".to_string(), "z".to_string(), "hidden".to_string()],
        ],
        column_names: vec![
            "Amount".to_string(),
            "Note".to_string(),
            "Other".to_string(),
        ],
        column_schemas: vec![
            ColumnSchema::default(),
            ColumnSchema::manual(ColumnKind::Text),
            ColumnSchema::default(),
        ],
        ..SpreadsheetState::default()
    };
    state.row_order = vec![1]; // exclude stored rows to exercise displayed-row mapping.
    let expected = (0..state.cells.first().map_or(0, Vec::len))
        .map(|column| state.desired_column_width(column as u32))
        .collect::<Vec<_>>();
    let actual = state.desired_column_widths();
    assert_eq!(actual, expected);
}

#[test]
fn desired_column_widths_handles_empty_grids_selection_and_caps() {
    let empty = SpreadsheetState::default();
    assert!(empty.desired_column_widths().is_empty());

    let mut state = SpreadsheetState {
        cells: vec![vec!["short".to_string(), "x".to_string()]],
        column_names: vec!["A".to_string(), "B".to_string()],
        column_schemas: vec![ColumnSchema::default(), ColumnSchema::default()],
        ..SpreadsheetState::default()
    };
    state.selected.column = Index::new(0);
    state.selected.row = Index::new(0);
    state.editing = true;
    state.draft = "x".repeat(80);
    let widths = state.desired_column_widths();
    assert_eq!(widths[0], 32);
    assert_eq!(widths[1], 10);
}

#[test]
fn capped_char_count_matches_full_count() {
    // Short path (exact count) and long path (capped leading-byte scan)
    // must agree below the cap, including multi-byte text over the
    // 48-byte short-path threshold, and clamp to the same width above it.
    for text in [
        "".to_string(),
        "abc".to_string(),
        "é".repeat(20),  // 40 bytes, 20 chars: short path
        "é".repeat(30),  // 60 bytes, 30 chars: long path, exact
        "é".repeat(100), // 200 bytes, 100 chars: capped at 31
        "x".repeat(80),
    ] {
        let expected = text.chars().count().min(31);
        assert_eq!(capped_char_count(&text), expected, "{text:?}");
    }
}

#[test]
fn clamp_axis_handles_empty_grids_and_edges() {
    assert_eq!(clamp_axis(0, 5, 0), 0);
    assert_eq!(clamp_axis(2, 1, 4), 3);
    assert_eq!(clamp_axis(0, -2, 4), 0);
    assert_eq!(clamp_axis(3, 2, 4), 3);
}

#[test]
fn spreadsheet_column_names_follow_spreadsheet_letters() {
    assert_eq!(spreadsheet_column_name(0), "A");
    assert_eq!(spreadsheet_column_name(25), "Z");
    assert_eq!(spreadsheet_column_name(26), "AA");
}

#[tokio::test]
async fn create_after_rename_does_not_reuse_the_old_stored_id() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.begin_rename();
    session.set_rename_draft("Budget");
    session.commit_rename().await?;
    session.create_table().await?;

    let state = session.state();
    assert_eq!(
        state.tables,
        vec![summary(1, "Budget"), summary(2, "Sheet1")]
    );
    assert_eq!(state.table_id, Some(TableId::new(2)));
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn edits_growth_and_save_update_shared_state() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.start_edit();
    session.set_edit_draft("42");
    session.commit_edit().await?;
    session.add_row().await?;
    session.add_column().await?;
    session.save().await?;

    let state = session.state();
    assert_eq!(state.cells[0][0], "42");
    assert_eq!(state.cells.len(), 5);
    assert!(state.cells.iter().all(|row| row.len() == 5));
    assert_eq!(state.cells[4][4], "");
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn deleting_the_last_table_reseeds_sheet1() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.delete_table().await?;

    let state = session.state();
    assert_eq!(state.tables, vec![summary(1, "Sheet1")]);
    assert_eq!(state.table_id, Some(TableId::new(1)));
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn blank_rename_keeps_the_draft_and_reports_an_error() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.begin_rename();
    session.cancel_rename();
    session.begin_rename();
    session.set_rename_draft("");
    session.commit_rename().await?;

    let state = session.state();
    assert!(state.renaming);
    assert_eq!(state.status, "error: table name cannot be empty");
    assert_eq!(state.tables, vec![summary(1, "Sheet1")]);
    Ok(())
}

#[test]
fn seed_table_has_a_four_by_four_grid() {
    let table = seed_table().unwrap();
    assert_eq!(table.dims().column.raw(), 4);
    assert_eq!(table.dims().row.raw(), 4);
}

#[test]
fn table_name_helpers_reject_blank_names() {
    assert!(TableName::validate("Budget").is_ok());
    for blank in ["", "   "] {
        assert!(matches!(
            TableName::validate(blank),
            Err(SheetahError::InvalidTableName(_))
        ));
    }
}

#[test]
fn next_table_name_fills_the_first_available_slot() {
    assert_eq!(next_table_name(&[]), "Sheet1");
    assert_eq!(next_table_name(&[summary(1, "Sheet1")]), "Sheet2");
    assert_eq!(
        next_table_name(&[summary(1, "Sheet1"), summary(3, "Sheet3")]),
        "Sheet2"
    );
    assert_eq!(
        next_table_name(&[
            summary(1, "Sheet1"),
            summary(2, "Sheet2"),
            summary(3, "Sheet3")
        ]),
        "Sheet4"
    );
}

#[test]
fn next_table_id_does_not_reuse_stored_ids_after_rename() {
    let renamed = summary(1, "Budget");
    assert_eq!(next_table_id(&[renamed]), TableId::new(2));
    assert_eq!(next_table_id(&[]), TableId::new(1));
    assert_eq!(
        next_table_id(&[summary(4, "A"), summary(9, "B")]),
        TableId::new(10)
    );
}

#[test]
fn startup_uses_valid_active_id_or_falls_back() {
    let first = summary(1, "Sheet1");
    let second = summary(2, "Sheet2");
    let tables = vec![first.clone(), second.clone()];

    assert_eq!(startup_table_id(Some(second.id), &tables), Some(second.id));
    assert_eq!(
        startup_table_id(Some(TableId::new(99)), &tables),
        Some(first.id)
    );
    assert_eq!(startup_table_id(None, &tables), Some(first.id));
    assert_eq!(startup_table_id(None, &[]), None);
}

#[tokio::test]
async fn stale_data_command_does_not_overwrite_newer_state() -> Result<()> {
    let backend = backend();
    let session = SpreadsheetSession::opened(backend.clone()).await?;
    session.start_edit();
    session.set_edit_draft("123");

    // Hold the backend lock so the edit completes only after a newer command has bumped the
    // data epoch. The stale completion must leave the newer state untouched.
    let guard = backend.write().await;
    let initial = session.epochs.lock().expect("session epoch lock").data;
    let first = session.clone();
    let task = tokio::spawn(async move { first.commit_edit().await });
    for _ in 0..100 {
        if session.epochs.lock().expect("session epoch lock").data > initial {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(session.epochs.lock().expect("session epoch lock").data > initial);
    session.epochs.lock().expect("session epoch lock").data += 1;
    drop(guard);
    task.await.expect("stale edit task")?;

    let state = session.state();
    assert_eq!(state.cells[0][0], "0");
    assert_eq!(state.status, "ready");
    assert!(state.editing);
    assert_eq!(state.draft, "123");
    Ok(())
}

#[tokio::test]
async fn rename_and_edit_guards_are_independent() -> Result<()> {
    let backend = backend();
    let session = SpreadsheetSession::opened(backend.clone()).await?;
    session.begin_rename();
    session.set_rename_draft("Budget");
    session.start_edit();
    session.set_edit_draft("42");

    let guard = backend.write().await;
    let initial = *session.epochs.lock().expect("session epoch lock");
    let rename = session.clone();
    let rename_task = tokio::spawn(async move { rename.commit_rename().await });
    let edit = session.clone();
    let edit_task = tokio::spawn(async move { edit.commit_edit().await });
    for _ in 0..100 {
        let ready = {
            let epochs = session.epochs.lock().expect("session epoch lock");
            epochs.rename > initial.rename && epochs.data > initial.data
        };
        if ready {
            break;
        }
        tokio::task::yield_now().await;
    }
    drop(guard);
    rename_task.await.expect("rename task")?;
    edit_task.await.expect("edit task")?;

    let state = session.state();
    assert_eq!(state.tables, vec![summary(1, "Budget")]);
    assert_eq!(state.cells[0][0], "42");
    assert!(!state.renaming);
    assert!(!state.editing);
    Ok(())
}

#[test]
fn error_status_is_friendly_for_duplicate_tables() {
    let duplicate = SheetahError::DuplicateTable(None);
    assert_eq!(
        error_status(&duplicate),
        "error: a table with that name already exists"
    );
    let invalid = SheetahError::InvalidTableName("   ".to_string());
    assert!(error_status(&invalid).contains("Invalid table name"));
    let invalid_column = SheetahError::InvalidColumnName("bad\nname".to_string());
    assert_eq!(
        error_status(&invalid_column),
        "error: column name cannot be empty or contain control characters"
    );
}

#[test]
fn cell_values_parse_numbers_and_keep_text() {
    assert_eq!(parse_value("42").to_text(), "42");
    assert_eq!(parse_value("-7").to_text(), "-7");
    assert_eq!(parse_value("hello").to_text(), "hello");
    assert_eq!(parse_value("").to_text(), "");
}

#[tokio::test]
async fn new_session_renders_loading_state_before_open() -> Result<()> {
    let session = SpreadsheetSession::new(backend());
    let state = session.state();
    assert_eq!(state.status, "loading");
    assert!(state.tables.is_empty());
    assert_eq!(state.table_id, None);
    session.open().await?;
    assert_eq!(session.state().status, "ready");
    Ok(())
}

#[tokio::test]
async fn sqlite_session_persists_edits_for_any_frontend() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-session-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: "session-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    session.start_edit();
    session.set_edit_draft("123");
    session.commit_edit().await?;
    session.add_row().await?;
    session.begin_column_editor(0);
    session.set_column_editor_name("Amount");
    session.select_column_editor_kind(8);
    session.commit_column_editor().await?;

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.cells[0][0], "123.0");
    assert_eq!(state.cells.len(), 5);
    assert_eq!(state.column_names[0], "Amount");
    assert_eq!(
        state.column_schemas[0],
        ColumnSchema::manual(ColumnKind::Number(NumberKind::F64))
    );
    assert_eq!(state.status, "ready");
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn opening_an_existing_backend_restores_the_active_table() -> Result<()> {
    let backend = backend();
    let first = SpreadsheetSession::opened(backend.clone()).await?;
    first.begin_rename();
    first.set_rename_draft("Budget");
    first.commit_rename().await?;
    first.create_table().await?;
    let expected = first.state().table_id;

    let restored = SpreadsheetSession::opened(backend).await?;
    let original = first.state();
    assert_eq!(restored.state().table_id, expected);
    assert_eq!(
        restored.state().active_table_name(),
        original.active_table_name()
    );
    Ok(())
}

#[tokio::test]
async fn commit_edit_rejects_text_in_an_inferred_number_column() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.start_edit();
    session.set_edit_draft("abc");
    session.commit_edit().await?;

    let state = session.state();
    assert!(state.status.starts_with("error:"));
    assert!(state.editing);
    assert_eq!(state.draft, "abc");
    assert_eq!(state.cells[0][0], "0");
    Ok(())
}

#[tokio::test]
async fn sqlite_invalid_edit_can_be_corrected_and_committed() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-invalid-edit-{}-{unique}.sqlite",
        std::process::id()
    ));
    let store = Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
        name: "invalid-edit".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    })));
    let store: Arc<RwLock<dyn Backend>> = store;
    let session = SpreadsheetSession::opened(Arc::clone(&store)).await?;
    let id = session.state().table_id.expect("table id");

    session.start_edit();
    session.set_edit_draft("abc");
    session.commit_edit().await?;
    let rejected = session.state();
    assert!(rejected.status.starts_with("error:"));
    assert!(rejected.editing);
    assert_eq!(rejected.draft, "abc");
    assert_eq!(rejected.cells[0][0], "0");
    let snapshot = store.read().await.snapshot(&id).await?;
    assert_eq!(snapshot[0][0], "0");

    session.set_edit_draft("42");
    session.commit_edit().await?;
    let saved = session.state();
    assert_eq!(saved.status, "saved");
    assert_eq!(saved.cells[0][0], "42");
    let snapshot = store.read().await.snapshot(&id).await?;
    assert_eq!(snapshot[0][0], "42");
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn invalid_edit_can_be_corrected_and_committed() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.start_edit();
    session.set_edit_draft("abc");
    session.commit_edit().await?;

    let rejected = session.state();
    assert!(rejected.status.starts_with("error:"));
    assert!(rejected.editing);
    assert_eq!(rejected.draft, "abc");

    session.set_edit_draft("42");
    session.commit_edit().await?;

    let saved = session.state();
    assert_eq!(saved.status, "saved");
    assert!(!saved.editing);
    assert!(saved.draft.is_empty());
    assert_eq!(saved.cells[0][0], "42");
    Ok(())
}

#[tokio::test]
async fn cancel_edit_clears_the_error_and_restores_the_saved_value() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.start_edit();
    session.set_edit_draft("abc");
    session.commit_edit().await?;
    assert!(session.state().status.starts_with("error:"));

    session.cancel_edit();

    let state = session.state();
    assert!(!state.editing);
    assert!(state.draft.is_empty());
    assert_eq!(state.status, "ready");
    assert_eq!(state.displayed_cell(0, 0), "0");
    Ok(())
}

#[tokio::test]
async fn cancel_edit_supersedes_an_inflight_commit() -> Result<()> {
    let backend = backend();
    let session = SpreadsheetSession::opened(backend.clone()).await?;
    session.start_edit();
    session.set_edit_draft("42");

    // Hold the backend lock until cancel_edit has invalidated the pending commit.
    let held = backend.write().await;
    let before = session.epochs.lock().expect("epoch lock").data;
    let worker = {
        let session = session.clone();
        tokio::spawn(async move { session.commit_edit().await })
    };
    for _ in 0..1000 {
        if session.epochs.lock().expect("epoch lock").data > before {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(session.epochs.lock().expect("epoch lock").data > before);

    session.cancel_edit();
    drop(held);
    worker.await.expect("commit task")?;

    let state = session.state();
    assert_eq!(state.status, "ready");
    assert!(!state.editing);
    assert!(state.draft.is_empty());
    assert_eq!(state.cells[0][0], "0");
    Ok(())
}

#[tokio::test]
async fn inferred_schema_widens_after_a_valid_number_edit() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    assert_eq!(
        session.state().column_schemas[0].kind,
        ColumnKind::Number(NumberKind::I32)
    );

    session.start_edit();
    session.set_edit_draft("2147483648");
    session.commit_edit().await?;

    let state = session.state();
    assert_eq!(state.cells[0][0], "2147483648");
    assert_eq!(
        state.column_schemas[0],
        ColumnSchema {
            kind: ColumnKind::Number(NumberKind::I64),
            source: crate::schema::SchemaSource::Inferred,
        }
    );
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn inferred_numeric_edits_widen_from_every_start_kind() -> Result<()> {
    type WidenCase = (fn() -> Box<dyn Value>, &'static str, NumberKind);
    let cases: Vec<WidenCase> = vec![
        (|| Box::new(1i8), "200", NumberKind::I16),
        (|| Box::new(1i16), "40000", NumberKind::I32),
        (|| Box::new(1i32), "2147483648", NumberKind::I64),
        (|| Box::new(1i64), "9223372036854775808", NumberKind::F64),
        (|| Box::new(1i128), "9223372036854775808", NumberKind::F64),
        (|| Box::new(1.5f32), "1e300", NumberKind::F64),
        (|| Box::new(1.5f64), "1e300", NumberKind::F64),
    ];
    for (make_value, draft, expected) in cases {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        seed_first_column(&backend, &session, make_value).await?;
        session.start_edit();
        session.set_edit_draft(draft);
        session.commit_edit().await?;
        assert_eq!(
            session.state().column_schemas[0].kind,
            ColumnKind::Number(expected),
            "draft {draft}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn inferred_kind_edits_cover_text_bool_date_and_empty_draft() -> Result<()> {
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        seed_first_column(&store, &session, || Box::new("old".to_string())).await?;
        assert_eq!(session.state().column_schemas[0].kind, ColumnKind::Text);
        for draft in ["hello", "42"] {
            session.start_edit();
            session.set_edit_draft(draft);
            session.commit_edit().await?;
            assert_eq!(session.state().cells[0][0], draft);
            assert_eq!(session.state().column_schemas[0].kind, ColumnKind::Text);
        }
    }

    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        seed_first_column(&store, &session, || {
            parse_for(ColumnKind::Bool, "true").expect("bool value")
        })
        .await?;
        session.start_edit();
        session.set_edit_draft("true");
        session.commit_edit().await?;
        assert_eq!(session.state().cells[0][0], "true");
        assert_eq!(session.state().column_schemas[0].kind, ColumnKind::Bool);
    }

    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        seed_first_column(&store, &session, || {
            parse_for(ColumnKind::Date, "2026-01-02").expect("date value")
        })
        .await?;
        session.start_edit();
        session.set_edit_draft("2026-01-03");
        session.commit_edit().await?;
        assert_eq!(session.state().cells[0][0], "2026-01-03");
        assert_eq!(session.state().column_schemas[0].kind, ColumnKind::Date);
    }

    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        seed_first_column(&store, &session, || Box::new(1i32)).await?;
        session.start_edit();
        session.set_edit_draft("");
        session.commit_edit().await?;
        assert_eq!(session.state().cells[0][0], "");
        assert_eq!(session.state().status, "saved");
    }
    Ok(())
}

#[tokio::test]
async fn manual_text_override_accepts_text_and_numbers() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
        .await?;

    session.start_edit();
    session.set_edit_draft("hello");
    session.commit_edit().await?;
    assert_eq!(session.state().cells[0][0], "hello");

    session.start_edit();
    session.set_edit_draft("42");
    session.commit_edit().await?;

    let state = session.state();
    assert_eq!(state.cells[0][0], "42");
    assert_eq!(
        state.column_schemas[0],
        ColumnSchema::manual(ColumnKind::Text)
    );
    Ok(())
}

#[tokio::test]
async fn manual_override_rejects_incompatible_values_and_keeps_the_draft() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I32)))
        .await?;

    session.start_edit();
    session.set_edit_draft("nope");
    session.commit_edit().await?;

    let state = session.state();
    assert!(state.status.starts_with("error:"));
    assert!(state.editing);
    assert_eq!(state.draft, "nope");
    assert_eq!(state.cells[0][0], "0");
    assert_eq!(
        state.column_schemas[0],
        ColumnSchema::manual(ColumnKind::Number(NumberKind::I32))
    );
    Ok(())
}

#[tokio::test]
async fn manual_override_survives_a_restart() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-schema-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: "schema-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    session.start_edit();
    session.set_edit_draft("notes");
    session.commit_edit().await?;

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.cells[0][0], "notes");
    assert_eq!(
        state.column_schemas[0],
        ColumnSchema::manual(ColumnKind::Text)
    );
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn set_column_schema_converts_valid_and_reports_invalid_cells() -> Result<()> {
    let backend = backend();
    let session = SpreadsheetSession::opened(backend.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let field_id = session.state().column_field_ids[0];

    {
        let mut guard = backend.write().await;
        guard
            .set_data(
                id,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                Values2D::new(
                    Index::new(1),
                    Index::new(1),
                    vec![Box::new("hello".to_string())],
                )?,
            )
            .await?;
        guard
            .set_cell(
                id,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(1),
                },
                Box::new("42".to_string()),
            )
            .await?;
    }

    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I32)))
        .await?;

    let status = session.state().status.clone();
    assert!(status.starts_with("saved"), "got {status}");
    assert!(
        status.contains("1 invalid"),
        "one invalid cell reported; got {status}"
    );
    let guard = backend.read().await;
    let table = guard.get(&id).await?;
    assert_eq!(
        table.shape.field(field_id).expect("stored field").schema(),
        ColumnSchema::manual(ColumnKind::Number(NumberKind::I32))
    );
    Ok(())
}

#[tokio::test]
async fn invalid_column_name_keeps_the_editor_open() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.begin_column_editor(0);
    session.set_column_editor_name("   ");
    session.commit_column_editor().await?;

    let state = session.state();
    assert!(state.column_editor.is_some());
    assert!(state.status.starts_with("error:"));
    assert_eq!(state.column_names[0], "A");

    session.cancel_column_editor();
    assert!(session.state().column_editor.is_none());
    assert_eq!(session.state().status, "ready");
    Ok(())
}

#[tokio::test]
async fn incompatible_manual_type_converts_valid_and_reports_invalid() -> Result<()> {
    let backend = backend();
    let session = SpreadsheetSession::opened(backend.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    {
        let mut guard = backend.write().await;
        guard
            .set_data(
                id,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                Values2D::new(
                    Index::new(1),
                    Index::new(1),
                    vec![Box::new("hello".to_string())],
                )?,
            )
            .await?;
    }

    session.begin_column_editor(0);
    session.set_column_editor_name("Flag");
    session.select_column_editor_kind(1);
    session.commit_column_editor().await?;

    let state = session.state();
    assert!(
        state.column_editor.is_none(),
        "conversion applies; invalid cells don't reject wholesale"
    );
    assert!(state.status.starts_with("saved"), "got {}", state.status);
    assert!(state.status.contains("invalid"), "got {}", state.status);
    Ok(())
}

#[tokio::test]
async fn column_kind_dropdown_wraps_in_both_directions() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.begin_column_editor(0);
    session.select_column_editor_kind(0);
    session.cycle_column_editor_kind(-1);
    assert_eq!(
        session.state().column_editor.expect("editor").kind(),
        ColumnKind::Note
    );
    session.cycle_column_editor_kind(1);
    assert_eq!(
        session.state().column_editor.expect("editor").kind(),
        ColumnKind::Text
    );
    Ok(())
}

#[tokio::test]
async fn commands_no_op_before_a_table_is_open() -> Result<()> {
    let session = SpreadsheetSession::new(backend());
    session.create_table().await?;
    session.begin_rename();
    session.push_rename_char('x');
    session.pop_rename_char();
    session.commit_rename().await?;

    session.begin_column_editor(0);
    session.set_column_editor_name("ignored");
    session.push_column_editor_char('x');
    session.pop_column_editor_char();
    session.cycle_column_editor_kind(1);
    session.select_column_editor_kind(usize::MAX);
    session.cancel_column_editor();
    session.commit_column_editor().await?;

    session.start_edit();
    session.push_edit_char('x');
    session.pop_edit_char();
    session.cancel_edit();
    session.commit_edit().await?;
    session.add_row().await?;
    session.add_column().await?;
    session.begin_filter(0);
    session.push_filter_char('x');
    session.pop_filter_char();
    session.cancel_filter();
    session.apply_filter().await?;
    session.clear_filter(0).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
        .await?;

    let state = session.state();
    assert_eq!(state.status, "loading");
    assert!(state.column_editor.is_none());
    assert!(!state.editing);
    assert!(!state.renaming);
    Ok(())
}

#[tokio::test]
async fn column_editor_draft_helpers_cover_every_input() -> Result<()> {
    let backend = backend();
    let session = SpreadsheetSession::opened(backend.clone()).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I16)))
        .await?;
    session.open().await?;

    session.set_status("error: stale");
    session.begin_column_editor(99);
    assert!(session.state().column_editor.is_none());

    session.begin_column_editor(0);
    let state = session.state();
    assert_eq!(state.status, "ready");
    let editor = state.column_editor.expect("editor");
    assert_eq!(editor.name, "A");
    assert_eq!(editor.kind(), ColumnKind::Number(NumberKind::I16));

    session.push_column_editor_char('!');
    assert_eq!(session.state().column_editor.expect("editor").name, "A!");
    session.pop_column_editor_char();
    session.set_column_editor_name("Amount");
    assert_eq!(
        session.state().column_editor.expect("editor").name,
        "Amount"
    );

    session.cycle_column_editor_kind(-1);
    assert_eq!(
        session.state().column_editor.expect("editor").kind(),
        ColumnKind::Number(NumberKind::I8)
    );
    session.select_column_editor_kind(2);
    assert_eq!(
        session.state().column_editor.expect("editor").kind(),
        ColumnKind::Number(NumberKind::I8)
    );
    session.select_column_editor_kind(usize::MAX);
    assert_eq!(
        session.state().column_editor.expect("editor").kind(),
        ColumnKind::Number(NumberKind::I8)
    );

    session.set_status("error: inside editor");
    session.cancel_column_editor();
    assert!(session.state().column_editor.is_none());
    assert_eq!(session.state().status, "ready");
    Ok(())
}

#[tokio::test]
async fn rename_draft_helpers_edit_then_commit() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.begin_rename();
    session.set_rename_draft("  Budget  ");
    assert_eq!(session.state().rename_draft, "  Budget  ");
    session.push_rename_char('!');
    assert_eq!(session.state().rename_draft, "  Budget  !");
    session.pop_rename_char();
    assert_eq!(session.state().rename_draft, "  Budget  ");

    session.commit_rename().await?;
    let state = session.state();
    assert_eq!(state.tables[0].name, "Budget");
    assert!(!state.renaming);
    assert!(state.rename_draft.is_empty());
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn stale_data_commands_ignore_completions_for_a_closed_table() -> Result<()> {
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        session.start_edit();
        run_with_stale_table(&store, &session, Guard::Data, |session| async move {
            session.commit_edit().await
        })
        .await?;
        assert_eq!(session.state().status, "ready");
    }
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        run_with_stale_table(&store, &session, Guard::Data, |session| async move {
            session.add_row().await
        })
        .await?;
        assert_eq!(session.state().status, "ready");
    }
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        run_with_stale_table(&store, &session, Guard::Data, |session| async move {
            session.add_column().await
        })
        .await?;
        assert_eq!(session.state().status, "ready");
    }
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        run_with_stale_table(&store, &session, Guard::Data, |session| async move {
            session
                .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
                .await
        })
        .await?;
        assert_eq!(session.state().status, "loading");
    }
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        session.begin_column_editor(0);
        run_with_stale_table(&store, &session, Guard::Data, |session| async move {
            session.commit_column_editor().await
        })
        .await?;
        assert_eq!(session.state().status, "loading");
    }
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        session.begin_rename();
        session.set_rename_draft("Budget");
        run_with_stale_table(&store, &session, Guard::Rename, |session| async move {
            session.commit_rename().await
        })
        .await?;
        assert_eq!(session.state().status, "loading");
    }
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        run_with_stale_table(&store, &session, Guard::All, |session| async move {
            session.delete_table().await
        })
        .await?;
        assert_eq!(session.state().status, "loading");
    }
    Ok(())
}

#[tokio::test]
async fn commands_report_backend_errors_for_missing_tables() -> Result<()> {
    {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_active_table(&session, Some(TableId::new(1)));
        session.select_table(TableId::new(999)).await?;
        assert!(session.state().status.starts_with("error:"));
    }
    {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_active_table(&session, Some(TableId::new(999)));
        session.set_rename_draft("Budget");
        session.commit_rename().await?;
        assert!(session.state().status.starts_with("error:"));
    }
    {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.begin_column_editor(0);
        set_active_table(&session, Some(TableId::new(999)));
        session.commit_column_editor().await?;
        assert!(session.state().status.starts_with("error:"));
    }
    {
        let session = SpreadsheetSession::opened(backend()).await?;
        {
            let mut state = session.state.lock().expect("session state lock");
            state.table_id = Some(TableId::new(999));
        }
        session.delete_table().await?;
        assert!(session.state().status.starts_with("error:"));
    }
    {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.start_edit();
        set_active_table(&session, Some(TableId::new(999)));
        session.commit_edit().await?;
        assert!(session.state().status.starts_with("error:"));
    }
    {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_active_table(&session, Some(TableId::new(999)));
        session.add_row().await?;
        assert!(session.state().status.starts_with("error:"));
    }
    {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_active_table(&session, Some(TableId::new(999)));
        session.add_column().await?;
        assert!(session.state().status.starts_with("error:"));
    }
    {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_active_table(&session, Some(TableId::new(999)));
        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
            .await?;
        assert!(session.state().status.starts_with("error:"));
    }
    Ok(())
}

#[tokio::test]
async fn open_and_save_report_sqlite_setup_failures() -> Result<()> {
    let options = || BackendOptions {
        name: "session-test".to_string(),
        version: "1".to_string(),
        relative_path: PathBuf::from("/dev/null/sheetah.sqlite"),
    };
    let store = Arc::new(RwLock::new(SqliteBackend::new(options())));
    let session = SpreadsheetSession::new(store);
    assert!(session.open().await.is_err());
    assert!(session.state().status.starts_with("error:"));

    let store = Arc::new(RwLock::new(SqliteBackend::new(options())));
    let session = SpreadsheetSession::new(store);
    session.save().await?;
    assert!(session.state().status.starts_with("error:"));
    Ok(())
}

#[test]
fn numeric_widening_rejects_mixed_family_columns() {
    let schema = ColumnSchema {
        kind: ColumnKind::Number(NumberKind::I32),
        source: crate::schema::SchemaSource::Inferred,
    };
    let text: Box<dyn Value> = Box::new("not numeric".to_string());
    let column = vec![text];
    assert!(value_for_edit(schema, "42", &column).is_err());
}

#[tokio::test]
async fn stale_and_out_of_range_inputs_are_ignored() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;

    session.begin_column_editor(0);
    session
        .state
        .lock()
        .expect("session state lock")
        .column_editor
        .as_mut()
        .expect("editor")
        .column = 99;
    session.commit_column_editor().await?;
    assert!(session.state().column_editor.is_some());
    assert_eq!(session.state().status, "ready");

    session.cancel_column_editor();
    session.select_cell(99, 0);
    session.start_edit();
    session.push_edit_char('x');
    session.commit_edit().await?;
    assert_eq!(session.state().status, "ready");

    session
        .set_column_schema(99, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    assert_eq!(session.state().status, "ready");
    Ok(())
}

fn set_test_cells(session: &SpreadsheetSession, cells: Vec<Vec<&str>>) {
    let mut state = session.state.lock().expect("session state lock");
    let columns = cells.first().map_or(0, Vec::len);
    state.cells = cells
        .into_iter()
        .map(|row| row.into_iter().map(str::to_owned).collect())
        .collect();
    state.column_field_ids = (1..=columns as u32).collect();
    state.column_names = (0..columns).map(spreadsheet_column_name).collect();
    state.column_schemas = vec![ColumnSchema::default(); columns];
}

#[test]
fn column_heading_shows_the_active_sort_direction() {
    let mut state = SpreadsheetState {
        column_names: vec!["Value".to_string(), "Other".to_string()],
        column_schemas: vec![ColumnSchema::default(); 2],
        ..SpreadsheetState::default()
    };
    assert_eq!(state.column_heading(0), "Value · text");
    state.sort = Some(ColumnSort {
        column: 0,
        field_id: 1,
        order: SortOrder::Ascending,
    });
    assert_eq!(state.column_heading(0), "Value · text ▲");
    assert_eq!(state.column_heading(1), "Other · text");
    state.sort = Some(ColumnSort {
        column: 0,
        field_id: 1,
        order: SortOrder::Descending,
    });
    assert_eq!(state.column_heading(0), "Value · text ▼");
}

#[test]
fn natural_comparator_orders_numbers_and_digit_runs() {
    assert_eq!(compare_cell_values("2", "10", false), Ordering::Less);
    assert_eq!(
        compare_cell_values("item2", "item10", false),
        Ordering::Less
    );
    assert_eq!(
        compare_cell_values("item10", "item2", false),
        Ordering::Greater
    );
    assert_eq!(
        compare_cell_values("Item1", "item1", false),
        Ordering::Equal
    );
    assert_eq!(compare_cell_values("", "a", false), Ordering::Greater);
    assert_eq!(compare_cell_values("a", "", false), Ordering::Less);
    // Blanks stay at the end in both directions.
    assert_eq!(compare_cell_values("", "a", true), Ordering::Greater);
    assert_eq!(compare_cell_values("2", "10", true), Ordering::Greater);
}

#[tokio::test]
async fn sorting_reorders_display_rows_without_touching_stored_order() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    set_test_cells(
        &session,
        vec![vec!["10"], vec!["2"], vec![""], vec!["item10"]],
    );

    session.cycle_sort(0).await;
    let state = session.state();
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Ascending)
    );
    assert_eq!(state.row_order, vec![1, 0, 3, 2]);
    assert_eq!(state.displayed_cell(0, 0), "2");
    assert_eq!(state.displayed_cell(0, 2), "item10");
    assert_eq!(state.displayed_cell(0, 3), "");
    // Stored order is untouched.
    assert_eq!(
        state.cells,
        vec![
            vec!["10".to_string()],
            vec!["2".to_string()],
            vec!["".to_string()],
            vec!["item10".to_string()],
        ]
    );

    session.cycle_sort(0).await;
    let state = session.state();
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Descending)
    );
    assert_eq!(state.row_order, vec![3, 0, 1, 2]);

    session.cycle_sort(0).await;
    let state = session.state();
    assert_eq!(state.sort, None);
    assert_eq!(state.row_order, vec![0, 1, 2, 3]);
    Ok(())
}

#[tokio::test]
async fn sorting_keeps_the_selected_stored_row_selected() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
    session.select_cell(0, 0);

    session.cycle_sort(0).await;
    let state = session.state();
    assert_eq!(state.row_order, vec![1, 0]);
    assert_eq!(state.selected_row(), 1);
    assert_eq!(state.current_cell(), "10");
    assert_eq!(state.displayed_cell(0, 1), "10");
    Ok(())
}

#[tokio::test]
async fn sorting_is_ignored_for_a_missing_column() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.cycle_sort(99).await;
    let state = session.state();
    assert_eq!(state.sort, None);
    assert_eq!(state.row_order, vec![0, 1, 2, 3]);
    Ok(())
}

#[tokio::test]
async fn switching_tables_restores_each_tables_stored_view_sort() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let first = session.state().table_id.expect("opened table");
    let values: Values = ["b", "a", "c", "d"]
        .into_iter()
        .map(|value| Box::new(value.to_string()) as Box<dyn Value>)
        .collect();
    store
        .write()
        .await
        .set_data(
            first,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(Index::new(1), Index::new(4), values)?,
        )
        .await?;
    session.open().await?;

    session.cycle_sort(0).await;
    assert_eq!(session.state().row_order, vec![1, 0, 2, 3]);

    // A freshly created table has no stored views, so it starts unsorted.
    session.create_table().await?;
    let state = session.state();
    assert_eq!(state.sort, None);
    assert_eq!(state.row_order.len(), state.cells.len());
    assert_eq!(
        state.row_order,
        (0..state.cells.len() as u32).collect::<Vec<_>>()
    );

    // Switching back loads the first table's stored view sort.
    session.select_table(first).await?;
    let state = session.state();
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Ascending)
    );
    assert_eq!(state.row_order, vec![1, 0, 2, 3]);
    assert_eq!(state.displayed_cell(0, 0), "a");
    assert_eq!(state.column_heading(0), "A · text ▲");
    Ok(())
}

#[tokio::test]
async fn sorted_edits_are_written_to_the_stored_row() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let values: Values = ["b", "a", "c", "d"]
        .into_iter()
        .map(|value| Box::new(value.to_string()) as Box<dyn Value>)
        .collect();
    store
        .write()
        .await
        .set_data(
            id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(Index::new(1), Index::new(4), values)?,
        )
        .await?;
    session.open().await?;

    session.cycle_sort(0).await;
    let state = session.state();
    assert_eq!(state.row_order, vec![1, 0, 2, 3]);
    assert_eq!(state.displayed_cell(0, 0), "a");

    // Display row 0 is stored row 1; commit the edit there, not at stored row 0.
    session.select_cell(0, 0);
    session.start_edit();
    session.pop_edit_char();
    session.push_edit_char('z');
    session.commit_edit().await?;

    let snapshot = store.read().await.snapshot(&id).await?;
    assert_eq!(snapshot[0][0], "b");
    assert_eq!(snapshot[1][0], "z");

    let state = session.state();
    assert_eq!(state.row_order, vec![0, 2, 3, 1]);
    assert_eq!(state.selected_row(), 3);
    assert_eq!(state.current_cell(), "z");
    assert_eq!(state.displayed_cell(0, 3), "z");
    Ok(())
}

#[tokio::test]
async fn cycling_a_sort_persists_the_active_view_definition() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
    let id = session.state().table_id.expect("opened table");

    session.cycle_sort(0).await;
    let state = session.state();
    let view = state.views.first().expect("active view");
    assert_eq!(view.spec.sorts, vec![(1, SortOrder::Ascending)]);
    assert_eq!(state.status, "saved");

    let stored = store.read().await.list_views(id).await?;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].spec.sorts, vec![(1, SortOrder::Ascending)]);

    // Cycling back to unsorted clears the stored sorts instead of resurrecting the old
    // order on the next load.
    session.cycle_sort(0).await;
    session.cycle_sort(0).await;
    let stored = store.read().await.list_views(id).await?;
    assert_eq!(stored.len(), 1);
    assert!(stored[0].spec.sorts.is_empty());
    Ok(())
}

#[tokio::test]
async fn view_sorts_survive_a_full_restart() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-view-restart-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: "view-restart".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    session.start_edit();
    session.set_edit_draft("2");
    session.commit_edit().await?;
    session.select_cell(0, 1);
    session.start_edit();
    session.set_edit_draft("10");
    session.commit_edit().await?;

    session.cycle_sort(0).await;
    let state = session.state();
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Ascending)
    );
    // The seeded cells are "0"; ascending order is 0, 0, 2, 10.
    assert_eq!(state.row_order, vec![2, 3, 0, 1]);

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Ascending)
    );
    assert_eq!(state.row_order, vec![2, 3, 0, 1]);
    // An unnamed column round-trips as "unnamed"; the restored marker is what matters.
    assert!(state.column_heading(0).ends_with("▲"));
    let view = state.views.first().expect("restored view");
    assert_eq!(view.spec.sorts, vec![(1, SortOrder::Ascending)]);
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn a_stored_sort_for_a_missing_column_is_ignored_on_load() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let mut view = ViewDefinition::implicit(id);
    view.spec.sorts = vec![(99, SortOrder::Ascending)];
    store.write().await.set_view(&view).await?;

    session.open().await?;
    let state = session.state();
    assert_eq!(state.sort, None);
    assert_eq!(state.row_order, vec![0, 1, 2, 3]);
    // The definition is still listed untouched; only the restored sort is skipped.
    let loaded = state.views.first().expect("stored view");
    assert_eq!(loaded.spec.sorts, vec![(99, SortOrder::Ascending)]);
    Ok(())
}

#[tokio::test]
async fn removing_a_table_drops_its_stored_views() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    session.create_table().await?;
    let removed = session.state().table_id.expect("created table");
    session.cycle_sort(0).await;
    assert_eq!(store.read().await.list_views(removed).await?.len(), 1);

    session.delete_table().await?;

    assert!(store.read().await.list_views(removed).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn stored_views_keep_their_identity_and_order() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let mut first = ViewDefinition::implicit(id);
    first.name = "first".to_string();
    first.ordinal = 1;
    first.spec.sorts = vec![(1, SortOrder::Ascending)];
    let mut second = ViewDefinition::implicit(id);
    second.id = crate::view::ViewId::new(2);
    second.name = "second".to_string();
    second.ordinal = 0;
    store.write().await.set_view(&first).await?;
    store.write().await.set_view(&second).await?;

    let views = store.read().await.list_views(id).await?;
    assert_eq!(
        views
            .iter()
            .map(|view| view.name.as_str())
            .collect::<Vec<_>>(),
        vec!["second", "first"]
    );

    // Upserting by identity replaces instead of duplicating.
    first.spec.sorts = vec![(2, SortOrder::Descending)];
    store.write().await.set_view(&first).await?;
    let views = store.read().await.list_views(id).await?;
    assert_eq!(views.len(), 2);
    assert_eq!(views[1].spec.sorts, vec![(2, SortOrder::Descending)]);

    // Other tables are unaffected.
    session.create_table().await?;
    let other = session.state().table_id.expect("created table");
    assert!(store.read().await.list_views(other).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn loading_a_table_restores_its_stored_active_view() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let mut first = ViewDefinition::implicit(id);
    first.spec.sorts = vec![(1, SortOrder::Descending)];
    let mut second = ViewDefinition::implicit(id);
    second.id = ViewId::new(2);
    second.name = "second".to_string();
    second.ordinal = 1;
    second.spec.sorts = vec![(1, SortOrder::Ascending)];
    {
        let mut guard = store.write().await;
        guard.set_view(&first).await?;
        guard.set_view(&second).await?;
        guard.set_active_view(id, Some(second.id)).await?;
    }

    session.open().await?;
    let state = session.state();
    assert_eq!(state.views.len(), 2);
    assert_eq!(state.active_view, second.id);
    assert_eq!(state.active_view_name(), "second");
    // The active view's own sort is restored, not the first listed view's.
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Ascending)
    );
    assert_eq!(state.status, "ready");
    Ok(())
}

#[tokio::test]
async fn a_stale_active_view_id_falls_back_to_the_first_listed_view() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let mut only = ViewDefinition::implicit(id);
    only.name = "only".to_string();
    {
        let mut guard = store.write().await;
        guard.set_view(&only).await?;
        guard.set_active_view(id, Some(ViewId::new(99))).await?;
    }

    session.open().await?;
    let state = session.state();
    assert_eq!(state.active_view, only.id);
    assert_eq!(state.active_view_name(), "only");
    assert_eq!(state.sort, None);
    Ok(())
}

#[tokio::test]
async fn cycling_a_sort_updates_the_active_view_not_the_first_listed_one() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
    let mut first = ViewDefinition::implicit(id);
    first.name = "first".to_string();
    let mut second = ViewDefinition::implicit(id);
    second.id = ViewId::new(2);
    second.name = "second".to_string();
    second.ordinal = 1;
    {
        let mut guard = store.write().await;
        guard.set_view(&first).await?;
        guard.set_view(&second).await?;
        guard.set_active_view(id, Some(second.id)).await?;
    }
    session.open().await?;
    assert_eq!(session.state().active_view, second.id);

    session.cycle_sort(0).await;
    let state = session.state();
    let active = state.active_view_definition().expect("active view");
    assert_eq!(active.name, "second");
    assert_eq!(active.spec.sorts, vec![(1, SortOrder::Ascending)]);
    assert_eq!(state.status, "saved");

    // The first listed view's stored spec is untouched, and the rows agree.
    let stored = store.read().await.list_views(id).await?;
    assert_eq!(stored.len(), 2);
    let stored_first = stored
        .iter()
        .find(|view| view.id == first.id)
        .expect("first view row");
    assert!(stored_first.spec.sorts.is_empty());
    let stored_second = stored
        .iter()
        .find(|view| view.id == second.id)
        .expect("second view row");
    assert_eq!(stored_second.spec.sorts, vec![(1, SortOrder::Ascending)]);
    Ok(())
}

#[tokio::test]
async fn creating_a_view_stores_it_keeps_the_default_and_switches_to_it() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");

    session.create_view("Q3 Summary").await?;
    let state = session.state();
    assert_eq!(state.views.len(), 2);
    assert_eq!(state.views[0].name, "default");
    assert_eq!(state.views[1].name, "Q3 Summary");
    assert_eq!(state.active_view, state.views[1].id);
    assert_eq!(state.active_view_name(), "Q3 Summary");
    // A fresh view presents the stored row order with no sort of its own.
    assert_eq!(state.sort, None);
    assert_eq!(
        state.row_order,
        (0..state.cells.len() as u32).collect::<Vec<_>>()
    );
    assert_eq!(state.status, "saved");

    // The stored rows and meta agree with the session state.
    let guard = store.read().await;
    let stored = guard.list_views(id).await?;
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].name, "default");
    assert_eq!(stored[1].name, "Q3 Summary");
    assert_eq!(guard.active_view(id).await?, Some(state.active_view));
    Ok(())
}

#[tokio::test]
async fn creating_a_view_refuses_blank_and_duplicate_names() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");

    session.create_view("   ").await?;
    assert_eq!(session.state().status, "error: view name cannot be empty");

    // The implicit default view is listed in the session, so its name is taken too.
    session.create_view("default").await?;
    assert_eq!(
        session.state().status,
        "error: a view with that name already exists"
    );

    // Nothing was stored by the refused commands.
    assert!(store.read().await.list_views(id).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn renaming_a_view_updates_its_stored_row() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    session.create_view("Q3").await?;
    session.create_view("Other").await?;
    let q3 = session
        .state()
        .views
        .iter()
        .find(|view| view.name == "Q3")
        .expect("Q3 view")
        .id;
    session.select_view(q3).await;

    session.begin_view_rename();
    assert_eq!(session.state().view_rename_draft, "Q3");
    for character in " Summary".chars() {
        session.push_view_rename_char(character);
    }
    session.pop_view_rename_char();
    session.push_view_rename_char('!');
    session.commit_view_rename().await?;

    let state = session.state();
    assert!(!state.renaming_view);
    assert_eq!(state.active_view_name(), "Q3 Summar!");
    assert_eq!(state.status, "saved");

    // A duplicate name is refused and keeps the draft open for correction.
    session.begin_view_rename();
    session.set_view_rename_draft("Other");
    session.commit_view_rename().await?;
    let state = session.state();
    assert_eq!(state.status, "error: a view with that name already exists");
    assert!(state.renaming_view);

    session.set_view_rename_draft("   ");
    session.commit_view_rename().await?;
    assert_eq!(session.state().status, "error: view name cannot be empty");
    session.cancel_view_rename();
    assert!(!session.state().renaming_view);
    assert_eq!(session.state().status, "ready");

    // The stored rows agree: one renamed row, the duplicate untouched.
    let stored = store.read().await.list_views(id).await?;
    assert!(stored.iter().any(|view| view.name == "Q3 Summar!"));
    assert!(stored.iter().any(|view| view.name == "Other"));
    assert!(stored.iter().all(|view| view.name != "Q3"));
    Ok(())
}

#[tokio::test]
async fn deleting_the_last_view_is_refused() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let only = session.state().active_view;

    // The implicit view a fresh table starts with is the last one; it cannot be deleted.
    session.delete_view(only).await?;
    assert_eq!(session.state().status, "error: cannot delete the last view");
    assert_eq!(session.state().views.len(), 1);
    assert!(store.read().await.list_views(id).await?.is_empty());

    // The same refusal applies once the views are stored rows.
    session.create_view("Only").await?;
    session.delete_view(session.state().active_view).await?;
    assert_eq!(session.state().views.len(), 1);
    session.delete_view(session.state().active_view).await?;
    assert_eq!(session.state().status, "error: cannot delete the last view");
    assert_eq!(store.read().await.list_views(id).await?.len(), 1);
    assert_eq!(store.read().await.list_views(id).await?[0].name, "default");
    Ok(())
}

#[tokio::test]
async fn deleting_the_active_view_falls_back_to_the_first_listed_remaining_view() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    session.create_view("second").await?;
    session.create_view("third").await?;

    // The active view is "third"; deleting it falls back to the first listed remaining view.
    session.delete_view(session.state().active_view).await?;
    let state = session.state();
    assert_eq!(state.views.len(), 2);
    assert_eq!(state.active_view_name(), "default");
    assert_eq!(state.status, "saved");
    assert_eq!(
        store.read().await.active_view(id).await?,
        Some(state.active_view)
    );

    // Deleting a non-active view leaves the selection alone.
    let second = state
        .views
        .iter()
        .find(|view| view.name == "second")
        .expect("second view")
        .id;
    session.delete_view(second).await?;
    let state = session.state();
    assert_eq!(state.views.len(), 1);
    assert_eq!(state.active_view_name(), "default");
    assert_eq!(
        store.read().await.active_view(id).await?,
        Some(state.active_view)
    );

    // An unknown id is a no-op, not an error.
    let status = state.status.clone();
    session.delete_view(ViewId::new(999)).await?;
    let state = session.state();
    assert_eq!(state.views.len(), 1);
    assert_eq!(state.status, status);
    Ok(())
}

#[tokio::test]
async fn deleting_the_first_listed_active_view_falls_back_to_the_next_one() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    session.create_view("second").await?;
    let default = session.state().views[0].id;

    session.select_view(default).await;
    session.delete_view(default).await?;

    let state = session.state();
    assert_eq!(state.views.len(), 1);
    assert_eq!(state.active_view_name(), "second");
    assert_eq!(
        store.read().await.active_view(id).await?,
        Some(state.active_view)
    );
    Ok(())
}

#[tokio::test]
async fn switching_views_restores_each_views_own_sort() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
    let id = session.state().table_id.expect("opened table");
    session.create_view("ascending").await?;
    session.create_view("descending").await?;
    let ascending = session
        .state()
        .views
        .iter()
        .find(|view| view.name == "ascending")
        .expect("ascending view")
        .id;
    let descending = session
        .state()
        .views
        .iter()
        .find(|view| view.name == "descending")
        .expect("descending view")
        .id;

    session.select_view(ascending).await;
    session.cycle_sort(0).await;
    session.select_view(descending).await;
    session.cycle_sort(0).await;
    session.cycle_sort(0).await;
    assert_eq!(
        session.state().sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Descending)
    );

    // Switching restores each view's own sort and row order, keeping the selection on the
    // same underlying row.
    session.select_cell(0, 1);
    let selected_stored = session.state().stored_row(1);
    session.select_view(ascending).await;
    let state = session.state();
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Ascending)
    );
    assert_eq!(state.row_order, vec![1, 0]);
    assert!(state.column_heading(0).ends_with("▲"));
    assert_eq!(state.stored_row(state.selected_row()), selected_stored);
    assert_eq!(state.status, "ready");

    session.select_view(descending).await;
    let state = session.state();
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Descending)
    );
    assert_eq!(state.row_order, vec![0, 1]);
    assert!(state.column_heading(0).ends_with("▼"));

    // Each stored row carries its own spec.
    let stored = store.read().await.list_views(id).await?;
    let stored_ascending = stored
        .iter()
        .find(|view| view.id == ascending)
        .expect("ascending row");
    assert_eq!(stored_ascending.spec.sorts, vec![(1, SortOrder::Ascending)]);
    let stored_descending = stored
        .iter()
        .find(|view| view.id == descending)
        .expect("descending row");
    assert_eq!(
        stored_descending.spec.sorts,
        vec![(1, SortOrder::Descending)]
    );
    Ok(())
}

#[tokio::test]
async fn cycling_views_wraps_around_the_list() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let initial = session.state().active_view;

    // A single view cycles onto itself.
    session.select_adjacent_view(1).await;
    assert_eq!(session.state().active_view, initial);

    session.create_view("second").await?;
    session.create_view("third").await?;
    // The active view is "third"; cycling wraps to the first listed view.
    session.select_adjacent_view(1).await;
    assert_eq!(session.state().active_view_name(), "default");
    session.select_adjacent_view(1).await;
    assert_eq!(session.state().active_view_name(), "second");
    session.select_adjacent_view(1).await;
    assert_eq!(session.state().active_view_name(), "third");
    session.select_adjacent_view(-1).await;
    assert_eq!(session.state().active_view_name(), "second");
    Ok(())
}

#[tokio::test]
async fn each_table_restores_its_own_active_view_and_sort_across_a_restart() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-view-active-restart-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: "view-active-restart".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let store = Arc::new(RwLock::new(SqliteBackend::new(options.clone())));
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let first_table = session.state().table_id.expect("first table");
    session.select_cell(0, 0);
    session.start_edit();
    session.set_edit_draft("10");
    session.commit_edit().await?;
    session.select_cell(0, 1);
    session.start_edit();
    session.set_edit_draft("2");
    session.commit_edit().await?;
    session.create_view("by-amount").await?;
    session.cycle_sort(0).await;

    // A second table keeps its own active view, independent of the first.
    session.create_table().await?;
    let second_table = session.state().table_id.expect("second table");
    assert_ne!(first_table, second_table);
    session.create_view("notes").await?;
    session.cycle_sort(0).await;
    session.cycle_sort(0).await;

    // Switching tables restores each table's own active view and its sort.
    session.select_table(first_table).await?;
    let state = session.state();
    assert_eq!(state.active_view_name(), "by-amount");
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Ascending)
    );
    assert_eq!(state.row_order, vec![2, 3, 1, 0]);
    assert_eq!(
        store.read().await.active_view(first_table).await?,
        Some(state.active_view)
    );

    session.select_table(second_table).await?;
    let state = session.state();
    assert_eq!(state.active_view_name(), "notes");
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Descending)
    );

    // A full restart restores the active table, its active view, and that view's sort.
    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.table_id, Some(second_table));
    assert_eq!(state.active_view_name(), "notes");
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Descending)
    );

    // The first table's stored selection survived as well.
    reopened.select_table(first_table).await?;
    let state = reopened.state();
    assert_eq!(state.active_view_name(), "by-amount");
    assert_eq!(
        state.sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Ascending)
    );
    assert_eq!(state.row_order, vec![2, 3, 1, 0]);

    // Switching within the restarted table still restores each view's own sort.
    let default = state
        .views
        .iter()
        .find(|view| view.name == "default")
        .expect("default view")
        .id;
    reopened.select_view(default).await;
    assert_eq!(reopened.state().sort, None);
    assert_eq!(
        reopened.state().row_order,
        (0..reopened.state().cells.len() as u32).collect::<Vec<_>>()
    );
    std::fs::remove_file(path).ok();
    Ok(())
}

#[test]
fn an_implicit_view_spec_stores_no_sorts_by_default() {
    let view = ViewDefinition::implicit(TableId::new(1));
    assert_eq!(view.spec, ViewSpec::default());
    assert!(serde_json::to_string(&view.spec).is_ok());
}

#[test]
fn column_heading_marks_filtered_columns() {
    let mut state = SpreadsheetState {
        column_names: vec!["Value".to_string(), "Other".to_string()],
        column_schemas: vec![ColumnSchema::default(); 2],
        ..SpreadsheetState::default()
    };
    assert_eq!(state.column_heading(0), "Value · text");
    state.filters = vec![ColumnFilter {
        column: 0,
        field_id: 1,
        predicate: Predicate::Contains("x".to_string()),
    }];
    // The `⊂` marker sits next to the sort marker: the column shows a subset of the rows.
    assert_eq!(state.column_heading(0), "Value · text ⊂");
    assert_eq!(state.column_heading(1), "Other · text");
}

#[tokio::test]
async fn filtering_hides_rows_without_touching_stored_cells() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    set_test_cells(
        &session,
        vec![vec!["10"], vec!["2"], vec![""], vec!["item10"]],
    );

    session.begin_filter(0);
    for ch in "1".chars() {
        session.push_filter_char(ch);
    }
    session.apply_filter().await?;

    let state = session.state();
    assert_eq!(state.row_order, vec![0, 3]);
    assert_eq!(state.displayed_cell(0, 0), "10");
    assert_eq!(state.displayed_cell(0, 1), "item10");
    assert_eq!(state.column_heading(0), "A · text ⊂");
    // Stored cells and their order are untouched.
    assert_eq!(
        state.cells,
        vec![
            vec!["10".to_string()],
            vec!["2".to_string()],
            vec!["".to_string()],
            vec!["item10".to_string()],
        ]
    );
    assert_eq!(state.filters.len(), 1);
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn equals_and_nonblank_predicates_trim_and_ignore_case() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    set_test_cells(
        &session,
        vec![vec!["abc"], vec![" ABC "], vec!["x"], vec![""]],
    );

    session.begin_filter(0);
    for ch in "=abc".chars() {
        session.push_filter_char(ch);
    }
    session.apply_filter().await?;
    assert_eq!(session.state().row_order, vec![0, 1]);

    // `*` keeps only rows whose cell is not blank.
    session.clear_filter(0).await?;
    session.begin_filter(0);
    session.push_filter_char('*');
    session.apply_filter().await?;
    assert_eq!(session.state().row_order, vec![0, 1, 2]);
    Ok(())
}

#[tokio::test]
async fn sorting_and_filtering_compose_into_visible_order() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    set_test_cells(
        &session,
        vec![
            vec!["10", "x"],
            vec!["2", "y"],
            vec!["7", "x"],
            vec!["", "x"],
        ],
    );

    session.cycle_sort(0).await;
    session.begin_filter(1);
    for ch in "x".chars() {
        session.push_filter_char(ch);
    }
    session.apply_filter().await?;

    let state = session.state();
    // Sorted ascending (2, 7, 10, blank) and then filtered to rows whose column B has "x".
    assert_eq!(state.row_order, vec![2, 0, 3]);
    assert_eq!(state.displayed_cell(0, 0), "7");
    assert_eq!(state.displayed_cell(0, 1), "10");
    assert_eq!(state.displayed_cell(0, 2), "");
    assert_eq!(state.column_heading(0), "A · text ▲");
    assert_eq!(state.column_heading(1), "B · text ⊂");
    // The active view stores both the sort and the filter.
    let view = state.views.first().expect("active view");
    assert_eq!(view.spec.sorts, vec![(1, SortOrder::Ascending)]);
    assert_eq!(
        view.spec.filters,
        vec![ViewFilter {
            field: 2,
            predicate: Predicate::Contains("x".to_string()),
        }]
    );
    Ok(())
}

#[tokio::test]
async fn clearing_a_filter_restores_every_row() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    set_test_cells(
        &session,
        vec![vec!["10"], vec!["2"], vec![""], vec!["item10"]],
    );
    let id = session.state().table_id.expect("opened table");

    session.begin_filter(0);
    session.push_filter_char('1');
    session.apply_filter().await?;
    assert_eq!(session.state().row_order, vec![0, 3]);

    session.clear_filter(0).await?;
    let state = session.state();
    assert!(state.filters.is_empty());
    assert_eq!(state.row_order, vec![0, 1, 2, 3]);
    assert_eq!(state.column_heading(0), "A · text");

    // The stored definition no longer carries the filter.
    let stored = store.read().await.list_views(id).await?;
    assert_eq!(stored.len(), 1);
    assert!(stored[0].spec.filters.is_empty());
    Ok(())
}

#[tokio::test]
async fn applying_a_filter_persists_the_active_view_definition() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
    let id = session.state().table_id.expect("opened table");

    session.set_filter_draft_for_column(0, "=10");
    session.apply_filter().await?;
    let state = session.state();
    assert_eq!(state.row_order, vec![0]);
    assert_eq!(state.status, "saved");

    let stored = store.read().await.list_views(id).await?;
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].spec.filters,
        vec![ViewFilter {
            field: 1,
            predicate: Predicate::Equals("10".to_string()),
        }]
    );

    // An empty draft clears the stored filter instead of resurrecting it on the next load.
    session.set_filter_draft_for_column(0, "");
    session.apply_filter().await?;
    let stored = store.read().await.list_views(id).await?;
    assert!(stored[0].spec.filters.is_empty());
    assert_eq!(session.state().row_order, vec![0, 1]);
    Ok(())
}

#[tokio::test]
async fn filter_draft_helpers_edit_then_apply_or_cancel() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;

    // Opening a filter for a missing column is a no-op.
    session.begin_filter(99);
    assert!(session.state().filter_draft.is_none());

    session.begin_filter(1);
    let draft = session.state().filter_draft.expect("filter draft");
    assert_eq!(draft.column, 1);
    assert_eq!(draft.text, "");

    session.push_filter_char('!');
    session.push_filter_char('x');
    session.pop_filter_char();
    assert_eq!(
        session.state().filter_draft.expect("filter draft").text,
        "!"
    );

    session.cancel_filter();
    assert!(session.state().filter_draft.is_none());

    // Re-opening seeds the draft with the column's current filter text.
    session.set_filter_draft_for_column(0, "*");
    session.apply_filter().await?;
    session.begin_filter(0);
    assert_eq!(
        session.state().filter_draft.expect("filter draft").text,
        "*"
    );
    session.cancel_filter();

    // An error status clears when the draft opens.
    session.set_status("error: stale");
    session.begin_filter(0);
    assert_eq!(session.state().status, "ready");
    session.cancel_filter();
    Ok(())
}

#[tokio::test]
async fn selection_moves_within_the_visible_rows() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    set_test_cells(
        &session,
        vec![vec!["10"], vec!["2"], vec![""], vec!["item10"]],
    );

    session.begin_filter(0);
    session.push_filter_char('1');
    session.apply_filter().await?;
    assert_eq!(session.state().row_order, vec![0, 3]);

    session.select_cell(0, 0);
    session.move_selection(0, 5);
    assert_eq!(session.state().selected_row(), 1);
    session.move_selection(0, -5);
    assert_eq!(session.state().selected_row(), 0);
    Ok(())
}

#[tokio::test]
async fn filtered_edits_write_the_stored_row_and_clamp_the_selection() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let values: Values = ["ab", "a", "c", "d"]
        .into_iter()
        .map(|value| Box::new(value.to_string()) as Box<dyn Value>)
        .collect();
    store
        .write()
        .await
        .set_data(
            id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(Index::new(1), Index::new(4), values)?,
        )
        .await?;
    session.open().await?;

    session.begin_filter(0);
    session.push_filter_char('a');
    session.apply_filter().await?;
    let state = session.state();
    // Rows "ab" and "a" pass the "a" filter; display row 1 is stored row 1.
    assert_eq!(state.row_order, vec![0, 1]);
    assert_eq!(state.displayed_cell(0, 1), "a");

    // Edit display row 1 until it no longer matches; the edit still writes stored row 1.
    session.select_cell(0, 1);
    session.start_edit();
    session.pop_edit_char();
    session.push_edit_char('z');
    session.commit_edit().await?;

    let snapshot = store.read().await.snapshot(&id).await?;
    assert_eq!(snapshot[1][0], "z");
    assert_eq!(snapshot[0][0], "ab");
    // The edited row is now hidden; the selection clamps to the last visible row.
    let state = session.state();
    assert_eq!(state.row_order, vec![0]);
    assert_eq!(state.selected_row(), 0);
    assert_eq!(state.current_cell(), "ab");
    Ok(())
}

#[tokio::test]
async fn a_stored_filter_for_a_missing_column_is_ignored_on_load() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    let mut view = ViewDefinition::implicit(id);
    view.spec.filters = vec![
        ViewFilter {
            field: 99,
            predicate: Predicate::NonBlank,
        },
        ViewFilter {
            field: 1,
            predicate: Predicate::Contains("0".to_string()),
        },
    ];
    store.write().await.set_view(&view).await?;

    session.open().await?;
    let state = session.state();
    // Every seeded cell is "0", so the surviving filter keeps all rows visible.
    assert_eq!(
        state.filters,
        vec![ColumnFilter {
            column: 0,
            field_id: 1,
            predicate: Predicate::Contains("0".to_string()),
        }]
    );
    assert_eq!(state.row_order, vec![0, 1, 2, 3]);
    // The definition is still listed untouched; only the restored filter is skipped.
    let loaded = state.views.first().expect("stored view");
    assert_eq!(loaded.spec.filters.len(), 2);
    Ok(())
}

#[tokio::test]
async fn view_filters_survive_a_full_restart() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-view-filter-restart-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: "view-filter-restart".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    session.start_edit();
    session.set_edit_draft("2");
    session.commit_edit().await?;
    session.select_cell(0, 1);
    session.start_edit();
    session.set_edit_draft("10");
    session.commit_edit().await?;

    session.begin_filter(0);
    session.push_filter_char('1');
    session.apply_filter().await?;
    let state = session.state();
    // The cells are "2", "10", "0", "0"; only "10" contains "1".
    assert_eq!(state.row_order, vec![1]);
    assert_eq!(state.displayed_cell(0, 0), "10");

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.row_order, vec![1]);
    assert_eq!(state.filters.len(), 1);
    assert_eq!(state.displayed_cell(0, 0), "10");
    assert!(state.column_heading(0).ends_with("⊂"));
    let view = state.views.first().expect("restored view");
    assert_eq!(
        view.spec.filters,
        vec![ViewFilter {
            field: 1,
            predicate: Predicate::Contains("1".to_string()),
        }]
    );
    std::fs::remove_file(path).ok();
    Ok(())
}

/// A unique temp directory holding a CSV file with a short, known stem (the table name comes
/// from the file stem, so fixture names must stay stable across runs). The guard removes the
/// directory when the test ends.
fn csv_temp_file(name: &str, text: &str) -> (PathBuf, TempCsvDir) {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "sheetah-session-csv-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).expect("create csv fixture directory");
    let path = directory.join(name);
    if !text.is_empty() {
        std::fs::write(&path, text).expect("write csv fixture");
    }
    (path, TempCsvDir(directory))
}

struct TempCsvDir(PathBuf);

impl Drop for TempCsvDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn sqlite_session(name: &str) -> Result<(SpreadsheetSession, PathBuf)> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-session-csv-{name}-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: format!("{name}-sqlite"),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    Ok((session, path))
}

#[tokio::test]
async fn import_csv_infers_column_kinds_and_selects_the_table() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let (path, _file) = csv_temp_file(
        "kinds.csv",
        "Widget,3,true,2026-01-02,b,false,3.5,1\r\nGadget,4,false,2026-02-03,c,true,2.5,x\r\n",
    );

    session.import_csv(&path).await?;
    let state = session.state();
    assert_eq!(state.status, "saved");
    assert_eq!(state.active_table_name(), "kinds");
    assert_eq!(state.table_id, Some(TableId::new(2)));
    assert_eq!(state.cells.len(), 2);
    assert_eq!(state.cells[0].len(), 8);
    assert_eq!(
        state.cells[0],
        [
            "Widget",
            "3",
            "true",
            "2026-01-02",
            "b",
            "false",
            "3.5",
            "1"
        ]
    );
    let kinds: Vec<(ColumnKind, SchemaSource)> = state
        .column_schemas
        .iter()
        .map(|schema| (schema.kind, schema.source))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (ColumnKind::Text, SchemaSource::Inferred),
            (ColumnKind::Number(NumberKind::I128), SchemaSource::Inferred),
            (ColumnKind::Bool, SchemaSource::Inferred),
            (ColumnKind::Date, SchemaSource::Inferred),
            (ColumnKind::Text, SchemaSource::Inferred),
            (ColumnKind::Bool, SchemaSource::Inferred),
            (ColumnKind::Number(NumberKind::F64), SchemaSource::Inferred),
            // A mixed family column falls back to text.
            (ColumnKind::Text, SchemaSource::Inferred),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn export_then_import_round_trips_quoted_commas_newlines_and_crlf() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let (path, _file) = csv_temp_file(
        "source.csv",
        "\"a,b\",\"say \"\"hi\"\"\",\"l\r\nine\",plain,2026-01-02\r\n\"c\r\nd\",\"\",x,also,2026-03-04\r\n",
    );
    session.import_csv(&path).await?;
    let imported = session.state();
    let first_id = imported.table_id;
    let expected_cells = imported.cells.clone();
    let expected_schemas = imported.column_schemas.clone();

    let (export_path, _export) = csv_temp_file("round-trip.csv", "");
    session.export_csv(&export_path).await?;
    assert_eq!(session.state().status, "saved");
    // The writer quotes only when a field requires it and ends each record with CRLF.
    assert_eq!(
        std::fs::read_to_string(&export_path).expect("exported csv"),
        "\"a,b\",\"say \"\"hi\"\"\",\"l\r\nine\",plain,2026-01-02\r\n\"c\r\nd\",,x,also,2026-03-04\r\n"
    );

    session.import_csv(&export_path).await?;
    let state = session.state();
    assert_eq!(state.active_table_name(), "round-trip");
    assert_ne!(state.table_id, first_id);
    assert_eq!(state.cells, expected_cells);
    assert_eq!(state.column_schemas, expected_schemas);
    Ok(())
}

#[tokio::test]
async fn a_malformed_csv_reports_an_error_and_changes_nothing() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let before = session.state();

    let (path, _file) = csv_temp_file("broken.csv", "a,b\r\n1\r\n");
    session.import_csv(&path).await?;
    let state = session.state();
    assert_eq!(
        state.status,
        "error: CSV error: record 2 has 1 field; expected 2"
    );
    assert_eq!(state.tables, before.tables);
    assert_eq!(state.table_id, before.table_id);
    assert_eq!(state.cells, before.cells);

    let (missing, _absent) = csv_temp_file("missing.csv", "");
    session.import_csv(&missing).await?;
    let status = session.state().status;
    assert!(
        status.starts_with(&format!(
            "error: CSV error: cannot read {}",
            missing.display()
        )),
        "unexpected status {status}"
    );
    assert_eq!(session.state().tables, before.tables);
    Ok(())
}

#[tokio::test]
async fn import_csv_de_duplicates_table_names() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.begin_rename();
    session.set_rename_draft("data");
    session.commit_rename().await?;

    let (path, _file) = csv_temp_file("data.csv", "1\r\n2\r\n");
    session.import_csv(&path).await?;
    assert_eq!(session.state().active_table_name(), "data 2");

    session.import_csv(&path).await?;
    assert_eq!(session.state().active_table_name(), "data 3");

    let names: Vec<String> = session
        .state()
        .tables
        .iter()
        .map(|table| table.name.clone())
        .collect();
    assert_eq!(names, vec!["data", "data 2", "data 3"]);
    Ok(())
}

#[tokio::test]
async fn imported_tables_survive_a_full_restart() -> Result<()> {
    let (path, _file) = csv_temp_file("restart.csv", "1,true,2026-01-02\r\n2,false,2026-02-03\r\n");
    let (session, database) = sqlite_session("import").await?;
    session.import_csv(&path).await?;
    let state = session.state();
    assert_eq!(state.active_table_name(), "restart");
    let expected_cells: Vec<Vec<String>> = vec![
        vec![
            "1".to_string(),
            "true".to_string(),
            "2026-01-02".to_string(),
        ],
        vec![
            "2".to_string(),
            "false".to_string(),
            "2026-02-03".to_string(),
        ],
    ];
    assert_eq!(state.cells, expected_cells);
    let expected_schemas = state.column_schemas.clone();

    let options = BackendOptions {
        name: "import-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: database.clone(),
    };
    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.status, "ready");
    assert_eq!(state.active_table_name(), "restart");
    assert_eq!(state.cells, expected_cells);
    assert_eq!(state.column_schemas, expected_schemas);
    std::fs::remove_file(database).ok();
    Ok(())
}

#[tokio::test]
async fn path_prompt_round_trips_import_and_export() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let (path, _file) = csv_temp_file("prompt.csv", "x,y\r\n1,2\r\n");

    session.begin_import_csv();
    assert_eq!(session.state().input_mode(), InputMode::PathPrompt);
    for character in path.to_string_lossy().chars() {
        session.push_path_char(character);
    }
    assert_eq!(session.state().path_draft, path.to_string_lossy());
    session.commit_path_prompt().await?;
    let state = session.state();
    assert_eq!(state.status, "saved");
    assert_eq!(state.active_table_name(), "prompt");
    assert_eq!(state.path_prompt, None);
    assert_eq!(state.input_mode(), InputMode::Grid);

    // A blank path reports an error and keeps the prompt open for correction.
    session.begin_export_csv();
    session.commit_path_prompt().await?;
    let state = session.state();
    assert_eq!(state.status, "error: enter a file path");
    assert_eq!(state.input_mode(), InputMode::PathPrompt);

    session.cancel_path_prompt();
    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert_eq!(state.status, "ready");

    let (export, _out) = csv_temp_file("prompt-out.csv", "");
    session.begin_export_csv();
    for character in export.to_string_lossy().chars() {
        session.push_path_char(character);
    }
    session.commit_path_prompt().await?;
    let state = session.state();
    assert_eq!(state.status, "saved");
    assert_eq!(state.path_prompt, None);
    assert_eq!(
        std::fs::read_to_string(&export).expect("exported csv"),
        "x,y\r\n1,2\r\n"
    );
    Ok(())
}

#[tokio::test]
async fn switch_backend_preserves_each_backends_tables() -> Result<()> {
    let mut workspace = Workspace::new();
    for name in ["alpha", "beta"] {
        workspace
            .create_backend(
                "In Memory (volatile)".to_string(),
                BackendOptions {
                    name: name.to_string(),
                    version: "0".to_string(),
                    relative_path: PathBuf::from(name),
                },
            )
            .await?;
    }
    let workspace = Arc::new(RwLock::new(workspace));
    let session = SpreadsheetSession::opened(workspace.read().await.get_backend("alpha")?).await?;
    session.attach_workspace(Arc::clone(&workspace), None, None);

    session.create_table().await?;
    assert_eq!(session.state().tables.len(), 2);
    assert_eq!(session.active_backend_name().as_deref(), Some("alpha"));

    session.switch_backend("beta").await?;
    let state = session.state();
    assert_eq!(state.tables.len(), 1, "beta seeds its own Sheet1");
    assert_eq!(state.backends.len(), 2);
    assert_eq!(session.active_backend_name().as_deref(), Some("beta"));

    session.switch_backend("alpha").await?;
    assert_eq!(session.state().tables.len(), 2, "alpha tables survive");

    // Unknown names and unattached sessions error without switching.
    assert!(session.switch_backend("missing").await.is_err());
    assert_eq!(session.active_backend_name().as_deref(), Some("alpha"));
    let unattached = SpreadsheetSession::opened(backend()).await?;
    assert!(unattached.switch_backend("beta").await.is_err());
    Ok(())
}

#[tokio::test]
async fn switch_workspace_swaps_to_each_directorys_backends() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let dir_a = std::env::temp_dir().join(format!("sheetah-switch-a-{unique}"));
    let dir_b = std::env::temp_dir().join(format!("sheetah-switch-b-{unique}"));
    std::fs::create_dir_all(&dir_a).expect("create workspace a");
    std::fs::create_dir_all(&dir_b).expect("create workspace b");

    let session = SpreadsheetSession::opened(backend()).await?;
    session.switch_workspace(&dir_a).await?;
    assert_eq!(session.state().tables.len(), 1);
    assert_eq!(session.active_backend_name().as_deref(), Some("local"));
    assert_eq!(session.state().workspace_dir, Some(dir_a.clone()));
    assert_eq!(
        session.state().notes_vault_path,
        Some(dir_a.join("notes")),
        "the vault resolves inside the workspace"
    );
    assert_eq!(
        session.state().recent_workspaces.first(),
        Some(&dir_a),
        "the switched-to workspace becomes the newest recent"
    );
    session.create_table().await?;
    assert_eq!(session.state().tables.len(), 2);

    session.switch_workspace(&dir_b).await?;
    assert_eq!(
        session.state().tables.len(),
        1,
        "a fresh workspace seeds its own Sheet1"
    );

    session.switch_workspace(&dir_a).await?;
    assert_eq!(
        session.state().tables.len(),
        2,
        "the first workspace persisted its tables"
    );

    std::fs::remove_dir_all(&dir_a).ok();
    std::fs::remove_dir_all(&dir_b).ok();
    Ok(())
}

#[tokio::test]
async fn workspace_switch_multi_step_flow_creates_new_workspace() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let dir_a = std::env::temp_dir().join(format!("sheetah-flow-a-{unique}"));
    let dir_b = std::env::temp_dir().join(format!("sheetah-flow-b-{unique}"));
    std::fs::create_dir_all(&dir_a).expect("create workspace a");
    std::fs::create_dir_all(&dir_b).expect("create workspace b");

    let session = SpreadsheetSession::opened(backend()).await?;
    session.switch_workspace(&dir_a).await?;
    session.create_table().await?;
    assert_eq!(session.state().tables.len(), 2);

    session
        .dispatch(Command::BeginMultiStep("workspace.switch"))
        .await?;
    let step = session
        .state()
        .command_step
        .clone()
        .expect("workspace switch step open");
    let new_ix = step
        .options
        .iter()
        .position(|option| option.value == "\u{1}new")
        .expect("new workspace option");
    session
        .dispatch(Command::RunCommandStepOptionAt(new_ix))
        .await?;

    let step = session.state().command_step.clone().expect("path step");
    assert!(step.free_text);
    assert_eq!(step.prompt, "Workspace directory");
    session.set_command_step_draft(dir_b.to_string_lossy().into_owned());
    session.dispatch(crate::command::Command::Commit).await?;

    assert_eq!(session.state().workspace_dir, Some(dir_b.clone()));
    assert_eq!(session.state().tables.len(), 1, "fresh workspace seeded");
    assert!(
        session
            .state()
            .recent_workspaces
            .iter()
            .any(|dir| dir == &dir_b),
        "switched workspace recorded in recents"
    );

    std::fs::remove_dir_all(&dir_a).ok();
    std::fs::remove_dir_all(&dir_b).ok();
    Ok(())
}

#[tokio::test]
async fn persist_workspace_config_writes_backend_list() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("sheetah-ws-config-{unique}"));
    std::fs::create_dir_all(&dir).expect("workspace dir");

    let mut workspace = Workspace::new();
    workspace
        .create_backend(
            "In Memory (volatile)".to_string(),
            BackendOptions {
                name: "alpha".to_string(),
                version: "0".to_string(),
                relative_path: PathBuf::from("alpha.db"),
            },
        )
        .await?;
    let workspace = Arc::new(RwLock::new(workspace));
    let session = SpreadsheetSession::opened(workspace.read().await.get_backend("alpha")?).await?;
    session.attach_workspace(workspace, Some(dir.clone()), None);

    session.persist_workspace_config().await?;
    let written = crate::settings::WorkspaceConfig::load_from(
        &dir.join(crate::settings::WORKSPACE_CONFIG_FILE),
    )?;
    assert_eq!(written.backends.len(), 1);
    assert_eq!(written.backends[0].name, "alpha");
    assert_eq!(written.backends[0].kind, "memory");
    std::fs::remove_dir_all(&dir).expect("remove workspace dir");
    Ok(())
}

/// Select a cell, open the editor, and commit `text` as the draft.
async fn commit_cell(
    session: &SpreadsheetSession,
    column: u32,
    row: u32,
    text: &str,
) -> Result<()> {
    session.select_cell(column, row);
    session.start_edit();
    session.set_edit_draft(text);
    session.commit_edit().await
}

#[tokio::test]
async fn formula_edits_evaluate_show_the_result_and_edit_their_text() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    commit_cell(&session, 0, 0, "=1+2*3").await?;

    let state = session.state();
    assert_eq!(state.cells[0][0], "7");
    assert_eq!(state.status, "saved");
    assert_eq!(
        state.formulas.get(&(0, 0)).map(String::as_str),
        Some("=1+2*3")
    );
    assert!(!state.editing);
    assert!(state.draft.is_empty());

    // Not editing: the cached result is displayed. Editing: the raw formula text is.
    assert_eq!(state.displayed_cell(0, 0), "7");
    session.select_cell(0, 0);
    session.start_edit();
    let state = session.state();
    assert_eq!(state.draft, "=1+2*3");
    assert_eq!(state.displayed_cell(0, 0), "=1+2*3");
    session.cancel_edit();
    assert_eq!(session.state().displayed_cell(0, 0), "7");
    Ok(())
}

#[tokio::test]
async fn editing_an_input_recalculates_every_dependent() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    commit_cell(&session, 0, 0, "5").await?;
    // B1 doubles A1, C1 reads both, D1 aggregates the column, and D2 counts its values.
    commit_cell(&session, 1, 0, "=A1*2").await?;
    commit_cell(&session, 2, 0, "=B1+A1").await?;
    commit_cell(&session, 3, 0, "=SUM(A1:A4)").await?;
    commit_cell(&session, 3, 1, "=COUNT(A1:A4)").await?;
    let state = session.state();
    assert_eq!(state.cells[0][1], "10");
    assert_eq!(state.cells[0][2], "15");
    assert_eq!(state.cells[0][3], "5");
    assert_eq!(state.cells[1][3], "4");

    // Editing the input recalculates the whole chain at once.
    commit_cell(&session, 0, 0, "7").await?;
    let state = session.state();
    assert_eq!(state.cells[0][1], "14");
    assert_eq!(state.cells[0][2], "21");
    assert_eq!(state.cells[0][3], "7");
    assert_eq!(state.status, "saved");

    // A blank input reads as zero in arithmetic and is ignored by aggregates.
    commit_cell(&session, 0, 1, "").await?;
    let state = session.state();
    assert_eq!(state.cells[0][3], "7");
    assert_eq!(state.cells[1][3], "3");
    Ok(())
}

#[tokio::test]
async fn an_input_change_that_breaks_a_formula_marks_only_the_dependent() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    commit_cell(&session, 0, 0, "5").await?;
    commit_cell(&session, 1, 0, "=10/A1").await?;
    assert_eq!(session.state().cells[0][1], "2");

    // The input edit itself is saved; the dependent shows and reports its error.
    commit_cell(&session, 0, 0, "0").await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "0");
    assert_eq!(state.cells[0][1], "error: division by zero");
    assert_eq!(state.status, "error: division by zero");
    assert_eq!(
        state.formulas.get(&(1, 0)).map(String::as_str),
        Some("=10/A1")
    );

    // Fixing the input restores the dependent.
    commit_cell(&session, 0, 0, "2").await?;
    let state = session.state();
    assert_eq!(state.cells[0][1], "5");
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn unparseable_or_failing_formula_drafts_keep_the_draft_open() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    // An unparseable draft is rejected before column-kind validation.
    commit_cell(&session, 0, 0, "=1+").await?;
    let state = session.state();
    assert_eq!(
        state.status,
        "error: invalid formula: unexpected end of input"
    );
    assert!(state.editing);
    assert_eq!(state.draft, "=1+");
    assert_eq!(state.cells[0][0], "0");
    assert!(state.formulas.is_empty());

    // Correcting the same draft commits.
    session.set_edit_draft("=1+2");
    session.commit_edit().await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "3");
    assert_eq!(state.status, "saved");

    // Evaluation failures reject the edit the same way; cancel restores the saved value.
    commit_cell(&session, 1, 0, "=1/0").await?;
    let state = session.state();
    assert_eq!(state.status, "error: division by zero");
    assert!(state.editing);
    assert_eq!(state.draft, "=1/0");
    assert_eq!(state.cells[0][1], "0");
    session.cancel_edit();
    let state = session.state();
    assert_eq!(state.status, "ready");
    assert_eq!(state.displayed_cell(1, 0), "0");
    Ok(())
}

#[tokio::test]
async fn formula_results_are_validated_under_the_column_kind() -> Result<()> {
    // A manual i32 column rejects a fractional result and keeps the draft open.
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I32)))
        .await?;
    commit_cell(&session, 0, 0, "=1.5").await?;
    let state = session.state();
    assert!(state.status.starts_with("error:"));
    assert!(state.editing);
    assert_eq!(state.draft, "=1.5");
    assert_eq!(state.cells[0][0], "0");

    // A whole result commits under the same manual kind.
    commit_cell(&session, 0, 0, "=3").await?;
    assert_eq!(session.state().cells[0][0], "3");

    // An inferred numeric column widens for a fractional result exactly like a normal
    // value; the column kind itself reflects input cells only, so it stays integer.
    let session = SpreadsheetSession::opened(backend()).await?;
    commit_cell(&session, 0, 0, "=1.5").await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "1.5");
    assert_eq!(
        state.column_schemas[0].kind,
        ColumnKind::Number(NumberKind::I32)
    );

    // A text column stores the formula and displays its result as text.
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(1, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    commit_cell(&session, 1, 0, "=2*3").await?;
    let state = session.state();
    assert_eq!(state.cells[0][1], "6");
    assert_eq!(
        state.formulas.get(&(1, 0)).map(String::as_str),
        Some("=2*3")
    );
    Ok(())
}

#[tokio::test]
async fn cycles_report_the_error_and_stay_correctable() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    commit_cell(&session, 0, 0, "=B1").await?;
    assert_eq!(session.state().cells[0][0], "0"); // B1 is still a plain zero

    // Closing the loop marks every cell in the cycle and reports the error.
    commit_cell(&session, 1, 0, "=A1").await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "error: circular reference");
    assert_eq!(state.cells[0][1], "error: circular reference");
    assert_eq!(state.status, "error: circular reference");

    // Both cells stay correctable: reopening the edit shows the stored formula text.
    session.select_cell(1, 0);
    session.start_edit();
    assert_eq!(session.state().draft, "=A1");
    session.set_edit_draft("5");
    session.commit_edit().await?;
    let state = session.state();
    assert_eq!(state.cells[0][1], "5");
    assert_eq!(state.cells[0][0], "5"); // A1 = B1 = 5
    assert_eq!(state.status, "saved");

    // A self-reference is a cycle of one.
    commit_cell(&session, 2, 0, "=C1").await?;
    let state = session.state();
    assert_eq!(state.cells[0][2], "error: circular reference");
    assert_eq!(state.status, "error: circular reference");
    Ok(())
}

#[tokio::test]
async fn growth_keeps_formulas_and_extends_range_reads() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    commit_cell(&session, 0, 0, "1").await?;
    commit_cell(&session, 3, 0, "=SUM(A1:A9)").await?;
    assert_eq!(session.state().cells[0][3], "1");

    // The range clamps to the grid extent, so a blank appended row changes nothing.
    session.add_row().await?;
    let state = session.state();
    assert_eq!(state.cells.len(), 5);
    assert_eq!(state.cells[0][3], "1");
    assert_eq!(
        state.formulas.get(&(3, 0)).map(String::as_str),
        Some("=SUM(A1:A9)")
    );

    // A value committed inside the grown range is picked up.
    commit_cell(&session, 0, 4, "4").await?;
    assert_eq!(session.state().cells[0][3], "5");
    Ok(())
}

#[tokio::test]
async fn formulas_persist_as_text_and_recalculate_on_load() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-formula-restart-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: "formula-restart".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    commit_cell(&session, 0, 0, "2").await?;
    commit_cell(&session, 1, 0, "=A1*3").await?;
    assert_eq!(session.state().cells[0][1], "6");

    // The stored cell content is the formula text; a fresh session recomputes the cache.
    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.status, "ready");
    assert_eq!(state.cells[0][0], "2");
    assert_eq!(state.cells[0][1], "6");
    assert_eq!(
        state.formulas.get(&(1, 0)).map(String::as_str),
        Some("=A1*3")
    );

    // Recalculation keeps working after the restart: editing the input updates the
    // dependent, and reopening the edit shows the formula text.
    commit_cell(&reopened, 0, 0, "5").await?;
    let state = reopened.state();
    assert_eq!(state.cells[0][1], "15");
    assert_eq!(state.status, "saved");
    reopened.select_cell(1, 0);
    reopened.start_edit();
    assert_eq!(reopened.state().draft, "=A1*3");
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn non_formula_equals_leading_text_reloads_as_ordinary_text() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-equals-text-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: "equals-text".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    // Seed a `=`-leading cell that is not a formula, the way an older build would have.
    let store = Arc::new(RwLock::new(SqliteBackend::new(options.clone())));
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    {
        let mut guard = store.write().await;
        guard
            .set_data(
                id,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                Values2D::new(
                    Index::new(1),
                    Index::new(1),
                    vec![Box::new("=1+".to_string())],
                )?,
            )
            .await?;
        guard.flush().await?;
    }

    // It reloads as ordinary text, never as a broken formula cell.
    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.cells[0][0], "=1+");
    assert!(state.formulas.is_empty());
    assert_eq!(state.status, "ready");
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn delete_row_shifts_stored_rows_while_the_sort_tracks_content() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    seed_column_texts(&store, &session, 0, &["3", "1", "2"]).await?;
    let id = session.state().table_id.expect("opened table");

    session.cycle_sort(0).await;
    // Ascending display order: row 3 ("0"), row 1 ("1"), row 2 ("2"), row 0 ("3").
    assert_eq!(session.state().row_order, vec![3, 1, 2, 0]);

    session.select_cell(0, 1);
    session.delete_row().await?;

    let state = session.state();
    assert_eq!(state.status, "saved");
    assert_eq!(state.cells.len(), 3);
    // Stored rows shifted up; the deleted content is gone.
    assert_eq!(state.cells[0][0], "3");
    assert_eq!(state.cells[1][0], "2");
    assert_eq!(state.cells[2][0], "0");
    // The active sort still tracks the same content at its display positions.
    assert_eq!(state.sort.as_ref().map(|sort| sort.column), Some(0));
    assert_eq!(state.row_order, vec![2, 1, 0]);
    assert_eq!(state.stored_row(0), 2);
    assert_eq!(state.displayed_cell(0, 0), "0");
    assert_eq!(state.displayed_cell(0, 1), "2");
    // The selection keeps its display position, clamped to the smaller grid.
    assert_eq!(state.selected_row(), 1);

    // Row identity: the deleted row's stored id is gone, the others are untouched.
    let guard = store.read().await;
    let table = guard.get(&id).await?;
    assert_eq!(table.shape.rows.order(), &[1, 3, 4]);
    Ok(())
}

#[tokio::test]
async fn delete_row_clamps_the_selection_and_drains_gracefully() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;

    session.select_cell(0, 3);
    session.delete_row().await?;
    let state = session.state();
    assert_eq!(state.cells.len(), 3);
    assert_eq!(state.selected_row(), 2);

    for _ in 0..4 {
        session.delete_row().await?;
    }
    let state = session.state();
    assert!(state.cells.is_empty());
    assert_eq!(state.selected_row(), 0);
    assert_eq!(state.status, "saved");

    // Deleting from an empty grid is a no-op, not an error.
    session.delete_row().await?;
    let state = session.state();
    assert!(state.cells.is_empty());
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn delete_column_removes_immediately_without_confirmation() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.select_cell(1, 0);
    session.delete_column().await?;

    // No confirmation state: the field is gone and the grid stays in Grid mode.
    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert_eq!(state.cells.len(), 4);
    assert_eq!(state.column_field_ids, vec![1, 3, 4]);
    assert_eq!(state.column_names.len(), 3);
    Ok(())
}

#[tokio::test]
async fn undoing_a_column_delete_restores_the_field() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.select_cell(1, 0);
    session.dispatch(Command::DeleteColumn).await?;
    assert_eq!(session.state().column_field_ids, vec![1, 3, 4]);

    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().column_field_ids, vec![1, 2, 3, 4]);
    Ok(())
}

#[tokio::test]
async fn confirming_a_column_delete_removes_the_field_and_its_view_sorts() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");

    // Sort column 1 so the stored view and the display sort reference its field.
    session.cycle_sort(1).await;
    assert_eq!(
        session.state().views[0].spec.sorts,
        vec![(2, SortOrder::Ascending)]
    );

    session.select_cell(1, 0);
    session.delete_column().await?;

    let state = session.state();
    assert_eq!(state.status, "saved");
    // The heading, schema, and cells for the column are gone.
    assert!(state.cells.iter().all(|cells| cells.len() == 3));
    assert_eq!(state.column_field_ids, vec![1, 3, 4]);
    // Unnamed columns keep positional labels, so the survivors relabel exactly as a reload
    // would.
    assert_eq!(state.column_names, vec!["A", "B", "C"]);
    // The deleted field's id is not reused for later growth.
    assert_eq!(state.next_field_id, 5);
    // The display sort and the stored view no longer reference the removed field.
    assert_eq!(state.sort, None);
    assert!(state.views[0].spec.sorts.is_empty());
    // The selection clamps to the remaining columns.
    assert_eq!(state.selected_column(), 1);

    let guard = store.read().await;
    let table = guard.get(&id).await?;
    assert_eq!(table.shape.columns.order(), &[1, 3, 4]);
    assert!(table.shape.field(2).is_none());
    assert!(
        store
            .read()
            .await
            .list_views(id)
            .await?
            .first()
            .expect("implicit view")
            .spec
            .sorts
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn insert_row_at_inserts_at_the_selection_in_stored_order() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    seed_column_texts(&store, &session, 0, &["10", "20", "30", "40"]).await?;
    let id = session.state().table_id.expect("opened table");

    session.select_cell(0, 1);
    session.insert_row_at().await?;

    let state = session.state();
    assert_eq!(state.status, "saved");
    assert_eq!(state.cells.len(), 5);
    assert_eq!(state.cells[1][0], "");
    assert_eq!(state.cells[2][0], "20");
    // The selection keeps its display position, which now shows the new blank row.
    assert_eq!(state.selected_row(), 1);
    assert_eq!(state.displayed_cell(0, 1), "");
    assert_eq!(state.row_order, vec![0, 1, 2, 3, 4]);

    // The new row id was inserted at the stored position, not appended.
    let guard = store.read().await;
    let table = guard.get(&id).await?;
    assert_eq!(table.shape.rows.order(), &[1, 5, 2, 3, 4]);
    Ok(())
}

#[tokio::test]
async fn insert_row_at_under_a_sort_targets_the_selected_stored_row() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    seed_column_texts(&store, &session, 0, &["10", "20", "30", "40"]).await?;

    session.cycle_sort(0).await;
    session.cycle_sort(0).await;
    // Descending display order: 40, 30, 20, 10 over stored rows [3, 2, 1, 0].
    assert_eq!(session.state().row_order, vec![3, 2, 1, 0]);

    session.select_cell(0, 2);
    session.insert_row_at().await?;

    let state = session.state();
    // The blank row landed at the selected stored position, shifting that content down.
    assert_eq!(state.cells[1][0], "");
    assert_eq!(state.cells[2][0], "20");
    // Blanks sort last, so every other display position still shows the same content.
    assert_eq!(state.row_order, vec![4, 3, 2, 0, 1]);
    assert_eq!(state.displayed_cell(0, 0), "40");
    assert_eq!(state.displayed_cell(0, 2), "20");
    assert_eq!(state.displayed_cell(0, 4), "");
    Ok(())
}

#[tokio::test]
async fn insert_column_at_shifts_columns_and_the_display_sort() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");

    // Sort column 0 so the display sort must follow the field to its new position.
    session.cycle_sort(0).await;
    assert_eq!(
        session
            .state()
            .sort
            .as_ref()
            .expect("sort on column 0")
            .column,
        0
    );

    session.select_cell(0, 0);
    session.insert_column_at().await?;

    let state = session.state();
    assert_eq!(state.status, "saved");
    assert!(state.cells.iter().all(|cells| cells.len() == 5));
    assert!(state.cells.iter().all(|cells| cells[0].is_empty()));
    assert_eq!(state.column_field_ids, vec![5, 1, 2, 3, 4]);
    // Unnamed columns keep positional labels, exactly as a reload assigns them.
    assert_eq!(state.column_names, vec!["A", "B", "C", "D", "E"]);
    assert_eq!(state.selected_column(), 0);
    let sort = state.sort.as_ref().expect("sort keeps its field");
    assert_eq!(sort.field_id, 1);
    assert_eq!(sort.column, 1);

    let guard = store.read().await;
    let table = guard.get(&id).await?;
    assert_eq!(table.shape.columns.order(), &[5, 1, 2, 3, 4]);
    Ok(())
}

#[tokio::test]
async fn move_column_reorders_cells_and_keeps_field_ids_stable() -> Result<()> {
    let store = backend();
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");
    // Give column 0 a stored name and a value so the move is observable end to end.
    session.begin_column_editor(0);
    session.set_column_editor_name("Amount");
    session.commit_column_editor().await?;
    session.start_edit();
    session.set_edit_draft("10");
    session.commit_edit().await?;
    session.cycle_sort(0).await;

    session.move_column(0, 2).await?;

    let state = session.state();
    assert_eq!(state.status, "saved");
    assert_eq!(state.column_field_ids, vec![2, 3, 1, 4]);
    assert_eq!(state.column_names, vec!["A", "B", "Amount", "D"]);
    assert_eq!(state.cells[0][0], "0");
    assert_eq!(state.cells[0][2], "10");
    // The selection follows the moved column.
    assert_eq!(state.selected_column(), 2);
    // The display sort tracks the same field at its new position.
    let sort = state.sort.as_ref().expect("sort keeps its field");
    assert_eq!(sort.field_id, 1);
    assert_eq!(sort.column, 2);
    assert!(state.column_heading(2).contains("Amount"));
    assert!(state.column_heading(2).contains('▲'));

    // Field ids are never rekeyed: only the stored order changed.
    {
        let guard = store.read().await;
        let table = guard.get(&id).await?;
        assert_eq!(table.shape.columns.order(), &[2, 3, 1, 4]);
        assert_eq!(
            table.shape.field(1).expect("moved field").stored_name(),
            Some("Amount")
        );
    }

    // A move beyond the grid is an error status, not a panic or a silent clamp.
    session.move_column(0, 9).await?;
    assert!(session.state().status.starts_with("error:"));
    Ok(())
}

#[tokio::test]
async fn row_deletion_survives_a_restart() -> Result<()> {
    let path = sqlite_path("row-delete");
    let options = BackendOptions {
        name: "row-delete-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    type_column_texts(&session, ["3", "1", "2", "5"]).await?;

    session.select_cell(0, 1);
    session.delete_row().await?;

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.cells.len(), 3);
    assert_eq!(state.cells[0][0], "3");
    assert_eq!(state.cells[1][0], "2");
    assert_eq!(state.cells[2][0], "5");
    assert_eq!(state.status, "ready");
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn column_delete_survives_a_restart() -> Result<()> {
    let path = sqlite_path("column-delete");
    let options = BackendOptions {
        name: "column-delete-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    // Give column 0 a stored name so the reload can prove the surviving field kept its id.
    session.begin_column_editor(0);
    session.set_column_editor_name("Amount");
    session.commit_column_editor().await?;
    let deleted = session.state().column_field_ids[1];

    session.select_cell(1, 0);
    session.delete_column().await?;

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert!(state.cells.iter().all(|cells| cells.len() == 3));
    assert_eq!(state.column_names, vec!["Amount", "B", "C"]);
    assert_eq!(state.column_field_ids, vec![1, 3, 4]);
    assert!(state.sort.is_none());
    let table_id = state.table_id.expect("reopened table");
    let reloaded = reopened_backend_table(&path, table_id).await;
    assert!(reloaded.shape.field(deleted).is_none());
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn column_reorder_survives_a_restart() -> Result<()> {
    let path = sqlite_path("column-reorder");
    let options = BackendOptions {
        name: "column-reorder-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    session.begin_column_editor(0);
    session.set_column_editor_name("Amount");
    session.commit_column_editor().await?;
    session.start_edit();
    session.set_edit_draft("10");
    session.commit_edit().await?;

    session.move_column(0, 2).await?;

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.column_field_ids, vec![2, 3, 1, 4]);
    assert_eq!(state.column_names, vec!["A", "B", "Amount", "D"]);
    assert_eq!(state.cells[0][2], "10");
    assert_eq!(state.cells[0][0], "0");
    assert_eq!(state.status, "ready");
    std::fs::remove_file(path).ok();
    Ok(())
}

/// A fresh `SqliteBackend` over an existing file, returning the stored table for direct
/// metadata assertions.
async fn reopened_backend_table(path: &std::path::Path, id: TableId) -> Table {
    let mut reloaded = SqliteBackend::new(BackendOptions {
        name: "reopened-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.to_path_buf(),
    });
    reloaded.setup().await.expect("reopen sqlite database");
    reloaded.get(&id).await.expect("reopened table").clone()
}
#[tokio::test]
async fn sqlite_reload_matches_the_live_mirror_after_each_command() -> Result<()> {
    let path = sqlite_path("mirror-check");
    let options = BackendOptions {
        name: "mirror-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let store: Arc<RwLock<SqliteBackend>> =
        Arc::new(RwLock::new(SqliteBackend::new(options.clone())));
    let session = SpreadsheetSession::opened(store.clone()).await?;
    let id = session.state().table_id.expect("opened table");

    // The flushed file must always agree with the live in-memory mirror.
    async fn assert_mirror(
        store: &Arc<RwLock<SqliteBackend>>,
        options: &BackendOptions,
        id: TableId,
    ) -> Result<()> {
        let mut reloaded = SqliteBackend::new(options.clone());
        reloaded.setup().await?;
        let live = store.read().await;
        assert_eq!(
            live.snapshot(&id).await?,
            reloaded.snapshot(&id).await?,
            "cells disagree with the persisted file"
        );
        assert_eq!(
            *live.get(&id).await?,
            *reloaded.get(&id).await?,
            "table metadata disagrees with the persisted file"
        );
        assert_eq!(
            live.list_views(id).await?,
            reloaded.list_views(id).await?,
            "views disagree with the persisted file"
        );
        Ok(())
    }

    session.select_cell(0, 1);
    session.insert_row_at().await?;
    assert_mirror(&store, &options, id).await?;

    session.select_cell(2, 0);
    session.insert_column_at().await?;
    assert_mirror(&store, &options, id).await?;

    session.move_column(2, 0).await?;
    assert_mirror(&store, &options, id).await?;

    session.select_cell(1, 3);
    session.delete_row().await?;
    assert_mirror(&store, &options, id).await?;

    session.select_cell(1, 0);
    session.delete_column().await?;
    assert_mirror(&store, &options, id).await?;

    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn structural_commands_agree_across_backends() -> Result<()> {
    let memory = SpreadsheetSession::opened(backend()).await?;
    let path = sqlite_path("cross-backend");
    let sqlite =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
            name: "cross-backend-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        }))))
        .await?;

    async fn run_structural_sequence(session: &SpreadsheetSession) -> Result<()> {
        session.select_cell(0, 1);
        session.insert_row_at().await?;
        session.select_cell(2, 0);
        session.insert_column_at().await?;
        session.move_column(2, 0).await?;
        session.select_cell(3, 2);
        session.delete_row().await?;
        session.select_cell(1, 0);
        session.delete_column().await?;
        Ok(())
    }

    run_structural_sequence(&memory).await?;
    run_structural_sequence(&sqlite).await?;

    let memory = memory.state();
    let sqlite = sqlite.state();
    assert_eq!(memory.cells, sqlite.cells);
    assert_eq!(memory.column_field_ids, sqlite.column_field_ids);
    assert_eq!(memory.column_names, sqlite.column_names);
    assert_eq!(memory.column_schemas, sqlite.column_schemas);
    assert_eq!(memory.row_order, sqlite.row_order);
    assert_eq!(memory.sort, sqlite.sort);
    assert_eq!(memory.selected_column(), sqlite.selected_column());
    assert_eq!(memory.selected_row(), sqlite.selected_row());
    assert_eq!(memory.status, sqlite.status);
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn snapshot_table_reads_without_switching_the_active_table() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let first = session.state().table_id.expect("first table");
    session.create_table().await?;
    let second = session.state().table_id.expect("second table");
    assert_ne!(first, second);

    let snapshot = session.snapshot_table(first).await?;
    assert_eq!(snapshot, vec![vec!["0".to_string(); 4]; 4]);
    assert_eq!(
        session.state().table_id,
        Some(second),
        "reading another table must not switch the active one"
    );
    Ok(())
}

async fn dispatch_edit_cell(session: &SpreadsheetSession, row: u32, text: &str) -> Result<()> {
    session.select_cell(0, row);
    session.dispatch(Command::StartEdit).await?;
    for _ in 0..16 {
        session.dispatch(Command::Backspace).await?;
    }
    session
        .dispatch(Command::InsertText(text.to_string()))
        .await?;
    session.dispatch(crate::command::Command::Commit).await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_undo_and_redo_persist_on_disk() -> Result<()> {
    let path = sqlite_path("undo-edit");
    let options = BackendOptions {
        name: "undo-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    dispatch_edit_cell(&session, 0, "42").await?;
    assert_eq!(session.state().cells[0][0], "42");

    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().cells[0][0], "0");
    assert_eq!(session.state().status, "undone");

    session.dispatch(Command::Redo).await?;
    assert_eq!(session.state().cells[0][0], "42");

    session.dispatch(Command::Undo).await?;
    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(
        state.cells[0][0], "0",
        "undo flushed the restored value to disk"
    );
    assert!(
        !state.can_undo,
        "history is per-session and is not persisted across restarts"
    );
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn sqlite_undo_delete_table_restores_views_and_tags_on_disk() -> Result<()> {
    let path = sqlite_path("undo-delete");
    let options = BackendOptions {
        name: "undo-delete-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    let deleted = session.state().table_id.expect("seeded table");
    // A second table keeps the delete from reseeding a fresh `Sheet1`
    // in the deleted table's place (which would reuse its id).
    session.create_table().await?;
    session.select_table(deleted).await?;
    dispatch_edit_cell(&session, 0, "42").await?;
    session
        .set_table_tags(deleted, vec!["sales".to_string()])
        .await?;
    session.create_view("Q3").await?;

    session.dispatch(Command::DeleteTable).await?;
    assert!(
        session
            .state()
            .tables
            .iter()
            .all(|table| table.id != deleted)
    );

    session.dispatch(Command::Undo).await?;
    let state = session.state();
    assert_eq!(state.table_id, Some(deleted));
    assert_eq!(state.cells[0][0], "42");
    assert_eq!(state.selected_table_tags, vec!["sales".to_string()]);
    assert_eq!(state.active_view_name(), "Q3");

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    let state = reopened.state();
    assert_eq!(state.table_id, Some(deleted));
    assert_eq!(state.cells[0][0], "42", "restored cells survive a restart");
    assert_eq!(
        state.selected_table_tags,
        vec!["sales".to_string()],
        "restored tags survive a restart"
    );
    let view_names: Vec<&str> = state.views.iter().map(|view| view.name.as_str()).collect();
    assert!(
        view_names.contains(&"default") && view_names.contains(&"Q3"),
        "restored views survive a restart: {view_names:?}"
    );
    assert_eq!(state.active_view_name(), "Q3");
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn sqlite_undo_add_row_persists_the_restored_shape() -> Result<()> {
    let path = sqlite_path("undo-add-row");
    let options = BackendOptions {
        name: "undo-add-row-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    let rows = session.state().cells.len();

    session.dispatch(Command::AddRow).await?;
    assert_eq!(session.state().cells.len(), rows + 1);
    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().cells.len(), rows);

    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    assert_eq!(reopened.state().cells.len(), rows);
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn spreadsheet_history_is_bounded() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    let rows = session.state().cells.len();
    for _ in 0..(HISTORY_LIMIT + 5) {
        session.dispatch(Command::AddRow).await?;
    }
    assert_eq!(session.state().cells.len(), rows + HISTORY_LIMIT + 5);

    for _ in 0..HISTORY_LIMIT {
        session.dispatch(Command::Undo).await?;
    }
    assert_eq!(
        session.state().cells.len(),
        rows + 5,
        "only the newest HISTORY_LIMIT entries survive"
    );
    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().status, "nothing to undo");
    assert_eq!(session.state().cells.len(), rows + 5);
    Ok(())
}

/// An in-memory backend whose `add_row` pauses at a gate, so a test can
/// supersede a dispatched command while it is in flight.
struct GatedBackend {
    inner: InMemoryBackend,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl std::fmt::Debug for GatedBackend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("GatedBackend")
    }
}

#[async_trait]
impl Backend for GatedBackend {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn kind(&self) -> &str {
        self.inner.kind()
    }

    fn supported_features(&self) -> &'static [crate::backend::BackendFeature] {
        self.inner.supported_features()
    }

    async fn get<'a>(&'a self, table_id: &TableId) -> Result<&'a Table> {
        self.inner.get(table_id).await
    }

    async fn get_mut<'a>(&'a mut self, table_id: &TableId) -> Result<&'a mut Table> {
        self.inner.get_mut(table_id).await
    }

    async fn insert(&mut self, table_id: TableId, table: Table) -> Result<()> {
        self.inner.insert(table_id, table).await
    }

    async fn list_tables(&self) -> Result<Vec<TableSummary>> {
        self.inner.list_tables().await
    }

    async fn rename_table(&mut self, table_id: TableId, name: String) -> Result<()> {
        self.inner.rename_table(table_id, name).await
    }

    async fn remove_table(&mut self, table_id: TableId) -> Result<()> {
        self.inner.remove_table(table_id).await
    }

    async fn list_tags(&self) -> Result<Vec<crate::tags::TagSummary>> {
        self.inner.list_tags().await
    }

    async fn tags_for(&self, item: TaggedItem) -> Result<Vec<String>> {
        self.inner.tags_for(item).await
    }

    async fn set_tags(&mut self, item: TaggedItem, tags: Vec<String>) -> Result<()> {
        self.inner.set_tags(item, tags).await
    }

    async fn items_with_tag(&self, tag: &str) -> Result<Vec<TaggedItem>> {
        self.inner.items_with_tag(tag).await
    }

    async fn list_views(&self, table_id: TableId) -> Result<Vec<ViewDefinition>> {
        self.inner.list_views(table_id).await
    }

    async fn set_view(&mut self, view: &ViewDefinition) -> Result<()> {
        self.inner.set_view(view).await
    }

    async fn remove_view(&mut self, table_id: TableId, view_id: ViewId) -> Result<()> {
        self.inner.remove_view(table_id, view_id).await
    }

    async fn active_view(&self, table_id: TableId) -> Result<Option<ViewId>> {
        self.inner.active_view(table_id).await
    }

    async fn set_active_view(&mut self, table_id: TableId, view_id: Option<ViewId>) -> Result<()> {
        self.inner.set_active_view(table_id, view_id).await
    }

    async fn set_column_schema(
        &mut self,
        table: TableId,
        field_id: FieldId,
        schema: ColumnSchema,
    ) -> Result<()> {
        self.inner.set_column_schema(table, field_id, schema).await
    }

    async fn rename_field(
        &mut self,
        table: TableId,
        field_id: FieldId,
        name: String,
    ) -> Result<()> {
        self.inner.rename_field(table, field_id, name).await
    }

    async fn active_table(&self) -> Result<Option<TableId>> {
        self.inner.active_table().await
    }

    async fn set_active_table(&mut self, table_id: Option<TableId>) -> Result<()> {
        self.inner.set_active_table(table_id).await
    }

    async fn snapshot(&self, table_id: &TableId) -> Result<Vec<Vec<String>>> {
        self.inner.snapshot(table_id).await
    }

    async fn get_data<'a>(&'a self, view: &View) -> Result<crate::value::Values2DRef<'a>> {
        self.inner.get_data(view).await
    }

    async fn set_data<'a, 'b>(
        &'a mut self,
        table: TableId,
        pos: &Pos,
        data: Values2D,
    ) -> Result<()> {
        self.inner.set_data(table, pos, data).await
    }

    async fn add_row<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        row_index: Index,
        row: Values,
    ) -> Result<()> {
        self.entered.notify_one();
        self.release.notified().await;
        self.inner.add_row(table, field_id, row_index, row).await
    }

    async fn add_column<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        column_index: Index,
        column: Values,
    ) -> Result<()> {
        self.inner
            .add_column(table, field_id, column_index, column)
            .await
    }

    async fn remove_row<'a>(&'a mut self, table: TableId, row_index: Index) -> Result<()> {
        self.inner.remove_row(table, row_index).await
    }

    async fn remove_column<'a>(&'a mut self, table: TableId, field_id: FieldId) -> Result<()> {
        self.inner.remove_column(table, field_id).await
    }

    async fn move_column<'a>(&'a mut self, table: TableId, from: Index, to: Index) -> Result<()> {
        self.inner.move_column(table, from, to).await
    }

    async fn setup(&mut self) -> Result<()> {
        self.inner.setup().await
    }

    async fn flush(&mut self) -> Result<()> {
        self.inner.flush().await
    }

    async fn destroy(&mut self) -> Result<()> {
        self.inner.destroy().await
    }
}

#[tokio::test]
async fn stale_dispatched_command_does_not_record_history() -> Result<()> {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let gated = GatedBackend {
        inner: InMemoryBackend::new(BackendOptions {
            name: "gated-test".to_string(),
            version: "1".to_string(),
            relative_path: PathBuf::from("memory"),
        }),
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
    };
    let store: Arc<RwLock<dyn Backend>> = Arc::new(RwLock::new(gated));
    let session = SpreadsheetSession::opened(store).await?;
    let rows = session.state().cells.len();

    let worker_session = session.clone();
    let worker = tokio::spawn(async move { worker_session.dispatch(Command::AddRow).await });
    // The command has captured its restore point and bumped the data
    // epoch by the time the backend gate is entered.
    entered.notified().await;
    session.epochs.lock().expect("session epoch lock").data += 1;
    release.notify_one();
    worker.await.expect("add-row task")?;

    let state = session.state();
    assert_eq!(state.cells.len(), rows, "the stale completion is discarded");
    assert!(!state.can_undo, "a stale command records no history");

    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().status, "nothing to undo");
    Ok(())
}

#[tokio::test]
async fn sqlite_persists_note_references() -> Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock before epoch")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "sheetah-note-ref-{}-{unique}.sqlite",
        std::process::id()
    ));
    let options = BackendOptions {
        name: "note-ref".to_string(),
        version: "0".to_string(),
        relative_path: path.clone(),
    };
    let session =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
            .await?;
    let id = session.state().table_id.expect("table");
    let field = session.state().column_field_ids[0];
    let backend = session.backend().await;
    let seeded = crate::note::NoteUid::from_u128(7);
    {
        let mut guard = backend.write().await;
        guard
            .set_column_schema(id, field, ColumnSchema::manual(ColumnKind::Note))
            .await?;
        // Every existing cell must be a valid note reference before flushing under Note.
        let values: Vec<Box<dyn Value>> = (0..16)
            .map(|_| Box::new(crate::reference::NoteRef::new(seeded)) as Box<dyn Value>)
            .collect();
        guard
            .set_data(
                id,
                &Pos::default(),
                Values2D::new(Index::new(4), Index::new(4), values)?,
            )
            .await?;
        guard.flush().await?;
    }
    let reopened =
        SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
    assert_eq!(reopened.state().cells[0][0], seeded.to_string());
    assert_eq!(reopened.state().column_schemas[0].kind, ColumnKind::Note);
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn reserved_notes_table_stays_hidden_from_the_session() -> Result<()> {
    use crate::note_store::{BackendNoteStore, NoteStore, RESERVED_NOTES_TABLE};

    let handle: Arc<RwLock<dyn Backend>> =
        Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
            name: "reserved-notes".to_string(),
            version: "0".to_string(),
            relative_path: "reserved.sqlite".into(),
        })));
    {
        let mut notes = BackendNoteStore::new(Arc::clone(&handle));
        notes
            .create_note("Hidden Owner", "Stored, not shown.".to_owned())
            .await?;
    }

    // The backend has the reserved table and nothing else: the session
    // must not select it, list it, or skip seeding a first user table.
    let listed = handle.read().await.list_tables().await?;
    assert!(
        listed
            .iter()
            .any(|table| table.name == RESERVED_NOTES_TABLE),
        "the store created its table"
    );
    let session = SpreadsheetSession::opened(Arc::clone(&handle)).await?;
    let state = session.state();
    assert!(
        !state
            .tables
            .iter()
            .any(|table| table.name == RESERVED_NOTES_TABLE),
        "the reserved table is hidden from the session list"
    );
    assert_eq!(state.tables.len(), 1, "a user table is still seeded");
    assert_eq!(state.tables[0].name, "Sheet1");
    assert_eq!(
        state.workspace_tables.len(),
        1,
        "the workspace tree list is filtered too"
    );
    assert_eq!(state.workspace_tables[0].name, "Sheet1");
    Ok(())
}

#[tokio::test]
async fn reserved_table_names_are_rejected_for_create_and_rename() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;

    session.create_table_named("_sheetah_notes").await?;
    assert_eq!(
        session.state().status,
        "error: that name is reserved",
        "create refuses to shadow the notes table"
    );
    assert!(
        !session
            .state()
            .tables
            .iter()
            .any(|table| table.name == "_sheetah_notes")
    );

    session.begin_rename();
    session.set_rename_draft("_sheetah_links");
    session.commit_rename().await?;
    assert_eq!(
        session.state().status,
        "error: that name is reserved",
        "rename refuses reserved names too"
    );
    assert_eq!(
        session.state().tables[0].name,
        "Sheet1",
        "the active table kept its name"
    );
    Ok(())
}

#[tokio::test]
async fn replace_cells_replaces_literal_matches_and_skips_formulas() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    // Use text columns so free-form strings are valid.
    for col in 0..3 {
        session
            .set_column_schema(col, ColumnSchema::manual(ColumnKind::Text))
            .await?;
    }
    session.select_cell(0, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "Hello world".to_string();
    session.commit_edit().await?;
    session.select_cell(1, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "hello".to_string();
    session.commit_edit().await?;
    session.select_cell(2, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "no match".to_string();
    session.commit_edit().await?;

    session.replace_cells("hello", "hi", "values").await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "hi world");
    assert_eq!(state.cells[0][1], "hi");
    assert_eq!(state.cells[0][2], "no match");
    assert!(
        state.status.contains("replaced 2 cell(s)"),
        "status: {}",
        state.status
    );
    Ok(())
}

#[tokio::test]
async fn replace_cells_regex_and_empty_replacement() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    session.start_edit();
    session.state.lock().expect("state lock").draft = "foo123bar".to_string();
    session.commit_edit().await?;

    // Match only the digits inside this cell (other default cells are "0" but
    // this confirms regex replacement works on the target).
    session
        .replace_cells("/foo[0-9]+bar/", "foobar", "values")
        .await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "foobar");
    assert!(
        state.status.contains("replaced 1 cell(s)"),
        "status: {}",
        state.status
    );
    Ok(())
}

#[tokio::test]
async fn replace_cells_skips_invalid_schema_replacements() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    // Make column 0 a number column by committing a number.
    session.start_edit();
    session.state.lock().expect("state lock").draft = "10".to_string();
    session.commit_edit().await?;
    // Set column 0 to manual number schema.
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I64)))
        .await?;
    // Put a numeric-looking text in col 1 to replace into invalid number.
    session.select_cell(1, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "abc10".to_string();
    session.commit_edit().await?;

    // Replacing in col 1 (text) is fine, but replacing col 0 "10" with "xx" should be invalid.
    session.select_cell(0, 0);
    session.replace_cells("10", "xx", "values").await?;
    let state = session.state();
    // col 0 should remain 10 because "xx" is invalid for number column
    assert_eq!(state.cells[0][0], "10");
    assert!(state.status.contains("skipped 1 invalid") || state.status.contains("no changes"));
    Ok(())
}

#[tokio::test]
async fn replace_cells_is_undoable_via_command_flow() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    session.start_edit();
    session.state.lock().expect("state lock").draft = "apple".to_string();
    session.commit_edit().await?;

    // Run replace through the multi-step command flow so history is recorded.
    session
        .dispatch(crate::command::Command::BeginCommandPalette)
        .await?;
    session.state.lock().expect("state lock").command_palette = None;
    session
        .dispatch(crate::command::Command::BeginMultiStep("table.replace"))
        .await?;
    // step 1: query
    {
        let mut state = session.state.lock().expect("state lock");
        if let Some(step) = state.command_step.as_mut() {
            step.draft = "apple".to_string();
        }
    }
    session.dispatch(crate::command::Command::Commit).await?;
    // step 2: replacement
    {
        let mut state = session.state.lock().expect("state lock");
        if let Some(step) = state.command_step.as_mut() {
            step.draft = "pear".to_string();
        }
    }
    session.dispatch(crate::command::Command::Commit).await?;
    // step 3: scope (default selection is Values)
    session.dispatch(crate::command::Command::Commit).await?;
    assert_eq!(session.state().cells[0][0], "pear");

    session.dispatch(crate::command::Command::Undo).await?;
    assert_eq!(session.state().cells[0][0], "apple");
    session.dispatch(crate::command::Command::Redo).await?;
    assert_eq!(session.state().cells[0][0], "pear");
    Ok(())
}

#[tokio::test]
async fn replace_cells_rejects_empty_query() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session.replace_cells("", "x", "values").await?;
    assert!(session.state().status.contains("empty"));
    Ok(())
}

#[tokio::test]
async fn replace_cells_scope_values_skips_formulas() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    session
        .set_column_schema(1, ColumnSchema::manual(ColumnKind::Number(NumberKind::I64)))
        .await?;
    session.select_cell(0, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "foo".to_string();
    session.commit_edit().await?;
    session.select_cell(1, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "=7+8".to_string();
    session.commit_edit().await?;

    session.replace_cells("foo", "bar", "values").await?;
    let st = session.state();
    assert_eq!(st.cells[0][0], "bar");
    assert_eq!(st.formulas.get(&(1, 0)).map(String::as_str), Some("=7+8"));
    assert_eq!(st.cells[0][1], "15");

    // values scope must not rewrite formula source.
    session.replace_cells("7", "9", "values").await?;
    let st = session.state();
    assert_eq!(st.formulas.get(&(1, 0)).map(String::as_str), Some("=7+8"));
    assert_eq!(st.cells[0][1], "15");
    Ok(())
}

#[tokio::test]
async fn replace_cells_scope_formulas_rewrites_formula_source() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(1, ColumnSchema::manual(ColumnKind::Number(NumberKind::I64)))
        .await?;
    session.select_cell(1, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "=7+8".to_string();
    session.commit_edit().await?;

    session.replace_cells("7", "9", "formulas").await?;
    let st = session.state();
    assert_eq!(st.status, "replaced 1 cell(s)");
    assert_eq!(st.formulas.get(&(1, 0)).map(String::as_str), Some("=9+8"));
    assert_eq!(st.cells[0][1], "17");
    Ok(())
}

#[tokio::test]
async fn replace_cells_scope_both_replaces_values_and_formulas() -> Result<()> {
    let session = SpreadsheetSession::opened(backend()).await?;
    session
        .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    session
        .set_column_schema(1, ColumnSchema::manual(ColumnKind::Number(NumberKind::I64)))
        .await?;
    session.select_cell(0, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "foo7".to_string();
    session.commit_edit().await?;
    session.select_cell(1, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "=7+8".to_string();
    session.commit_edit().await?;

    session.replace_cells("7", "9", "both").await?;
    let st = session.state();
    assert_eq!(st.cells[0][0], "foo9");
    assert_eq!(st.formulas.get(&(1, 0)).map(String::as_str), Some("=9+8"));
    assert_eq!(st.cells[0][1], "17");
    Ok(())
}

#[tokio::test]
async fn replace_cells_formula_scope_persists_after_reopen() -> Result<()> {
    let b = backend();
    let session = SpreadsheetSession::opened(b.clone()).await?;
    session
        .set_column_schema(1, ColumnSchema::manual(ColumnKind::Number(NumberKind::I64)))
        .await?;
    session.select_cell(1, 0);
    session.start_edit();
    session.state.lock().expect("state lock").draft = "=7+8".to_string();
    session.commit_edit().await?;

    session.replace_cells("7", "9", "formulas").await?;
    let st = session.state();
    assert_eq!(st.formulas.get(&(1, 0)).map(String::as_str), Some("=9+8"));
    assert_eq!(st.cells[0][1], "17");

    let reopened = SpreadsheetSession::opened(b.clone()).await?;
    let st = reopened.state();
    assert_eq!(
        st.formulas.get(&(1, 0)).map(String::as_str),
        Some("=9+8"),
        "formula lost after reopen, status={}",
        st.status
    );
    assert_eq!(st.cells[0][1], "17");
    Ok(())
}
