use sheetah_model::frontend::{
    Command, CommandOutcome, NodeId, ReplaceMode, ReplaceScope, Settings, SpreadsheetSession,
    TreeCommand, local_workspace_at,
};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
fn temp_dir() -> std::path::PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sheetah-cmd-cov-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

async fn dispatch(session: &SpreadsheetSession, cmd: Command) -> CommandOutcome {
    match session.dispatch(cmd.clone()).await {
        Ok(outcome) => outcome,
        Err(err) => {
            // Tree commands are rejected by SpreadsheetSession by design; they
            // are dispatched by WorkspaceSession. The variant is still exercised.
            if matches!(cmd, Command::Tree(_)) {
                return CommandOutcome::Continue;
            }
            panic!("dispatch {cmd:?}: {err}");
        }
    }
}

#[tokio::test]
async fn synthetic_all_spreadsheet_commands_are_dispatchable() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let _settings = Settings::default();

    // Setup: create a second table and a view so IDs exist.
    dispatch(&session, Command::CreateTable).await;
    let state = session.state();
    let tables = state.tables.clone();
    let table_id = state.table_id.expect("active table");
    let other_table = tables
        .iter()
        .find(|t| t.id != table_id)
        .map(|t| t.id)
        .unwrap_or(table_id);

    // create/select/delete view
    dispatch(&session, Command::CreateView("V2".to_string())).await;
    let view_id = session.state().active_view;

    // Exercise command variants (synthetic; not all are keymappable).
    let cmds: Vec<Command> = vec![
        Command::InsertText("x".into()),
        Command::SetDraftText("y".into()),
        Command::Backspace,
        Command::DeleteForward,
        Command::Cancel,
        Command::MoveSelection {
            columns: 1,
            rows: 0,
        },
        Command::SelectCell { column: 0, row: 0 },
        Command::CycleColumnKind(1),
        Command::SelectAdjacentTable(1),
        Command::SelectTable(other_table),
        Command::RandomTable {
            exclude: vec![other_table],
        },
        Command::SelectAdjacentView(1),
        Command::SelectView(view_id),
        Command::BeginViewRename,
        Command::SetDraftText("V2r".into()),
        Command::Commit,
        Command::DeleteView(view_id),
        Command::DeleteRow,
        Command::InsertRowAt,
        Command::InsertColumnAt,
        Command::DeleteColumn,
        Command::MoveColumn(1),
        Command::StartEdit,
        Command::SetDraftText("42".into()),
        Command::Commit,
        Command::BeginColumnEditor,
        Command::SetDraftText("Amount".into()),
        Command::Commit,
        Command::BeginColumnEditorAt(0),
        Command::Cancel,
        Command::CycleSort,
        Command::CycleSortAt(0),
        Command::BeginFilter,
        Command::SetDraftText("1".into()),
        Command::Commit,
        Command::BeginFilterAt(0),
        Command::Cancel,
        Command::BeginTagFilter,
        Command::SetDraftText("sales".into()),
        Command::Commit,
        Command::ClearTagFilter,
        Command::ShowKeybindingConflicts,
        Command::BeginRename,
        Command::SetDraftText("Renamed".into()),
        Command::Commit,
        Command::BeginImportCsv,
        Command::Cancel,
        Command::BeginExportCsv,
        Command::Cancel,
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
        Command::ReplaceSetQuery("a".into()),
        Command::ReplaceSetReplacement("b".into()),
        Command::ReplaceSetScope(ReplaceScope::Table),
        Command::ReplaceSetMode(ReplaceMode::Values),
        Command::ReplaceToggleCaptureGroups,
        Command::ReplaceFindNext,
        Command::ReplaceCurrent,
        Command::ReplaceSkip,
        Command::ReplaceAll,
        Command::ReplaceClose,
        Command::OpenKeybindingsPanel,
        Command::RandomFile { exclude: vec![] },
        Command::Tree(TreeCommand::CreateDirectory {
            parent: NodeId::Vault("v".into()),
            name: "tmp".into(),
        }),
        Command::DeleteTable,
        Command::Quit,
    ];

    let mut saw_quit = false;
    for cmd in cmds {
        let out = dispatch(&session, cmd).await;
        if out == CommandOutcome::Quit {
            saw_quit = true;
        }
    }
    assert!(saw_quit);
    // session still usable
    let _ = session.state();
    let _ = std::fs::remove_dir_all(dir);
}
