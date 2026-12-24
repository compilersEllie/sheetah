use sheetah_conformance::key_script::{run_key_script, run_key_script_with_modifiers};
use sheetah_model::frontend::{
    Command, CommandOutcome, InputMode, Key, Settings, local_workspace_at,
};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp_dir() -> std::path::PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "sheetah-conformance-keys-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[tokio::test]
async fn grid_key_script_drives_shared_session() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();

    let keys = sheetah_conformance::key_script::grid_script_keys();
    let trace = run_key_script(&session, &settings, &keys).await;

    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        sheetah_conformance::key_script::grid_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);
    assert!(
        trace
            .iter()
            .all(|step| step.outcome == Some(CommandOutcome::Continue))
    );

    let state = session.state();
    assert_eq!(state.tables.len(), 2); // default table + one created by 'n'
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert!(!state.editing);
    assert!(state.command_palette.is_none());

    let _ = std::fs::remove_dir_all(dir);
}

fn assert_golden(name: &str, actual: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var_os("SHEETAH_UPDATE_GOLDENS").is_some() {
        std::fs::write(&path, actual).expect("write golden");
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("missing golden {} ({e})", path.display()));
    assert_eq!(actual, expected, "golden mismatch: {}", path.display());
}

#[tokio::test]
async fn rebound_grid_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "rebound_grid")
        .expect("rebound_grid script");
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let trace = run_key_script(&session, &script.settings, &script.keys).await;
    let commands: Vec<Option<_>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<_>> = script.expected_commands.iter().cloned().map(Some).collect();
    assert_eq!(commands, expected);
    // The original default chords must no longer resolve under the override.
    for old_key in [Key::char('n'), Key::char('a'), Key::char('c')] {
        let trace =
            run_key_script(&session, &script.settings, std::slice::from_ref(&old_key)).await;
        assert_eq!(
            trace[0].command, None,
            "old chord {:?} still resolves",
            old_key
        );
    }
    assert_golden(
        "rebound_grid_key_script_trace.txt",
        &sheetah_conformance::key_script::format_trace(&trace),
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn rebound_modifier_key_script_trace_matches_golden() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = sheetah_conformance::key_script::rebound_keybindings_settings();
    let steps = sheetah_conformance::key_script::rebound_modifier_script_steps();
    let trace =
        sheetah_conformance::key_script::run_modifier_key_script(&session, &settings, &steps).await;
    let commands: Vec<Option<_>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<_>> =
        sheetah_conformance::key_script::rebound_modifier_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);
    assert_golden(
        "rebound_modifier_key_script_trace.txt",
        &sheetah_conformance::key_script::format_trace(&trace),
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn rebound_modifier_chord_resolves_to_same_command() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let mut settings = Settings::default();
    settings.keybindings.grid.undo = sheetah_model::frontend::KeyChord::ctrl("u");

    let trace = run_key_script_with_modifiers(
        &session,
        &settings,
        &[Key::char('u')],
        sheetah_model::frontend::KeyModifiers {
            ctrl: true,
            shift: false,
            alt: false,
        },
    )
    .await;
    assert_eq!(trace[0].command, Some(Command::Undo));

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn rebound_grid_key_resolves_to_same_command() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let mut settings = Settings::default();
    settings.keybindings.grid.add_row = sheetah_model::frontend::KeyChord::plain("m");

    let trace = run_key_script(&session, &settings, &[Key::char('m')]).await;
    assert_eq!(trace[0].command, Some(Command::AddRow));

    // Original binding no longer resolves (and is not a vim fallback in default mode).
    let trace = run_key_script(&session, &settings, &[Key::char('a')]).await;
    assert_eq!(trace[0].command, None);

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn cell_edit_script_drives_shared_session() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();

    let keys = sheetah_conformance::key_script::cell_edit_script_keys();
    let trace = run_key_script(&session, &settings, &keys).await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        sheetah_conformance::key_script::cell_edit_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);

    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert!(!state.editing);
    assert_eq!(state.cells[0][0], "1"); // committed
    assert_eq!(state.cells[0][1], "0"); // cancelled edit left default unchanged

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn rename_table_script_drives_shared_session() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();

    let keys = sheetah_conformance::key_script::rename_table_script_keys();
    let trace = run_key_script(&session, &settings, &keys).await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        sheetah_conformance::key_script::rename_table_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);

    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert!(!state.renaming);
    assert!(state.active_table_name().ends_with("B2"));

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn filter_script_drives_shared_session() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();

    let keys = sheetah_conformance::key_script::filter_script_keys();
    let trace = run_key_script(&session, &settings, &keys).await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        sheetah_conformance::key_script::filter_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);

    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert!(state.filter_draft.is_none());
    assert!(!state.filters.is_empty());

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn sort_script_drives_shared_session() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();

    let keys = sheetah_conformance::key_script::sort_script_keys();
    let trace = run_key_script(&session, &settings, &keys).await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        sheetah_conformance::key_script::sort_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);

    let state = session.state();
    assert!(state.sort.is_some());

    let _ = std::fs::remove_dir_all(dir);
}

fn assert_trace_golden(name: &str, actual: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(name);
    if std::env::var_os("SHEETAH_UPDATE_GOLDENS").is_some() {
        std::fs::create_dir_all(path.parent().expect("golden parent")).expect("create golden dir");
        std::fs::write(&path, actual).expect("write golden");
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|err| {
        panic!(
            "missing golden {} ({err}); run with SHEETAH_UPDATE_GOLDENS=1 to create it",
            path.display()
        )
    });
    assert_eq!(
        actual,
        expected,
        "golden {} mismatch; run with SHEETAH_UPDATE_GOLDENS=1 to update",
        path.display()
    );
}

#[tokio::test]
async fn grid_key_script_trace_matches_golden() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();

    let keys = sheetah_conformance::key_script::grid_script_keys();
    let trace = run_key_script(&session, &settings, &keys).await;
    let actual = sheetah_conformance::key_script::format_trace(&trace);
    assert_trace_golden("grid_key_script_trace.txt", &actual);

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn undo_redo_modifier_script_drives_shared_session() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();

    let setup = vec![Key::char('n'), Key::char('a')];
    run_key_script(&session, &settings, &setup).await;
    let before = session.state().cells.len();

    let undo = run_key_script_with_modifiers(
        &session,
        &settings,
        &[Key::char('z')],
        sheetah_model::frontend::KeyModifiers {
            ctrl: true,
            shift: false,
            alt: false,
        },
    )
    .await;
    assert_eq!(undo[0].command, Some(Command::Undo));
    assert!(session.state().cells.len() < before || session.state().can_redo);

    let redo = run_key_script_with_modifiers(
        &session,
        &settings,
        &[Key::char('z')],
        sheetah_model::frontend::KeyModifiers {
            ctrl: true,
            shift: true,
            alt: false,
        },
    )
    .await;
    assert_eq!(redo[0].command, Some(Command::Redo));

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn canonical_scripts_match_expected_commands_and_have_names() {
    let scripts = sheetah_conformance::key_script::canonical_scripts();
    let names: Vec<&str> = scripts.iter().map(|s| s.name).collect();
    assert_eq!(
        names,
        vec![
            "grid",
            "cell_edit",
            "rename_table",
            "filter",
            "sort",
            "structural_edit",
            "navigation",
            "delete_table",
            "prompt_cancel",
            "palette_navigation",
            "column_editor",
            "tag_filter",
            "editing_keys",
            "palette_run",
            "prompt_edit_cancel",
            "rename_cancel",
            "filter_cancel",
            "tag_filter_cancel",
            "rebound_grid"
        ]
    );
    for script in &scripts {
        assert_eq!(
            script.keys.len(),
            script.expected_commands.len(),
            "{}",
            script.name
        );
    }
}

async fn assert_script_trace_golden(script: &sheetah_conformance::key_script::NamedKeyScript) {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();
    let trace = run_key_script(&session, &settings, &script.keys).await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        script.expected_commands.iter().cloned().map(Some).collect();
    assert_eq!(commands, expected, "command mismatch for {}", script.name);
    let actual = sheetah_conformance::key_script::format_trace(&trace);
    assert_trace_golden(&format!("{}_key_script_trace.txt", script.name), &actual);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn cell_edit_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "cell_edit")
        .expect("cell_edit script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn rename_table_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "rename_table")
        .expect("rename_table script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn filter_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "filter")
        .expect("filter script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn sort_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "sort")
        .expect("sort script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn structural_edit_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "structural_edit")
        .expect("structural_edit script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn navigation_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "navigation")
        .expect("navigation script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn delete_table_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "delete_table")
        .expect("delete_table script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn prompt_cancel_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "prompt_cancel")
        .expect("prompt_cancel script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn palette_navigation_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "palette_navigation")
        .expect("palette_navigation script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn column_editor_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "column_editor")
        .expect("column_editor script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn tag_filter_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "tag_filter")
        .expect("tag_filter script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn editing_keys_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "editing_keys")
        .expect("editing_keys script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn command_step_cancel_key_script_trace_matches_golden() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();
    session
        .dispatch(sheetah_conformance::key_script::command_step_cancel_setup_command())
        .await
        .expect("setup");
    let trace = run_key_script(
        &session,
        &settings,
        &sheetah_conformance::key_script::command_step_cancel_script_keys(),
    )
    .await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        sheetah_conformance::key_script::command_step_cancel_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);
    let actual = sheetah_conformance::key_script::format_trace(&trace);
    assert_trace_golden("command_step_cancel_key_script_trace.txt", &actual);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn tag_filter_cancel_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "tag_filter_cancel")
        .expect("tag_filter_cancel script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn filter_cancel_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "filter_cancel")
        .expect("filter_cancel script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn rename_cancel_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "rename_cancel")
        .expect("rename_cancel script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn prompt_edit_cancel_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "prompt_edit_cancel")
        .expect("prompt_edit_cancel script");
    assert_script_trace_golden(&script).await;
}

#[tokio::test]
async fn command_step_key_script_trace_matches_golden() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();
    session
        .dispatch(sheetah_conformance::key_script::command_step_setup_command())
        .await
        .expect("setup");
    let trace = run_key_script(
        &session,
        &settings,
        &sheetah_conformance::key_script::command_step_script_keys(),
    )
    .await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        sheetah_conformance::key_script::command_step_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);
    let actual = sheetah_conformance::key_script::format_trace(&trace);
    assert_trace_golden("command_step_key_script_trace.txt", &actual);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn palette_run_key_script_trace_matches_golden() {
    let script = sheetah_conformance::key_script::canonical_scripts()
        .into_iter()
        .find(|s| s.name == "palette_run")
        .expect("palette_run script");
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();
    let trace = run_key_script(&session, &settings, &script.keys).await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        script.expected_commands.iter().cloned().map(Some).collect();
    assert_eq!(commands, expected, "command mismatch for {}", script.name);
    let actual = sheetah_conformance::key_script::format_trace(&trace);
    assert_trace_golden(&format!("{}_key_script_trace.txt", script.name), &actual);
    assert_eq!(session.state().status, "no keybinding conflicts");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn undo_redo_key_script_trace_matches_golden() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let settings = Settings::default();
    let steps = sheetah_conformance::key_script::undo_redo_script_steps();
    let trace =
        sheetah_conformance::key_script::run_modifier_key_script(&session, &settings, &steps).await;
    let commands: Vec<Option<Command>> = trace.iter().map(|step| step.command.clone()).collect();
    let expected: Vec<Option<Command>> =
        sheetah_conformance::key_script::undo_redo_script_expected_commands()
            .into_iter()
            .map(Some)
            .collect();
    assert_eq!(commands, expected);
    let actual = sheetah_conformance::key_script::format_trace(&trace);
    assert_trace_golden("undo_redo_key_script_trace.txt", &actual);
    let _ = std::fs::remove_dir_all(dir);
}
