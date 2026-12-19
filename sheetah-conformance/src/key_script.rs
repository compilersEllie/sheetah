//! Shared key-script conformance harness (contract Phase 3).
//!
//! A key script is a sequence of platform-neutral [`Key`]s. Each step resolves
//! the key against the live [`SpreadsheetState`] using the model's default
//! keymap, asserts the expected [`Command`] trace, dispatches the command, and
//! records the resulting status. The same script can be run by any shell that
//! translates its native input to [`Key`] and dispatches through the session.

use sheetah_model::frontend::{Command, CommandOutcome, Key, SpreadsheetSession, command_for_key};

/// One step in a key script.
#[derive(Clone, Debug)]
pub struct KeyStep {
    /// Human label shown on failure.
    pub label: &'static str,
    /// The platform-neutral key.
    pub key: Key,
    /// The command `command_for_key` must produce for the live state.
    pub expected: Option<Command>,
}

/// The observed outcome of one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyStepTrace {
    pub label: &'static str,
    pub command: Option<Command>,
    pub outcome: Option<CommandOutcome>,
    pub status: String,
}

/// Result of running a key script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyScriptReport {
    pub trace: Vec<KeyStepTrace>,
}

/// Run `steps` against `session` using the default model keymap.
///
/// For each step this resolves `command_for_key` against the state *before* the
/// key is applied, records the command, dispatches it when present, and captures
/// the resulting status. It panics with a descriptive message when a step's
/// resolved command differs from `expected`.
pub async fn run_spreadsheet_key_script(
    session: &SpreadsheetSession,
    steps: &[KeyStep],
) -> KeyScriptReport {
    let mut trace = Vec::with_capacity(steps.len());
    for step in steps {
        let command = session.with_state(|state| command_for_key(state, &step.key));
        assert_eq!(
            command, step.expected,
            "key script step `{}`: command trace mismatch",
            step.label
        );
        let outcome = if let Some(command) = command.clone() {
            Some(
                session
                    .dispatch(command)
                    .await
                    .expect("key script dispatch should not fail"),
            )
        } else {
            None
        };
        let status = session.with_state(|state| state.status.clone());
        trace.push(KeyStepTrace {
            label: step.label,
            command,
            outcome,
            status,
        });
    }
    KeyScriptReport { trace }
}

/// Canonical spreadsheet key script: navigation, edit, commit, palette cancel.
///
/// The script assumes a freshly opened in-memory session (default `Sheet1`,
/// 4x4 grid, selection at A1, grid mode). It uses only plain (no-modifier)
/// keys so it runs through the default `command_for_key` mapping.
pub fn canonical_navigation_edit_script() -> Vec<KeyStep> {
    vec![
        KeyStep {
            label: "move right",
            key: Key::Right,
            expected: Some(Command::MoveSelection {
                columns: 1,
                rows: 0,
            }),
        },
        KeyStep {
            label: "move down",
            key: Key::Down,
            expected: Some(Command::MoveSelection {
                columns: 0,
                rows: 1,
            }),
        },
        KeyStep {
            label: "start edit",
            key: Key::Enter,
            expected: Some(Command::StartEdit),
        },
        KeyStep {
            label: "backspace",
            key: Key::Backspace,
            expected: Some(Command::Backspace),
        },
        KeyStep {
            label: "type 4",
            key: Key::char('4'),
            expected: Some(Command::InsertText("4".to_owned())),
        },
        KeyStep {
            label: "type 2",
            key: Key::char('2'),
            expected: Some(Command::InsertText("2".to_owned())),
        },
        KeyStep {
            label: "commit edit",
            key: Key::Enter,
            expected: Some(Command::Commit),
        },
        KeyStep {
            label: "open command palette",
            key: Key::char(':'),
            expected: Some(Command::BeginCommandPalette),
        },
        KeyStep {
            label: "cancel palette",
            key: Key::Escape,
            expected: Some(Command::Cancel),
        },
    ]
}

/// Canonical spreadsheet key script: column editor open/cancel flow.
pub fn canonical_column_editor_script() -> Vec<KeyStep> {
    vec![
        KeyStep {
            label: "open column editor",
            key: Key::char('e'),
            expected: Some(Command::BeginColumnEditor),
        },
        KeyStep {
            label: "type name",
            key: Key::char('X'),
            expected: Some(Command::InsertText("X".to_owned())),
        },
        KeyStep {
            label: "cancel",
            key: Key::Escape,
            expected: Some(Command::Cancel),
        },
    ]
}
