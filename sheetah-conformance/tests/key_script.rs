use sheetah_conformance::key_script;
use sheetah_model::frontend::{Command, InputMode};

#[tokio::test]
async fn canonical_navigation_edit_trace_is_stable() {
    let session = sheetah_model::frontend::memory();
    session.open().await.expect("open memory session");
    let report = key_script::run_spreadsheet_key_script(
        &session,
        &key_script::canonical_navigation_edit_script(),
    )
    .await;

    let commands: Vec<Option<Command>> = report
        .trace
        .iter()
        .map(|step| step.command.clone())
        .collect();
    assert_eq!(
        commands,
        vec![
            Some(Command::MoveSelection {
                columns: 1,
                rows: 0
            }),
            Some(Command::MoveSelection {
                columns: 0,
                rows: 1
            }),
            Some(Command::StartEdit),
            Some(Command::Backspace),
            Some(Command::InsertText("4".to_owned())),
            Some(Command::InsertText("2".to_owned())),
            Some(Command::Commit),
            Some(Command::BeginCommandPalette),
            Some(Command::Cancel),
        ]
    );

    let state = session.state();
    assert_eq!(state.selected.column.raw(), 1);
    assert_eq!(state.selected.row.raw(), 1);
    assert_eq!(state.cells[1][1], "42");
    assert_eq!(state.status, "saved");
    assert_eq!(state.input_mode(), InputMode::Grid);
}

#[tokio::test]
async fn canonical_column_editor_cancel_leaves_state_unchanged() {
    let session = sheetah_model::frontend::memory();
    session.open().await.expect("open memory session");
    let before = session.state();

    let report = key_script::run_spreadsheet_key_script(
        &session,
        &key_script::canonical_column_editor_script(),
    )
    .await;
    assert_eq!(report.trace.len(), 3);
    assert!(report.trace.iter().all(|step| step.command.is_some()));

    let after = session.state();
    assert_eq!(after.column_names, before.column_names);
    assert_eq!(after.status, "ready");
    assert_eq!(after.input_mode(), InputMode::Grid);
}

#[tokio::test]
async fn canonical_undo_redo_script_uses_settings_aware_bindings() {
    let session = sheetah_model::frontend::memory();
    session.open().await.expect("open memory session");
    let bindings = sheetah_model::frontend::Keybindings::default();
    let report = key_script::run_spreadsheet_key_script_with_bindings(
        &session,
        &bindings,
        &key_script::canonical_undo_redo_script(),
    )
    .await;

    let commands: Vec<Option<Command>> = report
        .trace
        .iter()
        .map(|step| step.command.clone())
        .collect();
    assert_eq!(
        commands,
        vec![
            Some(Command::StartEdit),
            Some(Command::Backspace),
            Some(Command::InsertText("9".to_owned())),
            Some(Command::Commit),
            Some(Command::Undo),
            Some(Command::Redo),
        ]
    );

    let state = session.state();
    assert_eq!(state.cells[0][0], "9");
    assert_eq!(state.status, "redone");
    assert_eq!(state.input_mode(), InputMode::Grid);
}
