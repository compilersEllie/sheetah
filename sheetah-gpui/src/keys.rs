//! Pure GPUI keystroke translation into platform-neutral model keys.
//!
//! Kept separate from the GPUI view code so it can be tested without a window
//! and exercised against the shared key-script conformance scripts.

use sheetah_model::frontend::Key;

/// Translate a GPUI keystroke into the platform-neutral [`Key`]. `blocked` marks modifiers the
/// tables view does not bind, so modified combos never reach the shared keymap as text.
pub(crate) fn translate_key(blocked: bool, key: &str, key_char: Option<&str>) -> Option<Key> {
    if blocked {
        return None;
    }
    match key {
        "enter" => Some(Key::Enter),
        "escape" => Some(Key::Escape),
        "backspace" => Some(Key::Backspace),
        "delete" => Some(Key::Delete),
        "up" => Some(Key::Up),
        "down" => Some(Key::Down),
        "left" => Some(Key::Left),
        "right" => Some(Key::Right),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "tab" => Some(Key::Tab),
        _ => {
            let text = match key_char {
                Some(text) if !text.is_empty() => text,
                _ if key.chars().count() == 1 => key,
                _ => return None,
            };
            Some(Key::text(text))
        }
    }
}

/// Representative GPUI (key, key_char) pair that should translate to `expected`.
/// Used by conformance tests to prove the adapter covers canonical script keys.
pub(crate) fn gpui_keystroke_for_key(expected: &Key) -> (&'static str, Option<&'static str>) {
    match expected {
        Key::Enter => ("enter", None),
        Key::Escape => ("escape", None),
        Key::Backspace => ("backspace", None),
        Key::Delete => ("delete", None),
        Key::Up => ("up", None),
        Key::Down => ("down", None),
        Key::Left => ("left", None),
        Key::Right => ("right", None),
        Key::Home => ("home", None),
        Key::End => ("end", None),
        Key::Tab => ("tab", None),
        Key::Text(text) if text == ":" => (";", Some(":")),
        Key::Text(text) if text == " " => ("space", Some(" ")),
        Key::Text(text) if text.len() == 1 => {
            // Leak is fine for test-only static mapping; use known script chars.
            match text.as_str() {
                "4" => ("4", None),
                "2" => ("2", None),
                "9" => ("9", None),
                "e" => ("e", None),
                "X" => ("X", Some("X")),
                "z" => ("z", None),
                _ => ("?", None),
            }
        }
        Key::Text(_) => ("?", None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheetah_conformance::key_script;
    use sheetah_model::frontend::{Key, Keybindings};

    #[test]
    fn translates_named_keys_and_text() {
        assert_eq!(translate_key(false, "enter", None), Some(Key::Enter));
        assert_eq!(translate_key(false, "escape", None), Some(Key::Escape));
        assert_eq!(
            translate_key(false, "backspace", None),
            Some(Key::Backspace)
        );
        assert_eq!(translate_key(false, "a", None), Some(Key::text("a")));
        assert_eq!(translate_key(false, ";", Some(":")), Some(Key::text(":")));
        assert_eq!(translate_key(true, "a", None), None);
        assert_eq!(translate_key(false, "f1", None), None);
    }

    #[test]
    fn translates_all_canonical_script_keys() {
        let scripts = vec![
            key_script::canonical_navigation_edit_script(),
            key_script::canonical_column_editor_script(),
            key_script::canonical_undo_redo_script(),
        ];
        for script in scripts {
            for step in script {
                let (key, key_char) = gpui_keystroke_for_key(&step.key);
                let translated = translate_key(false, key, key_char);
                assert_eq!(
                    translated,
                    Some(step.key.clone()),
                    "GPUI adapter did not translate script step `{}`",
                    step.label
                );
            }
        }
    }

    #[test]
    fn gpui_adapter_runs_canonical_script_via_shared_resolver() {
        // Proves the GPUI key adapter feeds the same settings-aware resolution +
        // dispatch path as the shared conformance harness.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        runtime.block_on(async {
            let session = sheetah_model::frontend::memory();
            session.open().await.expect("open memory session");
            let bindings = Keybindings::default();
            let report = key_script::run_spreadsheet_key_script_with(
                &session,
                &key_script::canonical_undo_redo_script(),
                |state, step| {
                    let (key, key_char) = gpui_keystroke_for_key(&step.key);
                    let translated =
                        translate_key(false, key, key_char).expect("script key should translate");
                    bindings.command_for(state, &translated, step.modifiers)
                },
            )
            .await;
            assert_eq!(report.trace.len(), 6);
            assert!(report.trace.iter().all(|step| step.command.is_some()));
            let state = session.state();
            assert_eq!(state.cells[0][0], "9");
            assert_eq!(state.status, "redone");
        });
    }
}
