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
    /// User keybinding overrides under which this script must resolve.
    pub settings: Settings,
}

/// Rebound chord fixture: user overrides replace default plain/ctrl chords.
///
/// A rebound chord must produce the same command on every shell that reads
/// [`Settings::keybindings`].
pub fn rebound_keybindings_settings() -> Settings {
    let mut settings = Settings::default();
    settings.keybindings.grid.new_table = sheetah_model::frontend::KeyChord::plain("y");
    settings.keybindings.grid.add_row = sheetah_model::frontend::KeyChord::plain("m");
    settings.keybindings.grid.add_column = sheetah_model::frontend::KeyChord::plain("k");
    settings.keybindings.grid.undo = sheetah_model::frontend::KeyChord::ctrl("u");
    settings
}

/// Canonical rebound-chord script: use each overridden chord in grid mode.
pub fn rebound_grid_script_keys() -> Vec<Key> {
    vec![Key::char('y'), Key::char('m'), Key::char('k')]
}

/// Expected commands for [`rebound_grid_script_keys`].
pub fn rebound_grid_script_expected_commands() -> Vec<Command> {
    vec![Command::CreateTable, Command::AddRow, Command::AddColumn]
}

/// Canonical rebound modifier script: override undo to `Ctrl+U`, then redo as usual.
pub fn rebound_modifier_script_steps() -> Vec<ModifierKeyStep> {
    let none = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        shift: false,
        alt: false,
    };
    let ctrl_shift = KeyModifiers {
        ctrl: true,
        shift: true,
        alt: false,
    };
    vec![
        ModifierKeyStep {
            key: Key::char('y'),
            modifiers: none,
        },
        ModifierKeyStep {
            key: Key::char('m'),
            modifiers: none,
        },
        ModifierKeyStep {
            key: Key::char('u'),
            modifiers: ctrl,
        },
        ModifierKeyStep {
            key: Key::char('z'),
            modifiers: ctrl_shift,
        },
    ]
}

/// Expected commands for [`rebound_modifier_script_steps`].
pub fn rebound_modifier_script_expected_commands() -> Vec<Command> {
    vec![
        Command::CreateTable,
        Command::AddRow,
        Command::Undo,
        Command::Redo,
    ]
}

/// Canonical structural-edit script: insert/delete row/column on a fresh table.
pub fn structural_edit_script_keys() -> Vec<Key> {
    vec![
        Key::char('n'),
        Key::char('A'),
        Key::char('C'),
        Key::char('x'),
        Key::char('X'),
    ]
}

/// Expected commands for [`structural_edit_script_keys`].
pub fn structural_edit_script_expected_commands() -> Vec<Command> {
    vec![
        Command::CreateTable,
        Command::InsertRowAt,
        Command::InsertColumnAt,
        Command::DeleteRow,
        Command::DeleteColumn,
    ]
}

/// Canonical navigation/command script covering extra keymappable grid actions.
pub fn navigation_script_keys() -> Vec<Key> {
    vec![
        Key::char('n'), // create table
        Key::char(']'), // next table
        Key::char('['), // prev table
        Key::char('v'), // next view
        Key::char('>'), // move column right
        Key::char('<'), // move column left
        Key::char('q'), // quit
    ]
}

pub fn navigation_script_expected_commands() -> Vec<Command> {
    vec![
        Command::CreateTable,
        Command::SelectAdjacentTable(1),
        Command::SelectAdjacentTable(-1),
        Command::SelectAdjacentView(1),
        Command::MoveColumn(1),
        Command::MoveColumn(-1),
        Command::Quit,
    ]
}

/// Canonical delete-table script (keymappable grid command).
pub fn delete_table_script_keys() -> Vec<Key> {
    vec![Key::char('n'), Key::char('d')]
}

pub fn delete_table_script_expected_commands() -> Vec<Command> {
    vec![Command::CreateTable, Command::DeleteTable]
}

/// Canonical prompt-flow script: open export/import prompts then cancel (keymappable).
pub fn prompt_cancel_script_keys() -> Vec<Key> {
    vec![Key::char('w'), Key::Escape, Key::char('i'), Key::Escape]
}

pub fn prompt_cancel_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginExportCsv,
        Command::Cancel,
        Command::BeginImportCsv,
        Command::Cancel,
    ]
}

/// Canonical command-palette script: open, filter, move, cancel.
pub fn palette_navigation_script_keys() -> Vec<Key> {
    vec![
        Key::char(':'),
        Key::char('s'),
        Key::Down,
        Key::Up,
        Key::Escape,
    ]
}

pub fn palette_navigation_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginCommandPalette,
        Command::InsertText("s".to_string()),
        Command::MovePaletteSelection(1),
        Command::MovePaletteSelection(-1),
        Command::Cancel,
    ]
}

/// Column editor mode key interactions (keymappable in mode).
pub fn column_editor_script_keys() -> Vec<Key> {
    vec![
        Key::char('e'),
        Key::char('A'),
        Key::Backspace,
        Key::Delete,
        Key::Down,
        Key::Up,
        Key::Enter,
    ]
}

pub fn column_editor_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginColumnEditor,
        Command::InsertText("A".to_string()),
        Command::Backspace,
        Command::DeleteForward,
        Command::CycleColumnKind(1),
        Command::CycleColumnKind(-1),
        Command::Commit,
    ]
}

/// Tag filter mode key interactions.
pub fn tag_filter_script_keys() -> Vec<Key> {
    vec![
        Key::char('t'),
        Key::char('s'),
        Key::Backspace,
        Key::char('x'),
        Key::Enter,
    ]
}

pub fn tag_filter_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginTagFilter,
        Command::InsertText("s".to_string()),
        Command::Backspace,
        Command::InsertText("x".to_string()),
        Command::Commit,
    ]
}

pub fn tag_filter_cancel_script_keys() -> Vec<Key> {
    vec![Key::char('t'), Key::char('x'), Key::Escape]
}
pub fn tag_filter_cancel_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginTagFilter,
        Command::InsertText("x".to_string()),
        Command::Cancel,
    ]
}

/// Editing mode key interactions (backspace/deleteforward/commit).
pub fn editing_keys_script_keys() -> Vec<Key> {
    vec![
        Key::Enter,
        Key::char('1'),
        Key::char('2'),
        Key::Backspace,
        Key::Delete,
        Key::Enter,
    ]
}

pub fn editing_keys_script_expected_commands() -> Vec<Command> {
    vec![
        Command::StartEdit,
        Command::InsertText("1".to_string()),
        Command::InsertText("2".to_string()),
        Command::Backspace,
        Command::DeleteForward,
        Command::Commit,
    ]
}

/// Prompt edit+cancel script (covers text/delete/backspace in path prompt mode).
pub fn prompt_edit_cancel_script_keys() -> Vec<Key> {
    vec![
        Key::char('w'),
        Key::char('a'),
        Key::char('b'),
        Key::Backspace,
        Key::Delete,
        Key::Escape,
    ]
}

pub fn prompt_edit_cancel_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginExportCsv,
        Command::InsertText("a".to_string()),
        Command::InsertText("b".to_string()),
        Command::Backspace,
        Command::DeleteForward,
        Command::Cancel,
    ]
}

/// Deterministic palette run: filter to a unique entry, then Enter to run it.
pub fn palette_run_script_keys() -> Vec<Key> {
    vec![
        Key::char(':'),
        Key::char('c'),
        Key::char('o'),
        Key::char('n'),
        Key::char('f'),
        Key::char('l'),
        Key::char('i'),
        Key::char('c'),
        Key::char('t'),
        Key::char('s'),
        Key::Enter,
    ]
}

pub fn palette_run_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginCommandPalette,
        Command::InsertText("c".to_string()),
        Command::InsertText("o".to_string()),
        Command::InsertText("n".to_string()),
        Command::InsertText("f".to_string()),
        Command::InsertText("l".to_string()),
        Command::InsertText("i".to_string()),
        Command::InsertText("c".to_string()),
        Command::InsertText("t".to_string()),
        Command::InsertText("s".to_string()),
        Command::Commit,
    ]
}

/// Command-step mode script (after BeginMultiStep is dispatched).
pub fn command_step_script_keys() -> Vec<Key> {
    vec![
        Key::char('B'),
        Key::Backspace,
        Key::char('N'),
        Key::Down,
        Key::Up,
        Key::Enter,
    ]
}

pub fn command_step_script_expected_commands() -> Vec<Command> {
    vec![
        Command::InsertText("B".to_string()),
        Command::Backspace,
        Command::InsertText("N".to_string()),
        Command::MoveCommandStepSelection(1),
        Command::MoveCommandStepSelection(-1),
        Command::Commit,
    ]
}

pub fn command_step_setup_command() -> Command {
    Command::BeginMultiStep("table.new-named")
}

pub fn command_step_cancel_script_keys() -> Vec<Key> {
    vec![Key::char('x'), Key::Escape]
}
pub fn command_step_cancel_script_expected_commands() -> Vec<Command> {
    vec![Command::InsertText("x".to_string()), Command::Cancel]
}
pub fn command_step_cancel_setup_command() -> Command {
    Command::BeginMultiStep("table.new-named")
}

/// All canonical spreadsheet key scripts that every key-driven shell adapter
/// should consume. Each script starts from a fresh default workspace in grid mode.
pub fn canonical_scripts() -> Vec<NamedKeyScript> {
    vec![
        NamedKeyScript {
            name: "grid",
            keys: grid_script_keys(),
            settings: Settings::default(),
            expected_commands: grid_script_expected_commands(),
        },
        NamedKeyScript {
            name: "cell_edit",
            keys: cell_edit_script_keys(),
            settings: Settings::default(),
            expected_commands: cell_edit_script_expected_commands(),
        },
        NamedKeyScript {
            name: "rename_table",
            keys: rename_table_script_keys(),
            settings: Settings::default(),
            expected_commands: rename_table_script_expected_commands(),
        },
        NamedKeyScript {
            name: "filter",
            keys: filter_script_keys(),
            settings: Settings::default(),
            expected_commands: filter_script_expected_commands(),
        },
        NamedKeyScript {
            name: "sort",
            keys: sort_script_keys(),
            settings: Settings::default(),
            expected_commands: sort_script_expected_commands(),
        },
        NamedKeyScript {
            name: "structural_edit",
            keys: structural_edit_script_keys(),
            settings: Settings::default(),
            expected_commands: structural_edit_script_expected_commands(),
        },
        NamedKeyScript {
            name: "navigation",
            keys: navigation_script_keys(),
            settings: Settings::default(),
            expected_commands: navigation_script_expected_commands(),
        },
        NamedKeyScript {
            name: "delete_table",
            keys: delete_table_script_keys(),
            settings: Settings::default(),
            expected_commands: delete_table_script_expected_commands(),
        },
        NamedKeyScript {
            name: "prompt_cancel",
            keys: prompt_cancel_script_keys(),
            settings: Settings::default(),
            expected_commands: prompt_cancel_script_expected_commands(),
        },
        NamedKeyScript {
            name: "palette_navigation",
            keys: palette_navigation_script_keys(),
            settings: Settings::default(),
            expected_commands: palette_navigation_script_expected_commands(),
        },
        NamedKeyScript {
            name: "column_editor",
            keys: column_editor_script_keys(),
            settings: Settings::default(),
            expected_commands: column_editor_script_expected_commands(),
        },
        NamedKeyScript {
            name: "tag_filter",
            keys: tag_filter_script_keys(),
            settings: Settings::default(),
            expected_commands: tag_filter_script_expected_commands(),
        },
        NamedKeyScript {
            name: "editing_keys",
            keys: editing_keys_script_keys(),
            settings: Settings::default(),
            expected_commands: editing_keys_script_expected_commands(),
        },
        NamedKeyScript {
            name: "palette_run",
            keys: palette_run_script_keys(),
            settings: Settings::default(),
            expected_commands: palette_run_script_expected_commands(),
        },
        NamedKeyScript {
            name: "prompt_edit_cancel",
            keys: prompt_edit_cancel_script_keys(),
            settings: Settings::default(),
            expected_commands: prompt_edit_cancel_script_expected_commands(),
        },
        NamedKeyScript {
            name: "rename_cancel",
            keys: rename_cancel_script_keys(),
            settings: Settings::default(),
            expected_commands: rename_cancel_script_expected_commands(),
        },
        NamedKeyScript {
            name: "filter_cancel",
            keys: filter_cancel_script_keys(),
            settings: Settings::default(),
            expected_commands: filter_cancel_script_expected_commands(),
        },
        NamedKeyScript {
            name: "tag_filter_cancel",
            keys: tag_filter_cancel_script_keys(),
            settings: Settings::default(),
            expected_commands: tag_filter_cancel_script_expected_commands(),
        },
        NamedKeyScript {
            name: "rebound_grid",
            keys: rebound_grid_script_keys(),
            expected_commands: rebound_grid_script_expected_commands(),
            settings: rebound_keybindings_settings(),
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

/// Rename cancel script.
pub fn rename_cancel_script_keys() -> Vec<Key> {
    vec![Key::char('r'), Key::char('X'), Key::Escape]
}
pub fn rename_cancel_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginRename,
        Command::InsertText("X".to_string()),
        Command::Cancel,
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

pub fn filter_cancel_script_keys() -> Vec<Key> {
    vec![Key::char('/'), Key::char('1'), Key::Escape]
}
pub fn filter_cancel_script_expected_commands() -> Vec<Command> {
    vec![
        Command::BeginFilter,
        Command::InsertText("1".to_string()),
        Command::Cancel,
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
    run_translated_key_script_with_modifiers(session, settings, keys, modifiers, |key| key.clone())
        .await
}

/// Like [`run_key_script`] but each canonical key is first passed through
/// `translate`, allowing a frontend adapter to prove its native-key translation
/// produces the same trace as the shared model.
pub async fn run_translated_key_script(
    session: &SpreadsheetSession,
    settings: &Settings,
    keys: &[Key],
    translate: impl FnMut(&Key) -> Key,
) -> Vec<KeyStepTrace> {
    run_translated_key_script_with_modifiers(
        session,
        settings,
        keys,
        KeyModifiers::default(),
        translate,
    )
    .await
}

/// Like [`run_translated_key_script`] with explicit modifiers for every key.
pub async fn run_translated_key_script_with_modifiers(
    session: &SpreadsheetSession,
    settings: &Settings,
    keys: &[Key],
    modifiers: KeyModifiers,
    mut translate: impl FnMut(&Key) -> Key,
) -> Vec<KeyStepTrace> {
    let mut trace = Vec::new();
    for key in keys {
        let translated = translate(key);
        let command = session.with_state(|state| {
            settings
                .keybindings
                .command_for(state, &translated, modifiers)
        });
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
            key: translated,
            command,
            outcome,
            state: session.state(),
        });
    }
    trace
}

/// Read a conformance golden trace from this crate's `tests/golden` directory.
pub fn read_golden(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|err| {
        panic!(
            "missing golden {} ({err}); run with SHEETAH_UPDATE_GOLDENS=1 to create it",
            path.display()
        )
    })
}

/// A key step with explicit modifiers (for chord scripts like undo/redo).
#[derive(Clone, Debug)]
pub struct ModifierKeyStep {
    pub key: Key,
    pub modifiers: KeyModifiers,
}

/// Canonical modifier script: setup (new table, add row) then undo, redo.
pub fn undo_redo_script_steps() -> Vec<ModifierKeyStep> {
    let none = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        shift: false,
        alt: false,
    };
    let ctrl_shift = KeyModifiers {
        ctrl: true,
        shift: true,
        alt: false,
    };
    vec![
        ModifierKeyStep {
            key: Key::char('n'),
            modifiers: none,
        },
        ModifierKeyStep {
            key: Key::char('a'),
            modifiers: none,
        },
        ModifierKeyStep {
            key: Key::char('z'),
            modifiers: ctrl,
        },
        ModifierKeyStep {
            key: Key::char('z'),
            modifiers: ctrl_shift,
        },
    ]
}

/// Expected commands for [`undo_redo_script_steps`].
pub fn undo_redo_script_expected_commands() -> Vec<Command> {
    vec![
        Command::CreateTable,
        Command::AddRow,
        Command::Undo,
        Command::Redo,
    ]
}

/// Run modifier-aware script steps through the shared resolver/dispatch.
pub async fn run_modifier_key_script(
    session: &SpreadsheetSession,
    settings: &Settings,
    steps: &[ModifierKeyStep],
) -> Vec<KeyStepTrace> {
    run_translated_modifier_key_script(session, settings, steps, |key| key.clone()).await
}

/// Like [`run_modifier_key_script`] but with native-key translation.
pub async fn run_translated_modifier_key_script(
    session: &SpreadsheetSession,
    settings: &Settings,
    steps: &[ModifierKeyStep],
    mut translate: impl FnMut(&Key) -> Key,
) -> Vec<KeyStepTrace> {
    let mut trace = Vec::new();
    for step in steps {
        let translated = translate(&step.key);
        let command = session.with_state(|state| {
            settings
                .keybindings
                .command_for(state, &translated, step.modifiers)
        });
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
            key: translated,
            command,
            outcome,
            state: session.state(),
        });
    }
    trace
}
