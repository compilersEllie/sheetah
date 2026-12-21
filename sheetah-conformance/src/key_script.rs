//! Shared key-script conformance harness.
//!
//! A "key script" is a sequence of platform-neutral [`Key`] values. Every
//! frontend translates its native input into the same `Key`s and then resolves
//! and dispatches through the same shared session path. Running the script at
//! the model level therefore gives the canonical command trace and resulting
//! state that shell adapters must match.

use sheetah_model::frontend::{
    Command, CommandOutcome, Key, KeyModifiers, Settings, SpreadsheetSession, SpreadsheetState,
};

/// A named canonical key script with its expected resolved commands.
#[derive(Clone, Debug)]
pub struct NamedKeyScript {
    pub name: &'static str,
    pub keys: Vec<Key>,
    pub expected_commands: Vec<Command>,
}

/// All canonical spreadsheet key scripts that every key-driven shell adapter
/// should consume. Each script starts from a fresh default workspace in grid mode.
pub fn canonical_scripts() -> Vec<NamedKeyScript> {
    vec![
        NamedKeyScript {
            name: "grid",
            keys: grid_script_keys(),
            expected_commands: grid_script_expected_commands(),
        },
        NamedKeyScript {
            name: "cell_edit",
            keys: cell_edit_script_keys(),
            expected_commands: cell_edit_script_expected_commands(),
        },
        NamedKeyScript {
            name: "rename_table",
            keys: rename_table_script_keys(),
            expected_commands: rename_table_script_expected_commands(),
        },
        NamedKeyScript {
            name: "filter",
            keys: filter_script_keys(),
            expected_commands: filter_script_expected_commands(),
        },
        NamedKeyScript {
            name: "sort",
            keys: sort_script_keys(),
            expected_commands: sort_script_expected_commands(),
        },
    ]
}

/// Canonical spreadsheet key script used by cross-shell conformance adapters.
///
/// Scenario: create a table, add a row and column, open/close the column
/// editor, open/close the command palette, then save.
pub fn grid_script_keys() -> Vec<Key> {
    vec![
        Key::char('n'),
        Key::char('a'),
        Key::char('c'),
        Key::char('e'),
        Key::Escape,
        Key::char(':'),
        Key::Escape,
        Key::char('s'),
    ]
}

/// Expected commands resolved by the default keybindings for [`grid_script_keys`]
/// when starting in grid mode.
pub fn grid_script_expected_commands() -> Vec<Command> {
    vec![
        Command::CreateTable,
        Command::AddRow,
        Command::AddColumn,
        Command::BeginColumnEditor,
        Command::Cancel,
        Command::BeginCommandPalette,
        Command::Cancel,
        Command::Save,
    ]
}

/// Canonical edit script: start edit, type, commit, move, start edit, type, cancel.
pub fn cell_edit_script_keys() -> Vec<Key> {
    vec![
        Key::Enter,
        Key::char('1'),
        Key::Enter,
        Key::Right,
        Key::Enter,
        Key::char('x'),
        Key::Escape,
    ]
}

/// Expected commands for [`cell_edit_script_keys`] from grid mode.
pub fn cell_edit_script_expected_commands() -> Vec<Command> {
    vec![
        Command::StartEdit,
        Command::InsertText("1".to_string()),
        Command::Commit,
        Command::MoveSelection {
            columns: 1,
            rows: 0,
        },
        Command::StartEdit,
        Command::InsertText("x".to_string()),
        Command::Cancel,
    ]
}

/// Canonical rename script: create table, open rename, type a name, commit.
pub fn rename_table_script_keys() -> Vec<Key> {
    vec![
        Key::char('n'),
        Key::char('r'),
        Key::char('B'),
        Key::char('2'),
        Key::Enter,
    ]
}

/// Expected commands for [`rename_table_script_keys`] from grid mode.
pub fn rename_table_script_expected_commands() -> Vec<Command> {
    vec![
        Command::CreateTable,
        Command::BeginRename,
        Command::InsertText("B".to_string()),
        Command::InsertText("2".to_string()),
        Command::Commit,
    ]
}

/// Canonical filter script: open filter draft, type, commit.
pub fn filter_script_keys() -> Vec<Key> {
    vec![Key::char('/'), Key::char('1'), Key::Enter]
}

/// Expected commands for [`filter_script_keys`] from grid mode.
pub fn filter_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginFilter,
        Command::InsertText("1".to_string()),
        Command::Commit,
    ]
}

/// Canonical sort script: cycle sort on the selected column.
pub fn sort_script_keys() -> Vec<Key> {
    vec![Key::char('o')]
}

/// Expected commands for [`sort_script_keys`] from grid mode.
pub fn sort_script_expected_commands() -> Vec<Command> {
    vec![Command::CycleSort]
}

/// One observed step when a key is applied.
#[derive(Clone, Debug)]
pub struct KeyStepTrace {
    pub key: Key,
    /// The command the shared keybinding resolver produced, if any.
    pub command: Option<Command>,
    /// The outcome when a command was dispatched.
    pub outcome: Option<CommandOutcome>,
    /// Snapshot after the step.
    pub state: SpreadsheetState,
}

/// Stable text fixture format for a key-script trace.
///
/// This is the shared command-trace format used by conformance goldens: each
/// line records the key, resolved command, outcome, and the resulting mode.
pub fn format_trace(trace: &[KeyStepTrace]) -> String {
    let mut out = String::new();
    for (i, step) in trace.iter().enumerate() {
        let command = step
            .command
            .as_ref()
            .map(|c| format!("{c:?}"))
            .unwrap_or_else(|| "None".to_string());
        let outcome = step
            .outcome
            .as_ref()
            .map(|o| format!("{o:?}"))
            .unwrap_or_else(|| "None".to_string());
        out.push_str(&format!(
            "{i:02} key={:?} cmd={} outcome={} mode={:?} editing={} renaming={} palette={} tables={} rows={} cols={} selected=({}, {})\n",
            step.key,
            command,
            outcome,
            step.state.input_mode(),
            step.state.editing,
            step.state.renaming,
            step.state.command_palette.is_some(),
            step.state.tables.len(),
            step.state.cells.len(),
            step.state.cells.first().map_or(0, |r| r.len()),
            u32::from(step.state.selected.row),
            u32::from(step.state.selected.column),
        ));
    }
    out
}

/// Run `keys` through the shared settings keybinding resolver and dispatch
/// them against `session`, recording a trace for each key.
///
/// This is the canonical script runner used by shell conformance tests.
pub async fn run_key_script(
    session: &SpreadsheetSession,
    settings: &Settings,
    keys: &[Key],
) -> Vec<KeyStepTrace> {
    run_key_script_with_modifiers(session, settings, keys, KeyModifiers::default()).await
}

/// Like [`run_key_script`] but with explicit modifiers for every key.
pub async fn run_key_script_with_modifiers(
    session: &SpreadsheetSession,
    settings: &Settings,
    keys: &[Key],
    modifiers: KeyModifiers,
) -> Vec<KeyStepTrace> {
    let mut trace = Vec::new();
    for key in keys {
        let command =
            session.with_state(|state| settings.keybindings.command_for(state, key, modifiers));
        let outcome = match &command {
            Some(command) => Some(
                session
                    .dispatch(command.clone())
                    .await
                    .expect("key script dispatch should not fail"),
            ),
            None => None,
        };
        trace.push(KeyStepTrace {
            key: key.clone(),
            command,
            outcome,
            state: session.state(),
        });
    }
    trace
}
