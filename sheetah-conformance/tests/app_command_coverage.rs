use sheetah_model::frontend::{Command, KeyChord, Settings, local_workspace_at};
use sheetah_model::notes_command::NotesCommand;
use sheetah_model::{
    AppCommand, BindingId, GridBindingId, SettingsAction, SettingsCommand, SettingsScope,
};

#[tokio::test]
async fn synthetic_all_app_command_variants_construct_and_spreadsheet_dispatches() {
    let dir = std::env::temp_dir().join(format!("sheetah-app-cmd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let session = local_workspace_at(&dir).await.expect("open");

    // Spreadsheet variant
    let app = AppCommand::Spreadsheet(Command::Save);
    match app {
        AppCommand::Spreadsheet(cmd) => {
            let _ = session.dispatch(cmd).await;
        }
        _ => panic!("variant"),
    }

    // Notes variant (construct; dispatch covered elsewhere)
    let _notes = AppCommand::Notes(NotesCommand::Refresh);

    // Settings variant
    let _settings = AppCommand::Settings(SettingsCommand {
        scope: SettingsScope::Global,
        action: SettingsAction::SetBinding {
            id: BindingId::Grid(GridBindingId::AddRow),
            chord: KeyChord::plain("a"),
        },
    });

    let _ = Settings::default();
    let _ = std::fs::remove_dir_all(dir);
}
