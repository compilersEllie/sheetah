use crate::cursor::CursorMovement;
use crate::frontend::{FrontmatterKey, NoteId, NotesInputMode, NotesState};
use crate::settings::Keybindings;

/// A semantic command for the notes surface. Frontends translate input into these and the
/// [`NotesSession`] executes them, mirroring the spreadsheet command layer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NotesCommand {
    StartEdit,
    CancelEdit,
    CommitEdit,
    InsertText(String),
    Backspace,
    DeleteForward,
    MoveCursor {
        movement: CursorMovement,
        extend: bool,
    },
    SelectAll,
    Undo,
    Redo,
    MoveNoteSelection(i32),
    NewNote,
    DeleteNote,
    BeginTagFilter,
    SetTagFilterDraft(String),
    PushTagFilterChar(char),
    PopTagFilterChar,
    ApplyTagFilter,
    CancelTagFilter,
    ClearTagFilter,
    BeginQuickSwitch,
    BeginFullTextSearch,
    SetSearchQuery(String),
    PushSearchChar(char),
    PopSearchChar,
    MoveSearchSelection(i32),
    OpenSearchResult,
    CancelSearch,
    RunSearch,
    BeginPropertyEdit(FrontmatterKey),
    SetPropertyDraft(String),
    PushPropertyChar(String),
    PopPropertyChar,
    CommitProperty,
    CancelProperty,
    Save,
    FollowLink(String),
    SelectNoteByName(String),
    Refresh,
    BeginSearch,
    SelectNote(NoteId),
    RestoreByUid(String),
    CreateNote {
        name: String,
        source: String,
    },
    CursorToLine(usize),
    EnsureEditing,
    ToggleTask(usize),
    RenameNote(String),
    /// Replace the whole draft body (used by note editors syncing text).
    SetDraft(String),
    /// Load and show the trash panel.
    ShowTrash,
    /// Hide the trash panel.
    HideTrash,
    /// Move selection in the trash list.
    MoveTrashSelection(i32),
    /// Restore the selected trashed note.
    RestoreSelectedTrash,
    /// Permanently delete the selected trashed note (UI should confirm first).
    PurgeSelectedTrash,
    /// Permanently delete all trashed notes (UI should confirm first).
    PurgeAllTrash,
    /// Select a trash row by index.
    SelectTrash(usize),
    /// Open a random visible note, excluding the given note uids (e.g. open tabs/panes).
    RandomNote {
        exclude: Vec<crate::note::NoteUid>,
    },
    /// Toggle bookmark for the selected note (workspace-level, user-specific; no file change).
    ToggleBookmark,
    /// Toggle pin for the selected note on this device.
    TogglePin,
    /// Open or create today's daily note using configured format/template.
    OpenDailyNote,
    /// Accept the selected wikilink autocomplete suggestion.
    AcceptWikilinkSuggestion,
    /// Move wikilink autocomplete selection.
    MoveWikilinkSuggestion(i32),
    /// Select a wikilink autocomplete suggestion by index.
    SelectWikilinkSuggestion(usize),
}

/// What a frontend should do after resolving a notes key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NotesKeyAction {
    /// No state change and no repaint.
    Ignore,
    /// A state change that needs repaint but no model command.
    Notify,
    /// Run a notes command through the model.
    Command(NotesCommand),
    /// Frontend-owned action (clipboard paste needs platform access).
    Paste,
}

/// Resolve a key press in the notes view to a model command/action.
pub fn notes_key_action(
    state: &NotesState,
    blocked: bool,
    ctrl: bool,
    shift: bool,
    key: &str,
    key_char: Option<&str>,
    keys: &Keybindings,
) -> NotesKeyAction {
    if blocked {
        return NotesKeyAction::Ignore;
    }
    if ctrl {
        if state.property_edit.is_some() && key == "s" {
            return NotesKeyAction::Command(NotesCommand::CommitProperty);
        }
        let editing = state.input_mode() == NotesInputMode::Editing;
        if keys.notes.save.matches(key, true, shift, false) {
            return NotesKeyAction::Command(NotesCommand::Save);
        }
        if keys.notes.quick_switch.matches(key, true, shift, false) {
            return NotesKeyAction::Command(NotesCommand::BeginQuickSwitch);
        }
        if keys.notes.full_text_search.matches(key, true, shift, false) {
            return NotesKeyAction::Command(NotesCommand::BeginFullTextSearch);
        }
        return match (editing, key) {
            (true, "v") => NotesKeyAction::Paste,
            (true, "a") => NotesKeyAction::Command(NotesCommand::SelectAll),
            (true, "z") if shift => NotesKeyAction::Command(NotesCommand::Redo),
            (true, "z") => NotesKeyAction::Command(NotesCommand::Undo),
            (true, "y") => NotesKeyAction::Command(NotesCommand::Redo),
            _ => NotesKeyAction::Ignore,
        };
    }
    let typed = typed_text(key, key_char);
    match state.input_mode() {
        NotesInputMode::Search => match key {
            "enter" => NotesKeyAction::Command(NotesCommand::OpenSearchResult),
            "escape" => NotesKeyAction::Command(NotesCommand::CancelSearch),
            "up" => NotesKeyAction::Command(NotesCommand::MoveSearchSelection(-1)),
            "down" => NotesKeyAction::Command(NotesCommand::MoveSearchSelection(1)),
            "backspace" => NotesKeyAction::Command(NotesCommand::PopSearchChar),
            "delete" => NotesKeyAction::Ignore,
            _ => match key_char {
                Some(text) => NotesKeyAction::Command(NotesCommand::PushSearchChar(
                    text.chars().next().unwrap_or_default(),
                )),
                None => NotesKeyAction::Ignore,
            },
        },
        NotesInputMode::TagFilter => match key {
            "enter" => NotesKeyAction::Command(NotesCommand::ApplyTagFilter),
            "escape" => NotesKeyAction::Command(NotesCommand::CancelTagFilter),
            "backspace" => NotesKeyAction::Command(NotesCommand::PopTagFilterChar),
            "delete" => NotesKeyAction::Ignore,
            "tab" => NotesKeyAction::Ignore,
            _ => NotesKeyAction::Command(NotesCommand::PushTagFilterChar(
                typed.chars().next().unwrap_or_default(),
            )),
        },
        NotesInputMode::Property => match key {
            "enter" => NotesKeyAction::Command(NotesCommand::CommitProperty),
            "escape" => NotesKeyAction::Command(NotesCommand::CancelProperty),
            "backspace" => NotesKeyAction::Command(NotesCommand::PopPropertyChar),
            "delete" => NotesKeyAction::Ignore,
            _ => match key_char {
                Some(text) => {
                    NotesKeyAction::Command(NotesCommand::PushPropertyChar(text.to_owned()))
                }
                None => NotesKeyAction::Ignore,
            },
        },
        NotesInputMode::Editing => {
            let has_wikilink =
                state.wikilink_query.is_some() && !state.wikilink_suggestions.is_empty();
            match key {
                "enter" => NotesKeyAction::Command(NotesCommand::InsertText("\n".to_owned())),
                "escape" => NotesKeyAction::Command(NotesCommand::CancelEdit),
                "backspace" => NotesKeyAction::Command(NotesCommand::Backspace),
                "delete" => NotesKeyAction::Command(NotesCommand::DeleteForward),
                "up" if has_wikilink && !shift => {
                    NotesKeyAction::Command(NotesCommand::MoveWikilinkSuggestion(-1))
                }
                "down" if has_wikilink && !shift => {
                    NotesKeyAction::Command(NotesCommand::MoveWikilinkSuggestion(1))
                }
                "up" => NotesKeyAction::Command(NotesCommand::MoveCursor {
                    movement: CursorMovement::Up,
                    extend: shift,
                }),
                "down" => NotesKeyAction::Command(NotesCommand::MoveCursor {
                    movement: CursorMovement::Down,
                    extend: shift,
                }),
                "left" => NotesKeyAction::Command(NotesCommand::MoveCursor {
                    movement: CursorMovement::Left,
                    extend: shift,
                }),
                "right" => NotesKeyAction::Command(NotesCommand::MoveCursor {
                    movement: CursorMovement::Right,
                    extend: shift,
                }),
                "home" => NotesKeyAction::Command(NotesCommand::MoveCursor {
                    movement: CursorMovement::LineStart,
                    extend: shift,
                }),
                "end" => NotesKeyAction::Command(NotesCommand::MoveCursor {
                    movement: CursorMovement::LineEnd,
                    extend: shift,
                }),
                "tab" if has_wikilink => {
                    NotesKeyAction::Command(NotesCommand::AcceptWikilinkSuggestion)
                }
                "tab" => NotesKeyAction::Ignore,
                _ => NotesKeyAction::Command(NotesCommand::InsertText(typed)),
            }
        }
        NotesInputMode::List => {
            if keys.notes.new_note.matches(key, false, shift, false) {
                return NotesKeyAction::Command(NotesCommand::NewNote);
            }
            if keys.notes.random_note.matches(key, false, shift, false) {
                return NotesKeyAction::Command(NotesCommand::RandomNote {
                    exclude: Vec::new(),
                });
            }
            if keys.notes.toggle_bookmark.matches(key, false, shift, false) {
                return NotesKeyAction::Command(NotesCommand::ToggleBookmark);
            }
            if keys.notes.toggle_pin.matches(key, false, shift, false) {
                return NotesKeyAction::Command(NotesCommand::TogglePin);
            }
            match key {
                "enter" => NotesKeyAction::Command(NotesCommand::StartEdit),
                "escape" => NotesKeyAction::Command(NotesCommand::CancelEdit),
                "up" => NotesKeyAction::Command(NotesCommand::MoveNoteSelection(-1)),
                "down" => NotesKeyAction::Command(NotesCommand::MoveNoteSelection(1)),
                _ => NotesKeyAction::Notify,
            }
        }
    }
}

fn typed_text(key: &str, key_char: Option<&str>) -> String {
    key_char.unwrap_or(key).chars().collect()
}

#[cfg(test)]
mod tests {
    use super::{NotesCommand, NotesKeyAction, notes_key_action};
    use crate::cursor::CursorMovement;
    use crate::frontend::{FrontmatterKey, NoteId, NoteSummary, NotesSearchMode, NotesState};
    use crate::note::NoteUid;
    use crate::notes_session::PropertyEdit;
    use crate::settings::Settings;

    fn note_id(name: &str) -> NoteId {
        let mut hash: u128 = 0xcbf2_9ce4_8422_2325;
        let slug = name.trim().to_lowercase();
        let slug = slug.strip_suffix(".md").unwrap_or(&slug).replace(' ', "-");
        for byte in slug.bytes() {
            hash ^= u128::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        NoteId::new(NoteUid::from_u128(hash | 1), name).expect("test note name should be valid")
    }

    fn notes_state() -> NotesState {
        NotesState {
            notes: vec![NoteSummary {
                id: note_id("Trip"),
                title: "Trip".to_string(),
                tags: vec!["travel".to_string()],
                aliases: Vec::new(),
            }],
            selected: Some(note_id("Trip")),
            source: "---\ntitle: Trip\n---\n\nBody.\n".to_string(),
            status: "ready".to_string(),
            ..NotesState::default()
        }
    }

    fn keys() -> crate::settings::Keybindings {
        Settings::default().keybindings
    }

    #[test]
    fn list_mode_maps_navigation_and_new_note() {
        let state = notes_state();
        let keys = keys();
        assert_eq!(
            notes_key_action(&state, true, false, false, "y", None, &keys),
            NotesKeyAction::Ignore
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None, &keys),
            NotesKeyAction::Command(NotesCommand::StartEdit)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "n", None, &keys),
            NotesKeyAction::Command(NotesCommand::NewNote)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "up", None, &keys),
            NotesKeyAction::Command(NotesCommand::MoveNoteSelection(-1))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "down", None, &keys),
            NotesKeyAction::Command(NotesCommand::MoveNoteSelection(1))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "x", None, &keys),
            NotesKeyAction::Notify
        );
    }

    #[test]
    fn editing_mode_maps_text_and_cursor_keys() {
        let mut state = notes_state();
        state.editing = true;
        let keys = keys();
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None, &keys),
            NotesKeyAction::Command(NotesCommand::InsertText("\n".to_owned()))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "backspace", None, &keys),
            NotesKeyAction::Command(NotesCommand::Backspace)
        );
        assert_eq!(
            notes_key_action(&state, false, false, true, "right", None, &keys),
            NotesKeyAction::Command(NotesCommand::MoveCursor {
                movement: CursorMovement::Right,
                extend: true,
            })
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "7", None, &keys),
            NotesKeyAction::Command(NotesCommand::InsertText("7".to_owned()))
        );
    }

    #[test]
    fn ctrl_shortcuts_map_to_commands() {
        let list = notes_state();
        let mut editing = notes_state();
        editing.editing = true;
        let keys = keys();
        assert_eq!(
            notes_key_action(&list, false, true, false, "s", None, &keys),
            NotesKeyAction::Command(NotesCommand::Save)
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "v", None, &keys),
            NotesKeyAction::Paste
        );
        assert_eq!(
            notes_key_action(&editing, false, true, false, "z", None, &keys),
            NotesKeyAction::Command(NotesCommand::Undo)
        );
        assert_eq!(
            notes_key_action(&editing, false, true, true, "z", None, &keys),
            NotesKeyAction::Command(NotesCommand::Redo)
        );
        assert_eq!(
            notes_key_action(&list, false, true, false, "v", None, &keys),
            NotesKeyAction::Ignore
        );
    }

    #[test]
    fn search_mode_maps_query_and_navigation_keys() {
        let mut state = notes_state();
        state.search_mode = Some(NotesSearchMode::Search);
        let keys = keys();
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None, &keys),
            NotesKeyAction::Command(NotesCommand::OpenSearchResult)
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "a", Some("a"), &keys),
            NotesKeyAction::Command(NotesCommand::PushSearchChar('a'))
        );
        assert_eq!(
            notes_key_action(&state, false, false, false, "left", None, &keys),
            NotesKeyAction::Ignore
        );
    }

    #[test]
    fn property_edit_maps_commit_and_ctrl_s() {
        let mut state = notes_state();
        state.property_edit = Some(PropertyEdit {
            key: FrontmatterKey::Title,
            draft: "Trip".to_string(),
        });
        let keys = keys();
        assert_eq!(
            notes_key_action(&state, false, false, false, "enter", None, &keys),
            NotesKeyAction::Command(NotesCommand::CommitProperty)
        );
        assert_eq!(
            notes_key_action(&state, false, true, false, "s", None, &keys),
            NotesKeyAction::Command(NotesCommand::CommitProperty)
        );
    }
}
