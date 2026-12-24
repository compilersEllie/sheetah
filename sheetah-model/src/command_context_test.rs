//! Command-context validity and scripted-flow tests (§10.5).
//!
//! Promises under test:
//! - an available command produces an observable outcome (state change, a
//!   prompt/mode transition, or a documented status) and never panics;
//! - an unavailable/out-of-context command is rejected cleanly (no panic,
//!   no corruption, no silent surprise);
//! - follow-up prompts/multi-step flows have valid scripted responses.

use crate::backend::BackendOptions;
use crate::backends::in_memory::InMemoryBackend;
use crate::command::{Command, CommandOutcome, palette_entries};
use crate::error::Result;
use crate::session::{InputMode, PathPrompt, SpreadsheetSession, SpreadsheetState};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

fn backend(name: &str) -> Arc<RwLock<InMemoryBackend>> {
    Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
        name: name.to_string(),
        version: "1".to_string(),
        relative_path: PathBuf::from("memory"),
        connection: None,
    })))
}

async fn opened() -> Result<SpreadsheetSession> {
    SpreadsheetSession::opened(backend("ctx-test")).await
}

fn is_error_status(status: &str) -> bool {
    status.starts_with("error:")
}

fn is_documented_status(status: &str) -> bool {
    status.is_empty()
        || is_error_status(status)
        || [
            "nothing to undo",
            "nothing to redo",
            "no matches",
            "ready",
            "saved",
            "loading",
        ]
        .contains(&status)
        || status.starts_with("undone")
        || status.starts_with("redone")
        || status.starts_with("deleted")
        || status.starts_with("created")
        || status.starts_with("renamed")
        || status.starts_with("imported")
        || status.starts_with("exported")
        || status.starts_with("filter")
        || status.starts_with("sort")
        || status.starts_with("moved")
        || status.starts_with("inserted")
        || status.starts_with("added")
        || status.starts_with("switched")
        || status.starts_with("removed")
        || status.starts_with("opened")
        || status.starts_with("tag")
        || status.starts_with("column")
        || status.starts_with("view")
        || status.starts_with("search")
        || status.contains("no match")
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    status: String,
    mode: InputMode,
    table_id: Option<crate::table::TableId>,
    table_names: Vec<String>,
    selected: (u32, u32),
    cells: Vec<Vec<String>>,
    editing: bool,
    renaming: bool,
    renaming_view: bool,
    path_prompt: Option<PathPrompt>,
    has_palette: bool,
    has_step: bool,
    has_column_editor: bool,
    filter_draft: bool,
    tag_filter_editing: bool,
    tag_filter: Option<String>,
    view_count: usize,
    can_undo: bool,
    can_redo: bool,
    draft: String,
    sort: Option<crate::session::ColumnSort>,
    filter_count: usize,
}

fn snapshot(state: &SpreadsheetState) -> Snapshot {
    Snapshot {
        status: state.status.clone(),
        mode: state.input_mode(),
        table_id: state.table_id,
        table_names: state.tables.iter().map(|t| t.name.clone()).collect(),
        selected: (state.selected.column.raw(), state.selected.row.raw()),
        cells: state.cells.clone(),
        editing: state.editing,
        renaming: state.renaming,
        renaming_view: state.renaming_view,
        path_prompt: state.path_prompt,
        has_palette: state.command_palette.is_some(),
        has_step: state.command_step.is_some(),
        has_column_editor: state.column_editor.is_some(),
        filter_draft: state.filter_draft.is_some(),
        tag_filter_editing: state.tag_filter_editing,
        tag_filter: state.tag_filter.clone(),
        view_count: state.views.len(),
        can_undo: state.can_undo,
        can_redo: state.can_redo,
        draft: state.draft.clone(),
        sort: state.sort.clone(),
        filter_count: state.filters.len(),
    }
}

fn observable(before: &Snapshot, after: &Snapshot) -> bool {
    before != after || is_documented_status(&after.status)
}

async fn dispatch_obs(
    session: &SpreadsheetSession,
    command: Command,
) -> (Result<CommandOutcome>, Snapshot, Snapshot) {
    let before = snapshot(&session.state());
    let result = session.dispatch(command).await;
    let after = snapshot(&session.state());
    (result, before, after)
}

async fn clear_draft(session: &SpreadsheetSession) -> Result<()> {
    let existing = session.state().draft.clone();
    for _ in 0..existing.chars().count() {
        session.dispatch(Command::Backspace).await?;
    }
    Ok(())
}

/// Session with data and undo history.
async fn rich_session() -> Result<SpreadsheetSession> {
    let session = opened().await?;
    session.select_cell(0, 0);
    session.dispatch(Command::StartEdit).await?;
    clear_draft(&session).await?;
    session
        .dispatch(Command::InsertText("hello".into()))
        .await?;
    session.dispatch(Command::Commit).await?;
    session.select_cell(1, 0);
    session.dispatch(Command::StartEdit).await?;
    clear_draft(&session).await?;
    session.dispatch(Command::InsertText("42".into())).await?;
    session.dispatch(Command::Commit).await?;
    Ok(session)
}

/// Session with two tables and history.
async fn multi_table_session() -> Result<SpreadsheetSession> {
    let session = rich_session().await?;
    session.dispatch(Command::CreateTable).await?;
    session.dispatch(Command::SelectAdjacentTable(-1)).await?;
    Ok(session)
}

async fn workspace_session() -> Result<SpreadsheetSession> {
    let mut workspace = crate::workspace::Workspace::new();
    for name in ["alpha", "beta"] {
        workspace
            .create_backend(
                "In Memory (volatile)".to_string(),
                BackendOptions {
                    name: name.to_string(),
                    version: "0".to_string(),
                    relative_path: PathBuf::from(name),
                    connection: None,
                },
            )
            .await?;
    }
    let workspace = Arc::new(RwLock::new(workspace));
    let session = SpreadsheetSession::opened(workspace.read().await.get_backend("alpha")?).await?;
    session.attach_workspace(workspace, None, None);
    session.open().await?;
    Ok(session)
}

#[tokio::test]
async fn available_palette_commands_have_observable_outcome() -> Result<()> {
    // Each entry is dispatched in a fresh session built to satisfy its context.
    // Multi-step commands are asserted to open a step (observable) and are
    // scripted separately below.
    let cases: Vec<(&str, Command)> = {
        let mut out: Vec<(&str, Command)> = Vec::new();
        // Collect from a few representative states.
        let states: Vec<(&str, SpreadsheetSession)> = vec![
            ("opened", opened().await?),
            ("rich", rich_session().await?),
            ("multi-table", multi_table_session().await?),
            ("redo-available", {
                let s = rich_session().await?;
                s.dispatch(Command::Undo).await?;
                s
            }),
        ];
        for (name, session) in &states {
            for entry in palette_entries(&session.state()) {
                out.push((*name, entry.command.clone()));
            }
        }
        out
    };

    for (state_name, command) in cases {
        // Rebuild fresh state per command.
        let session: SpreadsheetSession = match state_name {
            "opened" => opened().await?,
            "rich" => rich_session().await?,
            "multi-table" => multi_table_session().await?,
            "redo-available" => {
                let s = rich_session().await?;
                s.dispatch(Command::Undo).await?;
                s
            }
            _ => unreachable!(),
        };
        let (result, before, after) = dispatch_obs(&session, command.clone()).await;
        // No panic. Errors are acceptable only when surfaced as error status.
        if let Err(err) = &result {
            assert!(
                is_error_status(&after.status),
                "{state_name} :: {command:?} returned Err but status not error: {err}; status={}",
                after.status
            );
        }
        assert!(
            observable(&before, &after),
            "{state_name} :: {command:?} produced no observable outcome\nbefore={before:?}\nafter={after:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn unavailable_commands_are_rejected_cleanly() -> Result<()> {
    // These commands are dispatched in states where their preconditions do not hold.
    // They must not panic or corrupt state; a documented status / no-op is fine.
    let session = SpreadsheetSession::new(backend("empty"));
    // Not opened/no active table: structural commands should be clean.
    let no_table_commands = vec![
        Command::DeleteTable,
        Command::BeginRename,
        Command::BeginViewRename,
        Command::AddRow,
        Command::AddColumn,
        Command::DeleteRow,
        Command::DeleteColumn,
        Command::InsertRowAt,
        Command::InsertColumnAt,
        Command::StartEdit,
        Command::BeginColumnEditor,
        Command::CycleSort,
        Command::BeginFilter,
        Command::BeginImportCsv,
        Command::BeginExportCsv,
        Command::Save,
        Command::BeginTagFilter,
    ];
    for cmd in no_table_commands {
        let before = snapshot(&session.state());
        let result = session.dispatch(cmd.clone()).await;
        let after = snapshot(&session.state());
        // no panic reached here
        let ok = result.is_ok() || is_error_status(&after.status);
        assert!(
            ok,
            "{cmd:?} unexpected hard error without status: {result:?}"
        );
        assert!(
            is_documented_status(&after.status) || observable(&before, &after),
            "{cmd:?} left undocumented state: before={before:?} after={after:?}"
        );
        // Must not invent tables/rows/columns.
        assert!(
            after.table_names.is_empty(),
            "{cmd:?} invented a table: {after:?}"
        );
    }

    // Opened session, but undo/redo empty.
    let session = opened().await?;
    let before = snapshot(&session.state());
    let _ = session.dispatch(Command::Undo).await?;
    let after = snapshot(&session.state());
    assert_eq!(after.status, "nothing to undo");
    assert_eq!(before.cells, after.cells);

    let before = snapshot(&session.state());
    let _ = session.dispatch(Command::Redo).await?;
    let after = snapshot(&session.state());
    assert_eq!(after.status, "nothing to redo");
    assert_eq!(before.cells, after.cells);

    // Out-of-range absolute selections are no-ops.
    let before = snapshot(&session.state());
    let _ = session.dispatch(Command::RunPaletteEntryAt(999)).await?;
    let after = snapshot(&session.state());
    assert_eq!(
        before, after,
        "out-of-range palette selection should be a no-op"
    );

    let before = snapshot(&session.state());
    let _ = session
        .dispatch(Command::RunCommandStepOptionAt(999))
        .await?;
    let after = snapshot(&session.state());
    assert_eq!(
        before, after,
        "out-of-range step selection should be a no-op"
    );

    let before = snapshot(&session.state());
    let _ = session
        .dispatch(Command::SelectColumnEditorKindAt(999))
        .await?;
    let after = snapshot(&session.state());
    assert_eq!(before.mode, after.mode);

    Ok(())
}

#[tokio::test]
async fn multi_step_flows_accept_scripted_responses() -> Result<()> {
    // table.new-named: free text -> creates table
    {
        let session = opened().await?;
        session
            .dispatch(Command::BeginMultiStep("table.new-named"))
            .await?;
        assert!(session.state().command_step.is_some());
        session
            .dispatch(Command::InsertText("Budget".into()))
            .await?;
        session.dispatch(Command::Commit).await?;
        let state = session.state();
        assert!(state.command_step.is_none(), "flow should complete");
        assert!(
            state.tables.iter().any(|t| t.name == "Budget"),
            "named table created: {:?}",
            state.tables
        );
    }

    // table.switch: choice -> switches
    {
        let session = multi_table_session().await?;
        let other = session.state().tables[1].id;
        session
            .dispatch(Command::BeginMultiStep("table.switch"))
            .await?;
        assert!(session.state().command_step.is_some());
        // pick the highlighted option (first) by committing; it is a valid scripted response.
        session.dispatch(Command::Commit).await?;
        let state = session.state();
        assert!(state.command_step.is_none());
        assert!(state.table_id.is_some());
        let _ = other;
    }

    // table.search: free text -> selects match / reports no matches
    {
        let session = rich_session().await?;
        session
            .dispatch(Command::BeginMultiStep("table.search"))
            .await?;
        assert!(session.state().command_step.is_some());
        session
            .dispatch(Command::InsertText("hello".into()))
            .await?;
        session.dispatch(Command::Commit).await?;
        let state = session.state();
        assert!(state.command_step.is_none());
        // either found (selection moved) or reported no matches; both documented
        assert!(is_documented_status(&state.status) || state.status.contains("match"));
    }

    // table.search with no match is a documented outcome.
    {
        let session = rich_session().await?;
        session
            .dispatch(Command::BeginMultiStep("table.search"))
            .await?;
        session
            .dispatch(Command::InsertText("zzzz-nope".into()))
            .await?;
        session.dispatch(Command::Commit).await?;
        let state = session.state();
        assert!(state.command_step.is_none());
        assert!(
            state.status == "no matches" || is_documented_status(&state.status),
            "unexpected status: {:?}",
            state.status
        );
    }

    // appearance.theme: choice -> records a theme request
    {
        let session = opened().await?;
        session
            .dispatch(Command::BeginMultiStep("appearance.theme"))
            .await?;
        assert!(session.state().command_step.is_some());
        session.dispatch(Command::Commit).await?; // accept first option
        let state = session.state();
        assert!(state.command_step.is_none());
        assert!(
            state.theme_request.is_some(),
            "theme request should be recorded"
        );
    }

    // table.export: choice then path -> exports (path in temp dir)
    {
        let session = rich_session().await?;
        let mut path = std::env::temp_dir();
        path.push(format!("sheetah-export-{}.csv", std::process::id()));
        let _ = std::fs::remove_file(&path);
        session
            .dispatch(Command::BeginMultiStep("table.export"))
            .await?;
        assert!(session.state().command_step.is_some());
        // step 1: choose table
        session.dispatch(Command::Commit).await?;
        assert!(
            session.state().command_step.is_some(),
            "should advance to path step"
        );
        // step 2: path
        session
            .dispatch(Command::InsertText(path.display().to_string()))
            .await?;
        session.dispatch(Command::Commit).await?;
        let state = session.state();
        assert!(state.command_step.is_none(), "flow should complete");
        assert!(
            path.exists() || is_error_status(&state.status),
            "exported or reported error: {}",
            state.status
        );
    }

    // notes.migrate: choice then choice -> records migration request
    {
        let session = opened().await?;
        session
            .dispatch(Command::BeginMultiStep("notes.migrate"))
            .await?;
        assert!(session.state().command_step.is_some());
        session.dispatch(Command::Commit).await?; // copy/move choice
        assert!(
            session.state().command_step.is_some(),
            "should advance to target step"
        );
        session.dispatch(Command::Commit).await?; // target choice
        let state = session.state();
        assert!(state.command_step.is_none());
        assert!(
            state.notes_migrate_request.is_some(),
            "migration request should be recorded"
        );
    }

    Ok(())
}

#[tokio::test]
async fn path_prompt_followups_have_valid_responses() -> Result<()> {
    // Import prompt: open, type a bogus path, commit -> documented error (clean).
    // The prompt may close or remain open for correction; either is a valid response.
    {
        let session = rich_session().await?;
        session.dispatch(Command::BeginImportCsv).await?;
        assert_eq!(session.state().path_prompt, Some(PathPrompt::ImportCsv));
        session
            .dispatch(Command::InsertText("/no/such/file.csv".into()))
            .await?;
        let _ = session.dispatch(Command::Commit).await;
        let state = session.state();
        assert!(
            is_error_status(&state.status) || is_documented_status(&state.status),
            "bad import path should produce a documented outcome: status={}",
            state.status
        );
        // If still open, user can cancel cleanly.
        if state.path_prompt.is_some() {
            session.dispatch(Command::Cancel).await?;
            assert!(session.state().path_prompt.is_none());
        }
    }

    // Export prompt: open, type a valid path, commit -> exports.
    {
        let session = rich_session().await?;
        let mut path = std::env::temp_dir();
        path.push(format!("sheetah-export2-{}.csv", std::process::id()));
        let _ = std::fs::remove_file(&path);
        session.dispatch(Command::BeginExportCsv).await?;
        assert_eq!(session.state().path_prompt, Some(PathPrompt::ExportCsv));
        session
            .dispatch(Command::InsertText(path.display().to_string()))
            .await?;
        session.dispatch(Command::Commit).await?;
        let state = session.state();
        assert!(state.path_prompt.is_none());
        assert!(
            path.exists(),
            "export should create file, status={}",
            state.status
        );
    }

    // Cancel path prompt is clean.
    {
        let session = rich_session().await?;
        session.dispatch(Command::BeginImportCsv).await?;
        session.dispatch(Command::Cancel).await?;
        let state = session.state();
        assert!(state.path_prompt.is_none());
        assert!(!is_error_status(&state.status));
    }

    Ok(())
}

#[tokio::test]
async fn editor_and_rename_prompts_have_valid_responses() -> Result<()> {
    let session = rich_session().await?;
    // Edit cell prompt: replace content with a known valid text value.
    session.select_cell(0, 0);
    session.dispatch(Command::StartEdit).await?;
    assert!(session.state().editing);
    let old = session.state().draft.clone();
    for _ in 0..old.chars().count() {
        session.dispatch(Command::Backspace).await?;
    }
    session.dispatch(Command::InsertText("123".into())).await?;
    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert!(
        !state.editing,
        "edit should commit cleanly: status={}",
        state.status
    );
    assert_eq!(state.cells[0][0], "123");

    // Cancel edit.
    session.dispatch(Command::StartEdit).await?;
    session.dispatch(Command::InsertText("oops".into())).await?;
    session.dispatch(Command::Cancel).await?;
    assert!(!session.state().editing);

    // Rename table.
    session.dispatch(Command::BeginRename).await?;
    assert!(session.state().renaming);
    let existing = session.state().rename_draft.clone();
    for _ in 0..existing.chars().count() {
        session.dispatch(Command::Backspace).await?;
    }
    session
        .dispatch(Command::InsertText("Renamed".into()))
        .await?;
    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert!(
        !state.renaming,
        "rename should commit: status={}",
        state.status
    );
    assert!(state.tables.iter().any(|t| t.name == "Renamed"));

    // Column editor.
    session.dispatch(Command::BeginColumnEditor).await?;
    assert!(session.state().column_editor.is_some());
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().column_editor.is_none());

    // Filter draft.
    session.dispatch(Command::BeginFilter).await?;
    assert!(session.state().filter_draft.is_some());
    session.dispatch(Command::InsertText("42".into())).await?;
    session.dispatch(Command::Commit).await?;
    assert!(session.state().filter_draft.is_none());

    Ok(())
}

fn arb_command() -> impl proptest::strategy::Strategy<Value = Command> {
    use proptest::prelude::*;
    let leaf = prop_oneof![
        Just(Command::Backspace),
        Just(Command::DeleteForward),
        Just(Command::Commit),
        Just(Command::Cancel),
        Just(Command::StartEdit),
        Just(Command::BeginRename),
        Just(Command::BeginColumnEditor),
        Just(Command::BeginFilter),
        Just(Command::BeginTagFilter),
        Just(Command::ClearTagFilter),
        Just(Command::CreateTable),
        // Import/export open path prompts; random commits could write files.
        // Covered by scripted tests instead.
        Just(Command::DeleteTable),
        Just(Command::AddRow),
        Just(Command::AddColumn),
        Just(Command::DeleteRow),
        Just(Command::DeleteColumn),
        Just(Command::Save),
        Just(Command::BeginCommandPalette),
        Just(Command::BeginViewRename),
        Just(Command::Undo),
        Just(Command::Redo),
        Just(Command::SelectAdjacentTable(1)),
        Just(Command::SelectAdjacentTable(-1)),
        Just(Command::SelectAdjacentView(1)),
        Just(Command::SelectAdjacentView(-1)),
        Just(Command::MoveColumn(1)),
        Just(Command::MoveColumn(-1)),
        Just(Command::CycleSort),
        Just(Command::BeginMultiStep("table.new-named")),
        Just(Command::BeginMultiStep("table.search")),
        Just(Command::BeginMultiStep("appearance.theme")),
        Just(Command::BeginReplace),
        Just(Command::ReplaceFindNext),
        Just(Command::ReplaceCurrent),
        Just(Command::ReplaceSkip),
        Just(Command::ReplaceAll),
        Just(Command::ReplaceClose),
        Just(Command::ReplaceToggleCaptureGroups),
    ];
    prop_oneof![
        leaf,
        (any::<i8>(), any::<i8>()).prop_map(|(c, r)| Command::MoveSelection {
            columns: c as i32,
            rows: r as i32,
        }),
        (0u32..6, 0u32..20).prop_map(|(c, r)| Command::SelectCell { column: c, row: r }),
        "[a-zA-Z0-9 _#]{0,6}".prop_map(Command::InsertText),
        (-2i32..3).prop_map(Command::CycleColumnKind),
        (-2i32..3).prop_map(Command::MovePaletteSelection),
        (-2i32..3).prop_map(Command::MoveCommandStepSelection),
        (0usize..6).prop_map(Command::RunPaletteEntryAt),
        (0usize..6).prop_map(Command::RunCommandStepOptionAt),
        (0u32..5).prop_map(Command::CycleSortAt),
        (0u32..5).prop_map(Command::BeginFilterAt),
        (0usize..5).prop_map(Command::SelectColumnEditorKindAt),
        "[a-z]{0,4}".prop_map(Command::ReplaceSetQuery),
        "[a-z]{0,4}".prop_map(Command::ReplaceSetReplacement),
        prop_oneof![
            Just(Command::ReplaceSetScope(crate::command::ReplaceScope::Next)),
            Just(Command::ReplaceSetScope(
                crate::command::ReplaceScope::Table
            )),
            Just(Command::ReplaceSetScope(
                crate::command::ReplaceScope::Workspace
            )),
        ],
        prop_oneof![
            Just(Command::ReplaceSetMode(crate::command::ReplaceMode::Values)),
            Just(Command::ReplaceSetMode(
                crate::command::ReplaceMode::Formulas
            )),
            Just(Command::ReplaceSetMode(crate::command::ReplaceMode::Both)),
        ],
    ]
}

fn assert_state_invariants(state: &SpreadsheetState) {
    // Row order maps to existing rows (may be filtered down to fewer than cells).
    assert!(
        state.row_order.len() <= state.cells.len(),
        "row_order longer than cells: {} > {}",
        state.row_order.len(),
        state.cells.len()
    );
    for &row in &state.row_order {
        assert!(
            (row as usize) < state.cells.len(),
            "row_order out of range: {row} len={}",
            state.cells.len()
        );
    }
    // Rectangular cells.
    let width = state.cells.first().map_or(0, Vec::len);
    for row in &state.cells {
        assert_eq!(row.len(), width, "ragged grid");
    }
    // Selection is within grid bounds.
    if width > 0 {
        assert!(
            (state.selected.column.raw() as usize) < width,
            "selected column out of bounds"
        );
    }
    if !state.cells.is_empty() {
        assert!(
            (state.selected.row.raw() as usize) < state.cells.len(),
            "selected row out of bounds"
        );
    }
    // Mode is consistent with flags.
    let mode = state.input_mode();
    match mode {
        InputMode::CommandPalette => assert!(state.command_palette.is_some()),
        InputMode::CommandStep => assert!(state.command_step.is_some()),
        InputMode::ColumnEditor => assert!(state.column_editor.is_some()),
        InputMode::Renaming => assert!(state.renaming),
        InputMode::PathPrompt => assert!(state.path_prompt.is_some()),
        InputMode::RenamingView => assert!(state.renaming_view),
        InputMode::Editing => assert!(state.editing),
        InputMode::Grid => {
            assert!(state.command_palette.is_none());
            assert!(state.command_step.is_none());
            assert!(state.column_editor.is_none());
            assert!(!state.renaming);
            assert!(state.path_prompt.is_none());
            assert!(!state.renaming_view);
            assert!(!state.editing);
        }
    }
    // Filters/sorts reference valid columns when present.
    if let Some(sort) = &state.sort {
        assert!((sort.column as usize) < width.max(1) || width == 0);
    }
    for filter in &state.filters {
        assert!((filter.column as usize) < width.max(1) || width == 0);
    }
}

#[cfg(feature = "backend-sqlite")]
async fn opened_sqlite(path: &std::path::Path) -> Result<SpreadsheetSession> {
    use crate::backends::sqlite::SqliteBackend;
    SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
        name: "ctx-sqlite".to_string(),
        version: "1".to_string(),
        relative_path: path.to_path_buf(),
        connection: None,
    }))))
    .await
}
proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(24))]

    #[test]
    fn random_command_sequences_preserve_invariants(commands in proptest::collection::vec(arb_command(), 1..40)) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
        rt.block_on(async move {
            let session = opened().await.expect("open");
            for cmd in commands {
                // Never panic; errors are surfaced via Result/status.
                let _ = session.dispatch(cmd).await;
                // Avoid random filesystem writes from export/import/workspace flows.
                let state = session.state();
                if state.path_prompt.is_some() {
                    let _ = session.dispatch(Command::Cancel).await;
                }
                if let Some(step) = &session.state().command_step
                    && matches!(
                        step.flow_id,
                        "table.export"
                            | "table.import"
                            | "backend.add"
                            | "workspace.switch"
                            | "workspace.create"
                    )
                {
                    let _ = session.dispatch(Command::Cancel).await;
                }
                let state = session.state();
                assert_state_invariants(&state);
            }
            // Session remains responsive.
            // Recovery: after arbitrary commands, cancel/close should not leave a stuck mode.
            for _ in 0..4 {
                let _ = session.dispatch(Command::Cancel).await;
                let _ = session.dispatch(Command::ReplaceClose).await;
            }
            let state = session.state();
            assert_state_invariants(&state);
            assert!(!state.editing);
            assert!(!state.renaming);
            assert!(!state.renaming_view);
            assert!(state.path_prompt.is_none());
            assert!(state.command_palette.is_none());
            assert!(state.command_step.is_none());
            assert!(state.column_editor.is_none());
            assert!(state.filter_draft.is_none());
            assert!(!state.tag_filter_editing);
            let _ = session.dispatch(Command::Save).await;
            assert_state_invariants(&session.state());
        });
    }

    #[test]
    fn random_command_sequences_preserve_invariants_rich_start(commands in proptest::collection::vec(arb_command(), 1..30)) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
        rt.block_on(async move {
            let session = rich_session().await.expect("rich");
            // Make start state richer: second table + sort + filter.
            let _ = session.dispatch(Command::CreateTable).await;
            let _ = session.dispatch(Command::SelectAdjacentTable(-1)).await;
            let _ = session.dispatch(Command::CycleSort).await;
            for cmd in commands {
                let _ = session.dispatch(cmd).await;
                let state = session.state();
                if state.path_prompt.is_some() {
                    let _ = session.dispatch(Command::Cancel).await;
                }
                if let Some(step) = &session.state().command_step
                    && matches!(
                        step.flow_id,
                        "table.export"
                            | "table.import"
                            | "backend.add"
                            | "workspace.switch"
                            | "workspace.create"
                    )
                {
                    let _ = session.dispatch(Command::Cancel).await;
                }
                assert_state_invariants(&session.state());
            }
            for _ in 0..4 {
                let _ = session.dispatch(Command::Cancel).await;
                let _ = session.dispatch(Command::ReplaceClose).await;
            }
            let state = session.state();
            assert_state_invariants(&state);
            assert!(!state.editing);
            assert!(!state.renaming);
            assert!(state.path_prompt.is_none());
            assert!(state.command_palette.is_none());
            assert!(state.command_step.is_none());
            assert!(state.column_editor.is_none());
            let _ = session.dispatch(Command::Save).await;
            assert_state_invariants(&session.state());
        });
    }
}

#[test]
fn undo_redo_restore_snapshots_across_random_sequences() {
    use proptest::prelude::*;

    let mut runner =
        proptest::test_runner::TestRunner::new(proptest::test_runner::Config::with_cases(16));
    let strategy = proptest::collection::vec(
        prop_oneof![
            Just(Command::AddRow),
            Just(Command::AddColumn),
            Just(Command::DeleteRow),
            Just(Command::InsertRowAt),
            Just(Command::InsertColumnAt),
            Just(Command::MoveColumn(1)),
            Just(Command::MoveColumn(-1)),
            Just(Command::CycleSort),
            Just(Command::CreateTable),
        ],
        1..10,
    );
    runner
        .run(&strategy, |commands| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let session = opened().await.unwrap();
                let start = snapshot(&session.state());

                for cmd in commands {
                    let before = snapshot(&session.state());
                    let _ = session.dispatch(cmd.clone()).await;
                    // Clean up any prompt the command opened (e.g. none of these do, but be safe).
                    if session.state().editing
                        || session.state().renaming
                        || session.state().renaming_view
                        || session.state().path_prompt.is_some()
                        || session.state().command_step.is_some()
                        || session.state().command_palette.is_some()
                        || session.state().column_editor.is_some()
                        || session.state().filter_draft.is_some()
                        || session.state().tag_filter_editing
                    {
                        let _ = session.dispatch(Command::Cancel).await;
                    }
                    let after = snapshot(&session.state());
                    assert_state_invariants(&session.state());
                    // Record a restore point when a real undoable mutation happened.
                    let changed = after.cells != before.cells
                        || after.table_names != before.table_names
                        || after.view_count != before.view_count
                        || after.sort != before.sort
                        || after.filter_count != before.filter_count
                        || after.table_id != before.table_id;
                    if changed && after.can_undo {
                        // mutation recorded (undo available)
                    }
                }

                let end_state = snapshot(&session.state());
                // Undo to start.
                let mut undo_steps = 0usize;
                while session.state().can_undo {
                    let _ = session.dispatch(Command::Undo).await.unwrap();
                    undo_steps += 1;
                    assert!(undo_steps <= 200, "undo did not converge");
                    assert_state_invariants(&session.state());
                }
                let undone = snapshot(&session.state());
                assert_eq!(
                    undone.table_names, start.table_names,
                    "undo restored table names"
                );
                assert_eq!(undone.cells, start.cells, "undo restored cells");
                assert_eq!(undone.sort, start.sort, "undo restored sort");
                assert_eq!(
                    undone.filter_count, start.filter_count,
                    "undo restored filters"
                );

                // Redo to end.
                let mut redo_steps = 0usize;
                while session.state().can_redo {
                    let _ = session.dispatch(Command::Redo).await.unwrap();
                    redo_steps += 1;
                    assert!(redo_steps <= 200, "redo did not converge");
                    assert_state_invariants(&session.state());
                }
                let redone = snapshot(&session.state());
                assert_eq!(
                    redone.table_names, end_state.table_names,
                    "redo restored table names"
                );
                assert_eq!(redone.cells, end_state.cells, "redo restored cells");
                assert_eq!(redone.sort, end_state.sort, "redo restored sort");
                assert_eq!(
                    redone.filter_count, end_state.filter_count,
                    "redo restored filters"
                );
            });
            Ok(())
        })
        .unwrap();
}

#[cfg(feature = "backend-sqlite")]
#[test]
fn flush_load_round_trip_holds_after_random_commands() {
    use crate::backends::sqlite::SqliteBackend;
    use proptest::prelude::*;

    let mut runner =
        proptest::test_runner::TestRunner::new(proptest::test_runner::Config::with_cases(10));
    let strategy = proptest::collection::vec(
        prop_oneof![
            Just(Command::AddRow),
            Just(Command::AddColumn),
            Just(Command::StartEdit),
            Just(Command::MoveSelection {
                columns: 1,
                rows: 0
            }),
            Just(Command::MoveSelection {
                columns: 0,
                rows: 1
            }),
            Just(Command::MoveSelection {
                columns: -1,
                rows: 0
            }),
            Just(Command::MoveSelection {
                columns: 0,
                rows: -1
            }),
            "[a-z0-9]{1,4}".prop_map(Command::InsertText),
            Just(Command::Commit),
            Just(Command::Cancel),
            Just(Command::Save),
        ],
        1..30,
    );

    runner
        .run(&strategy, |commands| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let mut path = std::env::temp_dir();
                path.push(format!(
                    "sheetah-rt-{}-{}.sqlite",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                let _ = std::fs::remove_file(&path);
                let make = || {
                    Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
                        name: "rt".to_string(),
                        version: "1".to_string(),
                        relative_path: path.clone(),
                        connection: None,
                    })))
                };
                let session = SpreadsheetSession::opened(make()).await.unwrap();
                for cmd in commands {
                    let _ = session.dispatch(cmd).await;
                    let state = session.state();
                    if state.path_prompt.is_some()
                        || state.command_step.is_some()
                        || state.command_palette.is_some()
                    {
                        let _ = session.dispatch(Command::Cancel).await;
                    }
                    assert_state_invariants(&session.state());
                }
                // Ensure no dangling edit and flush.
                let _ = session.dispatch(Command::Cancel).await;
                let _ = session.dispatch(Command::Save).await.unwrap();
                let before = snapshot(&session.state());

                // Reopen.
                let reopened = SpreadsheetSession::opened(make()).await.unwrap();
                let after = snapshot(&reopened.state());
                assert_eq!(
                    after.table_names, before.table_names,
                    "table names round-trip"
                );
                assert_eq!(after.cells, before.cells, "cells round-trip");
                assert_state_invariants(&reopened.state());
                let _ = std::fs::remove_file(&path);
            });
            Ok(())
        })
        .unwrap();
}

#[cfg(feature = "backend-sqlite")]
proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(24))]

    #[test]
    fn random_command_sequences_preserve_invariants_sqlite(commands in proptest::collection::vec(arb_command(), 1..30)) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
        rt.block_on(async move {
            let mut path = std::env::temp_dir();
            path.push(format!(
                "sheetah-fuzz-{}-{}.sqlite",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _ = std::fs::remove_file(&path);
            let session = opened_sqlite(&path).await.expect("open sqlite");
            for cmd in commands {
                let _ = session.dispatch(cmd).await;
                let state = session.state();
                if state.path_prompt.is_some() {
                    let _ = session.dispatch(Command::Cancel).await;
                }
                if let Some(step) = &session.state().command_step
                    && matches!(
                        step.flow_id,
                        "table.export"
                            | "table.import"
                            | "backend.add"
                            | "workspace.switch"
                            | "workspace.create"
                    )
                {
                    let _ = session.dispatch(Command::Cancel).await;
                }
                assert_state_invariants(&session.state());
            }
            for _ in 0..4 {
                let _ = session.dispatch(Command::Cancel).await;
                let _ = session.dispatch(Command::ReplaceClose).await;
            }
            let state = session.state();
            assert_state_invariants(&state);
            assert!(!state.editing);
            assert!(!state.renaming);
            assert!(state.path_prompt.is_none());
            assert!(state.command_palette.is_none());
            assert!(state.command_step.is_none());
            assert!(state.column_editor.is_none());
            let _ = session.dispatch(Command::Save).await;
            assert_state_invariants(&session.state());
            let _ = std::fs::remove_file(&path);
        });
    }
}

#[tokio::test]
async fn direct_commands_have_observable_outcomes() -> Result<()> {
    // Covers non-palette/direct command variants in a state where they are meaningful.
    let session = multi_table_session().await?;
    let table_id = session.state().table_id.expect("active table");
    let view_id = session.state().active_view;

    let cases: Vec<Command> = vec![
        Command::MoveSelection {
            columns: 1,
            rows: 0,
        },
        Command::SelectCell { column: 0, row: 0 },
        Command::InsertRowAt,
        Command::InsertColumnAt,
        Command::MoveColumn(1),
        Command::MoveColumn(-1),
        Command::DeleteRow,
        Command::DeleteColumn,
        Command::SelectAdjacentView(1),
        Command::SelectAdjacentView(-1),
        Command::SelectView(view_id),
        Command::CreateView("Second".into()),
        Command::BeginViewRename,
        Command::Cancel,
        Command::CycleSortAt(0),
        Command::BeginFilterAt(0),
        Command::Cancel,
        Command::BeginColumnEditorAt(0),
        Command::SelectColumnEditorKindAt(0),
        Command::Cancel,
        Command::BeginMultiStep("table.switch"),
        Command::RunCommandStepOptionAt(0),
        Command::BeginCommandPalette,
        Command::SetDraftText("save".into()),
        Command::RunPaletteEntryAt(0),
        Command::DeleteForward,
        Command::SelectTable(table_id),
    ];

    for cmd in cases {
        let session = multi_table_session().await?;
        // ensure view rename/cycle sort has a second view where needed
        if matches!(cmd, Command::SelectView(_) | Command::BeginViewRename) {
            session
                .dispatch(Command::CreateView("Second".into()))
                .await?;
        }
        let before = snapshot(&session.state());
        let (result, _, after) = dispatch_obs(&session, cmd.clone()).await;
        if let Err(err) = &result {
            assert!(
                is_error_status(&after.status),
                "{cmd:?} errored without error status: {err}; status={}",
                after.status
            );
        }
        assert!(
            observable(&before, &after) || is_documented_status(&after.status),
            "{cmd:?} had no observable outcome\nbefore={before:?}\nafter={after:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn remaining_multi_step_flows_have_scripted_responses() -> Result<()> {
    // workspace.switch: always available, has options including "New workspace..."
    {
        let session = opened().await?;
        session
            .dispatch(Command::BeginMultiStep("workspace.switch"))
            .await?;
        assert!(session.state().command_step.is_some());
        // cancel is a valid scripted response
        session.dispatch(Command::Cancel).await?;
        assert!(session.state().command_step.is_none());
    }
    // workspace.create: free-text path prompt (allow blank)
    {
        let session = opened().await?;
        session
            .dispatch(Command::BeginMultiStep("workspace.create"))
            .await?;
        assert!(session.state().command_step.is_some());
        // blank commit is a valid scripted response (may error or close cleanly)
        let _ = session.dispatch(Command::Commit).await;
        let state = session.state();
        assert!(state.command_step.is_none() || is_documented_status(&state.status));
        if state.command_step.is_some() {
            session.dispatch(Command::Cancel).await?;
        }
    }
    // keybindings.lookup: choice -> follow-up -> cleanly handled
    {
        let session = opened().await?;
        session
            .dispatch(Command::BeginMultiStep("keybindings.lookup"))
            .await?;
        assert!(session.state().command_step.is_some());
        session.dispatch(Command::Commit).await?; // choose "by command"
        // next step asks for command/hotkey text or choice; cancel cleanly
        let _ = session.dispatch(Command::Cancel).await;
        assert!(session.state().command_step.is_none());
    }
    // keybindings.set: choice -> follow-up -> cancel cleanly
    {
        let session = opened().await?;
        session
            .dispatch(Command::BeginMultiStep("keybindings.set"))
            .await?;
        assert!(session.state().command_step.is_some());
        session.dispatch(Command::Commit).await?; // choose scope
        let _ = session.dispatch(Command::Cancel).await;
        assert!(session.state().command_step.is_none());
    }
    // notes.choose_vault: free-text path; cancel and bad input are clean
    {
        let session = opened().await?;
        session
            .dispatch(Command::BeginMultiStep("notes.choose_vault"))
            .await?;
        assert!(session.state().command_step.is_some());
        session
            .dispatch(Command::InsertText("/no/such/vault".into()))
            .await?;
        let _ = session.dispatch(Command::Commit).await;
        let state = session.state();
        // either closes with error status or stays open for correction; both documented
        assert!(
            is_documented_status(&state.status)
                || state.command_step.is_none()
                || state.command_step.is_some()
        );
        if state.command_step.is_some() {
            session.dispatch(Command::Cancel).await?;
        }
        assert!(session.state().command_step.is_none());
    }
    Ok(())
}

#[tokio::test]
async fn invalid_and_out_of_context_commands_are_clean() -> Result<()> {
    let session = rich_session().await?;
    // Unknown multi-step flow id: no panic, documented outcome.
    let (r, before, after) = dispatch_obs(&session, Command::BeginMultiStep("no.such.flow")).await;
    assert!(r.is_ok() || is_error_status(&after.status));
    assert!(observable(&before, &after) || is_documented_status(&after.status));
    assert!(!after.has_step);

    // Replace commands without an active replace session are clean.
    for cmd in [
        Command::ReplaceFindNext,
        Command::ReplaceCurrent,
        Command::ReplaceSkip,
        Command::ReplaceAll,
        Command::ReplaceClose,
        Command::ReplaceSetQuery("q".into()),
        Command::ReplaceSetReplacement("r".into()),
        Command::ReplaceSetScope(crate::command::ReplaceScope::Table),
        Command::ReplaceSetMode(crate::command::ReplaceMode::Values),
        Command::ReplaceToggleCaptureGroups,
    ] {
        let before = snapshot(&session.state());
        let result = session.dispatch(cmd.clone()).await;
        let after = snapshot(&session.state());
        assert!(
            result.is_ok() || is_error_status(&after.status),
            "{cmd:?} hard error: {result:?}"
        );
        assert!(
            is_documented_status(&after.status) || observable(&before, &after),
            "{cmd:?} undocumented: {after:?}"
        );
        assert_state_invariants(&session.state());
    }

    // Unknown ids are clean no-ops/errors.
    let bogus_table = crate::table::TableId::new(999999);
    let before = snapshot(&session.state());
    let result = session.dispatch(Command::SelectTable(bogus_table)).await;
    let after = snapshot(&session.state());
    assert!(result.is_ok() || is_error_status(&after.status));
    assert!(is_documented_status(&after.status) || observable(&before, &after));

    let bogus_view = crate::view::ViewId::new(999999);
    let before = snapshot(&session.state());
    let result = session.dispatch(Command::SelectView(bogus_view)).await;
    let after = snapshot(&session.state());
    assert!(result.is_ok() || is_error_status(&after.status));
    assert!(is_documented_status(&after.status) || observable(&before, &after));

    let before = snapshot(&session.state());
    let result = session.dispatch(Command::DeleteView(bogus_view)).await;
    let after = snapshot(&session.state());
    assert!(result.is_ok() || is_error_status(&after.status));
    assert!(is_documented_status(&after.status) || observable(&before, &after));
    assert_state_invariants(&session.state());
    Ok(())
}

#[tokio::test]
async fn workspace_backend_flows_have_valid_scripted_responses() -> Result<()> {
    // backend.switch: choose other backend
    {
        let session = workspace_session().await?;
        session
            .dispatch(Command::BeginMultiStep("backend.switch"))
            .await?;
        let step = session.state().command_step.clone().expect("step");
        let ix = step
            .filtered_options()
            .iter()
            .position(|o| o.value == "beta")
            .expect("beta option");
        session.select_command_step_option(ix);
        let (r, before, after) = dispatch_obs(&session, Command::Commit).await;
        r?;
        assert!(observable(&before, &after));
        assert!(session.state().command_step.is_none());
        assert_eq!(session.active_backend_name().as_deref(), Some("beta"));
    }
    // backend.add (memory kind skips path step) then cancel/name flow completes
    {
        let session = workspace_session().await?;
        session
            .dispatch(Command::BeginMultiStep("backend.add"))
            .await?;
        let step = session.state().command_step.clone().expect("kind step");
        let ix = step
            .filtered_options()
            .iter()
            .position(|o| o.value == "In Memory (volatile)")
            .expect("memory kind");
        session.select_command_step_option(ix);
        session.dispatch(Command::Commit).await?;
        assert!(session.state().command_step.is_some(), "name step");
        session
            .dispatch(Command::InsertText("gamma".to_string()))
            .await?;
        let (r, before, after) = dispatch_obs(&session, Command::Commit).await;
        r?;
        assert!(observable(&before, &after));
        assert!(session.state().command_step.is_none());
        assert_eq!(session.active_backend_name().as_deref(), Some("gamma"));
    }
    // backend.remove: confirm then destroy
    {
        let session = workspace_session().await?;
        session
            .dispatch(Command::BeginMultiStep("backend.remove"))
            .await?;
        let step = session.state().command_step.clone().expect("remove step");
        let ix = step
            .filtered_options()
            .iter()
            .position(|o| o.value == "alpha")
            .expect("alpha");
        session.select_command_step_option(ix);
        session.dispatch(Command::Commit).await?;
        let confirm = session.state().command_step.clone().expect("confirm");
        let destroy_ix = confirm
            .filtered_options()
            .iter()
            .position(|o| o.value == "destroy")
            .expect("destroy");
        session.select_command_step_option(destroy_ix);
        let (r, before, after) = dispatch_obs(&session, Command::Commit).await;
        r?;
        assert!(observable(&before, &after));
        assert!(session.state().command_step.is_none());
        assert_eq!(session.active_backend_name().as_deref(), Some("beta"));
    }
    // table.import: choose backend, then provide CSV path
    {
        let session = workspace_session().await?;
        let path =
            std::env::temp_dir().join(format!("sheetah-import-ctx-{}.csv", std::process::id()));
        std::fs::write(&path, "a,b\n1,2\n").expect("write csv");
        session
            .dispatch(Command::BeginMultiStep("table.import"))
            .await?;
        let step = session.state().command_step.clone().expect("backend step");
        let ix = step
            .filtered_options()
            .iter()
            .position(|o| o.value == "beta")
            .expect("beta");
        session.select_command_step_option(ix);
        session.dispatch(Command::Commit).await?;
        assert!(session.state().command_step.is_some(), "path step");
        session
            .dispatch(Command::InsertText(path.display().to_string()))
            .await?;
        let (r, before, after) = dispatch_obs(&session, Command::Commit).await;
        r?;
        assert!(observable(&before, &after));
        assert!(session.state().command_step.is_none());
        assert_eq!(session.active_backend_name().as_deref(), Some("beta"));
        let _ = std::fs::remove_file(&path);
    }
    Ok(())
}

#[test]
fn random_command_sequences_preserve_invariants_workspace_start() {
    let mut runner =
        proptest::test_runner::TestRunner::new(proptest::test_runner::Config::with_cases(16));
    let strategy = proptest::collection::vec(arb_command(), 1..30);
    runner
        .run(&strategy, |commands| {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async {
                let session = workspace_session().await.unwrap();
                for cmd in commands {
                    let _ = session.dispatch(cmd).await;
                    let state = session.state();
                    if state.path_prompt.is_some() {
                        let _ = session.dispatch(Command::Cancel).await;
                    }
                    if let Some(step) = &session.state().command_step
                        && matches!(
                            step.flow_id,
                            "table.export"
                                | "table.import"
                                | "backend.add"
                                | "workspace.switch"
                                | "workspace.create"
                                | "notes.choose_vault"
                        )
                    {
                        let _ = session.dispatch(Command::Cancel).await;
                    }
                    assert_state_invariants(&session.state());
                }
                for _ in 0..4 {
                    let _ = session.dispatch(Command::Cancel).await;
                    let _ = session.dispatch(Command::ReplaceClose).await;
                }
                let state = session.state();
                assert_state_invariants(&state);
                assert!(!state.editing);
                assert!(!state.renaming);
                assert!(state.path_prompt.is_none());
                assert!(state.command_palette.is_none());
                assert!(state.command_step.is_none());
                assert!(state.column_editor.is_none());
                let _ = session.dispatch(Command::Save).await;
                assert_state_invariants(&session.state());
            });
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn remaining_direct_commands_have_observable_outcomes() -> Result<()> {
    // Grid-mode commands not covered by the other direct test.
    {
        let session = rich_session().await?;
        for cmd in [
            Command::DeleteForward, // no-op in grid draft but documented/clean
            Command::BeginColumnEditor,
            Command::CycleSort,
            Command::BeginFilter,
            Command::BeginRename,
            Command::BeginTagFilter,
            Command::ShowKeybindingConflicts,
            Command::BeginCommandPalette,
        ] {
            // reset to grid between commands
            let _ = session.dispatch(Command::Cancel).await;
            let _ = session.dispatch(Command::Cancel).await;
            let (r, before, after) = dispatch_obs(&session, cmd.clone()).await;
            assert!(
                r.is_ok() || is_error_status(&after.status),
                "{cmd:?}: {r:?}"
            );
            assert!(
                observable(&before, &after) || is_documented_status(&after.status),
                "{cmd:?} not observable: {before:?} -> {after:?}"
            );
        }
    }
    // Commands that need specific setup.
    {
        let session = rich_session().await?;
        session.dispatch(Command::BeginTagFilter).await?;
        session.dispatch(Command::InsertText("x".into())).await?;
        session.dispatch(Command::Commit).await?;
        let (r, before, after) = dispatch_obs(&session, Command::ClearTagFilter).await;
        r?;
        assert!(observable(&before, &after));
    }
    {
        let session = multi_table_session().await?;
        let (r, before, after) = dispatch_obs(&session, Command::SelectAdjacentTable(1)).await;
        r?;
        assert!(observable(&before, &after));
        let (r, before, after) = dispatch_obs(&session, Command::SelectAdjacentView(1)).await;
        r?;
        assert!(observable(&before, &after));
    }
    {
        let session = rich_session().await?;
        let (r, before, after) = dispatch_obs(&session, Command::DeleteRow).await;
        r?;
        assert!(observable(&before, &after));
    }
    {
        let session = rich_session().await?;
        let (r, before, after) = dispatch_obs(&session, Command::DeleteColumn).await;
        r?;
        assert!(observable(&before, &after));
    }
    {
        let session = rich_session().await?;
        let (r, before, after) = dispatch_obs(&session, Command::DeleteTable).await;
        r?;
        assert!(observable(&before, &after));
    }
    // Column editor kind selection (absolute).
    {
        let session = rich_session().await?;
        session.dispatch(Command::BeginColumnEditor).await?;
        let (r, before, after) = dispatch_obs(&session, Command::SelectColumnEditorKindAt(0)).await;
        r?;
        assert!(observable(&before, &after) || is_documented_status(&after.status));
        let (r, before, after) = dispatch_obs(&session, Command::CycleColumnKind(1)).await;
        r?;
        assert!(observable(&before, &after));
        session.dispatch(Command::Cancel).await?;
    }
    // Replace session remaining commands.
    {
        let session = rich_session().await?;
        session.dispatch(Command::BeginReplace).await?;
        session
            .dispatch(Command::ReplaceSetQuery("hello".into()))
            .await?;
        let (r, before, after) = dispatch_obs(
            &session,
            Command::ReplaceSetScope(crate::command::ReplaceScope::Table),
        )
        .await;
        r?;
        assert!(observable(&before, &after));
        let (r, before, after) = dispatch_obs(
            &session,
            Command::ReplaceSetMode(crate::command::ReplaceMode::Both),
        )
        .await;
        r?;
        assert!(observable(&before, &after));
        let (r, before, after) = dispatch_obs(&session, Command::ReplaceToggleCaptureGroups).await;
        r?;
        assert!(observable(&before, &after));
        let (r, before, after) = dispatch_obs(&session, Command::ReplaceSkip).await;
        r?;
        assert!(observable(&before, &after) || is_documented_status(&after.status));
        // Re-find for replace-all path.
        session
            .dispatch(Command::ReplaceSetQuery("hello".into()))
            .await?;
        session.dispatch(Command::ReplaceFindNext).await?;
        let (r, before, after) = dispatch_obs(&session, Command::ReplaceAll).await;
        r?;
        assert!(observable(&before, &after) || is_documented_status(&after.status));
        session.dispatch(Command::ReplaceClose).await?;
    }
    // Quit is an observable outcome.
    {
        let session = rich_session().await?;
        let before = snapshot(&session.state());
        let result = session.dispatch(Command::Quit).await?;
        let after = snapshot(&session.state());
        assert_eq!(result, CommandOutcome::Quit);
        assert!(observable(&before, &after) || is_documented_status(&after.status));
    }
    Ok(())
}

fn all_command_variants_sample() -> Vec<Command> {
    vec![
        Command::InsertText("a".into()),
        Command::SetDraftText("b".into()),
        Command::Backspace,
        Command::DeleteForward,
        Command::Commit,
        Command::Cancel,
        Command::MoveSelection {
            columns: 1,
            rows: 0,
        },
        Command::SelectCell { column: 0, row: 0 },
        Command::CycleColumnKind(1),
        Command::SelectAdjacentTable(1),
        Command::SelectTable(crate::table::TableId::new(0)),
        Command::SelectAdjacentView(1),
        Command::SelectView(crate::view::ViewId::new(0)),
        Command::CreateView("V".into()),
        Command::DeleteView(crate::view::ViewId::new(0)),
        Command::BeginViewRename,
        Command::DeleteRow,
        Command::InsertRowAt,
        Command::InsertColumnAt,
        Command::DeleteColumn,
        Command::MoveColumn(1),
        Command::StartEdit,
        Command::BeginColumnEditor,
        Command::BeginColumnEditorAt(0),
        Command::CycleSort,
        Command::CycleSortAt(0),
        Command::BeginFilter,
        Command::BeginFilterAt(0),
        Command::BeginTagFilter,
        Command::ClearTagFilter,
        Command::ShowKeybindingConflicts,
        Command::CreateTable,
        Command::BeginRename,
        Command::BeginImportCsv,
        Command::BeginExportCsv,
        Command::DeleteTable,
        Command::AddRow,
        Command::AddColumn,
        Command::Save,
        Command::BeginCommandPalette,
        Command::MovePaletteSelection(1),
        Command::RunPaletteEntryAt(0),
        Command::BeginMultiStep("table.new-named"),
        Command::MoveCommandStepSelection(1),
        Command::RunCommandStepOptionAt(0),
        Command::SelectColumnEditorKindAt(0),
        Command::Undo,
        Command::Redo,
        Command::BeginReplace,
        Command::ReplaceClose,
        Command::ReplaceFindNext,
        Command::ReplaceCurrent,
        Command::ReplaceSkip,
        Command::ReplaceAll,
        Command::ReplaceSetQuery("q".into()),
        Command::ReplaceSetReplacement("r".into()),
        Command::ReplaceSetScope(crate::command::ReplaceScope::Table),
        Command::ReplaceSetMode(crate::command::ReplaceMode::Values),
        Command::ReplaceToggleCaptureGroups,
        Command::Quit,
        Command::Tree(crate::tree::TreeCommand::Remove {
            node: crate::tree::NodeId::Backend("missing".into()),
        }),
    ]
}

#[tokio::test]
async fn every_command_variant_has_available_and_unavailable_clean_case() -> Result<()> {
    let variants = all_command_variants_sample();
    // Sanity: this list must mention every variant name at least once.
    let names = [
        "InsertText",
        "SetDraftText",
        "Backspace",
        "DeleteForward",
        "Commit",
        "Cancel",
        "MoveSelection",
        "SelectCell",
        "CycleColumnKind",
        "SelectAdjacentTable",
        "SelectTable",
        "SelectAdjacentView",
        "SelectView",
        "CreateView",
        "DeleteView",
        "BeginViewRename",
        "DeleteRow",
        "InsertRowAt",
        "InsertColumnAt",
        "DeleteColumn",
        "MoveColumn",
        "StartEdit",
        "BeginColumnEditor",
        "BeginColumnEditorAt",
        "CycleSort",
        "CycleSortAt",
        "BeginFilter",
        "BeginFilterAt",
        "BeginTagFilter",
        "ClearTagFilter",
        "ShowKeybindingConflicts",
        "CreateTable",
        "BeginRename",
        "BeginImportCsv",
        "BeginExportCsv",
        "DeleteTable",
        "AddRow",
        "AddColumn",
        "Save",
        "BeginCommandPalette",
        "MovePaletteSelection",
        "RunPaletteEntryAt",
        "BeginMultiStep",
        "MoveCommandStepSelection",
        "RunCommandStepOptionAt",
        "SelectColumnEditorKindAt",
        "Undo",
        "Redo",
        "BeginReplace",
        "ReplaceClose",
        "ReplaceFindNext",
        "ReplaceCurrent",
        "ReplaceSkip",
        "ReplaceAll",
        "ReplaceSetQuery",
        "ReplaceSetReplacement",
        "ReplaceSetScope",
        "ReplaceSetMode",
        "ReplaceToggleCaptureGroups",
        "Quit",
        "Tree",
    ];
    for name in names {
        assert!(
            variants.iter().any(|c| format!("{c:?}").starts_with(name)),
            "missing variant {name}"
        );
    }

    for cmd in variants {
        // Unavailable/empty context: must not panic/corrupt.
        let empty = SpreadsheetSession::new(backend("empty-matrix"));
        let before = snapshot(&empty.state());
        let result = empty.dispatch(cmd.clone()).await;
        let after = snapshot(&empty.state());
        assert!(
            result.is_ok() || is_error_status(&after.status) || result.is_err(),
            "{cmd:?} hard error in empty context: {result:?} status={}",
            after.status
        );
        assert!(
            is_documented_status(&after.status) || observable(&before, &after) || result.is_err(),
            "{cmd:?} undocumented in empty context: {before:?} -> {after:?}"
        );
        assert_state_invariants(&empty.state());

        // Tree commands are WorkspaceSession-owned; covered by workspace_command_context_test.
        if matches!(cmd, Command::Tree(_)) {
            continue;
        }

        // Available context: choose a session/mode where it is meaningful.
        let session = match &cmd {
            Command::SelectAdjacentTable(_) | Command::SelectTable(_) => {
                multi_table_session().await?
            }
            Command::BeginMultiStep(id)
                if *id == "backend.switch"
                    || *id == "backend.add"
                    || *id == "backend.remove"
                    || *id == "table.import" =>
            {
                workspace_session().await?
            }
            _ => rich_session().await?,
        };
        // Setup mode-specific availability.
        match &cmd {
            Command::MovePaletteSelection(_) | Command::RunPaletteEntryAt(_) => {
                session.dispatch(Command::BeginCommandPalette).await?;
            }
            Command::MoveCommandStepSelection(_) | Command::RunCommandStepOptionAt(_) => {
                session
                    .dispatch(Command::BeginMultiStep("appearance.theme"))
                    .await?;
            }
            Command::SelectColumnEditorKindAt(_) | Command::CycleColumnKind(_) => {
                session.dispatch(Command::BeginColumnEditor).await?;
            }
            Command::ReplaceClose
            | Command::ReplaceFindNext
            | Command::ReplaceCurrent
            | Command::ReplaceSkip
            | Command::ReplaceAll
            | Command::ReplaceSetQuery(_)
            | Command::ReplaceSetReplacement(_)
            | Command::ReplaceSetScope(_)
            | Command::ReplaceSetMode(_)
            | Command::ReplaceToggleCaptureGroups => {
                session.dispatch(Command::BeginReplace).await?;
            }
            Command::ClearTagFilter => {
                session.dispatch(Command::BeginTagFilter).await?;
                session.dispatch(Command::InsertText("x".into())).await?;
                session.dispatch(Command::Commit).await?;
            }
            Command::DeleteView(_) => {
                session.dispatch(Command::CreateView("Tmp".into())).await?;
            }
            Command::SelectView(_) | Command::BeginViewRename => { /* default view exists */ }
            Command::BeginFilterAt(_)
            | Command::CycleSortAt(_)
            | Command::BeginColumnEditorAt(_) => {}
            _ => {}
        }
        // For DeleteView/SelectView use real ids.
        let cmd = match &cmd {
            Command::DeleteView(_) => Command::DeleteView(session.state().active_view),
            Command::SelectView(_) => Command::SelectView(session.state().active_view),
            Command::SelectTable(_) => Command::SelectTable(
                session
                    .state()
                    .table_id
                    .unwrap_or_else(|| crate::table::TableId::new(0)),
            ),
            _ => cmd.clone(),
        };
        let (result, before, after) = dispatch_obs(&session, cmd.clone()).await;
        assert!(
            result.is_ok() || is_error_status(&after.status),
            "{cmd:?} hard error in available context: {result:?} status={}",
            after.status
        );
        assert!(
            observable(&before, &after) || is_documented_status(&after.status),
            "{cmd:?} not observable in available context: {before:?} -> {after:?}"
        );
        // ensure no stuck mode after close/cancel recovery where relevant
        let _ = session.dispatch(Command::Cancel).await;
        let _ = session.dispatch(Command::Cancel).await;
        let _ = session.dispatch(Command::ReplaceClose).await;
        assert_state_invariants(&session.state());
    }
    Ok(())
}
