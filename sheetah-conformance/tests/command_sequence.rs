use sheetah_conformance::key_script::{KeyStepTrace, format_trace};
use sheetah_model::frontend::{
    Command, CommandOutcome, ReplaceMode, ReplaceScope, Settings, SpreadsheetSession,
    local_workspace_at,
};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
fn temp_dir() -> std::path::PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sheetah-cmd-seq-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn assert_golden(name: &str, actual: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    if std::env::var_os("SHEETAH_UPDATE_GOLDENS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap();
    assert_eq!(actual, expected, "golden {name} mismatch");
}

async fn run_commands(session: &SpreadsheetSession, commands: &[Command]) -> Vec<KeyStepTrace> {
    let mut trace = Vec::new();
    for command in commands {
        let outcome = session.dispatch(command.clone()).await.expect("dispatch");
        trace.push(KeyStepTrace {
            key: sheetah_model::frontend::Key::Enter, // placeholder; command trace is what matters
            command: Some(command.clone()),
            outcome: Some(outcome),
            state: session.state(),
        });
    }
    trace
}

#[tokio::test]
async fn replace_flow_command_sequence_trace_matches_golden() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let _ = Settings::default();
    let commands = vec![
        Command::BeginReplace,
        Command::ReplaceSetQuery("0".into()),
        Command::ReplaceSetReplacement("9".into()),
        Command::ReplaceSetScope(ReplaceScope::Table),
        Command::ReplaceSetMode(ReplaceMode::Values),
        Command::ReplaceFindNext,
        Command::ReplaceCurrent,
        Command::ReplaceAll,
        Command::ReplaceClose,
    ];
    let trace = run_commands(&session, &commands).await;
    assert_golden("replace_flow_command_trace.txt", &format_trace(&trace));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn multistep_new_table_command_sequence_trace_matches_golden() {
    let dir = temp_dir();
    let session = local_workspace_at(&dir).await.expect("open workspace");
    let commands = vec![
        Command::BeginMultiStep("table.new-named"),
        Command::SetDraftText("Budget".into()),
        Command::Commit,
    ];
    let trace = run_commands(&session, &commands).await;
    assert_golden(
        "multistep_new_table_command_trace.txt",
        &format_trace(&trace),
    );
    let _ = std::fs::remove_dir_all(dir);
}
