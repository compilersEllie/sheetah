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
use std::{error::Error, io, sync::Arc};
use tokio::sync::RwLock;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let backend = Arc::new(RwLock::new(SqliteBackend::new(
        BackendOptions::local_sqlite(),
    )));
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
        InputMode::ConfirmColumnDelete => match code {
            KeyCode::Char('q') => return Ok(true),
            KeyCode::Char('y') | KeyCode::Char('Y') => session.confirm_delete_column().await?,
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                session.cancel_delete_column()
            }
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
        InputMode::PathPrompt => match code {
            KeyCode::Enter => session.commit_path_prompt().await?,
            KeyCode::Esc => session.cancel_path_prompt(),
            KeyCode::Backspace => session.pop_path_char(),
            KeyCode::Char(character) => session.push_path_char(character),
            _ => {}
        },
        InputMode::RenamingView => match code {
            KeyCode::Enter => session.commit_view_rename().await?,
            KeyCode::Esc => session.cancel_view_rename(),
            KeyCode::Backspace => session.pop_view_rename_char(),
            KeyCode::Char(character) => session.push_view_rename_char(character),
            _ => {}
        },
        InputMode::Editing => match code {
            KeyCode::Enter => session.commit_edit().await?,
            KeyCode::Esc => session.cancel_edit(),
            KeyCode::Backspace => session.pop_edit_char(),
            KeyCode::Char(character) => session.push_edit_char(character),
            _ => {}
        },
        InputMode::Grid if state.filter_draft.is_some() => match code {
            KeyCode::Enter => session.apply_filter().await?,
            KeyCode::Esc => session.cancel_filter(),
            KeyCode::Backspace => session.pop_filter_char(),
            KeyCode::Char(character) => session.push_filter_char(character),
            _ => {}
        },
        InputMode::Grid if state.tag_filter_editing => match code {
            KeyCode::Enter => session.apply_tag_filter().await?,
            KeyCode::Esc => session.cancel_tag_filter(),
            KeyCode::Backspace => session.pop_tag_filter_char(),
            KeyCode::Char(character) => session.push_tag_filter_char(character),
            _ => {}
        },
        InputMode::Grid => match code {
            KeyCode::Up => session.move_selection(0, -1),
            KeyCode::Down => session.move_selection(0, 1),
            KeyCode::Left => session.move_selection(-1, 0),
            KeyCode::Right => session.move_selection(1, 0),
            KeyCode::Char('[') | KeyCode::Char(']') => {
                let direction = if code == KeyCode::Char(']') { 1 } else { -1 };
                session.select_adjacent_table(direction).await?;
            }
            KeyCode::Char('v') => session.select_adjacent_view(1).await,
            KeyCode::Enter => session.start_edit(),
            KeyCode::Char('e') => session.begin_column_editor(state.selected_column()),
            KeyCode::Char('o') => session.cycle_sort(state.selected_column()).await,
            KeyCode::Char('/') => session.begin_filter(state.selected_column()),
            KeyCode::Char('t') => session.begin_tag_filter(),
            KeyCode::Char('n') => session.create_table().await?,
            KeyCode::Char('r') => session.begin_rename(),
            KeyCode::Char('i') => session.begin_import_csv(),
            KeyCode::Char('w') => session.begin_export_csv(),
            KeyCode::Char('d') => session.request_delete(),
            KeyCode::Char('x') => session.delete_row().await?,
            KeyCode::Char('X') => session.request_delete_column(),
            KeyCode::Char('a') => session.add_row().await?,
            KeyCode::Char('A') => session.insert_row_at().await?,
            KeyCode::Char('c') => session.add_column().await?,
            KeyCode::Char('C') => session.insert_column_at().await?,
            KeyCode::Char('<') | KeyCode::Char('>') => {
                // Move the selected column one slot; the grid bounds come from the rendered state.
                let columns = state.cells.first().map_or(0, Vec::len) as i32;
                let selected = state.selected_column() as i32;
                let target = if code == KeyCode::Char('>') {
                    selected + 1
                } else {
                    selected - 1
                };
                if (0..columns).contains(&target) {
                    session.move_column(selected as u32, target as u32).await?;
                }
            }
            KeyCode::Char('s') => session.save().await?,
            KeyCode::Char('q') => return Ok(true),
            _ => {}
        },
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheetah_model::session::PathPrompt;
    use sheetah_model::shape::SortOrder;
    use std::{
        error::Error,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    static NEXT_DB: AtomicUsize = AtomicUsize::new(0);

    struct TempDb(PathBuf);

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    async fn opened_session() -> Result<(SpreadsheetSession<SqliteBackend>, TempDb), Box<dyn Error>>
    {
        let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sheetah-tui-keys-{}-{id}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let backend = Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
            name: "tui-test".to_string(),
            version: "0".to_string(),
            relative_path: path.clone(),
        })));
        let session = SpreadsheetSession::opened(backend).await?;
        Ok((session, TempDb(path)))
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[tokio::test]
    async fn grid_keys_drive_the_shared_session() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        for code in [KeyCode::Up, KeyCode::Down, KeyCode::Left, KeyCode::Right] {
            assert!(!handle_key(&session, key(code)).await?);
        }
        let selected = session.state().selected;
        assert_eq!((selected.column.raw(), selected.row.raw()), (1, 1));

        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        assert!(session.state().editing);
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(!session.state().editing);

        assert!(!handle_key(&session, key(KeyCode::Char('n'))).await?);
        assert_eq!(session.state().tables.len(), 2);
        let second = session.state().table_id.expect("second table");
        assert!(!handle_key(&session, key(KeyCode::Char(']'))).await?);
        let first = session.state().table_id.expect("first table");
        assert_ne!(first, second);
        assert!(!handle_key(&session, key(KeyCode::Char('['))).await?);
        assert_eq!(session.state().table_id, Some(second));

        assert!(!handle_key(&session, key(KeyCode::Char('e'))).await?);
        assert!(session.state().column_editor.is_some());
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(session.state().column_editor.is_none());

        assert!(!handle_key(&session, key(KeyCode::Char('o'))).await?);
        assert_eq!(
            session.state().sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        assert!(!handle_key(&session, key(KeyCode::Char('o'))).await?);
        assert_eq!(
            session.state().sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Descending)
        );
        assert!(!handle_key(&session, key(KeyCode::Char('o'))).await?);
        assert!(session.state().sort.is_none());

        assert!(!handle_key(&session, key(KeyCode::Char('r'))).await?);
        assert!(session.state().renaming);
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(!session.state().renaming);

        assert!(!handle_key(&session, key(KeyCode::Char('d'))).await?);
        assert!(session.state().pending_delete.is_some());
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(session.state().pending_delete.is_none());

        let rows = session.state().cells.len();
        let columns = session.state().cells[0].len();
        assert!(!handle_key(&session, key(KeyCode::Char('a'))).await?);
        assert!(!handle_key(&session, key(KeyCode::Char('c'))).await?);
        assert_eq!(session.state().cells.len(), rows + 1);
        assert_eq!(session.state().cells[0].len(), columns + 1);

        assert!(!handle_key(&session, key(KeyCode::Char('s'))).await?);
        assert_eq!(session.state().status, "saved");
        assert!(!handle_key(&session, key(KeyCode::Char('?'))).await?);
        assert!(handle_key(&session, key(KeyCode::Char('q'))).await?);
        Ok(())
    }

    #[tokio::test]
    async fn filter_keys_open_type_apply_and_clear() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        // '/' opens a filter draft for the selected column.
        assert!(!handle_key(&session, key(KeyCode::Char('/'))).await?);
        let draft = session.state().filter_draft.expect("filter draft");
        assert_eq!(draft.column, session.state().selected_column());
        assert_eq!(draft.text, "");

        // Typed characters and backspace edit the draft.
        assert!(!handle_key(&session, key(KeyCode::Char('9'))).await?);
        assert_eq!(session.state().filter_draft.expect("draft").text, "9");
        assert!(!handle_key(&session, key(KeyCode::Backspace)).await?);
        assert_eq!(session.state().filter_draft.expect("draft").text, "");

        // Enter applies: every seeded cell is "0", so "9" hides every row.
        assert!(!handle_key(&session, key(KeyCode::Char('9'))).await?);
        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        let state = session.state();
        assert!(state.filter_draft.is_none());
        assert_eq!(state.filters.len(), 1);
        assert!(state.row_order.is_empty());

        // '/' again seeds the draft with the current filter; emptying it and applying clears.
        assert!(!handle_key(&session, key(KeyCode::Char('/'))).await?);
        assert_eq!(session.state().filter_draft.expect("draft").text, "9");
        assert!(!handle_key(&session, key(KeyCode::Backspace)).await?);
        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        let state = session.state();
        assert!(state.filters.is_empty());
        assert_eq!(state.row_order.len(), state.cells.len());

        // Escape cancels without changing the filter.
        assert!(!handle_key(&session, key(KeyCode::Char('/'))).await?);
        assert!(!handle_key(&session, key(KeyCode::Char('7'))).await?);
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        let state = session.state();
        assert!(state.filter_draft.is_none());
        assert!(state.filters.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn view_keys_cycle_and_rename_views() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let single = session.state().active_view;

        // A single view cycles onto itself.
        assert!(!handle_key(&session, key(KeyCode::Char('v'))).await?);
        assert_eq!(session.state().active_view, single);

        session.create_view("Q3").await?;
        assert!(!handle_key(&session, key(KeyCode::Char('v'))).await?);
        assert_eq!(session.state().active_view_name(), "default");

        // The view rename draft is driven by the same keys as the table rename.
        session.begin_view_rename();
        assert_eq!(session.state().view_rename_draft, "default");
        assert!(!handle_key(&session, key(KeyCode::Char('!'))).await?);
        assert_eq!(session.state().view_rename_draft, "default!");
        assert!(!handle_key(&session, key(KeyCode::Backspace)).await?);
        assert_eq!(session.state().view_rename_draft, "default");
        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        assert!(!session.state().renaming_view);
        assert_eq!(session.state().status, "saved");

        // Escape cancels the rename draft without changing the view.
        session.begin_view_rename();
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(!session.state().renaming_view);
        assert_eq!(session.state().active_view_name(), "default");
        Ok(())
    }

    #[tokio::test]
    async fn confirm_delete_keys_cancel_confirm_and_quit() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        session.request_delete();
        assert!(!handle_key(&session, key(KeyCode::Char('n'))).await?);
        assert!(session.state().pending_delete.is_none());

        session.request_delete();
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(session.state().pending_delete.is_none());

        session.create_table().await?;
        assert_eq!(session.state().tables.len(), 2);
        let original = session.state().table_id.expect("original table");
        session.request_delete();
        assert!(!handle_key(&session, key(KeyCode::Char('y'))).await?);
        assert_eq!(session.state().tables.len(), 1);
        assert_ne!(session.state().table_id, Some(original));

        session.request_delete();
        assert!(handle_key(&session, key(KeyCode::Char('q'))).await?);
        Ok(())
    }

    #[tokio::test]
    async fn structural_keys_delete_insert_and_reorder() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        // x deletes the selected row directly.
        let rows = session.state().cells.len();
        assert!(!handle_key(&session, key(KeyCode::Char('x'))).await?);
        assert_eq!(session.state().cells.len(), rows - 1);
        assert_eq!(session.state().status, "saved");

        // A inserts a row at the selection; a appends one.
        session.select_cell(0, 0);
        assert!(!handle_key(&session, key(KeyCode::Char('A'))).await?);
        assert_eq!(session.state().cells.len(), rows);
        assert_eq!(session.state().cells[0][0], "");
        assert!(!handle_key(&session, key(KeyCode::Char('a'))).await?);
        assert_eq!(session.state().cells.len(), rows + 1);

        // C inserts a column at the selection; c appends one.
        session.select_cell(1, 0);
        let columns = session.state().cells[0].len();
        assert!(!handle_key(&session, key(KeyCode::Char('C'))).await?);
        assert_eq!(session.state().cells[0].len(), columns + 1);
        assert!(
            session
                .state()
                .cells
                .iter()
                .all(|cells| cells[1].is_empty())
        );
        assert!(!handle_key(&session, key(KeyCode::Char('c'))).await?);
        assert_eq!(session.state().cells[0].len(), columns + 2);

        // < and > move the selected column within the grid bounds.
        session.select_cell(2, 0);
        let moved = session.state().column_field_ids.clone();
        assert!(!handle_key(&session, key(KeyCode::Char('<'))).await?);
        let order = session.state().column_field_ids.clone();
        assert_ne!(order, moved);
        assert_eq!(session.state().selected_column(), 1);
        assert!(!handle_key(&session, key(KeyCode::Char('>'))).await?);
        assert_eq!(session.state().column_field_ids, moved);
        assert_eq!(session.state().selected_column(), 2);

        // Moving past either edge is ignored, not an error.
        let last = (session.state().cells[0].len() - 1) as u32;
        session.select_cell(last, 0);
        let edge = session.state().column_field_ids.clone();
        assert!(!handle_key(&session, key(KeyCode::Char('>'))).await?);
        assert_eq!(session.state().column_field_ids, edge);
        session.select_cell(0, 0);
        assert!(!handle_key(&session, key(KeyCode::Char('<'))).await?);
        assert_eq!(session.state().column_field_ids, edge);
        assert_eq!(session.state().status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn confirm_column_delete_keys_cancel_confirm_and_quit() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        // X asks for confirmation; n and Esc cancel without changing the grid.
        session.select_cell(1, 0);
        assert!(!handle_key(&session, key(KeyCode::Char('X'))).await?);
        assert_eq!(session.state().input_mode(), InputMode::ConfirmColumnDelete);
        assert!(!handle_key(&session, key(KeyCode::Char('n'))).await?);
        assert!(session.state().pending_column_delete.is_none());
        assert_eq!(session.state().cells[0].len(), 4);

        assert!(!handle_key(&session, key(KeyCode::Char('X'))).await?);
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(session.state().pending_column_delete.is_none());

        // y confirms and the column is gone.
        assert!(!handle_key(&session, key(KeyCode::Char('X'))).await?);
        assert!(!handle_key(&session, key(KeyCode::Char('y'))).await?);
        let state = session.state();
        assert!(state.cells.iter().all(|cells| cells.len() == 3));
        // Unnamed columns keep positional labels, so the survivors relabel like a reload.
        assert_eq!(state.column_names, vec!["A", "B", "C"]);
        assert_eq!(state.status, "saved");

        // q still quits from the confirmation mode.
        session.select_cell(0, 0);
        assert!(!handle_key(&session, key(KeyCode::Char('X'))).await?);
        assert!(handle_key(&session, key(KeyCode::Char('q'))).await?);
        Ok(())
    }

    #[tokio::test]
    async fn column_editor_keys_edit_navigate_and_commit() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        session.begin_column_editor(0);
        let original = session.state().column_editor.expect("editor").name;
        assert!(!handle_key(&session, key(KeyCode::Char('!'))).await?);
        assert_eq!(
            session.state().column_editor.expect("editor").name,
            format!("{original}!")
        );
        assert!(!handle_key(&session, key(KeyCode::Backspace)).await?);
        assert_eq!(
            session.state().column_editor.expect("editor").name,
            original
        );

        let kind_index = session.state().column_editor.expect("editor").kind_index;
        assert!(!handle_key(&session, key(KeyCode::Up)).await?);
        assert_ne!(
            session.state().column_editor.expect("editor").kind_index,
            kind_index
        );
        assert!(!handle_key(&session, key(KeyCode::Down)).await?);
        assert_eq!(
            session.state().column_editor.expect("editor").kind_index,
            kind_index
        );

        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        assert!(session.state().column_editor.is_none());
        assert_eq!(session.state().status, "saved");

        session.begin_column_editor(0);
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(session.state().column_editor.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn rename_and_cell_edit_keys_commit_or_cancel() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        session.begin_rename();
        assert!(!handle_key(&session, key(KeyCode::Char('!'))).await?);
        assert_eq!(session.state().rename_draft, "Sheet1!");
        assert!(!handle_key(&session, key(KeyCode::Backspace)).await?);
        assert_eq!(session.state().rename_draft, "Sheet1");
        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        assert!(!session.state().renaming);
        assert_eq!(session.state().status, "saved");

        session.begin_rename();
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(!session.state().renaming);

        session.start_edit();
        assert!(!handle_key(&session, key(KeyCode::Char('7'))).await?);
        assert_eq!(session.state().draft, "07");
        assert!(!handle_key(&session, key(KeyCode::Backspace)).await?);
        assert_eq!(session.state().draft, "0");
        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        assert!(!session.state().editing);
        assert_eq!(session.state().status, "saved");

        session.start_edit();
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert!(!session.state().editing);
        Ok(())
    }

    #[tokio::test]
    async fn modified_keys_are_ignored() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let before = session.state();

        let modified = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
        assert!(!handle_key(&session, modified).await?);
        assert_eq!(session.state().selected, before.selected);
        assert_eq!(session.state().status, before.status);
        Ok(())
    }

    #[tokio::test]
    async fn path_prompt_keys_import_and_export_csv() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("sheetah-tui-csv-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&directory)?;
        let csv = directory.join("leads.csv");
        std::fs::write(&csv, "a,b\r\n1,2\r\n")?;

        assert!(!handle_key(&session, key(KeyCode::Char('i'))).await?);
        assert_eq!(session.state().input_mode(), InputMode::PathPrompt);
        for character in csv.to_string_lossy().chars() {
            assert!(!handle_key(&session, key(KeyCode::Char(character))).await?);
        }
        assert_eq!(session.state().path_draft, csv.to_string_lossy());
        assert!(!handle_key(&session, key(KeyCode::Backspace)).await?);
        assert_eq!(
            session.state().path_draft,
            csv.to_string_lossy().trim_end_matches('v').to_string()
        );
        assert!(!handle_key(&session, key(KeyCode::Char('v'))).await?);
        assert_eq!(session.state().path_draft, csv.to_string_lossy());

        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        let state = session.state();
        assert_eq!(state.status, "saved");
        assert_eq!(state.active_table_name(), "leads");
        assert_eq!(state.path_prompt, None);
        assert_eq!(state.input_mode(), InputMode::Grid);
        let expected = vec![
            vec!["a".to_string(), "b".to_string()],
            vec!["1".to_string(), "2".to_string()],
        ];
        assert_eq!(state.cells, expected);

        let out = directory.join("out.csv");
        assert!(!handle_key(&session, key(KeyCode::Char('w'))).await?);
        assert_eq!(session.state().path_prompt, Some(PathPrompt::ExportCsv));
        for character in out.to_string_lossy().chars() {
            assert!(!handle_key(&session, key(KeyCode::Char(character))).await?);
        }
        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        assert_eq!(session.state().status, "saved");
        assert_eq!(std::fs::read_to_string(&out)?, "a,b\r\n1,2\r\n");

        assert!(!handle_key(&session, key(KeyCode::Char('i'))).await?);
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert_eq!(session.state().input_mode(), InputMode::Grid);

        std::fs::remove_dir_all(directory).ok();
        Ok(())
    }

    #[tokio::test]
    async fn unhandled_keys_are_ignored_in_every_mode() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let unsupported = key(KeyCode::F(1));

        assert!(!handle_key(&session, unsupported).await?);

        session.request_delete();
        assert!(!handle_key(&session, unsupported).await?);
        assert!(session.state().pending_delete.is_some());
        session.cancel_delete();

        session.request_delete_column();
        assert!(!handle_key(&session, unsupported).await?);
        assert!(session.state().pending_column_delete.is_some());
        session.cancel_delete_column();

        session.begin_rename();
        assert!(!handle_key(&session, unsupported).await?);
        assert!(session.state().renaming);
        session.cancel_rename();

        session.start_edit();
        assert!(!handle_key(&session, unsupported).await?);
        assert!(session.state().editing);
        session.cancel_edit();

        session.begin_column_editor(0);
        assert!(!handle_key(&session, unsupported).await?);
        assert!(session.state().column_editor.is_some());
        session.cancel_column_editor();

        session.begin_import_csv();
        assert!(!handle_key(&session, unsupported).await?);
        assert!(session.state().path_prompt.is_some());
        session.cancel_path_prompt();
        Ok(())
    }
}
