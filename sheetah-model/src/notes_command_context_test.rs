use crate::cursor::CursorMovement;
use crate::note::{FrontmatterKey, NoteId, NoteUid};
use crate::note_store::{InMemoryNoteStore, NoteStore};
use crate::notes_command::NotesCommand;
use crate::notes_session::{NotesInputMode, NotesSession};
use std::sync::Arc;
use tokio::sync::RwLock;

fn note_id(name: &str) -> NoteId {
    let mut hash: u128 = 0xcbf2_9ce4_8422_2325;
    let slug = name.trim().to_lowercase();
    let slug = slug.strip_suffix(".md").unwrap_or(&slug).replace(' ', "-");
    for byte in slug.bytes() {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    NoteId::new(NoteUid::from_u128(hash | 1), name).expect("test note name")
}

async fn seeded() -> NotesSession<InMemoryNoteStore> {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(
                &note_id("Trip"),
                "---\ntitle: Trip\ntags: [travel]\n---\n\nPack bag.\n- [ ] passport\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("Packing"),
                "---\ntitle: Packing\n---\n\nSee [[Trip]].\n".to_owned(),
            )
            .await
            .unwrap();
    }
    NotesSession::opened(store).await.expect("open notes")
}

fn assert_notes_invariants(state: &crate::notes_session::NotesState) {
    // Mode is self-consistent.
    match state.input_mode() {
        NotesInputMode::Search => assert!(state.search_mode.is_some()),
        NotesInputMode::TagFilter => assert!(state.tag_filter_editing),
        NotesInputMode::Property => assert!(state.property_edit.is_some()),
        NotesInputMode::Editing => assert!(state.editing),
        NotesInputMode::List => {
            assert!(!state.editing);
            assert!(!state.tag_filter_editing);
            assert!(state.search_mode.is_none());
            assert!(state.property_edit.is_none());
        }
    }
    // Dirty flag matches draft/source.
    assert_eq!(state.is_dirty(), state.draft != state.source);
    // Selected note, if any, is present in list.
    if let Some(selected) = &state.selected {
        assert!(
            state.notes.iter().any(|n| &n.id == selected),
            "selected note missing from list"
        );
    }
    // Cursor is within draft text bounds by char count.
    let total_chars = state.draft.chars().count();
    let lines: Vec<&str> = state.draft.split('\n').collect();
    assert!(state.cursor.line < lines.len().max(1));
    let line_len = lines
        .get(state.cursor.line)
        .map_or(0, |l| l.chars().count());
    assert!(state.cursor.column <= line_len);
    let _ = total_chars;
}

#[tokio::test]
async fn notes_commands_have_observable_outcomes() {
    let session = seeded().await;
    let before = session.state();
    session.dispatch(NotesCommand::StartEdit).await.unwrap();
    let after = session.state();
    assert!(after.editing);
    assert_ne!(before.input_mode(), after.input_mode());

    session
        .dispatch(NotesCommand::InsertText("hi ".into()))
        .await
        .unwrap();
    session.dispatch(NotesCommand::CommitEdit).await.unwrap();
    let after = session.state();
    assert!(!after.editing);
    assert!(after.draft.contains("hi ") || after.source.contains("hi "));

    session
        .dispatch(NotesCommand::BeginTagFilter)
        .await
        .unwrap();
    assert!(session.state().tag_filter_editing);
    session
        .dispatch(NotesCommand::PushTagFilterChar('t'))
        .await
        .unwrap();
    session
        .dispatch(NotesCommand::CancelTagFilter)
        .await
        .unwrap();
    assert!(!session.state().tag_filter_editing);

    session
        .dispatch(NotesCommand::BeginQuickSwitch)
        .await
        .unwrap();
    assert!(session.state().search_mode.is_some());
    session.dispatch(NotesCommand::CancelSearch).await.unwrap();
    assert!(session.state().search_mode.is_none());

    session.dispatch(NotesCommand::NewNote).await.unwrap();
    let created = session.state();
    assert!(created.selected.is_some());
    assert_notes_invariants(&created);
}

fn arb_notes_command() -> impl proptest::strategy::Strategy<Value = NotesCommand> {
    use proptest::prelude::*;
    prop_oneof![
        Just(NotesCommand::StartEdit),
        Just(NotesCommand::CancelEdit),
        Just(NotesCommand::CommitEdit),
        Just(NotesCommand::Save),
        Just(NotesCommand::Undo),
        Just(NotesCommand::Redo),
        Just(NotesCommand::NewNote),
        Just(NotesCommand::DeleteNote),
        Just(NotesCommand::BeginTagFilter),
        Just(NotesCommand::CancelTagFilter),
        Just(NotesCommand::ApplyTagFilter),
        Just(NotesCommand::ClearTagFilter),
        Just(NotesCommand::BeginQuickSwitch),
        Just(NotesCommand::BeginFullTextSearch),
        Just(NotesCommand::CancelSearch),
        Just(NotesCommand::RunSearch),
        Just(NotesCommand::OpenSearchResult),
        Just(NotesCommand::Refresh),
        Just(NotesCommand::MoveNoteSelection(1)),
        Just(NotesCommand::MoveNoteSelection(-1)),
        Just(NotesCommand::MoveSearchSelection(1)),
        Just(NotesCommand::MoveSearchSelection(-1)),
        Just(NotesCommand::Backspace),
        Just(NotesCommand::DeleteForward),
        Just(NotesCommand::SelectAll),
        "[a-zA-Z0-9 #\\n]{0,8}".prop_map(NotesCommand::InsertText),
        "[a-z]{0,6}".prop_map(NotesCommand::SetDraft),
        "[a-z]{0,6}".prop_map(NotesCommand::SetSearchQuery),
        "[a-z]{0,4}".prop_map(NotesCommand::SetTagFilterDraft),
        Just(NotesCommand::MoveCursor {
            movement: CursorMovement::Left,
            extend: false
        }),
        Just(NotesCommand::MoveCursor {
            movement: CursorMovement::Right,
            extend: false
        }),
        Just(NotesCommand::MoveCursor {
            movement: CursorMovement::Up,
            extend: false
        }),
        Just(NotesCommand::MoveCursor {
            movement: CursorMovement::Down,
            extend: false
        }),
        Just(NotesCommand::MoveCursor {
            movement: CursorMovement::LineStart,
            extend: false
        }),
        Just(NotesCommand::MoveCursor {
            movement: CursorMovement::LineEnd,
            extend: false
        }),
        Just(NotesCommand::MoveCursor {
            movement: CursorMovement::DocumentStart,
            extend: true
        }),
        Just(NotesCommand::MoveCursor {
            movement: CursorMovement::DocumentEnd,
            extend: true
        }),
        Just(NotesCommand::ToggleTask(0)),
        Just(NotesCommand::CursorToLine(0)),
        Just(NotesCommand::BeginPropertyEdit(FrontmatterKey::Title)),
        Just(NotesCommand::CancelProperty),
        Just(NotesCommand::CommitProperty),
    ]
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(24))]

    #[test]
    fn random_notes_command_sequences_preserve_invariants(commands in proptest::collection::vec(arb_notes_command(), 1..40)) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
        rt.block_on(async move {
            let session = seeded().await;
            for cmd in commands {
                let _ = session.dispatch(cmd).await;
                assert_notes_invariants(&session.state());
            }
            let _ = session.dispatch(NotesCommand::CancelSearch).await;
            let _ = session.dispatch(NotesCommand::CancelTagFilter).await;
            let _ = session.dispatch(NotesCommand::CancelProperty).await;
            let _ = session.dispatch(NotesCommand::CancelEdit).await;
            let _ = session.dispatch(NotesCommand::Save).await;
            assert_notes_invariants(&session.state());
        });
    }
}
