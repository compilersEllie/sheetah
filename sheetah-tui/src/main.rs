mod ui;

use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use sheetah_model::{
    backend::BackendOptions,
    backends::sqlite::SqliteBackend,
    session::{InputMode, SpreadsheetSession},
};
use std::{error::Error, io, path::PathBuf, sync::Arc};
use tokio::sync::RwLock;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let backend = Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
        name: "local".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("sheetah.sqlite"),
    })));
    let session = SpreadsheetSession::new(backend);
    session.open().await?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;

    let result = run_loop(&session, &mut terminal).await;

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

async fn run_loop(
    session: &SpreadsheetSession<SqliteBackend>,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) -> Result<(), Box<dyn Error>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(event) = event::read() {
            if sender.send(event).is_err() {
                break;
            }
        }
    });

    loop {
        terminal.draw(|frame| ui::draw(frame, &session.state()))?;
        match receiver.recv()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if handle_key(session, key).await? {
                    break;
                }
            }
            Event::Resize(..) => {}
            _ => {}
        }
    }
    Ok(())
}

/// Map a key press onto the shared session. Every domain mutation lives in `sheetah-model`; this
/// function only decides which command a key means. Mode arbitration comes from the shared state
/// so the terminal cannot send a key to the wrong editor.
async fn handle_key(
    session: &SpreadsheetSession<SqliteBackend>,
    key: KeyEvent,
) -> Result<bool, Box<dyn Error>> {
    if key.modifiers.intersects(
        KeyModifiers::CONTROL
            | KeyModifiers::ALT
            | KeyModifiers::SUPER
            | KeyModifiers::HYPER
            | KeyModifiers::META,
    ) {
        return Ok(false);
    }
    let code = key.code;
    let state = session.state();

    match state.input_mode() {
        InputMode::ConfirmDelete => match code {
            KeyCode::Char('q') => return Ok(true),
            KeyCode::Char('y') | KeyCode::Char('Y') => session.confirm_delete().await?,
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => session.cancel_delete(),
            _ => {}
        },
        InputMode::ColumnEditor => match code {
            KeyCode::Enter => session.commit_column_editor().await?,
            KeyCode::Esc => session.cancel_column_editor(),
            KeyCode::Backspace => session.pop_column_editor_char(),
            KeyCode::Up => session.cycle_column_editor_kind(-1),
            KeyCode::Down => session.cycle_column_editor_kind(1),
            KeyCode::Char(character) => session.push_column_editor_char(character),
            _ => {}
        },
        InputMode::Renaming => match code {
            KeyCode::Enter => session.commit_rename().await?,
            KeyCode::Esc => session.cancel_rename(),
            KeyCode::Backspace => session.pop_rename_char(),
            KeyCode::Char(character) => session.push_rename_char(character),
            _ => {}
        },
        InputMode::Editing => match code {
            KeyCode::Enter => session.commit_edit().await?,
            KeyCode::Esc => session.cancel_edit(),
            KeyCode::Backspace => session.pop_edit_char(),
            KeyCode::Char(character) => session.push_edit_char(character),
            _ => {}
        },
        InputMode::Grid => match code {
            KeyCode::Up => session.move_selection(0, -1),
            KeyCode::Down => session.move_selection(0, 1),
            KeyCode::Left => session.move_selection(-1, 0),
            KeyCode::Right => session.move_selection(1, 0),
            KeyCode::Char('[') | KeyCode::Char(']') => {
                let direction = if code == KeyCode::Char(']') { 1 } else { -1 };
                if let Some(id) = ui::adjacent_table(&state, direction) {
                    session.select_table(id).await?;
                }
            }
            KeyCode::Enter => session.start_edit(),
            KeyCode::Char('e') => session.begin_column_editor(state.selected_column()),
            KeyCode::Char('n') => session.create_table().await?,
            KeyCode::Char('r') => session.begin_rename(),
            KeyCode::Char('d') => session.request_delete(),
            KeyCode::Char('a') => session.add_row().await?,
            KeyCode::Char('c') => session.add_column().await?,
            KeyCode::Char('s') => session.save().await?,
            KeyCode::Char('q') => return Ok(true),
            _ => {}
        },
    }
    Ok(false)
}
