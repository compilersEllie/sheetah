//! Shared key-script conformance harness (contract Phase 3).
//!
//! A key script is a sequence of platform-neutral [`Key`]s. Each step resolves
//! the key against the live [`SpreadsheetState`] using the model's default
//! keymap, asserts the expected [`Command`] trace, dispatches the command, and
//! records the resulting status. The same script can be run by any shell that
//! translates its native input to [`Key`] and dispatches through the session.

use sheetah_model::frontend::{
    Command, CommandOutcome, Key, KeyModifiers, Keybindings, SpreadsheetSession, command_for_key,
};

/// One step in a key script.
#[derive(Clone, Debug)]
pub struct KeyStep {
    /// Human label shown on failure.
    pub label: &'static str,
    /// The platform-neutral key.
    pub key: Key,
    /// Modifier state for settings-aware resolution.
    pub modifiers: KeyModifiers,
    /// The command the resolver must produce for the live state.
    pub expected: Option<Command>,
}

impl KeyStep {
    pub fn plain(label: &'static str, key: Key, expected: Option<Command>) -> Self {
        Self {
            label,
            key,
            modifiers: KeyModifiers::default(),
            expected,
        }
    }

    pub fn chord(
        label: &'static str,
        key: Key,
        modifiers: KeyModifiers,
        expected: Option<Command>,
    ) -> Self {
        Self {
            label,
            key,
            modifiers,
            expected,
        }
    }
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

/// Run `steps` against `session` using the default model keymap (`command_for_key`).
///
/// For each step this resolves against the state *before* the key is applied,
/// records the command, dispatches it when present, and captures the resulting
/// status. It panics when a step's resolved command differs from `expected`.
pub async fn run_spreadsheet_key_script(
    session: &SpreadsheetSession,
    steps: &[KeyStep],
) -> KeyScriptReport {
    run_spreadsheet_key_script_with(session, steps, |state, step| {
        command_for_key(state, &step.key)
    })
    .await
}

/// Run `steps` against `session` using settings-aware keybinding resolution.
///
/// This is the path real shells use (`Settings::keybindings.command_for`), so it
/// covers modifier chords and user overrides/conflicts.
pub async fn run_spreadsheet_key_script_with_bindings(
    session: &SpreadsheetSession,
    bindings: &Keybindings,
    steps: &[KeyStep],
) -> KeyScriptReport {
    run_spreadsheet_key_script_with(session, steps, |state, step| {
        bindings.command_for(state, &step.key, step.modifiers)
    })
    .await
}

/// Run `steps` against `session` with a caller-provided resolver.
pub async fn run_spreadsheet_key_script_with<F>(
    session: &SpreadsheetSession,
    steps: &[KeyStep],
    mut resolve: F,
) -> KeyScriptReport
where
    F: FnMut(&sheetah_model::frontend::SpreadsheetState, &KeyStep) -> Option<Command>,
{
    let mut trace = Vec::with_capacity(steps.len());
    for step in steps {
        let command = session.with_state(|state| resolve(state, step));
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
        KeyStep::plain(
            "move right",
            Key::Right,
            Some(Command::MoveSelection {
                columns: 1,
                rows: 0,
            }),
        ),
        KeyStep::plain(
            "move down",
            Key::Down,
            Some(Command::MoveSelection {
                columns: 0,
                rows: 1,
            }),
        ),
        KeyStep::plain("start edit", Key::Enter, Some(Command::StartEdit)),
        KeyStep::plain("backspace", Key::Backspace, Some(Command::Backspace)),
        KeyStep::plain(
            "type 4",
            Key::char('4'),
            Some(Command::InsertText("4".to_owned())),
        ),
        KeyStep::plain(
            "type 2",
            Key::char('2'),
            Some(Command::InsertText("2".to_owned())),
        ),
        KeyStep::plain("commit edit", Key::Enter, Some(Command::Commit)),
        KeyStep::plain(
            "open command palette",
            Key::char(':'),
            Some(Command::BeginCommandPalette),
        ),
        KeyStep::plain("cancel palette", Key::Escape, Some(Command::Cancel)),
    ]
}

/// Canonical spreadsheet key script: column editor open/cancel flow.
pub fn canonical_column_editor_script() -> Vec<KeyStep> {
    vec![
        KeyStep::plain(
            "open column editor",
            Key::char('e'),
            Some(Command::BeginColumnEditor),
        ),
        KeyStep::plain(
            "type name",
            Key::char('X'),
            Some(Command::InsertText("X".to_owned())),
        ),
        KeyStep::plain("cancel", Key::Escape, Some(Command::Cancel)),
    ]
}

/// Canonical settings-aware script: modifier chords (undo/redo) via keybindings.
///
/// Uses the default keybindings, so Ctrl+Z undoes and Ctrl+Shift+Z redoes.
pub fn canonical_undo_redo_script() -> Vec<KeyStep> {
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
        KeyStep::plain("start edit", Key::Enter, Some(Command::StartEdit)),
        KeyStep::plain("backspace", Key::Backspace, Some(Command::Backspace)),
        KeyStep::plain(
            "type 9",
            Key::char('9'),
            Some(Command::InsertText("9".to_owned())),
        ),
        KeyStep::plain("commit edit", Key::Enter, Some(Command::Commit)),
        KeyStep::chord("undo", Key::char('z'), ctrl, Some(Command::Undo)),
        KeyStep::chord("redo", Key::char('z'), ctrl_shift, Some(Command::Redo)),
    ]
}
