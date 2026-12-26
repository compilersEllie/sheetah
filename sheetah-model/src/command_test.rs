//! Tests for the platform-neutral command layer.

use crate::backend::BackendOptions;
use crate::backends::in_memory::InMemoryBackend;
use crate::command::{
    Command, CommandOutcome, Key, command_for_key, matching_palette_entries, multi_step_flow,
    next_command_step, palette_entries,
};
use crate::error::Result;
use crate::session::{InputMode, PathPrompt, SpreadsheetSession};
use crate::shape::SortOrder;
use crate::view::ViewId;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

fn backend() -> Arc<RwLock<InMemoryBackend>> {
    Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
        name: "command-test".to_string(),
        version: "1".to_string(),
        relative_path: PathBuf::from("memory"),
        connection: None,
    })))
}

async fn opened_session() -> Result<SpreadsheetSession> {
    SpreadsheetSession::opened(backend()).await
}

#[test]
fn grid_keys_map_to_semantic_commands() {
    let state = crate::session::SpreadsheetState::default();
    assert_eq!(
        command_for_key(&state, &Key::Up),
        Some(Command::MoveSelection {
            columns: 0,
            rows: -1
        })
    );
    assert_eq!(
        command_for_key(&state, &Key::Right),
        Some(Command::MoveSelection {
            columns: 1,
            rows: 0
        })
    );
    assert_eq!(
        command_for_key(&state, &Key::Down),
        Some(Command::MoveSelection {
            columns: 0,
            rows: 1
        })
    );
    assert_eq!(
        command_for_key(&state, &Key::Left),
        Some(Command::MoveSelection {
            columns: -1,
            rows: 0
        })
    );
    assert_eq!(
        command_for_key(&state, &Key::Enter),
        Some(Command::StartEdit)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('e')),
        Some(Command::BeginColumnEditor)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('o')),
        Some(Command::CycleSort)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('/')),
        Some(Command::BeginFilter)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('t')),
        Some(Command::BeginTagFilter)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('n')),
        Some(Command::CreateTable)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('r')),
        Some(Command::BeginRename)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('i')),
        Some(Command::BeginImportCsv)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('w')),
        Some(Command::BeginExportCsv)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('d')),
        Some(Command::DeleteTable)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('a')),
        Some(Command::AddRow)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('c')),
        Some(Command::AddColumn)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('s')),
        Some(Command::Save)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('[')),
        Some(Command::SelectAdjacentTable(-1))
    );
    assert_eq!(
        command_for_key(&state, &Key::char(']')),
        Some(Command::SelectAdjacentTable(1))
    );
    assert_eq!(
        command_for_key(&state, &Key::char(':')),
        Some(Command::BeginCommandPalette)
    );
    assert_eq!(
        command_for_key(&state, &Key::char('q')),
        Some(Command::Quit)
    );
    assert_eq!(command_for_key(&state, &Key::char('?')), None);
    assert_eq!(command_for_key(&state, &Key::Tab), None);
}

#[test]
fn draft_modes_route_text_backspace_and_commit() {
    let mut state = crate::session::SpreadsheetState {
        editing: true,
        ..Default::default()
    };

    assert_eq!(
        command_for_key(&state, &Key::text("7")),
        Some(Command::InsertText("7".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(
        command_for_key(&state, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
    // Arrows do nothing while a cell draft is open.
    assert_eq!(command_for_key(&state, &Key::Up), None);

    state.editing = false;
    state.renaming = true;
    assert_eq!(
        command_for_key(&state, &Key::text("x")),
        Some(Command::InsertText("x".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));

    state.renaming = false;
    state.column_editor = Some(crate::session::ColumnEditor {
        column: 0,
        name: "A".to_string(),
        kind_index: 0,
    });
    assert_eq!(
        command_for_key(&state, &Key::Up),
        Some(Command::CycleColumnKind(-1))
    );
    assert_eq!(
        command_for_key(&state, &Key::Down),
        Some(Command::CycleColumnKind(1))
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(
        command_for_key(&state, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(
        command_for_key(&state, &Key::text("z")),
        Some(Command::InsertText("z".to_string()))
    );
    assert_eq!(command_for_key(&state, &Key::Left), None);

    state.column_editor = None;
    state.path_prompt = Some(crate::session::PathPrompt::ImportCsv);
    assert_eq!(
        command_for_key(&state, &Key::text("/tmp/a.csv")),
        Some(Command::InsertText("/tmp/a.csv".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
}

#[test]
fn grid_drafts_own_text_keys_until_committed() {
    let mut state = crate::session::SpreadsheetState {
        filter_draft: Some(crate::session::ColumnFilterDraft {
            column: 0,
            text: String::new(),
        }),
        ..Default::default()
    };
    assert_eq!(
        command_for_key(&state, &Key::text("9")),
        Some(Command::InsertText("9".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Left), None);

    state.filter_draft = None;
    state.tag_filter_editing = true;
    assert_eq!(
        command_for_key(&state, &Key::text("#sales")),
        Some(Command::InsertText("#sales".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(
        command_for_key(&state, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
}

#[test]
fn palette_entries_follow_the_active_table() {
    let empty = crate::session::SpreadsheetState::default();
    let ids: Vec<_> = palette_entries(&empty)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    // Only the Always-context entries are usable with no tables at all.
    assert_eq!(
        ids,
        vec![
            "table.new",
            "table.new-named",
            "workspace.switch",
            "workspace.create",
            "theme.switch",
            "keybindings.lookup",
            "keybindings.set",
            "keybindings.conflicts",
            "workspace.refresh",
            "notes.search",
            "file.move",
            "file.new_folder",
            "file.rename",
            "file.duplicate",
            "file.delete_folder",
            "file.collapse_all",
            "app.shortcuts",
            "notes.migrate",
            "notes.choose_vault",
            "file.random",
        ]
    );

    let state = crate::session::SpreadsheetState {
        table_id: Some(crate::table::TableId::new(1)),
        tables: vec![crate::backend::TableSummary {
            id: crate::table::TableId::new(1),
            name: "Sheet1".to_string(),
        }],
        column_names: vec!["A".to_string()],
        ..empty
    };
    let ids: Vec<_> = palette_entries(&state)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(ids.contains(&"table.rename"));
    assert!(ids.contains(&"table.delete"));
    assert!(ids.contains(&"row.add"));
    assert!(ids.contains(&"column.edit"));
    assert!(ids.contains(&"table.export"));
    assert!(ids.contains(&"tag.filter"));
    // One table cannot be switched away from and back.
    assert!(!ids.contains(&"table.next"));
    assert!(!ids.contains(&"table.previous"));
    assert!(!ids.contains(&"table.switch"));

    let two_tables = crate::session::SpreadsheetState {
        tables: vec![
            crate::backend::TableSummary {
                id: crate::table::TableId::new(1),
                name: "Sheet1".to_string(),
            },
            crate::backend::TableSummary {
                id: crate::table::TableId::new(2),
                name: "Sheet2".to_string(),
            },
        ],
        ..state
    };
    let ids: Vec<_> = palette_entries(&two_tables)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(ids.contains(&"table.next"));
    assert!(ids.contains(&"table.previous"));
    assert!(ids.contains(&"table.switch"));
}

#[test]
fn workspace_switch_flow_lists_recents_and_new_workspace() {
    let state = crate::session::SpreadsheetState {
        workspace_dir: Some(std::path::PathBuf::from("/tmp/current-ws")),
        recent_workspaces: vec![
            std::path::PathBuf::from("/tmp/current-ws"),
            std::path::PathBuf::from("/tmp/other-ws"),
        ],
        ..crate::session::SpreadsheetState::default()
    };
    let first = multi_step_flow("workspace.switch", &state).expect("workspace flow exists");
    assert!(!first.free_text);
    let labels: Vec<&str> = first
        .options
        .iter()
        .map(|option| option.label.as_str())
        .collect();
    assert_eq!(labels[0], "/tmp/current-ws (current)");
    assert_eq!(labels[1], "/tmp/other-ws");
    assert_eq!(labels[2], "New workspace…");

    // Choosing a recent workspace completes the flow in one step.
    assert!(next_command_step(&first, "/tmp/other-ws".to_string(), &state).is_none());

    // Choosing "New workspace…" asks for a directory path.
    let new_option = first.options.last().expect("new workspace option").clone();
    let second = next_command_step(&first, new_option.value, &state).expect("path step follows");
    assert!(second.free_text);
    assert_eq!(second.prompt, "Workspace directory");
}

#[test]
fn workspace_create_flow_prompts_for_directory() {
    let state = crate::session::SpreadsheetState::default();
    let step = multi_step_flow("workspace.create", &state).expect("workspace create flow exists");
    assert!(step.free_text);
    assert_eq!(step.title, "Create workspace");
    assert_eq!(step.prompt, "Workspace directory");
    assert!(next_command_step(&step, "/tmp/new-ws".to_string(), &state).is_none());
}

#[test]
fn notes_choose_vault_flow_prompts_for_path() {
    let state = crate::session::SpreadsheetState::default();
    let step =
        multi_step_flow("notes.choose_vault", &state).expect("notes choose vault flow exists");
    assert!(step.free_text);
    assert_eq!(step.title, "Choose notes vault");
    assert_eq!(step.prompt, "Vault path or content:// URI");
    assert!(
        next_command_step(&step, "content://com.example/tree/abc".to_string(), &state,).is_none()
    );
}

#[test]
fn theme_flow_lists_every_embedded_theme() {
    let state = crate::session::SpreadsheetState::default();
    let step = multi_step_flow("appearance.theme", &state).expect("theme flow exists");
    assert!(!step.free_text);
    assert_eq!(step.title, "Switch theme");
    let values: Vec<&str> = step
        .options
        .iter()
        .map(|option| option.value.as_str())
        .collect();
    for expected in [
        "tokyo-night-storm",
        "tokyo-night-day",
        "dracula",
        "burgundy",
        "monokai-pro-ristretto",
        "rip-and-tear",
    ] {
        assert!(values.contains(&expected), "theme flow missing {expected}");
    }
    // Labels carry the display name and mode.
    let rip = step
        .options
        .iter()
        .find(|option| option.value == "rip-and-tear")
        .expect("rip and tear option");
    assert_eq!(rip.label, "Rip and Tear (Dark)");
    // One step only: choosing a theme completes the flow.
    assert!(next_command_step(&step, "rip-and-tear".to_string(), &state).is_none());

    // The palette offers the flow in every state.
    let ids: Vec<&str> = palette_entries(&state)
        .iter()
        .map(|entry| entry.id)
        .collect();
    assert!(ids.contains(&"theme.switch"));
}

#[test]
fn palette_entries_require_a_selected_column_for_column_commands() {
    // An active table whose grid has no columns yet (state before load) must
    // not offer the commands that act on the selected column.
    let state = crate::session::SpreadsheetState {
        table_id: Some(crate::table::TableId::new(1)),
        tables: vec![crate::backend::TableSummary {
            id: crate::table::TableId::new(1),
            name: "Sheet1".to_string(),
        }],
        ..Default::default()
    };
    let ids: Vec<_> = palette_entries(&state)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(ids.contains(&"row.add"));
    assert!(ids.contains(&"column.add"));
    assert!(!ids.contains(&"column.edit"));
    assert!(!ids.contains(&"column.sort"));
    assert!(!ids.contains(&"column.filter"));
    assert!(!ids.contains(&"cell.edit"));
}

#[test]
fn command_contexts_gate_each_entry() {
    use crate::command::CommandContext;
    let empty = crate::session::SpreadsheetState::default();
    assert!(CommandContext::Always.allows(&empty));
    assert!(!CommandContext::ActiveTable.allows(&empty));
    assert!(!CommandContext::ActiveTableWithColumns.allows(&empty));
    assert!(!CommandContext::MultipleTables.allows(&empty));
    assert!(!CommandContext::AnyTable.allows(&empty));
    assert!(!CommandContext::TagFilterActive.allows(&empty));

    let state = crate::session::SpreadsheetState {
        table_id: Some(crate::table::TableId::new(1)),
        tables: vec![crate::backend::TableSummary {
            id: crate::table::TableId::new(1),
            name: "Sheet1".to_string(),
        }],
        column_names: vec!["A".to_string()],
        ..empty
    };
    assert!(CommandContext::ActiveTable.allows(&state));
    assert!(CommandContext::ActiveTableWithColumns.allows(&state));
    assert!(CommandContext::AnyTable.allows(&state));
    assert!(!CommandContext::MultipleTables.allows(&state));
    assert!(!CommandContext::TagFilterActive.allows(&state));

    let filtered = crate::session::SpreadsheetState {
        tag_filter: Some("sales".to_string()),
        ..state
    };
    assert!(CommandContext::TagFilterActive.allows(&filtered));
}

#[test]
fn palette_query_filters_and_ranks_entries() {
    let state = crate::session::SpreadsheetState {
        table_id: Some(crate::table::TableId::new(1)),
        ..Default::default()
    };

    let all = matching_palette_entries("", &state);
    assert_eq!(all, palette_entries(&state));

    let csv: Vec<_> = matching_palette_entries("csv", &state)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(
        csv,
        vec!["table.import-csv", "table.export-csv", "notes.choose_vault"]
    );

    assert!(matching_palette_entries("zzz", &state).is_empty());
}

#[test]
fn palette_selection_wraps_and_clamps() {
    let state = crate::session::SpreadsheetState {
        tables: vec![crate::backend::TableSummary {
            id: crate::table::TableId::new(1),
            name: "Sheet1".to_string(),
        }],
        ..Default::default()
    };
    let mut palette = crate::command::CommandPalette::open(&state);
    assert_eq!(palette.selected, 0);

    palette.move_selection(-1);
    assert_eq!(palette.selected, palette.entries.len() - 1);
    palette.move_selection(1);
    assert_eq!(palette.selected, 0);

    palette.set_query("tag".to_string(), &state);
    assert_eq!(palette.selected, 0);
    assert_eq!(
        palette.selected_entry().map(|entry| entry.id),
        Some("tag.filter")
    );

    palette.set_query("zzz".to_string(), &state);
    assert!(palette.entries.is_empty());
    assert_eq!(palette.selected_entry().map(|entry| entry.id), None);
    palette.move_selection(1);
    assert_eq!(palette.selected, 0);
}

#[tokio::test]
async fn dispatch_types_edits_and_commits_a_cell() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::StartEdit).await?;
    assert!(session.state().editing);
    session.dispatch(Command::Backspace).await?;
    session
        .dispatch(Command::InsertText("42".to_string()))
        .await?;
    assert_eq!(session.state().draft, "42");
    session.dispatch(Command::Commit).await?;

    let state = session.state();
    assert!(!state.editing);
    assert_eq!(state.cells[0][0], "42");
    assert_eq!(state.status, "saved");
    Ok(())
}

#[tokio::test]
async fn dispatch_moves_the_selection_and_quits() -> Result<()> {
    let session = opened_session().await?;
    session
        .dispatch(Command::MoveSelection {
            columns: 1,
            rows: 1,
        })
        .await?;
    assert!(session.state().is_selected(1, 1));

    assert_eq!(session.dispatch(Command::Quit).await?, CommandOutcome::Quit);
    Ok(())
}

#[tokio::test]
async fn dispatch_selects_an_absolute_cell_without_history() -> Result<()> {
    let session = opened_session().await?;
    session
        .dispatch(Command::SelectCell { column: 2, row: 1 })
        .await?;
    let state = session.state();
    assert!(state.is_selected(2, 1));
    assert!(!state.can_undo, "selection is not recorded in history");

    // Selecting clears the active draft, as the session helper does.
    session.select_cell(0, 0);
    session.dispatch(Command::StartEdit).await?;
    session
        .dispatch(Command::InsertText("draft".to_string()))
        .await?;
    session
        .dispatch(Command::SelectCell { column: 1, row: 2 })
        .await?;
    let state = session.state();
    assert!(state.is_selected(1, 2));
    assert!(!state.editing);
    assert!(state.draft.is_empty());
    Ok(())
}

#[tokio::test]
async fn dispatch_cycles_sort_for_an_absolute_column_and_records_history() -> Result<()> {
    let session = opened_session().await?;
    assert_eq!(session.state().selected_column(), 0);

    // The GPUI heading click sorts the clicked column, not the selected one,
    // and dispatching records the sort in history like the keyboard `CycleSort`.
    session.dispatch(Command::CycleSortAt(1)).await?;
    let state = session.state();
    let sort = state.sort.as_ref().expect("sort after CycleSortAt(1)");
    assert_eq!(sort.column, 1);
    assert_eq!(sort.order, SortOrder::Ascending);
    assert_eq!(
        state.selected_column(),
        0,
        "absolute sort keeps the selection"
    );
    assert!(state.can_undo, "dispatched sort is recorded in history");

    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().sort, None);
    session.dispatch(Command::Redo).await?;
    let state = session.state();
    assert_eq!(
        state
            .sort
            .as_ref()
            .map(|sort| (sort.column, sort.order.clone())),
        Some((1, SortOrder::Ascending))
    );

    session.dispatch(Command::CycleSortAt(1)).await?;
    assert_eq!(
        session.state().sort.as_ref().map(|sort| sort.order.clone()),
        Some(SortOrder::Descending)
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_begins_filter_for_an_absolute_column() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::BeginFilterAt(1)).await?;
    let state = session.state();
    assert_eq!(state.filter_draft.as_ref().expect("filter draft").column, 1);
    assert_eq!(
        state.selected_column(),
        0,
        "absolute filter keeps the selection"
    );

    session.dispatch(Command::Cancel).await?;
    assert!(session.state().filter_draft.is_none());
    Ok(())
}

#[tokio::test]
async fn dispatch_absolute_column_commands_ignore_missing_columns() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::CycleSortAt(99)).await?;
    let state = session.state();
    assert_eq!(state.sort, None);
    assert!(!state.can_undo, "a no-op absolute sort records no history");

    session.dispatch(Command::BeginFilterAt(99)).await?;
    assert!(session.state().filter_draft.is_none());
    Ok(())
}

#[tokio::test]
async fn dispatch_selects_a_table_by_id_without_recording() -> Result<()> {
    let session = opened_session().await?;
    let first = session.state().table_id.expect("opened table");
    session.dispatch(Command::CreateTable).await?;
    let second = session.state().table_id.expect("created table");
    assert_ne!(first, second);

    let undoable = session.state().can_undo;
    session.dispatch(Command::SelectTable(first)).await?;
    assert_eq!(session.state().table_id, Some(first));
    assert_eq!(
        session.state().can_undo,
        undoable,
        "table selection is navigation, not history"
    );
    session.dispatch(Command::SelectTable(second)).await?;
    assert_eq!(session.state().table_id, Some(second));
    Ok(())
}

#[tokio::test]
async fn dispatch_selects_a_view_by_id_without_recording() -> Result<()> {
    let session = opened_session().await?;
    let first = session.state().active_view;
    session.create_view("Second").await?;
    let second = session.state().active_view;
    assert_ne!(first, second);

    let undoable = session.state().can_undo;
    session.dispatch(Command::SelectView(first)).await?;
    assert_eq!(session.state().active_view, first);
    assert_eq!(
        session.state().can_undo,
        undoable,
        "view selection is navigation, not history"
    );

    // An unknown view id is a no-op.
    session
        .dispatch(Command::SelectView(ViewId::new(9999)))
        .await?;
    assert_eq!(session.state().active_view, first);
    Ok(())
}

#[tokio::test]
async fn dispatch_creates_and_deletes_views_and_records_history() -> Result<()> {
    let session = opened_session().await?;
    let views_before = session.state().views.len();
    let active_before = session.state().active_view;

    session
        .dispatch(Command::CreateView("Mine".to_string()))
        .await?;
    let state = session.state();
    assert_eq!(state.views.len(), views_before + 1);
    assert_eq!(state.active_view_name(), "Mine");
    assert!(state.can_undo, "dispatched view create is recorded");
    let mine = state.active_view;

    session.dispatch(Command::Undo).await?;
    let state = session.state();
    assert!(!state.views.iter().any(|view| view.name == "Mine"));
    assert_eq!(state.active_view, active_before);

    session.dispatch(Command::Redo).await?;
    let state = session.state();
    assert!(state.views.iter().any(|view| view.name == "Mine"));
    assert_eq!(state.active_view_name(), "Mine");

    session.dispatch(Command::DeleteView(mine)).await?;
    let state = session.state();
    assert!(!state.views.iter().any(|view| view.name == "Mine"));
    assert_eq!(state.views.len(), views_before);

    session.dispatch(Command::Undo).await?;
    assert!(session.state().views.iter().any(|view| view.name == "Mine"));
    Ok(())
}

#[tokio::test]
async fn dispatch_refused_view_create_and_delete_record_nothing() -> Result<()> {
    let session = opened_session().await?;
    let views = session.state().views.len();
    assert_eq!(views, 1, "a fresh table starts with its implicit view");

    session.dispatch(Command::CreateView(String::new())).await?;
    assert_eq!(session.state().views.len(), views);
    assert!(!session.state().can_undo);

    let existing = session.state().views[0].name.clone();
    session.dispatch(Command::CreateView(existing)).await?;
    assert_eq!(session.state().views.len(), views);
    assert!(!session.state().can_undo);

    let only = session.state().active_view;
    session.dispatch(Command::DeleteView(only)).await?;
    let state = session.state();
    assert_eq!(state.views.len(), views);
    assert_eq!(state.status, "error: cannot delete the last view");
    assert!(!state.can_undo);
    Ok(())
}

#[tokio::test]
async fn dispatch_begins_view_rename_for_the_active_view() -> Result<()> {
    let session = opened_session().await?;
    let ids: Vec<_> = palette_entries(&session.state())
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(ids.contains(&"view.rename"), "palette offers view rename");

    let active_name = session.state().active_view_name().to_string();
    session.dispatch(Command::BeginViewRename).await?;
    let state = session.state();
    assert!(state.renaming_view);
    assert_eq!(state.view_rename_draft, active_name);

    session
        .dispatch(Command::InsertText("X".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    assert!(
        session
            .state()
            .views
            .iter()
            .any(|view| view.name == format!("{active_name}X"))
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_runs_palette_entry_at_absolute_index() -> Result<()> {
    let session = opened_session().await?;
    let rows = session.state().cells.len();

    session.dispatch(Command::BeginCommandPalette).await?;
    let index = session
        .state()
        .command_palette
        .expect("palette open")
        .entries
        .iter()
        .position(|entry| entry.id == "row.add")
        .expect("row.add entry");

    // Out-of-range taps are no-ops: the palette stays open and nothing runs.
    session.dispatch(Command::RunPaletteEntryAt(999)).await?;
    assert!(session.state().command_palette.is_some());
    assert_eq!(session.state().cells.len(), rows);

    session.dispatch(Command::RunPaletteEntryAt(index)).await?;
    let state = session.state();
    assert!(
        state.command_palette.is_none(),
        "palette closes after running"
    );
    assert_eq!(state.cells.len(), rows + 1);
    assert!(state.can_undo, "the run entry command records history");
    Ok(())
}

#[tokio::test]
async fn dispatch_runs_command_step_option_at_absolute_index() -> Result<()> {
    let session = opened_session().await?;
    let first = session.state().table_id.expect("opened table");
    session.dispatch(Command::CreateTable).await?;

    session
        .dispatch(Command::BeginMultiStep("table.switch"))
        .await?;
    let step = session.state().command_step.expect("step open");
    let index = step
        .filtered_options()
        .iter()
        .position(|option| option.value == first.raw().to_string())
        .expect("first table option");

    // Out-of-range taps leave the step open and the table unchanged.
    session
        .dispatch(Command::RunCommandStepOptionAt(999))
        .await?;
    assert!(session.state().command_step.is_some());
    assert_ne!(session.state().table_id, Some(first));

    session
        .dispatch(Command::RunCommandStepOptionAt(index))
        .await?;
    assert!(session.state().command_step.is_none());
    assert_eq!(session.state().table_id, Some(first));
    Ok(())
}

#[tokio::test]
async fn dispatch_selects_column_editor_kind_at_absolute_index() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::BeginColumnEditor).await?;
    let before = session
        .state()
        .column_editor
        .expect("column editor")
        .kind_index;

    session
        .dispatch(Command::SelectColumnEditorKindAt(before + 2))
        .await?;
    assert_eq!(
        session
            .state()
            .column_editor
            .expect("column editor")
            .kind_index,
        before + 2
    );
    assert!(!session.state().can_undo, "kind selection records nothing");

    // Out-of-range taps are ignored.
    session
        .dispatch(Command::SelectColumnEditorKindAt(usize::MAX))
        .await?;
    assert_eq!(
        session
            .state()
            .column_editor
            .expect("column editor")
            .kind_index,
        before + 2
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_runs_the_selected_palette_command() -> Result<()> {
    let session = opened_session().await?;
    let rows = session.state().cells.len();

    session.dispatch(Command::BeginCommandPalette).await?;
    assert_eq!(session.state().input_mode(), InputMode::CommandPalette);
    session
        .dispatch(Command::InsertText("add row".to_string()))
        .await?;
    let state = session.state();
    let palette = state.command_palette.expect("palette open");
    assert_eq!(
        palette.selected_entry().map(|entry| entry.id),
        Some("row.add")
    );

    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert_eq!(state.cells.len(), rows + 1);
    Ok(())
}

#[tokio::test]
async fn dispatch_cancels_the_palette_without_running_anything() -> Result<()> {
    let session = opened_session().await?;
    let tables = session.state().tables.len();

    session.dispatch(Command::BeginCommandPalette).await?;
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().command_palette.is_none());
    assert_eq!(session.state().tables.len(), tables);
    Ok(())
}

#[tokio::test]
async fn dispatch_routes_cancel_by_mode() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::BeginRename).await?;
    assert!(session.state().renaming);
    session.dispatch(Command::Cancel).await?;
    assert!(!session.state().renaming);

    session.dispatch(Command::BeginImportCsv).await?;
    assert!(session.state().path_prompt.is_some());
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().path_prompt.is_none());

    session.dispatch(Command::StartEdit).await?;
    assert!(session.state().editing);
    session.dispatch(Command::Cancel).await?;
    assert!(!session.state().editing);
    Ok(())
}

#[tokio::test]
async fn dispatch_delete_table_is_immediate_and_undoable() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::CreateTable).await?;
    assert_eq!(session.state().tables.len(), 2);

    session.dispatch(Command::DeleteTable).await?;
    assert_eq!(session.state().tables.len(), 1);

    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().tables.len(), 2);
    Ok(())
}

#[test]
fn key_helpers_expose_typed_text() {
    assert_eq!(Key::char('a'), Key::Text("a".to_string()));
    assert_eq!(Key::text("ab").typed(), Some("ab"));
    assert_eq!(Key::Enter.typed(), None);
}

#[test]
fn palette_mode_maps_navigation_text_and_commit() {
    let state = crate::session::SpreadsheetState {
        command_palette: Some(crate::command::CommandPalette::open(
            &crate::session::SpreadsheetState::default(),
        )),
        ..Default::default()
    };

    assert_eq!(
        command_for_key(&state, &Key::Up),
        Some(Command::MovePaletteSelection(-1))
    );
    assert_eq!(
        command_for_key(&state, &Key::Down),
        Some(Command::MovePaletteSelection(1))
    );
    assert_eq!(
        command_for_key(&state, &Key::text("csv")),
        Some(Command::InsertText("csv".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(
        command_for_key(&state, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
    // Navigation keys that are not palette bindings stay inert.
    assert_eq!(command_for_key(&state, &Key::Left), None);
    assert_eq!(command_for_key(&state, &Key::Tab), None);
}

#[tokio::test]
async fn dispatch_edits_the_palette_query_and_selection() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::BeginCommandPalette).await?;

    session
        .dispatch(Command::InsertText("csv".to_string()))
        .await?;
    session
        .dispatch(Command::InsertText("x".to_string()))
        .await?;
    session.dispatch(Command::Backspace).await?;
    let palette = session.state().command_palette.expect("palette open");
    assert_eq!(palette.query, "csv");
    assert_eq!(
        palette.selected_entry().map(|entry| entry.id),
        Some("table.import-csv")
    );

    session.dispatch(Command::MovePaletteSelection(1)).await?;
    assert_eq!(
        session
            .state()
            .command_palette
            .expect("palette open")
            .selected_entry()
            .map(|entry| entry.id),
        Some("table.export-csv")
    );
    session.dispatch(Command::MovePaletteSelection(-1)).await?;
    assert_eq!(
        session
            .state()
            .command_palette
            .expect("palette open")
            .selected_entry()
            .map(|entry| entry.id),
        Some("table.import-csv")
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_routes_text_into_every_draft_mode() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::BeginRename).await?;
    session
        .dispatch(Command::InsertText("X".to_string()))
        .await?;
    assert!(session.state().rename_draft.ends_with('X'));
    session.dispatch(Command::Backspace).await?;
    assert!(!session.state().rename_draft.ends_with('X'));
    session.dispatch(Command::Cancel).await?;

    session.dispatch(Command::BeginImportCsv).await?;
    session
        .dispatch(Command::InsertText("a.csv".to_string()))
        .await?;
    assert_eq!(session.state().path_draft, "a.csv");
    session.dispatch(Command::Backspace).await?;
    assert_eq!(session.state().path_draft, "a.cs");
    session.set_path_draft("/tmp/leads.csv");
    assert_eq!(session.state().path_prompt, Some(PathPrompt::ImportCsv));
    assert_eq!(session.state().path_draft, "/tmp/leads.csv");
    session.dispatch(Command::Cancel).await?;

    session.dispatch(Command::BeginColumnEditor).await?;
    session
        .dispatch(Command::InsertText("Z".to_string()))
        .await?;
    assert!(
        session
            .state()
            .column_editor
            .expect("column editor")
            .name
            .ends_with('Z')
    );
    session.dispatch(Command::CycleColumnKind(1)).await?;
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().column_editor.is_none());

    session.dispatch(Command::BeginFilter).await?;
    session
        .dispatch(Command::InsertText("9".to_string()))
        .await?;
    assert_eq!(
        session.state().filter_draft.expect("filter draft").text,
        "9"
    );
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().filter_draft.is_none());

    session.dispatch(Command::BeginTagFilter).await?;
    session
        .dispatch(Command::InsertText("#sales".to_string()))
        .await?;
    assert_eq!(session.state().tag_filter_draft, "#sales");
    session.dispatch(Command::Cancel).await?;
    assert!(!session.state().tag_filter_editing);
    Ok(())
}

#[tokio::test]
async fn dispatch_switches_tables_adds_a_column_and_saves() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::CreateTable).await?;
    let second = session.state().table_id.expect("second table");

    session.dispatch(Command::SelectAdjacentTable(-1)).await?;
    assert_ne!(session.state().table_id, Some(second));
    session.dispatch(Command::SelectAdjacentTable(1)).await?;
    assert_eq!(session.state().table_id, Some(second));

    let columns = session.state().cells[0].len();
    session.dispatch(Command::AddColumn).await?;
    assert_eq!(session.state().cells[0].len(), columns + 1);

    session.dispatch(Command::Save).await?;
    assert_eq!(session.state().status, "saved");
    Ok(())
}

#[tokio::test]
async fn dispatch_commits_filter_and_tag_filter_drafts() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::BeginFilter).await?;
    session
        .dispatch(Command::InsertText("9".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert_eq!(state.filters.len(), 1);
    assert!(state.row_order.is_empty());

    session.dispatch(Command::BeginTagFilter).await?;
    session
        .dispatch(Command::InsertText("#sales".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    assert_eq!(session.state().tag_filter, Some("sales".to_string()));
    Ok(())
}

#[tokio::test]
async fn dispatch_clears_an_active_tag_filter() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::BeginTagFilter).await?;
    session
        .dispatch(Command::InsertText("#sales".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    assert_eq!(session.state().tag_filter, Some("sales".to_string()));

    session.dispatch(Command::ClearTagFilter).await?;
    let state = session.state();
    assert_eq!(state.tag_filter, None);
    assert!(state.tag_results.is_empty());
    assert!(!state.tag_filter_editing);
    assert!(state.tag_filter_draft.is_empty());
    assert_eq!(state.status, "ready");
    Ok(())
}

#[tokio::test]
async fn set_tag_filter_draft_replaces_the_draft() -> Result<()> {
    let session = opened_session().await?;
    session.begin_tag_filter();
    session.set_tag_filter_draft("#plan");
    let state = session.state();
    assert!(state.tag_filter_editing);
    assert_eq!(state.tag_filter_draft, "#plan");
    Ok(())
}

#[test]
fn tag_clear_palette_entry_tracks_active_tag_filter() {
    let empty = crate::session::SpreadsheetState::default();
    assert!(
        matching_palette_entries("clear tag", &empty)
            .iter()
            .all(|entry| entry.id != "tag.clear-filter")
    );

    let filtered = crate::session::SpreadsheetState {
        tag_filter: Some("sales".to_string()),
        ..empty
    };
    let ids: Vec<_> = matching_palette_entries("clear tag", &filtered)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert_eq!(ids, vec!["tag.clear-filter"]);
}

#[tokio::test]
async fn dispatch_opens_the_palette_only_from_the_grid() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::StartEdit).await?;
    session.dispatch(Command::BeginCommandPalette).await?;
    assert!(session.state().command_palette.is_none());
    session.dispatch(Command::Cancel).await?;

    session.dispatch(Command::BeginCommandPalette).await?;
    assert!(session.state().command_palette.is_some());
    Ok(())
}

#[tokio::test]
async fn dispatch_delete_table_runs_immediately() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::CreateTable).await?;

    session.dispatch(Command::DeleteTable).await?;
    assert_eq!(session.state().tables.len(), 1);
    Ok(())
}

#[tokio::test]
async fn dispatch_commit_with_no_palette_match_just_closes_it() -> Result<()> {
    let session = opened_session().await?;
    let tables = session.state().tables.len();

    session.dispatch(Command::BeginCommandPalette).await?;
    session
        .dispatch(Command::InsertText("zzz".to_string()))
        .await?;
    assert!(
        session
            .state()
            .command_palette
            .expect("palette open")
            .entries
            .is_empty()
    );

    session.dispatch(Command::Commit).await?;
    assert!(session.state().command_palette.is_none());
    assert_eq!(session.state().tables.len(), tables);
    Ok(())
}

#[test]
fn command_step_keys_route_text_navigation_commit_and_cancel() {
    let state = crate::session::SpreadsheetState {
        tables: vec![crate::backend::TableSummary {
            id: crate::table::TableId::new(1),
            name: "Sheet1".to_string(),
        }],
        command_step: crate::command::multi_step_flow(
            "table.switch",
            &crate::session::SpreadsheetState {
                tables: vec![crate::backend::TableSummary {
                    id: crate::table::TableId::new(1),
                    name: "Sheet1".to_string(),
                }],
                ..Default::default()
            },
        ),
        ..Default::default()
    };
    assert_eq!(state.input_mode(), InputMode::CommandStep);
    assert_eq!(
        command_for_key(&state, &Key::Down),
        Some(Command::MoveCommandStepSelection(1))
    );
    assert_eq!(
        command_for_key(&state, &Key::Up),
        Some(Command::MoveCommandStepSelection(-1))
    );
    assert_eq!(
        command_for_key(&state, &Key::text("ab")),
        Some(Command::InsertText("ab".to_string()))
    );
    assert_eq!(
        command_for_key(&state, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(
        command_for_key(&state, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(command_for_key(&state, &Key::Enter), Some(Command::Commit));
    assert_eq!(command_for_key(&state, &Key::Escape), Some(Command::Cancel));
    assert_eq!(command_for_key(&state, &Key::Left), None);
}

#[tokio::test]
async fn multi_step_new_named_table_asks_then_creates() -> Result<()> {
    let session = opened_session().await?;
    let tables = session.state().tables.len();

    session
        .dispatch(Command::BeginMultiStep("table.new-named"))
        .await?;
    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::CommandStep);
    let step = state.command_step.expect("step open");
    assert!(step.free_text);
    assert_eq!(step.prompt, "Table name");

    session
        .dispatch(Command::InsertText("Budget".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;

    let state = session.state();
    assert!(state.command_step.is_none());
    assert_eq!(state.tables.len(), tables + 1);
    assert_eq!(state.active_table_name(), "Budget");
    Ok(())
}

#[tokio::test]
async fn multi_step_blank_answer_keeps_the_step_open() -> Result<()> {
    let session = opened_session().await?;
    session
        .dispatch(Command::BeginMultiStep("table.new-named"))
        .await?;

    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert!(state.command_step.is_some());
    assert_eq!(state.status, "error: enter a value");

    session.dispatch(Command::Cancel).await?;
    assert!(session.state().command_step.is_none());
    Ok(())
}

#[tokio::test]
async fn multi_step_switch_table_picks_from_options() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::CreateTable).await?;
    let second = session.state().table_id.expect("second table");
    session.dispatch(Command::SelectAdjacentTable(-1)).await?;
    assert_ne!(session.state().table_id, Some(second));

    session
        .dispatch(Command::BeginMultiStep("table.switch"))
        .await?;
    session.select_command_step_option(1);
    session.dispatch(Command::Commit).await?;

    let state = session.state();
    assert!(state.command_step.is_none());
    assert_eq!(state.table_id, Some(second));
    Ok(())
}

#[tokio::test]
async fn multi_step_export_asks_table_then_path() -> Result<()> {
    let session = opened_session().await?;
    let path = std::env::temp_dir().join(format!("sheetah-step-export-{}.csv", std::process::id()));
    let _ = std::fs::remove_file(&path);

    session
        .dispatch(Command::BeginMultiStep("table.export"))
        .await?;
    session.dispatch(Command::Commit).await?;
    // The second step asks for the destination path.
    let step = session.state().command_step.expect("path step");
    assert!(step.free_text);
    assert_eq!(step.prompt, "Export path");
    assert_eq!(step.answers.len(), 1);

    session
        .dispatch(Command::InsertText(path.display().to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;

    let state = session.state();
    assert!(state.command_step.is_none());
    assert_eq!(state.status, "saved");
    assert!(path.exists(), "exported file at {}", path.display());
    let text = std::fs::read_to_string(&path).expect("read exported csv");
    assert!(text.contains(','), "csv content: {text:?}");
    std::fs::remove_file(&path).expect("remove exported csv");
    Ok(())
}

#[tokio::test]
async fn palette_selection_can_start_a_multi_step_flow() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::CreateTable).await?;

    session.dispatch(Command::BeginCommandPalette).await?;
    session
        .dispatch(Command::InsertText("switch table".to_string()))
        .await?;
    let entry = session
        .state()
        .command_palette
        .expect("palette open")
        .selected_entry()
        .expect("switch entry")
        .clone();
    assert_eq!(entry.id, "table.switch");

    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::CommandStep);
    assert_eq!(
        state.command_step.expect("step open").flow_id,
        "table.switch"
    );
    session.dispatch(Command::Cancel).await?;
    assert!(session.state().command_step.is_none());
    Ok(())
}

async fn set_cell_via_dispatch(
    session: &SpreadsheetSession,
    column: u32,
    row: u32,
    text: &str,
) -> Result<()> {
    let (current_column, current_row) = {
        let state = session.state();
        (state.selected_column(), state.selected_row())
    };
    session
        .dispatch(Command::MoveSelection {
            columns: column as i32 - current_column as i32,
            rows: row as i32 - current_row as i32,
        })
        .await?;
    session.dispatch(Command::StartEdit).await?;
    for _ in 0..16 {
        session.dispatch(Command::Backspace).await?;
    }
    session
        .dispatch(Command::InsertText(text.to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    Ok(())
}

#[tokio::test]
async fn cell_search_finds_literal_and_regex_matches_and_selects_first() -> Result<()> {
    let session = opened_session().await?;
    set_cell_via_dispatch(&session, 0, 0, "42").await?;
    set_cell_via_dispatch(&session, 1, 0, "1234").await?;

    let hits = session.search_cells("42");
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].column, hits[0].row), (0, 0));
    assert!(session.state().is_selected(0, 0));
    assert_eq!(session.state().status, "search: 1 match(es)");

    let hits = session.search_cells("/12.4/");
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].column, hits[0].row), (1, 0));
    assert!(session.state().is_selected(1, 0));

    // Editing the cell away invalidates the maintained index.
    set_cell_via_dispatch(&session, 1, 0, "9999").await?;
    assert!(session.search_cells("/12.4/").is_empty());
    assert_eq!(session.state().status, "search: no matches");

    // An invalid regex reports an error and matches nothing.
    assert!(session.search_cells("/([/").is_empty());
    assert!(session.state().status.starts_with("error: invalid regex"));
    Ok(())
}

#[tokio::test]
async fn multi_step_search_flow_selects_the_first_hit() -> Result<()> {
    let session = opened_session().await?;
    set_cell_via_dispatch(&session, 2, 1, "424242").await?;

    session
        .dispatch(Command::BeginMultiStep("table.search"))
        .await?;
    session
        .dispatch(Command::InsertText("424242".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;

    let state = session.state();
    assert!(state.command_step.is_none());
    assert_eq!(state.cell_search_hits.len(), 1);
    assert!(state.is_selected(2, 1));
    Ok(())
}

#[tokio::test]
async fn replace_session_replace_all_replaces_values_and_is_undoable() -> Result<()> {
    let session = opened_session().await?;
    set_cell_via_dispatch(&session, 0, 0, "12").await?;
    set_cell_via_dispatch(&session, 1, 0, "120").await?;

    session.dispatch(Command::BeginReplace).await?;
    session
        .dispatch(Command::ReplaceSetQuery("12".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetReplacement("99".to_string()))
        .await?;
    session.dispatch(Command::ReplaceAll).await?;

    let state = session.state();
    assert_eq!(state.cells[0][0], "99");
    assert_eq!(state.cells[0][1], "990");

    session.dispatch(Command::Undo).await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "12");
    assert_eq!(state.cells[0][1], "120");
    Ok(())
}

#[tokio::test]
async fn replace_current_is_undoable_and_advances() -> Result<()> {
    let session = opened_session().await?;
    set_cell_via_dispatch(&session, 0, 0, "11").await?;
    set_cell_via_dispatch(&session, 1, 0, "11").await?;

    session.dispatch(Command::BeginReplace).await?;
    session
        .dispatch(Command::ReplaceSetQuery("11".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetReplacement("22".to_string()))
        .await?;
    session.dispatch(Command::ReplaceFindNext).await?;
    session.dispatch(Command::ReplaceCurrent).await?;

    let state = session.state();
    assert_eq!(state.cells[0][0], "22");
    assert_eq!(state.cells[0][1], "11");
    let replace = state.replace.as_ref().expect("replace session");
    assert_eq!(
        replace.current.as_ref().map(|h| (h.column, h.row)),
        Some((1, 0))
    );

    session.dispatch(Command::Undo).await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "11");
    assert_eq!(state.cells[0][1], "11");
    Ok(())
}

#[tokio::test]
async fn replace_modes_values_formulas_both() -> Result<()> {
    let session = opened_session().await?;
    // A1 value cell "5", B1 formula "=A1+1" (displays 6)
    set_cell_via_dispatch(&session, 0, 0, "5").await?;
    set_cell_via_dispatch(&session, 1, 0, "=A1+1").await?;

    session.dispatch(Command::BeginReplace).await?;
    session
        .dispatch(Command::ReplaceSetQuery("5".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetReplacement("7".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetMode(crate::command::ReplaceMode::Values))
        .await?;
    session.dispatch(Command::ReplaceAll).await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "7");
    // formula source untouched by Values mode; value recalculated (7+1=8)
    assert_eq!(
        state.formulas.get(&(1, 0)).map(String::as_str),
        Some("=A1+1")
    );
    assert_eq!(state.cells[0][1], "8");

    // Formulas mode replaces inside formula source only.
    session
        .dispatch(Command::ReplaceSetQuery("A1".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetReplacement("A2".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetMode(
            crate::command::ReplaceMode::Formulas,
        ))
        .await?;
    session.dispatch(Command::ReplaceAll).await?;
    let state = session.state();
    assert_eq!(
        state.formulas.get(&(1, 0)).map(String::as_str),
        Some("=A2+1")
    );
    // A1 value remains 7 (Formulas mode didn't touch value cells)
    assert_eq!(state.cells[0][0], "7");

    // Both mode can replace in value cells (and would also match formula sources).
    session
        .dispatch(Command::ReplaceSetQuery("7".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetReplacement("9".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetMode(crate::command::ReplaceMode::Both))
        .await?;
    session.dispatch(Command::ReplaceAll).await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "9");
    Ok(())
}

#[tokio::test]
async fn replace_scope_next_steps_and_table_replaces_all() -> Result<()> {
    let session = opened_session().await?;
    set_cell_via_dispatch(&session, 0, 0, "5").await?;
    set_cell_via_dispatch(&session, 1, 0, "5").await?;
    set_cell_via_dispatch(&session, 0, 1, "5").await?;

    session.dispatch(Command::BeginReplace).await?;
    session
        .dispatch(Command::ReplaceSetQuery("5".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetReplacement("9".to_string()))
        .await?;
    // Default scope is Next.
    let state = session.state();
    let replace = state.replace.as_ref().expect("replace session");
    assert_eq!(replace.scope, crate::command::ReplaceScope::Next);
    assert_eq!(replace.match_count, 3);

    // Next-scope stepping: find/select advances one match at a time.
    session.dispatch(Command::ReplaceFindNext).await?;
    let state = session.state();
    let replace = state.replace.as_ref().expect("replace");
    assert_eq!(
        replace.current.as_ref().map(|h| (h.column, h.row)),
        Some((0, 0))
    );
    session.dispatch(Command::ReplaceFindNext).await?;
    let state = session.state();
    let replace = state.replace.as_ref().expect("replace");
    assert_eq!(
        replace.current.as_ref().map(|h| (h.column, h.row)),
        Some((1, 0))
    );

    // Table scope still targets the active table; ReplaceAll replaces every match.
    session
        .dispatch(Command::ReplaceSetScope(
            crate::command::ReplaceScope::Table,
        ))
        .await?;
    session.dispatch(Command::ReplaceAll).await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "9");
    assert_eq!(state.cells[0][1], "9");
    assert_eq!(state.cells[1][0], "9");
    let replace = state.replace.as_ref().expect("replace");
    assert_eq!(replace.scope, crate::command::ReplaceScope::Table);
    assert_eq!(replace.match_count, 0);
    Ok(())
}

#[tokio::test]
async fn replace_capture_group_toggle_controls_expansion() -> Result<()> {
    let session = opened_session().await?;
    set_cell_via_dispatch(&session, 0, 0, "12").await?;
    set_cell_via_dispatch(&session, 1, 0, "34").await?;

    session.dispatch(Command::BeginReplace).await?;
    let state = session.state();
    assert!(
        state
            .replace
            .as_ref()
            .expect("replace")
            .regex_capture_groups
    );

    // Regex query (/.../) with capture group expansion enabled.
    session
        .dispatch(Command::ReplaceSetQuery("/(1)(2)/".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetReplacement("$2$1".to_string()))
        .await?;
    session.dispatch(Command::ReplaceFindNext).await?;
    session.dispatch(Command::ReplaceCurrent).await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "21");

    // Toggle capture groups off: $1 is treated literally (not expanded).
    // Expanded would yield "3" (valid number); literal "$1" is invalid for a
    // numeric cell, so the failed apply proves expansion was disabled.
    session
        .dispatch(Command::ReplaceToggleCaptureGroups)
        .await?;
    let state = session.state();
    assert!(
        !state
            .replace
            .as_ref()
            .expect("replace")
            .regex_capture_groups
    );
    session
        .dispatch(Command::ReplaceSetQuery("/(3)(4)/".to_string()))
        .await?;
    session
        .dispatch(Command::ReplaceSetReplacement("$1".to_string()))
        .await?;
    session.dispatch(Command::ReplaceFindNext).await?;
    let err = session.dispatch(Command::ReplaceCurrent).await;
    assert!(
        err.is_err(),
        "literal $1 should fail numeric validation when capture expansion is off"
    );
    let state = session.state();
    assert_eq!(state.cells[0][1], "34");
    Ok(())
}

async fn workspace_session() -> Result<SpreadsheetSession> {
    let mut workspace = crate::workspace::Workspace::new();
    for name in ["alpha", "beta"] {
        workspace
            .create_backend(
                "In Memory (volatile)".to_string(),
                BackendOptions {
                    name: name.to_string(),
                    version: "0".to_string(),
                    relative_path: PathBuf::from(name),
                    connection: None,
                },
            )
            .await?;
    }
    let workspace = Arc::new(RwLock::new(workspace));
    let session = SpreadsheetSession::opened(workspace.read().await.get_backend("alpha")?).await?;
    session.attach_workspace(workspace, None, None);
    session.open().await?;
    Ok(session)
}

fn step_option_index(step: &crate::command::CommandStep, value: &str) -> usize {
    step.filtered_options()
        .iter()
        .position(|option| option.value == value)
        .unwrap_or_else(|| panic!("option {value:?} among {:?}", step.filtered_options()))
}

#[tokio::test]
async fn backend_palette_entries_follow_the_workspace() -> Result<()> {
    let plain = opened_session().await?;
    let ids: Vec<_> = palette_entries(&plain.state())
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(!ids.contains(&"backend.switch"));
    assert!(!ids.contains(&"backend.add"));
    assert!(!ids.contains(&"backend.remove"));
    assert!(!ids.contains(&"table.import-backend"));

    let session = workspace_session().await?;
    let state = session.state();
    assert!(state.workspace_attached);
    assert!(
        state
            .backend_kinds
            .contains(&"In Memory (volatile)".to_string())
    );
    let ids: Vec<_> = palette_entries(&state).into_iter().map(|e| e.id).collect();
    assert!(ids.contains(&"backend.switch"));
    assert!(ids.contains(&"backend.add"));
    assert!(ids.contains(&"backend.remove"));
    assert!(ids.contains(&"table.import-backend"));
    Ok(())
}

#[tokio::test]
async fn backend_switch_flow_changes_the_active_backend() -> Result<()> {
    let session = workspace_session().await?;
    session
        .dispatch(Command::BeginMultiStep("backend.switch"))
        .await?;
    let ix = step_option_index(&session.state().command_step.expect("step"), "beta");
    session.select_command_step_option(ix);
    session.dispatch(Command::Commit).await?;
    assert_eq!(session.active_backend_name().as_deref(), Some("beta"));
    assert!(session.state().command_step.is_none());
    Ok(())
}

#[tokio::test]
async fn backend_add_flow_memory_kind_skips_the_path_step() -> Result<()> {
    let session = workspace_session().await?;
    session
        .dispatch(Command::BeginMultiStep("backend.add"))
        .await?;
    let ix = step_option_index(
        &session.state().command_step.expect("kind step"),
        "In Memory (volatile)",
    );
    session.select_command_step_option(ix);
    session.dispatch(Command::Commit).await?;
    assert_eq!(
        session.state().command_step.expect("name step").prompt,
        "Backend name"
    );
    session
        .dispatch(Command::InsertText("gamma".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert!(state.command_step.is_none());
    assert_eq!(state.backends.len(), 3);
    assert_eq!(session.active_backend_name().as_deref(), Some("gamma"));
    Ok(())
}

#[tokio::test]
async fn backend_remove_flow_confirms_and_switches_away_from_active() -> Result<()> {
    let session = workspace_session().await?;
    session
        .dispatch(Command::BeginMultiStep("backend.remove"))
        .await?;
    let ix = step_option_index(&session.state().command_step.expect("step"), "alpha");
    session.select_command_step_option(ix);
    session.dispatch(Command::Commit).await?;
    let confirm = session.state().command_step.expect("confirm step");
    assert_eq!(confirm.prompt, "Remove this backend?");
    let destroy_ix = step_option_index(&confirm, "destroy");
    session.select_command_step_option(destroy_ix);
    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert_eq!(state.backends.len(), 1);
    assert_eq!(session.active_backend_name().as_deref(), Some("beta"));
    Ok(())
}

#[tokio::test]
async fn theme_flow_records_a_request_for_the_frontend() -> Result<()> {
    let session = opened_session().await?;
    session
        .dispatch(Command::BeginMultiStep("appearance.theme"))
        .await?;
    let ix = step_option_index(
        &session.state().command_step.expect("theme step"),
        "rip-and-tear",
    );
    session.select_command_step_option(ix);
    session.dispatch(Command::Commit).await?;
    let state = session.state();
    assert!(state.command_step.is_none());
    assert_eq!(state.theme_request.as_deref(), Some("rip-and-tear"));
    assert_eq!(state.status, "theme: Rip and Tear");
    // The frontend takes (and clears) the request exactly once.
    assert_eq!(
        session.take_theme_request().as_deref(),
        Some("rip-and-tear")
    );
    assert_eq!(session.take_theme_request(), None);
    Ok(())
}

#[tokio::test]
async fn import_flow_targets_the_chosen_backend() -> Result<()> {
    let session = workspace_session().await?;
    let path = std::env::temp_dir().join(format!("sheetah-import-flow-{}.csv", std::process::id()));
    std::fs::write(&path, "a,b\r\n1,2\r\n").expect("write csv fixture");

    session
        .dispatch(Command::BeginMultiStep("table.import"))
        .await?;
    let ix = step_option_index(&session.state().command_step.expect("step"), "beta");
    session.select_command_step_option(ix);
    session.dispatch(Command::Commit).await?;
    assert_eq!(
        session.state().command_step.expect("path step").prompt,
        "Import path"
    );
    session
        .dispatch(Command::InsertText(path.display().to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;

    let state = session.state();
    assert_eq!(session.active_backend_name().as_deref(), Some("beta"));
    assert_eq!(
        state.tables.len(),
        2,
        "beta gained the imported table: {state:?}"
    );
    std::fs::remove_file(&path).expect("remove csv fixture");
    Ok(())
}

#[tokio::test]
async fn export_flow_reads_a_table_from_another_backend() -> Result<()> {
    let session = workspace_session().await?;
    session
        .dispatch(Command::BeginMultiStep("table.new-named"))
        .await?;
    session
        .dispatch(Command::InsertText("AlphaSaved".to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    session.switch_backend("beta").await?;

    let out = std::env::temp_dir().join(format!("sheetah-export-flow-{}.csv", std::process::id()));
    let _ = std::fs::remove_file(&out);
    session
        .dispatch(Command::BeginMultiStep("table.export"))
        .await?;
    let step = session.state().command_step.expect("choose step");
    let ix = step
        .filtered_options()
        .iter()
        .position(|option| option.label.contains("AlphaSaved"))
        .expect("alpha table option");
    session.select_command_step_option(ix);
    session.dispatch(Command::Commit).await?;
    session
        .dispatch(Command::InsertText(out.display().to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;

    assert_eq!(session.state().status, "saved");
    let text = std::fs::read_to_string(&out).expect("exported csv");
    assert!(text.contains("0,0,0,0"), "seeded grid exported: {text:?}");
    std::fs::remove_file(&out).expect("remove exported csv");
    Ok(())
}

#[tokio::test]
async fn begin_multi_step_is_grid_only_and_unknown_flows_are_noops() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::StartEdit).await?;
    session
        .dispatch(Command::BeginMultiStep("table.new-named"))
        .await?;
    assert!(session.state().command_step.is_none());
    session.dispatch(Command::Cancel).await?;

    session
        .dispatch(Command::BeginMultiStep("no.such-flow"))
        .await?;
    assert!(session.state().command_step.is_none());
    Ok(())
}

async fn rename_table_via_dispatch(session: &SpreadsheetSession, name: &str) -> Result<()> {
    session.dispatch(Command::BeginRename).await?;
    for _ in 0..16 {
        session.dispatch(Command::Backspace).await?;
    }
    session
        .dispatch(Command::InsertText(name.to_string()))
        .await?;
    session.dispatch(Command::Commit).await?;
    Ok(())
}

#[tokio::test]
async fn dispatch_undo_and_redo_restore_and_reapply_a_cell_edit() -> Result<()> {
    let session = opened_session().await?;
    set_cell_via_dispatch(&session, 0, 0, "42").await?;
    assert_eq!(session.state().cells[0][0], "42");
    assert!(session.state().can_undo);
    assert!(!session.state().can_redo);

    session.dispatch(Command::Undo).await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "0", "undo restores the pre-edit value");
    assert_eq!(state.status, "undone");
    assert!(!state.can_undo);
    assert!(state.can_redo);

    session.dispatch(Command::Redo).await?;
    let state = session.state();
    assert_eq!(state.cells[0][0], "42", "redo reapplies the edit");
    assert_eq!(state.status, "redone");
    assert!(state.can_undo);
    assert!(!state.can_redo);
    Ok(())
}

#[tokio::test]
async fn dispatch_undo_and_redo_add_row_and_column() -> Result<()> {
    let session = opened_session().await?;
    let rows = session.state().cells.len();
    let columns = session.state().cells[0].len();

    session.dispatch(Command::AddRow).await?;
    assert_eq!(session.state().cells.len(), rows + 1);
    session.dispatch(Command::Undo).await?;
    assert_eq!(
        session.state().cells.len(),
        rows,
        "undo removes the added row"
    );
    session.dispatch(Command::Redo).await?;
    assert_eq!(
        session.state().cells.len(),
        rows + 1,
        "redo re-adds the row"
    );

    session.dispatch(Command::AddColumn).await?;
    assert_eq!(session.state().cells[0].len(), columns + 1);
    session.dispatch(Command::Undo).await?;
    assert_eq!(
        session.state().cells[0].len(),
        columns,
        "undo removes the added column"
    );
    session.dispatch(Command::Redo).await?;
    assert_eq!(
        session.state().cells[0].len(),
        columns + 1,
        "redo re-adds the column"
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_undo_and_redo_rename_a_table() -> Result<()> {
    let session = opened_session().await?;
    rename_table_via_dispatch(&session, "Budget").await?;
    assert_eq!(session.state().active_table_name(), "Budget");

    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().active_table_name(), "Sheet1");
    session.dispatch(Command::Redo).await?;
    assert_eq!(session.state().active_table_name(), "Budget");
    Ok(())
}

#[tokio::test]
async fn dispatch_undo_delete_table_restores_views_tags_and_cells() -> Result<()> {
    let session = opened_session().await?;
    let deleted = session.state().table_id.expect("seeded table");
    // A second table keeps the delete from reseeding a fresh `Sheet1` in
    // the deleted table's place (which would reuse its id).
    session.create_table().await?;
    session.select_table(deleted).await?;
    set_cell_via_dispatch(&session, 0, 0, "42").await?;
    session
        .set_table_tags(deleted, vec!["sales".to_string()])
        .await?;
    session.create_view("Q3").await?;

    session.dispatch(Command::DeleteTable).await?;
    assert!(
        session
            .state()
            .tables
            .iter()
            .all(|table| table.id != deleted),
        "table is deleted before undo: {:?}",
        session.state().tables
    );

    session.dispatch(Command::Undo).await?;
    let state = session.state();
    assert_eq!(state.status, "undone");
    assert_eq!(state.table_id, Some(deleted), "undo reactivates the table");
    assert_eq!(state.cells[0][0], "42", "undo restores the edited cell");
    assert_eq!(state.selected_table_tags, vec!["sales".to_string()]);
    let view_names: Vec<&str> = state.views.iter().map(|view| view.name.as_str()).collect();
    assert!(
        view_names.contains(&"default") && view_names.contains(&"Q3"),
        "undo restores stored views: {view_names:?}"
    );
    assert_eq!(state.active_view_name(), "Q3");

    session.dispatch(Command::Redo).await?;
    let state = session.state();
    assert_eq!(state.status, "redone");
    assert!(
        state.tables.iter().all(|table| table.id != deleted),
        "redo deletes the table again: {:?}",
        state.tables
    );
    Ok(())
}

#[tokio::test]
async fn dispatch_undo_create_table_removes_it_and_redo_recreates_it() -> Result<()> {
    let session = opened_session().await?;
    let first = session.state().table_id.expect("seeded table");

    session.dispatch(Command::CreateTable).await?;
    assert_eq!(session.state().tables.len(), 2);
    let created = session.state().table_id.expect("created table");
    assert_ne!(created, first);

    session.dispatch(Command::Undo).await?;
    let state = session.state();
    assert_eq!(state.tables.len(), 1, "undo removes the created table");
    assert_eq!(state.table_id, Some(first));

    session.dispatch(Command::Redo).await?;
    let state = session.state();
    assert_eq!(state.tables.len(), 2, "redo creates a table again");
    assert_ne!(state.table_id, Some(first));
    assert_eq!(state.active_table_name(), "Sheet2");
    Ok(())
}

#[tokio::test]
async fn dispatch_undo_and_redo_with_empty_history_are_noop_statuses() -> Result<()> {
    let session = opened_session().await?;
    let cells_before = session.state().cells.clone();

    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().status, "nothing to undo");
    assert_eq!(session.state().cells, cells_before);

    session.dispatch(Command::Redo).await?;
    assert_eq!(session.state().status, "nothing to redo");
    assert_eq!(session.state().cells, cells_before);
    Ok(())
}

#[tokio::test]
async fn failed_edit_is_not_recorded_in_history() -> Result<()> {
    let session = opened_session().await?;
    // The seeded columns are inferred numbers, so text is rejected and the
    // draft stays open; the failed command must leave no history entry.
    set_cell_via_dispatch(&session, 0, 0, "abc").await?;
    let state = session.state();
    assert!(state.status.starts_with("error:"), "got {}", state.status);
    assert!(state.editing, "the invalid draft stays open");
    assert_eq!(state.cells[0][0], "0");
    session.dispatch(Command::Cancel).await?;

    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().status, "nothing to undo");
    assert_eq!(session.state().cells[0][0], "0");
    Ok(())
}

#[tokio::test]
async fn palette_offers_undo_and_redo_only_when_history_allows() -> Result<()> {
    let session = opened_session().await?;
    let ids: Vec<_> = palette_entries(&session.state())
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(!ids.contains(&"edit.undo"));
    assert!(!ids.contains(&"edit.redo"));

    session.dispatch(Command::AddRow).await?;
    let ids: Vec<_> = palette_entries(&session.state())
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(ids.contains(&"edit.undo"), "undo offered after a mutation");
    assert!(!ids.contains(&"edit.redo"));

    session.dispatch(Command::Undo).await?;
    let ids: Vec<_> = palette_entries(&session.state())
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(!ids.contains(&"edit.undo"));
    assert!(ids.contains(&"edit.redo"), "redo offered after an undo");

    // The palette entries dispatch to the same commands.
    let session = opened_session().await?;
    session.dispatch(Command::AddRow).await?;
    let rows = session.state().cells.len();
    session.dispatch(Command::BeginCommandPalette).await?;
    session
        .dispatch(Command::InsertText("undo".to_string()))
        .await?;
    let entry = session
        .state()
        .command_palette
        .expect("palette open")
        .selected_entry()
        .expect("undo entry")
        .clone();
    assert_eq!(entry.id, "edit.undo");
    session.dispatch(Command::Commit).await?;
    assert_eq!(session.state().cells.len(), rows - 1);
    Ok(())
}

#[tokio::test]
async fn undo_after_switching_backends_is_refused_and_clears_history() -> Result<()> {
    let session = workspace_session().await?;
    set_cell_via_dispatch(&session, 0, 0, "42").await?;
    assert_eq!(session.state().cells[0][0], "42");

    // History belongs to the backend (and workspace) it was recorded in:
    // switching away refuses undo instead of writing alpha's restore point
    // into beta.
    session.switch_backend("beta").await?;
    assert_eq!(session.state().cells[0][0], "0");
    session.dispatch(Command::Undo).await?;
    assert_eq!(
        session.state().status,
        "error: cannot undo after switching backend"
    );
    assert_eq!(session.state().cells[0][0], "0", "beta is untouched");

    // The refusal cleared the history, and alpha kept its edit.
    session.switch_backend("alpha").await?;
    assert_eq!(session.state().cells[0][0], "42");
    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().status, "nothing to undo");
    Ok(())
}

#[tokio::test]
async fn dispatch_undo_and_redo_structural_row_and_column_edits() -> Result<()> {
    let session = opened_session().await?;
    let rows = session.state().cells.len();
    let columns = session.state().cells[0].len();

    set_cell_via_dispatch(&session, 0, 0, "21").await?;
    set_cell_via_dispatch(&session, 1, 0, "22").await?;
    session
        .dispatch(Command::SelectCell { row: 0, column: 0 })
        .await?;

    session.dispatch(Command::InsertRowAt).await?;
    assert_eq!(session.state().cells.len(), rows + 1);
    assert_eq!(session.state().cells[0][0], "", "inserted row is blank");
    assert_eq!(session.state().cells[1][0], "21");
    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().cells.len(), rows);
    assert_eq!(
        session.state().cells[0][0],
        "21",
        "undo removes inserted row"
    );
    session.dispatch(Command::Redo).await?;
    assert_eq!(session.state().cells.len(), rows + 1);

    session
        .dispatch(Command::SelectCell { row: 0, column: 0 })
        .await?;
    session.dispatch(Command::DeleteRow).await?;
    assert_eq!(session.state().cells.len(), rows);
    assert_eq!(session.state().cells[0][0], "21", "deleted selected row");
    session.dispatch(Command::Undo).await?;
    assert_eq!(
        session.state().cells.len(),
        rows + 1,
        "undo restores deleted row"
    );
    assert_eq!(session.state().cells[1][0], "21");
    session.dispatch(Command::Redo).await?;
    assert_eq!(session.state().cells.len(), rows);

    session
        .dispatch(Command::SelectCell { row: 0, column: 0 })
        .await?;
    session.dispatch(Command::InsertColumnAt).await?;
    assert_eq!(session.state().cells[0].len(), columns + 1);
    session.dispatch(Command::Undo).await?;
    assert_eq!(session.state().cells[0].len(), columns);
    session.dispatch(Command::Redo).await?;
    assert_eq!(session.state().cells[0].len(), columns + 1);

    let before_move = session.state().cells.clone();
    session
        .dispatch(Command::SelectCell { row: 0, column: 0 })
        .await?;
    session.dispatch(Command::MoveColumn(1)).await?;
    assert_ne!(
        session.state().cells,
        before_move,
        "move column changes layout"
    );
    session.dispatch(Command::Undo).await?;
    assert_eq!(
        session.state().cells,
        before_move,
        "undo restores column order"
    );
    session.dispatch(Command::Redo).await?;
    assert_ne!(session.state().cells, before_move);

    let before_delete_col = session.state().cells.clone();
    session
        .dispatch(Command::SelectCell { row: 0, column: 0 })
        .await?;
    session.dispatch(Command::DeleteColumn).await?;
    assert_eq!(session.state().cells[0].len(), columns);
    session.dispatch(Command::Undo).await?;
    assert_eq!(
        session.state().cells,
        before_delete_col,
        "undo restores deleted column"
    );
    session.dispatch(Command::Redo).await?;
    assert_eq!(session.state().cells[0].len(), columns);
    Ok(())
}

#[tokio::test]
async fn select_palette_entry_ignores_out_of_range_indices() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::BeginCommandPalette).await?;

    session.select_palette_entry(1);
    assert_eq!(
        session.state().command_palette.expect("palette").selected,
        1
    );
    session.select_palette_entry(999);
    assert_eq!(
        session.state().command_palette.expect("palette").selected,
        1
    );
    Ok(())
}

#[tokio::test]
async fn delete_forward_is_noop_in_end_only_drafts() -> Result<()> {
    let session = opened_session().await?;

    session.dispatch(Command::StartEdit).await?;
    // The draft is seeded with the displayed cell value ("0"); replace it with a known value.
    session.dispatch(Command::Backspace).await?;
    session
        .dispatch(Command::InsertText("ab".to_string()))
        .await?;
    session.dispatch(Command::DeleteForward).await?;
    assert_eq!(session.state().draft, "ab");
    session.dispatch(Command::Backspace).await?;
    assert_eq!(session.state().draft, "a");
    session.dispatch(Command::Cancel).await?;

    session.dispatch(Command::BeginRename).await?;
    let before = session.state().rename_draft.clone();
    session
        .dispatch(Command::InsertText("T".to_string()))
        .await?;
    let expected = format!("{before}T");
    session.dispatch(Command::DeleteForward).await?;
    assert_eq!(session.state().rename_draft, expected);
    session.dispatch(Command::Cancel).await?;
    Ok(())
}

#[test]
fn grid_mode_does_not_map_delete_or_backspace_key() {
    let state = crate::session::SpreadsheetState::default();
    assert_eq!(command_for_key(&state, &Key::Delete), None);
    assert_eq!(command_for_key(&state, &Key::Backspace), None);
}

#[test]
fn critical_keys_route_through_model_resolution() {
    use crate::settings::{KeyModifiers, Keybindings};

    let settings = Keybindings::default();
    let no_mods = KeyModifiers::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..no_mods
    };
    let shift = KeyModifiers {
        shift: true,
        ..no_mods
    };
    let alt = KeyModifiers {
        alt: true,
        ..no_mods
    };

    let grid = crate::session::SpreadsheetState::default();
    // Plain keys route through command_for_key.
    assert_eq!(
        command_for_key(&grid, &Key::Enter),
        Some(Command::StartEdit)
    );
    assert_eq!(command_for_key(&grid, &Key::Tab), None);
    assert_eq!(command_for_key(&grid, &Key::Delete), None);
    assert_eq!(command_for_key(&grid, &Key::Backspace), None);

    // Modified Enter: resolved by the model keybinding layer (no default binding = None),
    // not handled ad hoc in frontends.
    assert_eq!(
        settings.command_for(&grid, &Key::Enter, no_mods),
        Some(Command::StartEdit)
    );
    assert_eq!(settings.command_for(&grid, &Key::Enter, ctrl), None);
    assert_eq!(settings.command_for(&grid, &Key::Enter, shift), None);
    assert_eq!(settings.command_for(&grid, &Key::Enter, alt), None);

    // Draft/text-input modes.
    let editing = crate::session::SpreadsheetState {
        editing: true,
        ..Default::default()
    };
    assert_eq!(
        command_for_key(&editing, &Key::Enter),
        Some(Command::Commit)
    );
    assert_eq!(
        command_for_key(&editing, &Key::Backspace),
        Some(Command::Backspace)
    );
    assert_eq!(
        command_for_key(&editing, &Key::Delete),
        Some(Command::DeleteForward)
    );
    assert_eq!(command_for_key(&editing, &Key::Tab), None);

    // Shift+Enter falls through to normal key resolution in draft modes.
    assert_eq!(
        settings.command_for(&editing, &Key::Enter, shift),
        Some(Command::Commit)
    );
    // Ctrl/Alt+Enter are explicit model decisions in draft modes (currently no command).
    assert_eq!(settings.command_for(&editing, &Key::Enter, ctrl), None);
    assert_eq!(settings.command_for(&editing, &Key::Enter, alt), None);
}

#[test]
fn key_script_grid_default_trace_is_stable() {
    let state = crate::session::SpreadsheetState::default();
    let script = vec![
        (
            Key::Left,
            Some(Command::MoveSelection {
                columns: -1,
                rows: 0,
            }),
        ),
        (
            Key::Right,
            Some(Command::MoveSelection {
                columns: 1,
                rows: 0,
            }),
        ),
        (
            Key::Up,
            Some(Command::MoveSelection {
                columns: 0,
                rows: -1,
            }),
        ),
        (
            Key::Down,
            Some(Command::MoveSelection {
                columns: 0,
                rows: 1,
            }),
        ),
        (Key::Enter, Some(Command::StartEdit)),
        (Key::char('e'), Some(Command::BeginColumnEditor)),
        (Key::char('o'), Some(Command::CycleSort)),
        (Key::char('/'), Some(Command::BeginFilter)),
        (Key::char(':'), Some(Command::BeginCommandPalette)),
        (Key::char('s'), Some(Command::Save)),
        (Key::char('q'), Some(Command::Quit)),
        (Key::char('n'), Some(Command::CreateTable)),
        (Key::char('r'), Some(Command::BeginRename)),
        (Key::char('d'), Some(Command::DeleteTable)),
        (Key::char('a'), Some(Command::AddRow)),
        (Key::char('c'), Some(Command::AddColumn)),
        (Key::char(']'), Some(Command::SelectAdjacentTable(1))),
        (Key::char('['), Some(Command::SelectAdjacentTable(-1))),
        (Key::char('v'), Some(Command::SelectAdjacentView(1))),
        (Key::char('x'), Some(Command::DeleteRow)),
        (Key::char('X'), Some(Command::DeleteColumn)),
        (Key::char('A'), Some(Command::InsertRowAt)),
        (Key::char('C'), Some(Command::InsertColumnAt)),
        (Key::char('<'), Some(Command::MoveColumn(-1))),
        (Key::char('>'), Some(Command::MoveColumn(1))),
    ];
    let actual: Vec<Option<Command>> = script
        .iter()
        .map(|(key, _)| command_for_key(&state, key))
        .collect();
    let expected: Vec<Option<Command>> = script.into_iter().map(|(_, cmd)| cmd).collect();
    assert_eq!(actual, expected);
}

#[test]
fn shortcut_reference_reflects_active_keybindings() {
    let mut keybindings = crate::settings::Keybindings::default();
    let rows = crate::command::shortcut_reference(&keybindings);
    assert!(rows.iter().any(|row| {
        row.scope == "grid"
            && row.action == "Save"
            && row.chord == "s"
            && row.command_id == Some("file.save")
    }));
    assert!(
        rows.iter()
            .any(|row| { row.scope == "grid" && row.action == "Undo" && row.chord == "ctrl+z" })
    );
    assert!(rows.iter().any(|row| {
        row.scope == "notes"
            && row.action == "Quick switch"
            && row.chord == "ctrl+p"
            && row.command_id == Some("notes.quick_switch")
    }));
    // Only remappable/default bindings are listed (no fixed/unmappable keys).
    assert!(!rows.iter().any(|row| row.action == "Move up"));
    assert!(!rows.iter().any(|row| row.action == "Move left (vim)"));

    // Active keymap override is reflected.
    keybindings.grid.save = crate::settings::KeyChord::ctrl("s");
    keybindings.vim_mode = true;
    let rows = crate::command::shortcut_reference(&keybindings);
    assert!(
        rows.iter()
            .any(|row| row.action == "Save" && row.chord == "ctrl+s")
    );
    // Vim fallback keys are not remappable bindings.
    assert!(!rows.iter().any(|row| row.action == "Move left (vim)"));
}

#[test]
fn random_palette_entries_are_contextual() {
    let empty = crate::session::SpreadsheetState::default();
    let ids: Vec<_> = palette_entries(&empty)
        .into_iter()
        .map(|entry| entry.id)
        .collect();
    assert!(ids.contains(&"file.random"));
    assert!(!ids.contains(&"table.random"));

    let two_tables = crate::session::SpreadsheetState {
        table_id: Some(crate::table::TableId::new(1)),
        selected: crate::editor::Pos {
            column: crate::editor::Index::new(0),
            row: crate::editor::Index::new(0),
        },
        tables: vec![
            crate::backend::TableSummary {
                id: crate::table::TableId::new(1),
                name: "A".to_string(),
            },
            crate::backend::TableSummary {
                id: crate::table::TableId::new(2),
                name: "B".to_string(),
            },
        ],
        ..crate::session::SpreadsheetState::default()
    };
    let entries = palette_entries(&two_tables);
    let random_table = entries
        .iter()
        .find(|entry| entry.id == "table.random")
        .expect("table.random present");
    assert_eq!(random_table.label, "Random table");
    assert_eq!(
        random_table.command,
        Command::RandomTable {
            exclude: Vec::new()
        }
    );
    let random_file = entries
        .iter()
        .find(|entry| entry.id == "file.random")
        .expect("file.random present");
    assert_eq!(random_file.label, "Random file");
    assert_eq!(
        random_file.command,
        Command::RandomFile {
            exclude: Vec::new()
        }
    );
}

#[tokio::test]
async fn shortcut_reference_command_opens_palette_shortcuts_view() -> Result<()> {
    let session = opened_session().await?;
    session.dispatch(Command::ShowShortcutReference).await?;
    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::CommandPalette);
    let palette = state.command_palette.expect("palette open");
    assert_eq!(palette.view, crate::command::PaletteView::Shortcuts);
    assert!(palette.shortcuts.iter().any(|row| row.action == "Save"));
    assert!(
        palette
            .shortcuts
            .iter()
            .any(|row| row.action == "Quick switch")
    );

    session
        .dispatch(Command::InsertText("quick".to_string()))
        .await?;
    let state = session.state();
    let palette = state.command_palette.expect("palette open");
    assert!(!palette.shortcuts.is_empty());
    assert!(
        palette
            .shortcuts
            .iter()
            .any(|row| row.action == "Quick switch")
    );

    session.dispatch(Command::Cancel).await?;
    let state = session.state();
    assert_eq!(state.input_mode(), InputMode::Grid);
    assert!(state.command_palette.is_none());
    Ok(())
}
#[tokio::test]
async fn command_palette_offers_keyboard_shortcuts() -> Result<()> {
    let session = opened_session().await?;
    let entries = crate::command::palette_entries(&session.state());
    assert!(entries.iter().any(|entry| entry.id == "app.shortcuts"));
    Ok(())
}
