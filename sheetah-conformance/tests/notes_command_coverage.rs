use sheetah_model::frontend::CursorMovement;
use sheetah_model::frontend::FrontmatterKey;
use sheetah_model::frontend::{MemoryNotesSession, NotesInputMode};
use sheetah_model::notes_command::NotesCommand;

async fn dispatch(session: &MemoryNotesSession, cmd: NotesCommand) {
    let _ = session.dispatch(cmd.clone()).await;
}

#[tokio::test]
async fn synthetic_all_notes_commands_are_dispatchable() {
    let session = sheetah_model::frontend::memory_notes();
    session.open().await.expect("open");
    session
        .dispatch(NotesCommand::CreateNote {
            name: "Alpha".to_owned(),
            source: "---\ntitle: Alpha\n---\n\n- [ ] task\n".to_owned(),
        })
        .await
        .expect("create");
    session
        .dispatch(NotesCommand::CreateNote {
            name: "Beta".to_owned(),
            source: "---\ntitle: Beta\n---\n\nHello [Alpha](alpha.md)\n".to_owned(),
        })
        .await
        .expect("create2");
    let id1 = session.state().notes.first().expect("note").id.clone();

    // selection/navigation/editing
    dispatch(&session, NotesCommand::SelectNote(id1.clone())).await;
    dispatch(&session, NotesCommand::MoveNoteSelection(1)).await;
    dispatch(&session, NotesCommand::StartEdit).await;
    dispatch(&session, NotesCommand::InsertText("x".into())).await;
    dispatch(&session, NotesCommand::Backspace).await;
    dispatch(&session, NotesCommand::DeleteForward).await;
    dispatch(
        &session,
        NotesCommand::MoveCursor {
            movement: CursorMovement::Left,
            extend: false,
        },
    )
    .await;
    dispatch(&session, NotesCommand::SelectAll).await;
    dispatch(&session, NotesCommand::SetDraft("draft".into())).await;
    dispatch(&session, NotesCommand::Undo).await;
    dispatch(&session, NotesCommand::Redo).await;
    dispatch(&session, NotesCommand::CommitEdit).await;
    dispatch(&session, NotesCommand::StartEdit).await;
    dispatch(&session, NotesCommand::CancelEdit).await;

    // tags
    dispatch(&session, NotesCommand::BeginTagFilter).await;
    dispatch(&session, NotesCommand::SetTagFilterDraft("t".into())).await;
    dispatch(&session, NotesCommand::PushTagFilterChar('a')).await;
    dispatch(&session, NotesCommand::PopTagFilterChar).await;
    dispatch(&session, NotesCommand::ApplyTagFilter).await;
    dispatch(&session, NotesCommand::ClearTagFilter).await;
    dispatch(&session, NotesCommand::BeginTagFilter).await;
    dispatch(&session, NotesCommand::CancelTagFilter).await;

    // search
    dispatch(&session, NotesCommand::BeginQuickSwitch).await;
    dispatch(&session, NotesCommand::SetSearchQuery("Al".into())).await;
    dispatch(&session, NotesCommand::PushSearchChar('p')).await;
    dispatch(&session, NotesCommand::PopSearchChar).await;
    dispatch(&session, NotesCommand::RunSearch).await;
    dispatch(&session, NotesCommand::MoveSearchSelection(1)).await;
    dispatch(&session, NotesCommand::OpenSearchResult).await;
    dispatch(&session, NotesCommand::CancelSearch).await;
    dispatch(&session, NotesCommand::BeginFullTextSearch).await;
    dispatch(&session, NotesCommand::CancelSearch).await;
    dispatch(&session, NotesCommand::BeginSearch).await;
    dispatch(&session, NotesCommand::CancelSearch).await;

    // properties/frontmatter
    dispatch(
        &session,
        NotesCommand::BeginPropertyEdit(FrontmatterKey::Title),
    )
    .await;
    dispatch(&session, NotesCommand::SetPropertyDraft("Title2".into())).await;
    dispatch(&session, NotesCommand::PushPropertyChar("!".into())).await;
    dispatch(&session, NotesCommand::PopPropertyChar).await;
    dispatch(&session, NotesCommand::CommitProperty).await;
    dispatch(
        &session,
        NotesCommand::BeginPropertyEdit(FrontmatterKey::Title),
    )
    .await;
    dispatch(&session, NotesCommand::CancelProperty).await;

    // links/selection/misc
    dispatch(&session, NotesCommand::FollowLink("alpha.md".into())).await;
    dispatch(&session, NotesCommand::SelectNoteByName("Alpha".into())).await;
    dispatch(&session, NotesCommand::Refresh).await;
    let uid = session
        .state()
        .selected
        .as_ref()
        .map(|id| id.uid.to_string())
        .unwrap_or_default();
    if !uid.is_empty() {
        dispatch(&session, NotesCommand::RestoreByUid(uid)).await;
    }
    dispatch(&session, NotesCommand::CursorToLine(0)).await;
    dispatch(&session, NotesCommand::EnsureEditing).await;
    dispatch(&session, NotesCommand::ToggleTask(0)).await;
    dispatch(&session, NotesCommand::RenameNote("Alpha2".into())).await;
    dispatch(&session, NotesCommand::Save).await;

    // trash
    dispatch(&session, NotesCommand::ShowTrash).await;
    dispatch(&session, NotesCommand::MoveTrashSelection(1)).await;
    dispatch(&session, NotesCommand::SelectTrash(0)).await;
    dispatch(&session, NotesCommand::RestoreSelectedTrash).await;
    dispatch(&session, NotesCommand::HideTrash).await;
    dispatch(&session, NotesCommand::DeleteNote).await;
    dispatch(&session, NotesCommand::ShowTrash).await;
    dispatch(&session, NotesCommand::PurgeSelectedTrash).await;
    dispatch(&session, NotesCommand::PurgeAllTrash).await;

    // random/bookmark/pin/new
    dispatch(&session, NotesCommand::RandomNote { exclude: vec![] }).await;
    dispatch(&session, NotesCommand::ToggleBookmark).await;
    dispatch(&session, NotesCommand::TogglePin).await;
    dispatch(&session, NotesCommand::NewNote).await;

    let state = session.state();
    assert!(matches!(
        state.input_mode(),
        NotesInputMode::Editing
            | NotesInputMode::List
            | NotesInputMode::TagFilter
            | NotesInputMode::Search
            | NotesInputMode::Property
    ));
}
