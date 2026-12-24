use sheetah_conformance::notes_key_script::{
    list_edit_search_script_expected_commands, list_edit_search_script_keys, run_notes_key_script,
};
use sheetah_model::frontend::{NotesInputMode, Settings};
use sheetah_model::notes_command::NotesCommand;

#[tokio::test]
async fn notes_key_script_drives_shared_session() {
    let session = sheetah_model::frontend::memory_notes();
    session.open().await.expect("open notes");
    session
        .dispatch(NotesCommand::CreateNote {
            name: "Alpha".to_owned(),
            source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
        })
        .await
        .expect("create note");

    let keys = Settings::default().keybindings;
    let trace = run_notes_key_script(&session, &keys, &list_edit_search_script_keys()).await;

    let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
    assert_eq!(actions, list_edit_search_script_expected_commands());

    let state = session.state();
    assert_eq!(state.input_mode(), NotesInputMode::List);
    assert!(!state.editing);
    assert!(!state.search_mode.is_some());
    assert_eq!(state.notes.len(), 2);
    assert!(state.selected.is_some());
}

#[tokio::test]
async fn blocked_key_is_ignored() {
    let session = sheetah_model::frontend::memory_notes();
    session.open().await.expect("open notes");
    session
        .dispatch(NotesCommand::CreateNote {
            name: "Alpha".to_owned(),
            source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
        })
        .await
        .expect("create note");

    let keys = Settings::default().keybindings;
    let before = session.state();
    let action = sheetah_model::notes_command::notes_key_action(
        &before, true, false, false, "enter", None, &keys,
    );
    assert_eq!(action, sheetah_model::notes_command::NotesKeyAction::Ignore);
    assert_eq!(session.state().input_mode(), NotesInputMode::List);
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
async fn notes_rebound_ctrl_chords_script_trace_matches_golden() {
    let session = sheetah_model::frontend::memory_notes();
    session.open().await.expect("open notes");
    session
        .dispatch(NotesCommand::CreateNote {
            name: "Alpha".to_owned(),
            source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
        })
        .await
        .expect("create note");
    let keys = sheetah_conformance::notes_key_script::rebound_notes_keybindings();
    let trace = run_notes_key_script(
        &session,
        &keys,
        &sheetah_conformance::notes_key_script::rebound_ctrl_chords_script_keys(),
    )
    .await;
    let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
    assert_eq!(
        actions,
        sheetah_conformance::notes_key_script::rebound_ctrl_chords_script_expected_commands()
    );
    // Original chords no longer resolve under the rebound notes settings.
    for old_key in ["p", "f"] {
        let action = sheetah_model::notes_command::notes_key_action(
            &session.state(),
            true,
            false,
            false,
            old_key,
            None,
            &keys,
        );
        assert_eq!(
            action,
            sheetah_model::notes_command::NotesKeyAction::Ignore,
            "original notes chord Ctrl+{old_key} still resolves"
        );
    }
    assert_trace_golden(
        "notes_rebound_ctrl_chords_key_script_trace.txt",
        &sheetah_conformance::notes_key_script::format_trace(&trace),
    );
}

#[tokio::test]
async fn notes_ctrl_chords_script_trace_matches_golden() {
    let session = sheetah_model::frontend::memory_notes();
    session.open().await.expect("open notes");
    session
        .dispatch(NotesCommand::CreateNote {
            name: "Alpha".to_owned(),
            source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
        })
        .await
        .expect("create note");
    let keys = Settings::default().keybindings;
    let trace = run_notes_key_script(
        &session,
        &keys,
        &sheetah_conformance::notes_key_script::ctrl_chords_script_keys(),
    )
    .await;
    let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
    assert_eq!(
        actions,
        sheetah_conformance::notes_key_script::ctrl_chords_script_expected_commands()
    );
    let actual = sheetah_conformance::notes_key_script::format_trace(&trace);
    assert_trace_golden("notes_ctrl_chords_key_script_trace.txt", &actual);
}

#[tokio::test]
async fn notes_key_script_trace_matches_golden() {
    let session = sheetah_model::frontend::memory_notes();
    session.open().await.expect("open notes");
    session
        .dispatch(NotesCommand::CreateNote {
            name: "Alpha".to_owned(),
            source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
        })
        .await
        .expect("create note");

    let keys = Settings::default().keybindings;
    let trace = run_notes_key_script(&session, &keys, &list_edit_search_script_keys()).await;
    let actual = sheetah_conformance::notes_key_script::format_trace(&trace);
    assert_trace_golden("notes_key_script_trace.txt", &actual);
}
