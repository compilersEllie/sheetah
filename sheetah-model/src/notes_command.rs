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
    BeginOutline,
    MoveOutlineSelection(i32),
    OpenOutlineHeading,
    CancelOutline,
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
        if keys.notes.outline.matches(key, true, shift, false) {
            return NotesKeyAction::Command(NotesCommand::BeginOutline);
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
        NotesInputMode::Outline => match key {
            "enter" => NotesKeyAction::Command(NotesCommand::OpenOutlineHeading),
            "escape" => NotesKeyAction::Command(NotesCommand::CancelOutline),
            "up" => NotesKeyAction::Command(NotesCommand::MoveOutlineSelection(-1)),
            "down" => NotesKeyAction::Command(NotesCommand::MoveOutlineSelection(1)),
            _ => NotesKeyAction::Ignore,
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
        NotesInputMode::Editing => match key {
            "enter" => NotesKeyAction::Command(NotesCommand::InsertText("\n".to_owned())),
            "escape" => NotesKeyAction::Command(NotesCommand::CancelEdit),
            "backspace" => NotesKeyAction::Command(NotesCommand::Backspace),
            "delete" => NotesKeyAction::Command(NotesCommand::DeleteForward),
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
            "tab" => NotesKeyAction::Ignore,
            _ => NotesKeyAction::Command(NotesCommand::InsertText(typed)),
        },
        NotesInputMode::List => {
            if keys.notes.new_note.matches(key, false, shift, false) {
                return NotesKeyAction::Command(NotesCommand::NewNote);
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
