//! Shared notes key-script conformance harness.
//!
//! Notes frontends resolve keys through [`sheetah_model::notes_command::notes_key_action`] and
//! dispatch the resulting [`sheetah_model::notes_command::NotesCommand`] through
//! [`sheetah_model::frontend::NotesSession`]. Running the same script at the model level gives
//! the canonical action trace and resulting state that shell adapters must match.

use sheetah_model::frontend::{Keybindings, MemoryNotesSession, NotesState};
use sheetah_model::notes_command::{NotesCommand, NotesKeyAction, notes_key_action};

/// One key input in a notes key script.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotesKey {
    pub key: String,
    pub key_char: Option<String>,
    pub ctrl: bool,
    pub shift: bool,
}

impl NotesKey {
    pub fn named(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            key_char: None,
            ctrl: false,
            shift: false,
        }
    }

    pub fn ch(ch: impl Into<String>) -> Self {
        let ch = ch.into();
        Self {
            key: ch.clone(),
            key_char: Some(ch),
            ctrl: false,
            shift: false,
        }
    }

    pub fn ctrl(key: impl Into<String>) -> Self {
        let key = key.into();
        // Native ctrl-letter events carry the typed character alongside the name.
        let key_char = (key.chars().count() == 1).then(|| key.clone());
        Self {
            key,
            key_char,
            ctrl: true,
            shift: false,
        }
    }
}

/// Canonical notes script: edit/save, open quick switch, type, cancel, create a note.
///
/// Precondition: a note is selected in list mode.
pub fn list_edit_search_script_keys() -> Vec<NotesKey> {
    vec![
        NotesKey::named("enter"),
        NotesKey::ch("!"),
        NotesKey::ctrl("s"),
        NotesKey::ctrl("p"),
        NotesKey::ch("A"),
        NotesKey::named("escape"),
        NotesKey::ch("n"),
    ]
}

/// Notes ctrl-chord script (keymappable modifier chords).
pub fn ctrl_chords_script_keys() -> Vec<NotesKey> {
    vec![
        NotesKey::ctrl("p"),
        NotesKey::named("escape"),
        NotesKey::ctrl("f"),
        NotesKey::named("escape"),
    ]
}

pub fn ctrl_chords_script_expected_commands() -> Vec<NotesKeyAction> {
    vec![
        NotesKeyAction::Command(NotesCommand::BeginQuickSwitch),
        NotesKeyAction::Command(NotesCommand::CancelSearch),
        NotesKeyAction::Command(NotesCommand::BeginFullTextSearch),
        NotesKeyAction::Command(NotesCommand::CancelSearch),
    ]
}

/// Rebound notes chords: quick switch -> `Ctrl+K`, full-text search -> `Ctrl+J`.
pub fn rebound_notes_keybindings() -> Keybindings {
    let mut keys = Keybindings::default();
    keys.notes.quick_switch = sheetah_model::frontend::KeyChord::ctrl("k");
    keys.notes.full_text_search = sheetah_model::frontend::KeyChord::ctrl("j");
    keys
}

pub fn rebound_ctrl_chords_script_keys() -> Vec<NotesKey> {
    vec![
        NotesKey::ctrl("k"),
        NotesKey::named("escape"),
        NotesKey::ctrl("j"),
        NotesKey::named("escape"),
    ]
}

pub fn rebound_ctrl_chords_script_expected_commands() -> Vec<NotesKeyAction> {
    vec![
        NotesKeyAction::Command(NotesCommand::BeginQuickSwitch),
        NotesKeyAction::Command(NotesCommand::CancelSearch),
        NotesKeyAction::Command(NotesCommand::BeginFullTextSearch),
        NotesKeyAction::Command(NotesCommand::CancelSearch),
    ]
}

/// Expected actions for [`list_edit_search_script_keys`].
pub fn list_edit_search_script_expected_commands() -> Vec<NotesKeyAction> {
    vec![
        NotesKeyAction::Command(NotesCommand::StartEdit),
        NotesKeyAction::Command(NotesCommand::InsertText("!".to_owned())),
        NotesKeyAction::Command(NotesCommand::Save),
        NotesKeyAction::Command(NotesCommand::BeginQuickSwitch),
        NotesKeyAction::Command(NotesCommand::PushSearchChar('A')),
        NotesKeyAction::Command(NotesCommand::CancelSearch),
        NotesKeyAction::Command(NotesCommand::NewNote),
    ]
}

/// One observed step when a notes key is applied.
#[derive(Clone, Debug)]
pub struct NotesKeyStepTrace {
    pub key: NotesKey,
    pub action: NotesKeyAction,
    pub state: NotesState,
}

/// Stable text fixture format for a notes key-script trace.
pub fn format_trace(trace: &[NotesKeyStepTrace]) -> String {
    let mut out = String::new();
    for (i, step) in trace.iter().enumerate() {
        out.push_str(&format!(
            "{i:02} key={} ctrl={} shift={} char={:?} action={:?} mode={:?} editing={} notes={} selected={} search={} query={:?}\n",
            step.key.key,
            step.key.ctrl,
            step.key.shift,
            step.key.key_char,
            step.action,
            step.state.input_mode(),
            step.state.editing,
            step.state.notes.len(),
            step.state.selected.is_some(),
            step.state.search_mode.is_some(),
            step.state.search_query,
        ));
    }
    out
}

/// Run `keys` through the shared notes key resolver and dispatch model commands.
///
/// `blocked` is `false` for every step (matching an unfocused-overlay shell state). Frontend-only
/// actions like [`NotesKeyAction::Paste`] are recorded but not dispatched.
pub async fn run_notes_key_script(
    session: &MemoryNotesSession,
    keys: &Keybindings,
    script: &[NotesKey],
) -> Vec<NotesKeyStepTrace> {
    run_translated_notes_key_script(session, keys, script, |key| key.clone()).await
}

/// Like [`run_notes_key_script`] but each canonical key is first passed through
/// `translate`, allowing a frontend adapter to prove its native-key translation.
pub async fn run_translated_notes_key_script(
    session: &MemoryNotesSession,
    keys: &Keybindings,
    script: &[NotesKey],
    mut translate: impl FnMut(&NotesKey) -> NotesKey,
) -> Vec<NotesKeyStepTrace> {
    let mut trace = Vec::new();
    for key in script {
        let translated = translate(key);
        let state = session.state();
        let action = notes_key_action(
            &state,
            false,
            translated.ctrl,
            translated.shift,
            &translated.key,
            translated.key_char.as_deref(),
            keys,
        );
        if let NotesKeyAction::Command(command) = &action {
            session
                .dispatch(command.clone())
                .await
                .expect("notes key script dispatch should not fail");
        }
        trace.push(NotesKeyStepTrace {
            key: translated,
            action,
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
