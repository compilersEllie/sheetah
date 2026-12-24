mod cli;
mod frontend;
mod theme;
mod ui;

use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use sheetah_model::frontend::{
    AnyNoteStore, AppearanceSettings, Command, CommandOutcome, InputMode, Key,
    KeyModifiers as ChordModifiers, NodeId, NotesInputMode, Settings, SpreadsheetSession,
    ThemePalette, TreeView, WorkspaceSession, is_markdown_path,
};
#[cfg(test)]
use sheetah_model::frontend::{NotesSession, WorkspaceTree};
use std::{error::Error, io, path::PathBuf};

/// Which top-level tab the terminal shows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum View {
    Tables,
    Notes,
}

/// Which pane in the tables tab receives keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pane {
    Tree,
    Grid,
}

#[derive(Clone, Debug)]
struct TreePrompt {
    kind: TreePromptKind,
    draft: String,
}

#[derive(Clone, Debug)]
enum TreePromptKind {
    CreateDir { parent: NodeId },
    Rename { node: NodeId },
    Link { from: NodeId },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NotesTrashConfirm {
    PurgeSelected,
    PurgeAll,
}

struct App {
    view: View,
    pane: Pane,
    workspace: WorkspaceSession<AnyNoteStore>,
    /// Workspace directory the notes session is currently rooted in.
    workspace_dir: Option<PathBuf>,
    /// Active note-store choice (respected when re-rooting notes).
    note_store_kind: sheetah_model::frontend::NoteStoreKind,
    /// Control channel for the vault watcher thread (re-watch on switch).
    vault_watch: Option<std::sync::mpsc::Sender<WatchCommand>>,
    notes_scroll: u16,
    /// Vim-mode `g` prefix pending in the notes list (`gg`/`gf` sequences).
    notes_pending_g: bool,
    /// Pending destructive trash confirmation in notes view.
    #[allow(dead_code)]
    notes_trash_confirm: Option<NotesTrashConfirm>,
    /// Table trash panel state.
    show_table_trash: bool,
    table_trash: Vec<sheetah_model::frontend::TrashedTable>,
    table_trash_selected: usize,
    table_trash_confirm: Option<NotesTrashConfirm>,
    tree_view: TreeView,
    /// Inline tree CRUD/link prompt (workspace pane).
    tree_prompt: Option<TreePrompt>,
    /// Truecolor palette from the shared theme, loaded from settings.
    palette: theme::Palette,
    /// Resolved UI locale tag (e.g. `en`, `pt-BR`).
    locale: String,
    /// Uid of the selected note as last recorded in the global settings
    /// (`notes.last_opened`); selection changes are recorded when they differ.
    last_recorded_note: Option<String>,
}

/// Events driving the interactive loop: terminal input and debounced
/// vault-change ticks from the file watcher thread. Neither blocks the loop:
/// the watcher runs on its own thread and only sends coalesced ticks.
enum AppEvent {
    Term(Event),
    VaultChanged,
}

/// Commands understood by the vault watcher thread.
enum WatchCommand {
    Watch(std::path::PathBuf),
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Global flags may lead in any order before the subcommand.
    let mut workspace = None;
    let mut vault = None;
    let mut args = args;
    loop {
        let (split, rest) = cli::split_workspace_flag(&args);
        if split.is_some() {
            workspace = split;
            args = rest;
            continue;
        }
        let (split, rest) = cli::split_vault_flag(&args);
        if split.is_some() {
            vault = split;
            args = rest;
            continue;
        }
        break;
    }
    if !args.is_empty() {
        return match cli::parse(&args) {
            Ok(command) => cli::run_in(command, workspace).await,
            Err(message) => {
                eprintln!("{message}\n\n{}", cli::HELP);
                std::process::exit(2);
            }
        };
    }
    run_tui(workspace, vault).await
}

/// Open the interactive terminal UI on the local database.
async fn run_tui(
    workspace: Option<std::path::PathBuf>,
    vault: Option<std::path::PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let mut settings = Settings::load().unwrap_or_else(|error| {
        eprintln!("sheetah: {error}; using default settings");
        Settings::default()
    });
    if let Some(dir) = workspace {
        settings.active_workspace = Some(dir);
    }
    let workspace_dir = settings.workspace_dir();
    if let Err(error) = settings.overlay_workspace_config(&workspace_dir) {
        eprintln!("sheetah: {error}; ignoring workspace settings overlay");
    }
    // A --vault flag wins over both settings layers for this run.
    if let Some(vault) = vault {
        settings.notes.vault_path = vault;
    }
    let detected_locale = sys_locale::get_locale();
    let locale = sheetah_model::frontend::i18n::resolve_locale(
        &settings.i18n.locale,
        detected_locale.as_deref(),
    );
    let spreadsheet =
        sheetah_model::frontend::local_at(settings.resolve_in_workspace(&settings.database.path));
    // Attach the workspace when configured (backend manager); opening still
    // proceeds on the settings backend when anything goes wrong.
    let first_backend = sheetah_model::frontend::BackendConfig {
        name: "local".to_string(),
        kind: "sqlite".to_string(),
        version: "0".to_string(),
        relative_path: settings.database.path.clone(),
        connection: None,
        sync: None,
        cache: None,
    };
    if let Err(error) =
        sheetah_model::frontend::attach_local_workspace(&spreadsheet, &workspace_dir, first_backend)
            .await
    {
        eprintln!("sheetah: workspace attach failed: {error}; using the local backend only");
    }
    let _ = Settings::record_workspace_in_global(&workspace_dir);
    spreadsheet.open().await?;
    let vault_path = settings.resolve_in_workspace(&settings.notes.vault_path);
    let note_store_kind = settings.notes.store;
    let notes = sheetah_model::frontend::notes_for(
        note_store_kind,
        vault_path.clone(),
        spreadsheet.active_backend_sync(),
    );
    notes.open().await?;
    if let Some(uid) = &settings.notes.last_opened {
        let _ = notes.restore_by_uid(uid).await;
    }
    let mut workspace = sheetah_model::frontend::WorkspaceSession::new(spreadsheet, notes);
    let backend = workspace.spreadsheet().backend_handle().await;
    workspace = workspace.with_persistence(backend);
    if let Err(error) = workspace.open_tree().await {
        eprintln!("sheetah: workspace tree load failed: {error}");
    }
    workspace.sync_tables("local", &workspace.spreadsheet().state().tables)?;
    let mut tree_view = TreeView::new(workspace.tree());
    if let Some(id) = workspace.spreadsheet().table_id() {
        tree_view.select(&NodeId::Table(id));
    }
    let last_recorded_note = workspace.notes().selected_uid().map(|uid| uid.to_string());
    let mut app = App {
        view: View::Tables,
        pane: Pane::Grid,
        workspace,
        notes_scroll: 0,
        notes_pending_g: false,
        notes_trash_confirm: None,
        show_table_trash: false,
        table_trash: Vec::new(),
        table_trash_selected: 0,
        table_trash_confirm: None,
        // The workspace was already attached above, so seed the synced
        // directory: leaving it `None` would make the first keypress look
        // like a workspace switch and re-root notes at the spreadsheet
        // session's vault, discarding a `--vault` override's session.
        workspace_dir: Some(workspace_dir.clone()),
        note_store_kind,
        vault_watch: None,
        tree_view,
        tree_prompt: None,
        palette: theme::Palette::load(&settings.appearance),
        locale,
        last_recorded_note,
    };

    let (event_tx, event_rx) = std::sync::mpsc::channel::<AppEvent>();
    let term_tx = event_tx.clone();
    std::thread::spawn(move || {
        while let Ok(event) = event::read() {
            if term_tx.send(AppEvent::Term(event)).is_err() {
                break;
            }
        }
    });
    app.vault_watch = Some(spawn_vault_watcher(vault_path, event_tx));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;

    let result = run_loop(&mut app, &mut terminal, &settings, event_rx).await;

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

/// Spawn the vault watcher thread: it watches `initial` recursively and
/// sends one debounced `VaultChanged` tick per burst of Markdown changes.
/// Workspace switches re-target it through the returned control channel.
/// All filesystem work happens on this thread; the loop only refreshes.
fn spawn_vault_watcher(
    initial: std::path::PathBuf,
    events: std::sync::mpsc::Sender<AppEvent>,
) -> std::sync::mpsc::Sender<WatchCommand> {
    use notify::Watcher as _;
    let (commands_tx, commands_rx) = std::sync::mpsc::channel::<WatchCommand>();
    let (notify_tx, notify_rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    std::thread::spawn(move || {
        let mut watcher = match notify::RecommendedWatcher::new(
            move |event| {
                let _ = notify_tx.send(event);
            },
            notify::Config::default(),
        ) {
            Ok(watcher) => watcher,
            Err(error) => {
                eprintln!("sheetah: vault watcher unavailable: {error}");
                return;
            }
        };
        let mut current: Option<std::path::PathBuf> = None;
        let mut watch = |path: &std::path::Path| {
            if let Some(old) = current.take() {
                let _ = watcher.unwatch(&old);
            }
            let _ = std::fs::create_dir_all(path);
            match watcher.watch(path, notify::RecursiveMode::Recursive) {
                Ok(()) => current = Some(path.to_path_buf()),
                Err(error) => {
                    eprintln!("sheetah: cannot watch vault {}: {error}", path.display())
                }
            }
        };
        watch(&initial);
        loop {
            match commands_rx.try_recv() {
                Ok(WatchCommand::Watch(path)) => {
                    watch(&path);
                    continue;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            match notify_rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(Ok(event)) => {
                    let markdown = event.paths.iter().any(|path| is_markdown_path(path));
                    if !markdown {
                        continue;
                    }
                    // Coalesce a burst into one tick after a quiet period.
                    while notify_rx
                        .recv_timeout(std::time::Duration::from_millis(250))
                        .is_ok()
                    {}
                    if events.send(AppEvent::VaultChanged).is_err() {
                        break;
                    }
                }
                Ok(Err(error)) => eprintln!("sheetah: vault watch error: {error}"),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    commands_tx
}

async fn run_loop(
    app: &mut App,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    settings: &Settings,
    receiver: std::sync::mpsc::Receiver<AppEvent>,
) -> Result<(), Box<dyn Error>> {
    loop {
        app.workspace
            .sync_tables("local", &app.workspace.spreadsheet().state().tables)?;
        for delta in app.workspace.take_tree_deltas() {
            app.tree_view.apply(app.workspace.tree(), &delta);
        }
        // Persist selection changes as the last-opened note (restored on
        // the next launch); the diff keeps this to one write per change.
        let selected_uid = app
            .workspace
            .notes()
            .state()
            .selected
            .as_ref()
            .map(|id| id.uid.to_string());
        if selected_uid != app.last_recorded_note {
            if let Some(uid) = &selected_uid {
                let _ = Settings::record_last_opened_in_global(uid);
            }
            app.last_recorded_note = selected_uid;
        }
        let tree_prompt = app.tree_prompt.as_ref().map(|p| match &p.kind {
            TreePromptKind::CreateDir { .. } => sheetah_model::frontend::i18n::tf(
                &app.locale,
                sheetah_model::frontend::i18n::keys::TUI_PROMPT_NEW_FOLDER,
                &[("value", &p.draft)],
            ),
            TreePromptKind::Rename { .. } => sheetah_model::frontend::i18n::tf(
                &app.locale,
                sheetah_model::frontend::i18n::keys::TUI_PROMPT_RENAME,
                &[("value", &p.draft)],
            ),
            TreePromptKind::Link { .. } => sheetah_model::frontend::i18n::tf(
                &app.locale,
                sheetah_model::frontend::i18n::keys::TUI_PROMPT_LINK_TARGET,
                &[("value", &p.draft)],
            ),
        });
        terminal.draw(|frame| match app.view {
            View::Tables => {
                ui::draw(
                    frame,
                    &app.workspace.spreadsheet().state(),
                    app.workspace.tree(),
                    &app.tree_view,
                    app.pane == Pane::Tree,
                    tree_prompt.as_deref(),
                    app.palette,
                    &app.locale,
                );
                if app.show_table_trash {
                    let confirm = match app.table_trash_confirm {
                        Some(NotesTrashConfirm::PurgeSelected) => 1,
                        Some(NotesTrashConfirm::PurgeAll) => 2,
                        None => 0,
                    };
                    ui::draw_table_trash(
                        frame,
                        &app.table_trash,
                        app.table_trash_selected,
                        confirm,
                        app.palette,
                    );
                }
            }
            View::Notes => ui::draw_notes(
                frame,
                &app.workspace.notes().state(),
                app.notes_scroll,
                app.palette,
                &app.locale,
            ),
        })?;
        match receiver.recv()? {
            AppEvent::Term(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                if handle_app_key(app, key, settings).await? {
                    break;
                }
            }
            AppEvent::Term(_) => {}
            AppEvent::VaultChanged => {
                if let Err(error) = app.workspace.notes().refresh().await {
                    eprintln!("sheetah: notes refresh failed: {error}");
                }
            }
        }
    }
    Ok(())
}

/// Dispatch a key to the active tab, with Tab switching between the spreadsheet and notes.
async fn handle_app_key(
    app: &mut App,
    key: KeyEvent,
    settings: &Settings,
) -> Result<bool, Box<dyn Error>> {
    if key.code == KeyCode::Tab {
        match app.view {
            View::Tables if app.workspace.spreadsheet().input_mode() == InputMode::Grid => {
                match app.pane {
                    Pane::Grid => {
                        app.pane = Pane::Tree;
                        if let Some(id) = app.workspace.spreadsheet().table_id() {
                            app.tree_view.select(&NodeId::Table(id));
                        }
                    }
                    Pane::Tree => {
                        app.pane = Pane::Grid;
                        app.view = View::Notes;
                        app.notes_scroll = 0;
                        // Entering the notes surface resyncs from the store (edits/renames).
                        let _ = app.workspace.notes().refresh().await;
                    }
                }
            }
            View::Notes if app.workspace.notes().input_mode() == NotesInputMode::List => {
                app.view = View::Tables;
                app.pane = Pane::Tree;
                if let Some(id) = app.workspace.spreadsheet().table_id() {
                    app.tree_view.select(&NodeId::Table(id));
                }
            }
            _ => {}
        }
        return Ok(false);
    }
    let result = match app.view {
        View::Tables => {
            if app.show_table_trash {
                return handle_table_trash_key(app, key).await;
            }
            let spreadsheet_modal = app.workspace.spreadsheet().input_mode() != InputMode::Grid;
            if !spreadsheet_modal && key.code == KeyCode::Char('T') {
                app.table_trash = app
                    .workspace
                    .spreadsheet()
                    .list_table_trash()
                    .await
                    .unwrap_or_default();
                app.show_table_trash = true;
                app.table_trash_selected = 0;
                app.table_trash_confirm = None;
                return Ok(false);
            }
            match app.pane {
                // Command steps/palette/path prompts opened from the tree pane
                // (e.g. workspace switch/create) need the spreadsheet handler.
                Pane::Tree if !spreadsheet_modal => handle_tree_key(app, key).await,
                Pane::Tree | Pane::Grid => {
                    handle_key(app.workspace.spreadsheet(), key, settings).await
                }
            }
        }
        View::Notes => {
            handle_notes_key(
                app,
                key,
                settings.keybindings.vim_mode,
                &settings.keybindings,
            )
            .await
        }
    };
    sync_workspace_notes(app).await;
    sync_theme_request(app);
    sync_notes_migrate_request(app).await;
    sync_notes_vault_request(app).await;
    sync_random_file_request(app);
    result
}

async fn sync_notes_vault_request(app: &mut App) {
    let Some(vault) = app.workspace.spreadsheet().take_notes_vault_request() else {
        return;
    };
    let vault = vault.trim().to_string();
    if vault.is_empty() {
        return;
    }
    if vault.starts_with("content://") && !cfg!(target_os = "android") {
        app.workspace.spreadsheet().set_status(
            "error: content:// vault URIs are only supported on Android (use a filesystem path)"
                .to_string(),
        );
        return;
    }
    let vault_path = PathBuf::from(&vault);
    if let Some(dir) = app.workspace.spreadsheet().workspace_dir() {
        let _ = sheetah_model::frontend::WorkspaceConfig::update_at(&dir, |settings| {
            settings.notes.vault_path = vault_path.clone();
        });
    }
    app.workspace
        .spreadsheet()
        .set_notes_vault_path(Some(vault_path.clone()));
    let notes = sheetah_model::frontend::shared_local_notes(vault_path.clone());
    app.workspace.replace_notes(notes);
    if let Err(error) = app.workspace.notes().open().await {
        app.workspace
            .spreadsheet()
            .set_status(format!("error: {error}"));
        return;
    }
    app.note_store_kind = sheetah_model::frontend::NoteStoreKind::File;
    if let Some(tx) = &app.vault_watch {
        let _ = tx.send(WatchCommand::Watch(vault_path));
    }
    app.workspace
        .spreadsheet()
        .set_status("notes vault updated".to_string());
}

async fn sync_notes_migrate_request(app: &mut App) {
    let Some((mode, target_kind)) = app.workspace.spreadsheet().take_notes_migrate_request() else {
        return;
    };
    let vault = app
        .workspace
        .spreadsheet()
        .with_state(|s| s.notes_vault_path.clone())
        .unwrap_or_else(|| PathBuf::from("notes"));
    let target = sheetah_model::frontend::note_store_for(
        target_kind,
        vault,
        app.workspace.spreadsheet().active_backend_sync(),
    );
    match app.workspace.notes().migrate_into(target, mode).await {
        Ok(report) => {
            if let Some(dir) = app.workspace.spreadsheet().workspace_dir() {
                let _ = sheetah_model::frontend::WorkspaceConfig::update_at(&dir, |settings| {
                    settings.notes.store = target_kind;
                });
            }
            app.note_store_kind = target_kind;
            app.workspace.spreadsheet().set_status(format!(
                "notes migrated: {} (skipped {}, removed {})",
                report.migrated, report.skipped, report.removed
            ));
        }
        Err(error) => app
            .workspace
            .spreadsheet()
            .set_status(format!("error: {error}")),
    }
}

fn sync_random_file_request(app: &mut App) {
    if let Some(exclude) = app.workspace.spreadsheet().take_random_file_request() {
        app.workspace.pick_random_file(&exclude);
    }
    if let Some(node) = app.workspace.take_pending_tree_selection() {
        let _ = app.tree_view.select(&node);
    }
}

/// When the command palette's `appearance.theme` flow recorded a choice,
/// swap the terminal palette now and persist it to the global settings
/// file (the same landing spot as GPUI's Settings theme picker).
fn sync_theme_request(app: &mut App) {
    let Some(stem) = app.workspace.spreadsheet().take_theme_request() else {
        return;
    };
    let mode = ThemePalette::embedded_for_name(&stem)
        .unwrap_or_else(ThemePalette::fallback)
        .mode;
    app.palette = theme::Palette::load(&AppearanceSettings {
        theme: Some(stem.clone()),
        color_mode: mode,
    });
    Settings::update_global(|settings| {
        settings.appearance.theme = Some(stem.clone());
        settings.appearance.color_mode = mode;
    });
}

/// When the spreadsheet session switched workspace (palette flow), point the
/// notes session at the new workspace's vault, resync the tree, and record
/// the switch in global recents.
async fn sync_workspace_notes(app: &mut App) {
    // One brief borrow for the fields this sync needs, instead of cloning
    // the whole spreadsheet state on every keypress.
    let (workspace_dir, notes_vault_path, selected_backend, tables, table_id) =
        app.workspace.spreadsheet().with_state(|state| {
            (
                state.workspace_dir.clone(),
                state.notes_vault_path.clone(),
                state.selected_backend.clone(),
                state.tables.clone(),
                state.table_id,
            )
        });
    if workspace_dir == app.workspace_dir {
        return;
    }
    app.workspace_dir = workspace_dir.clone();
    if let Some(dir) = &workspace_dir {
        let _ = Settings::record_workspace_in_global(dir);
    }
    if let Some(vault) = notes_vault_path.clone() {
        let note_store_kind = app.note_store_kind;
        let notes = sheetah_model::frontend::notes_for(
            note_store_kind,
            vault.clone(),
            app.workspace.spreadsheet().active_backend_sync(),
        );
        app.workspace.rebind_notes(notes);
        let _ = app.workspace.notes().open().await;
        if let Some(tx) = &app.vault_watch {
            let _ = tx.send(WatchCommand::Watch(vault));
        }
    } else {
        app.workspace.reset_tree();
    }
    let backend_handle = app.workspace.spreadsheet().backend_handle().await;
    app.workspace.set_persistence(backend_handle);
    if let Err(error) = app.workspace.open_tree().await {
        eprintln!("sheetah: workspace tree load failed: {error}");
    }
    let backend = selected_backend.unwrap_or_else(|| "local".to_string());
    if let Err(error) = app.workspace.sync_tables(&backend, &tables) {
        eprintln!("sheetah: workspace tree resync failed: {error}");
    }
    app.tree_view = TreeView::new(app.workspace.tree());
    if let Some(id) = table_id {
        app.tree_view.select(&NodeId::Table(id));
    }
    app.notes_scroll = 0;
}

/// Navigate the workspace tree: move, expand/collapse, open, mutate nodes, or
/// switch/create the workspace (command-driven).
async fn handle_tree_key(app: &mut App, key: KeyEvent) -> Result<bool, Box<dyn Error>> {
    if let Some(prompt) = app.tree_prompt.clone() {
        match key.code {
            KeyCode::Esc => app.tree_prompt = None,
            KeyCode::Backspace => {
                if let Some(p) = app.tree_prompt.as_mut() {
                    p.draft.pop();
                }
            }
            KeyCode::Enter => {
                app.tree_prompt = None;
                let name = prompt.draft.trim().to_string();
                if !name.is_empty() {
                    let command = match &prompt.kind {
                        TreePromptKind::CreateDir { parent } => {
                            Some(sheetah_model::frontend::Command::Tree(
                                sheetah_model::frontend::TreeCommand::CreateDirectory {
                                    parent: parent.clone(),
                                    name,
                                },
                            ))
                        }
                        TreePromptKind::Rename { node } => {
                            Some(sheetah_model::frontend::Command::Tree(
                                sheetah_model::frontend::TreeCommand::Rename {
                                    node: node.clone(),
                                    name,
                                },
                            ))
                        }
                        TreePromptKind::Link { from } => {
                            // Link the source to the currently selected node.
                            app.tree_view.selected().cloned().map(|to| {
                                sheetah_model::frontend::Command::Tree(
                                    sheetah_model::frontend::TreeCommand::Link {
                                        from: from.clone(),
                                        to,
                                        kind: sheetah_model::frontend::NodeLinkKind::Link,
                                    },
                                )
                            })
                        }
                    };
                    if let Some(command) = command {
                        let _ = app.workspace.dispatch(command).await;
                        for delta in app.workspace.take_tree_deltas() {
                            app.tree_view.apply(app.workspace.tree(), &delta);
                        }
                        if let Some(node) = app.workspace.take_pending_tree_selection() {
                            let _ = app.tree_view.select(&node);
                        }
                    }
                }
            }
            KeyCode::Char(ch) => {
                if let Some(p) = app.tree_prompt.as_mut() {
                    p.draft.push(ch);
                }
            }
            _ => {}
        }
        return Ok(false);
    }

    match key.code {
        KeyCode::Up => app.tree_view.move_selection(-1),
        KeyCode::Down => app.tree_view.move_selection(1),
        KeyCode::Right => {
            if let Some(node) = app.tree_view.selected().cloned() {
                let has_children = !app.workspace.tree().children(&node).is_empty();
                if has_children && !app.tree_view.is_expanded(&node) {
                    app.tree_view.toggle(app.workspace.tree(), node);
                } else if has_children {
                    app.tree_view.move_selection(1);
                }
            }
        }
        KeyCode::Left => {
            if let Some(node) = app.tree_view.selected().cloned() {
                if app.tree_view.is_expanded(&node) {
                    app.tree_view.toggle(app.workspace.tree(), node);
                } else if let Some(parent) = app
                    .workspace
                    .tree()
                    .node(&node)
                    .and_then(|n| n.parent.clone())
                {
                    app.tree_view.select(&parent);
                }
            }
        }
        KeyCode::Enter => {
            if let Some(node) = app.tree_view.selected().cloned() {
                match node {
                    NodeId::Table(id) => {
                        app.workspace.spreadsheet().select_table(id).await?;
                        app.pane = Pane::Grid;
                    }
                    _ => app.tree_view.toggle(app.workspace.tree(), node),
                }
            }
        }
        KeyCode::Char('n') => {
            if let Some(node) = app.tree_view.selected().cloned() {
                let parent = match app.workspace.tree().node(&node) {
                    Some(n) if n.kind.is_container() => node,
                    Some(n) => n.parent.clone().unwrap_or(node),
                    None => node,
                };
                app.tree_prompt = Some(TreePrompt {
                    kind: TreePromptKind::CreateDir { parent },
                    draft: String::new(),
                });
            }
        }
        KeyCode::Char('r') => {
            if let Some(node) = app.tree_view.selected().cloned() {
                let name = app
                    .workspace
                    .tree()
                    .node(&node)
                    .map(|n| n.name.clone())
                    .unwrap_or_default();
                app.tree_prompt = Some(TreePrompt {
                    kind: TreePromptKind::Rename { node },
                    draft: name,
                });
            }
        }
        KeyCode::Char('d') => {
            if let Some(node) = app.tree_view.selected().cloned() {
                let _ = app
                    .workspace
                    .dispatch(sheetah_model::frontend::Command::Tree(
                        sheetah_model::frontend::TreeCommand::Remove { node },
                    ))
                    .await;
                for delta in app.workspace.take_tree_deltas() {
                    app.tree_view.apply(app.workspace.tree(), &delta);
                }
                if let Some(node) = app.workspace.take_pending_tree_selection() {
                    let _ = app.tree_view.select(&node);
                }
            }
        }
        KeyCode::Char('l') => {
            if let Some(node) = app.tree_view.selected().cloned() {
                app.tree_prompt = Some(TreePrompt {
                    kind: TreePromptKind::Link { from: node },
                    draft: String::new(),
                });
            }
        }
        KeyCode::Char('w') => {
            app.workspace
                .spreadsheet()
                .dispatch(Command::BeginMultiStep("workspace.switch"))
                .await?;
        }
        KeyCode::Char('W') => {
            app.workspace
                .spreadsheet()
                .dispatch(Command::BeginMultiStep("workspace.create"))
                .await?;
        }
        KeyCode::Char('q') => return Ok(true),
        _ => {}
    }
    Ok(false)
}

/// Follow the selected note's first note-kind link (`f` in the list, or the
/// vim-mode `gf` sequence). Media links are not followable; with no note
/// link this is a no-op. Contextual: only called from list mode.
async fn follow_first_link(app: &mut App) -> Result<(), Box<dyn Error>> {
    if let Some(target) = app.workspace.notes().first_note_link_target() {
        app.workspace
            .notes()
            .dispatch(sheetah_model::notes_command::NotesCommand::FollowLink(
                target,
            ))
            .await?;
    }
    Ok(())
}

/// Select the `index`th visible note (vim-mode `gg`/`G` jumps).
async fn select_visible_note_at(app: &mut App, index: usize) -> Result<(), Box<dyn Error>> {
    if let Some(id) = app.workspace.notes().visible_note_id_at(index) {
        app.workspace
            .notes()
            .dispatch(sheetah_model::notes_command::NotesCommand::SelectNote(id))
            .await?;
    }
    Ok(())
}

fn persist_note_preferences(app: &App) {
    let Some(dir) = app.workspace_dir.clone() else {
        return;
    };
    let state = app.workspace.notes().note_user_state();
    let _ = sheetah_model::frontend::WorkspaceConfig::update_at(&dir, |s| {
        let user = sheetah_model::frontend::NotesSettings::local_user_key();
        s.notes.set_note_user_state(user, state);
    });
}

/// Ask for confirmation before purging tables in the trash view.
async fn handle_table_trash_key(app: &mut App, key: KeyEvent) -> Result<bool, Box<dyn Error>> {
    if let Some(confirm) = app.table_trash_confirm {
        match key.code {
            KeyCode::Char('y') => {
                match confirm {
                    NotesTrashConfirm::PurgeSelected => {
                        if let Some(entry) = app.table_trash.get(app.table_trash_selected) {
                            let name = entry.trash_name.clone();
                            let _ = app
                                .workspace
                                .spreadsheet()
                                .purge_table_trash(Some(&name))
                                .await;
                        }
                    }
                    NotesTrashConfirm::PurgeAll => {
                        let _ = app.workspace.spreadsheet().purge_table_trash(None).await;
                    }
                }
                app.table_trash_confirm = None;
                app.table_trash = app
                    .workspace
                    .spreadsheet()
                    .list_table_trash()
                    .await
                    .unwrap_or_default();
                app.table_trash_selected = app
                    .table_trash_selected
                    .min(app.table_trash.len().saturating_sub(1));
            }
            KeyCode::Esc | KeyCode::Char('n') => {
                app.table_trash_confirm = None;
            }
            _ => {}
        }
        return Ok(false);
    }
    match key.code {
        KeyCode::Esc | KeyCode::Char('T') => {
            app.show_table_trash = false;
            app.table_trash_confirm = None;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            app.table_trash_selected = app.table_trash_selected.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let max = app.table_trash.len().saturating_sub(1);
            app.table_trash_selected = (app.table_trash_selected + 1).min(max);
        }
        KeyCode::Char('r') => {
            if let Some(entry) = app.table_trash.get(app.table_trash_selected) {
                let name = entry.trash_name.clone();
                let _ = app.workspace.spreadsheet().restore_table_trash(&name).await;
                app.table_trash = app
                    .workspace
                    .spreadsheet()
                    .list_table_trash()
                    .await
                    .unwrap_or_default();
                app.table_trash_selected = app
                    .table_trash_selected
                    .min(app.table_trash.len().saturating_sub(1));
            }
        }
        KeyCode::Char('x') if !app.table_trash.is_empty() => {
            app.table_trash_confirm = Some(NotesTrashConfirm::PurgeSelected);
        }
        KeyCode::Char('X') if !app.table_trash.is_empty() => {
            app.table_trash_confirm = Some(NotesTrashConfirm::PurgeAll);
        }
        _ => {}
    }
    Ok(false)
}

/// Map a key press onto the shared notes session while the notes tab is active.
async fn handle_notes_key(
    app: &mut App,
    key: KeyEvent,
    vim_mode: bool,
    keybindings: &sheetah_model::frontend::Keybindings,
) -> Result<bool, Box<dyn Error>> {
    use sheetah_model::notes_command::{self, NotesCommand as ModelNotesCommand};

    let mode = app.workspace.notes().input_mode();
    if mode != NotesInputMode::List {
        app.notes_pending_g = false;
    }
    let control = key.modifiers.intersects(
        KeyModifiers::CONTROL
            | KeyModifiers::ALT
            | KeyModifiers::SUPER
            | KeyModifiers::HYPER
            | KeyModifiers::META,
    );
    let plain_control = key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.intersects(
            KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META,
        );
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    // Vim-mode `g` sequences (`gg` first note, `gf` follow first link) are
    // pending-prefix state in the shell, consumed only in list mode; any
    // other key aborts the sequence and is then processed normally.
    if !control && vim_mode && mode == NotesInputMode::List && app.notes_pending_g {
        app.notes_pending_g = false;
        match key.code {
            KeyCode::Char('f') => {
                follow_first_link(app).await?;
                return Ok(false);
            }
            KeyCode::Char('g') => {
                select_visible_note_at(app, 0).await?;
                return Ok(false);
            }
            _ => {}
        }
    }

    // TUI-only list-mode behavior (model keymap doesn't encode these shell semantics).
    if !control && mode == NotesInputMode::List {
        match key.code {
            KeyCode::Enter => {
                // Live preview: enter the document at its first body line
                // instead of resetting to the top of the draft.
                app.workspace.notes().ensure_editing();
                let line = app.workspace.notes().body_line_offset();
                app.workspace.notes().cursor_to_line(line);
                return Ok(false);
            }
            KeyCode::PageUp => {
                app.notes_scroll = app.notes_scroll.saturating_sub(5);
                return Ok(false);
            }
            KeyCode::PageDown => {
                app.notes_scroll = app.notes_scroll.saturating_add(5);
                return Ok(false);
            }
            KeyCode::Char('t') => {
                app.workspace.notes().begin_tag_filter();
                return Ok(false);
            }
            KeyCode::Char('f') => {
                follow_first_link(app).await?;
                return Ok(false);
            }
            KeyCode::Char('j') if vim_mode => {
                app.workspace.notes().select_adjacent_note(1).await?;
                return Ok(false);
            }
            KeyCode::Char('k') if vim_mode => {
                app.workspace.notes().select_adjacent_note(-1).await?;
                return Ok(false);
            }
            KeyCode::Char('g') if vim_mode => {
                app.notes_pending_g = true;
                return Ok(false);
            }
            KeyCode::Char('G') if vim_mode => {
                let last = app.workspace.notes().visible_note_count().saturating_sub(1);
                select_visible_note_at(app, last).await?;
                return Ok(false);
            }
            KeyCode::Char('n') => {
                let name = app.workspace.notes().next_note_name();
                let source = format!("---\ntitle: {name}\n---\n\n");
                app.workspace.notes().create_note(&name, source).await?;
                return Ok(false);
            }
            KeyCode::Char('d') => {
                app.workspace.notes().delete_note().await?;
                return Ok(false);
            }
            KeyCode::Char('o') => {
                // Jump to next heading in the current note (outline navigation).
                let (headings, line, offset) = app
                    .workspace
                    .notes()
                    .with_state(|s| (s.headings.clone(), s.cursor.line, s.body_line_offset()));
                if let Some(next) = headings
                    .iter()
                    .find(|h| h.line > line)
                    .or_else(|| headings.first())
                {
                    app.workspace.notes().ensure_editing();
                    let _ = offset;
                    app.workspace.notes().cursor_to_line(next.line);
                }
                return Ok(false);
            }
            KeyCode::Char('m') => {
                // Open next unlinked mention (cycles).
                let (mentions, selected) = app
                    .workspace
                    .notes()
                    .with_state(|s| (s.unlinked_mentions.clone(), s.selected.clone()));
                if !mentions.is_empty() {
                    let idx = selected
                        .as_ref()
                        .and_then(|id| mentions.iter().position(|m| &m.id == id))
                        .map(|i| (i + 1) % mentions.len())
                        .unwrap_or(0);
                    let id = mentions[idx].id.clone();
                    app.workspace
                        .notes()
                        .dispatch(sheetah_model::notes_command::NotesCommand::SelectNote(id))
                        .await?;
                }
                return Ok(false);
            }
            KeyCode::Char('q') => return Ok(true),
            _ => {}
        }
    }
    if plain_control && mode == NotesInputMode::List {
        match key.code {
            // Preserve TUI list-mode undo/redo (model keymap only emits these while editing).
            KeyCode::Char('z') => {
                app.workspace.notes().undo().await;
                return Ok(false);
            }
            KeyCode::Char('y') => {
                app.workspace.notes().redo().await;
                return Ok(false);
            }
            // Preserve TUI behavior: Ctrl+S does not save in list mode.
            KeyCode::Char('s') => return Ok(false),
            _ => {}
        }
    }

    let key_name = match key.code {
        KeyCode::Enter => "enter".to_string(),
        KeyCode::Esc => "escape".to_string(),
        KeyCode::Up => "up".to_string(),
        KeyCode::Down => "down".to_string(),
        KeyCode::Left => "left".to_string(),
        KeyCode::Right => "right".to_string(),
        KeyCode::Backspace => "backspace".to_string(),
        KeyCode::Delete => "delete".to_string(),
        KeyCode::Home => "home".to_string(),
        KeyCode::End => "end".to_string(),
        KeyCode::Tab => "tab".to_string(),
        KeyCode::Char(c) => c.to_string(),
        _ => return Ok(false),
    };
    let key_char = match key.code {
        KeyCode::Char(c) => Some(c.to_string()),
        _ => None,
    };

    let action = app.workspace.notes().with_state(|state| {
        notes_command::notes_key_action(
            state,
            false,
            control && plain_control,
            shift,
            &key_name,
            key_char.as_deref(),
            keybindings,
        )
    });

    match action {
        notes_command::NotesKeyAction::Ignore | notes_command::NotesKeyAction::Notify => {}
        notes_command::NotesKeyAction::Paste => {
            // TUI has no clipboard integration here; preserve no-op.
        }
        notes_command::NotesKeyAction::Command(command) => match command {
            ModelNotesCommand::CommitEdit | ModelNotesCommand::Save => {
                app.workspace.notes().commit_edit().await?;
            }
            ModelNotesCommand::CancelEdit => app.workspace.notes().cancel_edit(),
            ModelNotesCommand::InsertText(text) => app.workspace.notes().insert_text(&text),
            ModelNotesCommand::Backspace => app.workspace.notes().backspace(),
            ModelNotesCommand::DeleteForward => app.workspace.notes().delete_forward(),
            ModelNotesCommand::MoveCursor { movement, extend } => {
                app.workspace.notes().move_cursor(movement, extend);
            }
            ModelNotesCommand::SelectAll => app.workspace.notes().select_all(),
            ModelNotesCommand::Undo => {
                app.workspace.notes().undo().await;
            }
            ModelNotesCommand::Redo => {
                app.workspace.notes().redo().await;
            }
            ModelNotesCommand::MoveNoteSelection(delta) => {
                app.workspace.notes().select_adjacent_note(delta).await?;
            }
            ModelNotesCommand::NewNote => {
                let name = app.workspace.notes().next_note_name();
                let source = format!("---\ntitle: {name}\n---\n\n");
                app.workspace.notes().create_note(&name, source).await?;
            }
            ModelNotesCommand::BeginTagFilter => app.workspace.notes().begin_tag_filter(),
            ModelNotesCommand::SetTagFilterDraft(text) => {
                app.workspace.notes().set_tag_filter_draft(&text);
            }
            ModelNotesCommand::PushTagFilterChar(ch) => {
                app.workspace.notes().push_tag_filter_char(ch);
            }
            ModelNotesCommand::PopTagFilterChar => app.workspace.notes().pop_tag_filter_char(),
            ModelNotesCommand::ApplyTagFilter => app.workspace.notes().apply_tag_filter().await?,
            ModelNotesCommand::CancelTagFilter => app.workspace.notes().cancel_tag_filter(),
            ModelNotesCommand::BeginQuickSwitch | ModelNotesCommand::BeginFullTextSearch => {
                app.workspace.notes().begin_quick_switch();
            }
            ModelNotesCommand::SetSearchQuery(text) => {
                app.workspace.notes().set_search_query(&text)
            }
            ModelNotesCommand::PushSearchChar(ch) => {
                app.workspace.notes().push_search_char(ch);
                app.workspace.notes().run_search().await?;
            }
            ModelNotesCommand::PopSearchChar => {
                app.workspace.notes().pop_search_char();
                app.workspace.notes().run_search().await?;
            }
            ModelNotesCommand::MoveSearchSelection(delta) => {
                app.workspace.notes().move_search_selection(delta);
            }
            ModelNotesCommand::OpenSearchResult => {
                app.workspace.notes().open_selected_search_result().await?;
            }
            ModelNotesCommand::CancelSearch => app.workspace.notes().cancel_search(),
            ModelNotesCommand::RunSearch => {
                app.workspace.notes().run_search().await?;
            }
            ModelNotesCommand::BeginPropertyEdit(key) => {
                app.workspace.notes().begin_property_edit(key);
            }
            ModelNotesCommand::SetPropertyDraft(text) => {
                app.workspace.notes().set_property_draft(&text);
            }
            ModelNotesCommand::PushPropertyChar(text) => {
                app.workspace.notes().push_property_text(&text);
            }
            ModelNotesCommand::PopPropertyChar => app.workspace.notes().pop_property_char(),
            ModelNotesCommand::CommitProperty => {
                app.workspace.notes().commit_property_edit().await?;
            }
            ModelNotesCommand::CancelProperty => app.workspace.notes().cancel_property_edit(),
            ModelNotesCommand::SelectNote(id) => {
                app.workspace.notes().select_note(id).await?;
            }
            ModelNotesCommand::FollowLink(target) => {
                app.workspace.notes().follow_link(&target).await?;
            }
            ModelNotesCommand::Refresh => {
                app.workspace.notes().refresh().await?;
            }
            ModelNotesCommand::ToggleBookmark => {
                app.workspace.notes().toggle_bookmark();
                persist_note_preferences(app);
            }
            ModelNotesCommand::TogglePin => {
                app.workspace.notes().toggle_pin();
                persist_note_preferences(app);
            }
            ModelNotesCommand::RandomNote { exclude } => {
                app.workspace
                    .notes()
                    .random_note_excluding(&exclude)
                    .await?;
            }
            _ => {}
        },
    }
    Ok(false)
}

async fn handle_key(
    session: &SpreadsheetSession,
    key: KeyEvent,
    settings: &Settings,
) -> Result<bool, Box<dyn Error>> {
    // Super/Hyper/Meta have no bindings; Ctrl/Alt are arbitrated by the keymap (they only act
    // where a configured chord matches).
    if key
        .modifiers
        .intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META)
    {
        return Ok(false);
    }
    let modifiers = ChordModifiers {
        ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
        shift: key.modifiers.contains(KeyModifiers::SHIFT),
        alt: key.modifiers.contains(KeyModifiers::ALT),
    };
    let Some(key) = translate_key(key) else {
        return Ok(false);
    };
    // Resolve under one brief borrow; dispatch happens after the lock drops.
    let Some(command) =
        session.with_state(|state| settings.keybindings.command_for(state, &key, modifiers))
    else {
        return Ok(false);
    };
    Ok(session.dispatch(command).await? == CommandOutcome::Quit)
}

/// Translate a crossterm key event into the platform-neutral key.
fn translate_key(key: KeyEvent) -> Option<Key> {
    match key.code {
        KeyCode::Char(character) => Some(Key::char(character)),
        KeyCode::Enter => Some(Key::Enter),
        KeyCode::Esc => Some(Key::Escape),
        KeyCode::Backspace => Some(Key::Backspace),
        KeyCode::Delete => Some(Key::Delete),
        KeyCode::Up => Some(Key::Up),
        KeyCode::Down => Some(Key::Down),
        KeyCode::Left => Some(Key::Left),
        KeyCode::Right => Some(Key::Right),
        KeyCode::Home => Some(Key::Home),
        KeyCode::End => Some(Key::End),
        KeyCode::Tab => Some(Key::Tab),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheetah_model::frontend::SortOrder;
    use sheetah_model::frontend::{InputMode, PathPrompt};
    use sheetah_model::{
        frontend::FileNoteStore,
        frontend::NoteStore,
        frontend::NotesSearchMode,
        frontend::{NoteId, NoteUid},
    };
    use std::{
        error::Error,
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio::sync::RwLock;

    /// Deterministic identity for fixtures: the same name always yields the same uid, so seeded
    /// notes and assertions about them construct equal ids.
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

    /// The interactive tests exercise the default bindings; keymap-specific behavior is covered
    /// in `sheetah-model`'s settings tests.
    async fn handle_key(
        session: &SpreadsheetSession,
        key: KeyEvent,
    ) -> Result<bool, Box<dyn Error>> {
        super::handle_key(session, key, &Settings::default()).await
    }

    async fn handle_app_key(app: &mut App, key: KeyEvent) -> Result<bool, Box<dyn Error>> {
        super::handle_app_key(app, key, &Settings::default()).await
    }

    static NEXT_DB: AtomicUsize = AtomicUsize::new(0);

    struct TempDb(Vec<PathBuf>);

    impl Drop for TempDb {
        fn drop(&mut self) {
            for path in &self.0 {
                let _ = std::fs::remove_file(path);
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }

    fn temp_notes_dir() -> PathBuf {
        let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("sheetah-tui-notes-{}-{id}", std::process::id()))
    }

    async fn opened_session() -> Result<(SpreadsheetSession, TempDb), Box<dyn Error>> {
        let id = NEXT_DB.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sheetah-tui-keys-{}-{id}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let session = sheetah_model::frontend::open_local_at(path.clone()).await?;
        Ok((session, TempDb(vec![path])))
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn translate_key_maps_critical_keys() {
        assert_eq!(translate_key(key(KeyCode::Delete)), Some(Key::Delete));
        assert_eq!(translate_key(key(KeyCode::Backspace)), Some(Key::Backspace));
        assert_eq!(translate_key(key(KeyCode::Enter)), Some(Key::Enter));
        assert_eq!(translate_key(key(KeyCode::Tab)), Some(Key::Tab));
    }

    #[tokio::test]
    async fn modified_enter_is_routed_through_model() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let before = session.state().selected;
        for mods in [
            KeyModifiers::CONTROL,
            KeyModifiers::SHIFT,
            KeyModifiers::ALT,
        ] {
            assert!(!handle_key(&session, KeyEvent::new(KeyCode::Enter, mods)).await?);
        }
        // No default binding for modified Enter in grid mode; model decides (no command).
        assert_eq!(session.state().selected, before);
        Ok(())
    }

    fn native_key_for_script(script_key: &sheetah_model::frontend::Key) -> KeyEvent {
        match script_key {
            sheetah_model::frontend::Key::Text(text) => {
                let ch = text.chars().next().expect("script text key");
                key(KeyCode::Char(ch))
            }
            sheetah_model::frontend::Key::Enter => key(KeyCode::Enter),
            sheetah_model::frontend::Key::Escape => key(KeyCode::Esc),
            sheetah_model::frontend::Key::Backspace => key(KeyCode::Backspace),
            sheetah_model::frontend::Key::Delete => key(KeyCode::Delete),
            sheetah_model::frontend::Key::Up => key(KeyCode::Up),
            sheetah_model::frontend::Key::Down => key(KeyCode::Down),
            sheetah_model::frontend::Key::Left => key(KeyCode::Left),
            sheetah_model::frontend::Key::Right => key(KeyCode::Right),
            sheetah_model::frontend::Key::Home => key(KeyCode::Home),
            sheetah_model::frontend::Key::End => key(KeyCode::End),
            sheetah_model::frontend::Key::Tab => key(KeyCode::Tab),
        }
    }

    fn native_notes_key(
        key: &sheetah_conformance::notes_key_script::NotesKey,
    ) -> sheetah_conformance::notes_key_script::NotesKey {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers as CrosstermModifiers};
        use sheetah_conformance::notes_key_script::NotesKey;
        let code = match key.key.as_str() {
            "enter" => KeyCode::Enter,
            "escape" => KeyCode::Esc,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "backspace" => KeyCode::Backspace,
            "delete" => KeyCode::Delete,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "tab" => KeyCode::Tab,
            _ => KeyCode::Char(key.key.chars().next().expect("notes script key")),
        };
        let mut modifiers = CrosstermModifiers::empty();
        if key.ctrl {
            modifiers |= CrosstermModifiers::CONTROL;
        }
        if key.shift {
            modifiers |= CrosstermModifiers::SHIFT;
        }
        let native = KeyEvent::new(code, modifiers);
        // Mirror the native key name / key_char / modifier mapping in the TUI notes handler.
        let key_name = match native.code {
            KeyCode::Enter => "enter",
            KeyCode::Esc => "escape",
            KeyCode::Up => "up",
            KeyCode::Down => "down",
            KeyCode::Left => "left",
            KeyCode::Right => "right",
            KeyCode::Backspace => "backspace",
            KeyCode::Delete => "delete",
            KeyCode::Home => "home",
            KeyCode::End => "end",
            KeyCode::Tab => "tab",
            KeyCode::Char(c) => {
                return NotesKey {
                    key: c.to_string(),
                    key_char: Some(c.to_string()),
                    ctrl: native.modifiers.contains(CrosstermModifiers::CONTROL)
                        && !native.modifiers.intersects(
                            CrosstermModifiers::ALT
                                | CrosstermModifiers::SUPER
                                | CrosstermModifiers::HYPER
                                | CrosstermModifiers::META,
                        ),
                    shift: native.modifiers.contains(CrosstermModifiers::SHIFT),
                };
            }
            _ => panic!("unsupported notes script key"),
        }
        .to_string();
        let key_char = match native.code {
            KeyCode::Char(c) => Some(c.to_string()),
            _ => None,
        };
        let control = native.modifiers.contains(CrosstermModifiers::CONTROL);
        let plain_control = control
            && !native.modifiers.intersects(
                CrosstermModifiers::ALT
                    | CrosstermModifiers::SUPER
                    | CrosstermModifiers::HYPER
                    | CrosstermModifiers::META,
            );
        let translated = NotesKey {
            key: key_name,
            key_char,
            ctrl: control && plain_control,
            shift: native.modifiers.contains(CrosstermModifiers::SHIFT),
        };
        assert_eq!(
            &translated, key,
            "TUI native notes key translation mismatch"
        );
        translated
    }

    #[tokio::test]
    async fn key_script_matches_shared_model_trace() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        // Same canonical key script as sheetah-conformance: TUI translates native keys to the
        // same platform-neutral Keys, then resolves+dispatches through the shared path.
        for expected_key in sheetah_conformance::key_script::grid_script_keys() {
            let native = native_key_for_script(&expected_key);
            assert_eq!(translate_key(native).as_ref(), Some(&expected_key));
            assert!(!super::handle_key(&session, native, &settings).await?);
        }
        let state = session.state();
        assert_eq!(state.tables.len(), 2); // default table + one created by 'n'
        assert_eq!(state.input_mode(), InputMode::Grid);
        assert!(!state.editing);
        assert!(state.command_palette.is_none());

        // Cross-shell consumption: the same script produces the same shared trace fixture.
        let (model_session, _db2) = opened_session().await?;
        let trace = sheetah_conformance::key_script::run_key_script(
            &model_session,
            &settings,
            &sheetah_conformance::key_script::grid_script_keys(),
        )
        .await;
        let formatted = sheetah_conformance::key_script::format_trace(&trace);
        assert!(formatted.contains("cmd=CreateTable"));
        assert!(formatted.contains("cmd=Save"));
        assert_eq!(state.tables.len(), model_session.state().tables.len());
        assert_eq!(state.selected.row, model_session.state().selected.row);
        assert_eq!(state.selected.column, model_session.state().selected.column);
        Ok(())
    }

    #[tokio::test]
    async fn cell_edit_key_script_matches_shared_model_trace() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        for expected_key in sheetah_conformance::key_script::cell_edit_script_keys() {
            let native = native_key_for_script(&expected_key);
            assert_eq!(translate_key(native).as_ref(), Some(&expected_key));
            assert!(!super::handle_key(&session, native, &settings).await?);
        }
        let state = session.state();
        assert_eq!(state.input_mode(), InputMode::Grid);
        assert!(!state.editing);
        assert_eq!(state.cells[0][0], "1"); // committed
        assert_eq!(state.cells[0][1], "0"); // cancelled edit left default unchanged
        Ok(())
    }

    #[tokio::test]
    async fn rename_table_key_script_matches_shared_model_trace() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        for expected_key in sheetah_conformance::key_script::rename_table_script_keys() {
            let native = native_key_for_script(&expected_key);
            assert_eq!(translate_key(native).as_ref(), Some(&expected_key));
            assert!(!super::handle_key(&session, native, &settings).await?);
        }
        let state = session.state();
        assert_eq!(state.input_mode(), InputMode::Grid);
        assert!(!state.renaming);
        assert!(state.active_table_name().ends_with("B2"));
        Ok(())
    }

    #[tokio::test]
    async fn filter_key_script_matches_shared_model_trace() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        for expected_key in sheetah_conformance::key_script::filter_script_keys() {
            let native = native_key_for_script(&expected_key);
            assert_eq!(translate_key(native).as_ref(), Some(&expected_key));
            assert!(!super::handle_key(&session, native, &settings).await?);
        }
        let state = session.state();
        assert_eq!(state.input_mode(), InputMode::Grid);
        assert!(state.filter_draft.is_none());
        assert!(!state.filters.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn sort_key_script_matches_shared_model_trace() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        for expected_key in sheetah_conformance::key_script::sort_script_keys() {
            let native = native_key_for_script(&expected_key);
            assert_eq!(translate_key(native).as_ref(), Some(&expected_key));
            assert!(!super::handle_key(&session, native, &settings).await?);
        }
        let state = session.state();
        assert!(state.sort.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn notes_key_script_trace_matches_shared_conformance() -> Result<(), Box<dyn Error>> {
        let session = sheetah_model::frontend::memory_notes();
        session.open().await?;
        session
            .dispatch(sheetah_model::notes_command::NotesCommand::CreateNote {
                name: "Alpha".to_owned(),
                source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
            })
            .await?;
        let keys = Settings::default().keybindings;
        let trace = sheetah_conformance::notes_key_script::run_translated_notes_key_script(
            &session,
            &keys,
            &sheetah_conformance::notes_key_script::list_edit_search_script_keys(),
            native_notes_key,
        )
        .await;
        let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
        assert_eq!(
            actions,
            sheetah_conformance::notes_key_script::list_edit_search_script_expected_commands()
        );
        let actual = sheetah_conformance::notes_key_script::format_trace(&trace);
        assert_eq!(
            actual,
            sheetah_conformance::notes_key_script::read_golden("notes_key_script_trace.txt")
        );
        Ok(())
    }

    #[tokio::test]
    async fn notes_ctrl_chords_key_script_trace_matches_shared_conformance()
    -> Result<(), Box<dyn Error>> {
        let session = sheetah_model::frontend::memory_notes();
        session.open().await?;
        session
            .dispatch(sheetah_model::notes_command::NotesCommand::CreateNote {
                name: "Alpha".to_owned(),
                source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
            })
            .await?;
        let keys = Settings::default().keybindings;
        let trace = sheetah_conformance::notes_key_script::run_translated_notes_key_script(
            &session,
            &keys,
            &sheetah_conformance::notes_key_script::ctrl_chords_script_keys(),
            native_notes_key,
        )
        .await;
        let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
        assert_eq!(
            actions,
            sheetah_conformance::notes_key_script::ctrl_chords_script_expected_commands()
        );
        let actual = sheetah_conformance::notes_key_script::format_trace(&trace);
        assert_eq!(
            actual,
            sheetah_conformance::notes_key_script::read_golden(
                "notes_ctrl_chords_key_script_trace.txt"
            )
        );
        Ok(())
    }

    #[tokio::test]
    async fn notes_rebound_ctrl_chords_key_script_trace_matches_shared_conformance()
    -> Result<(), Box<dyn Error>> {
        let session = sheetah_model::frontend::memory_notes();
        session.open().await?;
        session
            .dispatch(sheetah_model::notes_command::NotesCommand::CreateNote {
                name: "Alpha".to_owned(),
                source: "---\ntitle: Alpha\n---\n\nHello.\n".to_owned(),
            })
            .await?;
        let keys = sheetah_conformance::notes_key_script::rebound_notes_keybindings();
        let trace = sheetah_conformance::notes_key_script::run_translated_notes_key_script(
            &session,
            &keys,
            &sheetah_conformance::notes_key_script::rebound_ctrl_chords_script_keys(),
            native_notes_key,
        )
        .await;
        let actions: Vec<_> = trace.iter().map(|step| step.action.clone()).collect();
        assert_eq!(
            actions,
            sheetah_conformance::notes_key_script::rebound_ctrl_chords_script_expected_commands()
        );
        assert_eq!(
            sheetah_conformance::notes_key_script::format_trace(&trace),
            sheetah_conformance::notes_key_script::read_golden(
                "notes_rebound_ctrl_chords_key_script_trace.txt"
            )
        );
        Ok(())
    }

    #[tokio::test]
    async fn command_step_cancel_key_script_trace_matches_shared_conformance()
    -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        session
            .dispatch(sheetah_conformance::key_script::command_step_cancel_setup_command())
            .await?;
        let trace = sheetah_conformance::key_script::run_translated_key_script(
            &session,
            &settings,
            &sheetah_conformance::key_script::command_step_cancel_script_keys(),
            |expected_key| {
                let native = native_key_for_script(expected_key);
                let t = translate_key(native).expect("script key translates");
                assert_eq!(&t, expected_key);
                t
            },
        )
        .await;
        let commands: Vec<Option<_>> = trace.iter().map(|s| s.command.clone()).collect();
        let expected: Vec<Option<_>> =
            sheetah_conformance::key_script::command_step_cancel_script_expected_commands()
                .into_iter()
                .map(Some)
                .collect();
        assert_eq!(commands, expected);
        assert_eq!(
            sheetah_conformance::key_script::format_trace(&trace),
            sheetah_conformance::key_script::read_golden(
                "command_step_cancel_key_script_trace.txt"
            )
        );
        Ok(())
    }
    #[tokio::test]
    async fn command_step_key_script_trace_matches_shared_conformance() -> Result<(), Box<dyn Error>>
    {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        session
            .dispatch(sheetah_conformance::key_script::command_step_setup_command())
            .await?;
        let trace = sheetah_conformance::key_script::run_translated_key_script(
            &session,
            &settings,
            &sheetah_conformance::key_script::command_step_script_keys(),
            |expected_key| {
                let native = native_key_for_script(expected_key);
                let translated = translate_key(native).expect("script key translates");
                assert_eq!(&translated, expected_key);
                translated
            },
        )
        .await;
        let commands: Vec<Option<_>> = trace.iter().map(|s| s.command.clone()).collect();
        let expected: Vec<Option<_>> =
            sheetah_conformance::key_script::command_step_script_expected_commands()
                .into_iter()
                .map(Some)
                .collect();
        assert_eq!(commands, expected);
        let actual = sheetah_conformance::key_script::format_trace(&trace);
        assert_eq!(
            actual,
            sheetah_conformance::key_script::read_golden("command_step_key_script_trace.txt")
        );
        Ok(())
    }

    #[tokio::test]
    async fn undo_redo_key_script_trace_matches_shared_conformance() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        let steps = sheetah_conformance::key_script::undo_redo_script_steps();
        let trace = sheetah_conformance::key_script::run_translated_modifier_key_script(
            &session,
            &settings,
            &steps,
            |expected| {
                let native = native_key_for_script(expected);
                let translated = translate_key(native).expect("script key translates");
                assert_eq!(&translated, expected);
                translated
            },
        )
        .await;
        let commands: Vec<Option<_>> = trace.iter().map(|s| s.command.clone()).collect();
        let expected_cmds: Vec<Option<_>> =
            sheetah_conformance::key_script::undo_redo_script_expected_commands()
                .into_iter()
                .map(Some)
                .collect();
        assert_eq!(commands, expected_cmds);
        let actual = sheetah_conformance::key_script::format_trace(&trace);
        assert_eq!(
            actual,
            sheetah_conformance::key_script::read_golden("undo_redo_key_script_trace.txt")
        );
        Ok(())
    }

    #[tokio::test]
    async fn undo_redo_modifier_script_matches_shared_model_trace() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = Settings::default();
        for code in [KeyCode::Char('n'), KeyCode::Char('a')] {
            assert!(!super::handle_key(&session, key(code), &settings).await?);
        }
        let before = session.state().cells.len();
        let undo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(
            translate_key(undo),
            Some(sheetah_model::frontend::Key::char('z'))
        );
        assert!(!super::handle_key(&session, undo, &settings).await?);
        assert!(session.state().can_redo || session.state().cells.len() < before);
        let redo = KeyEvent::new(
            KeyCode::Char('z'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        assert!(!super::handle_key(&session, redo, &settings).await?);
        Ok(())
    }

    #[tokio::test]
    async fn rebound_key_script_matches_shared_model_trace() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let mut settings = Settings::default();
        settings.keybindings.grid.add_row = sheetah_model::frontend::KeyChord::plain("m");

        let rebound = key(KeyCode::Char('m'));
        assert_eq!(
            translate_key(rebound),
            Some(sheetah_model::frontend::Key::char('m'))
        );
        assert!(!super::handle_key(&session, rebound, &settings).await?);
        let rows_after_rebound = session.state().cells.len();

        // Original key no longer triggers AddRow under the rebound settings.
        let original = key(KeyCode::Char('a'));
        assert_eq!(
            translate_key(original),
            Some(sheetah_model::frontend::Key::char('a'))
        );
        assert!(!super::handle_key(&session, original, &settings).await?);
        assert_eq!(session.state().cells.len(), rows_after_rebound);
        Ok(())
    }

    fn assert_tui_golden(name: &str, actual: &str) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(name);
        if std::env::var_os("SHEETAH_UPDATE_GOLDENS").is_some() {
            std::fs::create_dir_all(path.parent().expect("golden parent")).expect("mkdir");
            std::fs::write(&path, actual).expect("write golden");
            return;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "missing golden {} ({error}); run with SHEETAH_UPDATE_GOLDENS=1 to create it",
                path.display()
            )
        });
        assert_eq!(
            actual,
            expected,
            "golden snapshot mismatch: {} (run with SHEETAH_UPDATE_GOLDENS=1 to accept)",
            path.display()
        );
    }

    #[tokio::test]
    async fn rebound_key_script_trace_matches_shared_conformance() -> Result<(), Box<dyn Error>> {
        let script = sheetah_conformance::key_script::canonical_scripts()
            .into_iter()
            .find(|s| s.name == "rebound_grid")
            .expect("rebound_grid script");
        let (session, _db) = opened_session().await?;
        let trace = sheetah_conformance::key_script::run_translated_key_script(
            &session,
            &script.settings,
            &script.keys,
            |expected_key| {
                let native = native_key_for_script(expected_key);
                let translated = translate_key(native).expect("script key translates");
                assert_eq!(&translated, expected_key);
                translated
            },
        )
        .await;
        let commands: Vec<Option<_>> = trace.iter().map(|step| step.command.clone()).collect();
        let expected: Vec<Option<_>> = script.expected_commands.iter().cloned().map(Some).collect();
        assert_eq!(commands, expected);
        assert_eq!(
            sheetah_conformance::key_script::format_trace(&trace),
            sheetah_conformance::key_script::read_golden("rebound_grid_key_script_trace.txt")
        );
        Ok(())
    }

    #[tokio::test]
    async fn rebound_modifier_key_script_trace_matches_shared_conformance()
    -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let settings = sheetah_conformance::key_script::rebound_keybindings_settings();
        let steps = sheetah_conformance::key_script::rebound_modifier_script_steps();
        let trace = sheetah_conformance::key_script::run_translated_modifier_key_script(
            &session,
            &settings,
            &steps,
            |expected_key| {
                let native = native_key_for_script(expected_key);
                let translated = translate_key(native).expect("script key translates");
                assert_eq!(&translated, expected_key);
                translated
            },
        )
        .await;
        let commands: Vec<Option<_>> = trace.iter().map(|step| step.command.clone()).collect();
        let expected: Vec<Option<_>> =
            sheetah_conformance::key_script::rebound_modifier_script_expected_commands()
                .into_iter()
                .map(Some)
                .collect();
        assert_eq!(commands, expected);
        assert_eq!(
            sheetah_conformance::key_script::format_trace(&trace),
            sheetah_conformance::key_script::read_golden("rebound_modifier_key_script_trace.txt")
        );
        Ok(())
    }

    #[tokio::test]
    async fn canonical_key_scripts_match_shared_commands_and_trace_goldens()
    -> Result<(), Box<dyn Error>> {
        for script in sheetah_conformance::key_script::canonical_scripts() {
            let (session, _db) = opened_session().await?;
            let settings = script.settings.clone();
            let trace = sheetah_conformance::key_script::run_translated_key_script(
                &session,
                &settings,
                &script.keys,
                |expected_key| {
                    let native = native_key_for_script(expected_key);
                    let translated = translate_key(native).expect("script key translates");
                    assert_eq!(&translated, expected_key);
                    translated
                },
            )
            .await;
            let commands: Vec<Option<_>> = trace.iter().map(|step| step.command.clone()).collect();
            let expected: Vec<Option<_>> =
                script.expected_commands.iter().cloned().map(Some).collect();
            assert_eq!(commands, expected, "command mismatch for {}", script.name);
            let actual = sheetah_conformance::key_script::format_trace(&trace);
            let expected_trace = sheetah_conformance::key_script::read_golden(&format!(
                "{}_key_script_trace.txt",
                script.name
            ));
            assert_eq!(
                actual, expected_trace,
                "TUI trace diverged from shared conformance golden for {}",
                script.name
            );
            // Also keep a TUI-owned copy so TUI tests can run independently.
            assert_tui_golden(
                &format!("tui_{}_key_script_trace.txt", script.name),
                &actual,
            );
        }
        Ok(())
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
    async fn delete_key_deletes_immediately_and_undo_restores() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        session.create_table().await?;
        assert_eq!(session.state().tables.len(), 2);
        let original = session.state().table_id.expect("original table");

        // d deletes with no confirmation; undo brings the table back.
        assert!(!handle_key(&session, key(KeyCode::Char('d'))).await?);
        assert_eq!(session.state().tables.len(), 1);
        assert_ne!(session.state().table_id, Some(original));

        session
            .dispatch(sheetah_model::frontend::Command::Undo)
            .await?;
        assert_eq!(session.state().tables.len(), 2);
        assert_eq!(session.state().table_id, Some(original));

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
    async fn column_delete_key_deletes_immediately_and_undo_restores() -> Result<(), Box<dyn Error>>
    {
        let (session, _db) = opened_session().await?;

        // X deletes the selected column immediately, with no confirmation.
        session.select_cell(1, 0);
        assert!(!handle_key(&session, key(KeyCode::Char('X'))).await?);
        let state = session.state();
        assert_eq!(state.input_mode(), InputMode::Grid);
        assert!(state.cells.iter().all(|cells| cells.len() == 3));
        // Unnamed columns keep positional labels, so the survivors relabel like a reload.
        assert_eq!(state.column_names, vec!["A", "B", "C"]);
        assert_eq!(state.status, "saved");

        session
            .dispatch(sheetah_model::frontend::Command::Undo)
            .await?;
        assert_eq!(session.state().cells[0].len(), 4);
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
    async fn command_palette_keys_open_filter_run_and_cancel() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        assert!(!handle_key(&session, key(KeyCode::Char(':'))).await?);
        assert_eq!(session.state().input_mode(), InputMode::CommandPalette);

        // Down/Up move the highlight while the full registry is listed.
        let selected = session.state().command_palette.expect("palette").selected;
        assert!(!handle_key(&session, key(KeyCode::Down)).await?);
        assert_ne!(
            session.state().command_palette.expect("palette").selected,
            selected
        );
        assert!(!handle_key(&session, key(KeyCode::Up)).await?);
        assert_eq!(
            session.state().command_palette.expect("palette").selected,
            selected
        );

        for character in "add row".chars() {
            assert!(!handle_key(&session, key(KeyCode::Char(character))).await?);
        }
        assert_eq!(
            session.state().command_palette.expect("palette").query,
            "add row"
        );

        // Backspace edits the query.
        assert!(!handle_key(&session, key(KeyCode::Backspace)).await?);
        assert_eq!(
            session.state().command_palette.expect("palette").query,
            "add ro"
        );

        let rows = session.state().cells.len();
        assert!(!handle_key(&session, key(KeyCode::Enter)).await?);
        assert_eq!(session.state().cells.len(), rows + 1);
        assert_eq!(session.state().input_mode(), InputMode::Grid);

        assert!(!handle_key(&session, key(KeyCode::Char(':'))).await?);
        assert!(!handle_key(&session, key(KeyCode::Esc)).await?);
        assert_eq!(session.state().input_mode(), InputMode::Grid);
        Ok(())
    }

    #[tokio::test]
    async fn colon_opens_the_palette_only_from_the_grid() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;

        session.start_edit();
        assert!(!handle_key(&session, key(KeyCode::Char(':'))).await?);
        assert_eq!(session.state().draft, "0:");
        assert!(session.state().command_palette.is_none());
        session.cancel_edit();

        assert!(!handle_key(&session, key(KeyCode::Char(':'))).await?);
        assert!(session.state().command_palette.is_some());
        Ok(())
    }

    #[tokio::test]
    async fn unhandled_keys_are_ignored_in_every_mode() -> Result<(), Box<dyn Error>> {
        let (session, _db) = opened_session().await?;
        let unsupported = key(KeyCode::F(1));

        assert!(!handle_key(&session, unsupported).await?);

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

    async fn opened_app(
        store: FileNoteStore,
        notes_root: PathBuf,
    ) -> Result<(App, TempDb), Box<dyn Error>> {
        let (spreadsheet, mut db) = opened_session().await?;
        db.0.push(notes_root);
        let notes = NotesSession::opened(Arc::new(RwLock::new(
            sheetah_model::frontend::AnyNoteStore::File(store),
        )))
        .await?;
        let global = sheetah_model::frontend::Settings::load_from(
            sheetah_model::frontend::Settings::global_path().as_deref(),
            None,
        )
        .unwrap_or_default();
        notes.load_preferences_from_settings(&global.notes);
        let mut workspace = sheetah_model::frontend::WorkspaceSession::new(spreadsheet, notes);
        workspace.sync_tables("local", &workspace.spreadsheet().state().tables)?;
        let mut tree_view = TreeView::new(workspace.tree());
        if let Some(id) = workspace.spreadsheet().state().table_id {
            tree_view.select(&NodeId::Table(id));
        }
        Ok((
            App {
                view: View::Tables,
                pane: Pane::Grid,
                workspace,
                notes_scroll: 0,
                notes_pending_g: false,
                notes_trash_confirm: None,
                show_table_trash: false,
                table_trash: Vec::new(),
                table_trash_selected: 0,
                table_trash_confirm: None,
                workspace_dir: None,
                note_store_kind: sheetah_model::frontend::NoteStoreKind::File,
                vault_watch: None,
                tree_view,
                tree_prompt: None,
                palette: crate::theme::Palette::default(),
                locale: "en".to_owned(),
                last_recorded_note: None,
            },
            db,
        ))
    }

    #[tokio::test]
    async fn tree_pane_navigates_expands_and_opens_tables() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let (mut app, _db) = opened_app(FileNoteStore::new(&notes_root), notes_root).await?;
        assert!(!handle_app_key(&mut app, key(KeyCode::Tab)).await?);
        assert_eq!(app.pane, Pane::Tree);

        let backend = NodeId::Backend("local".to_string());
        assert!(app.tree_view.select(&backend));
        assert!(app.tree_view.rows().len() >= 2, "backend and its table");

        assert!(!handle_app_key(&mut app, key(KeyCode::Left)).await?);
        assert_eq!(app.tree_view.rows().len(), 1, "collapsed backend");
        assert!(!handle_app_key(&mut app, key(KeyCode::Right)).await?);
        assert!(app.tree_view.rows().len() >= 2, "expanded backend");

        app.tree_view.move_selection(1);
        assert!(!handle_app_key(&mut app, key(KeyCode::Enter)).await?);
        assert_eq!(app.pane, Pane::Grid, "opening a table focuses the grid");
        Ok(())
    }

    /// Tab twice from the grid: grid -> tree -> notes.
    async fn enter_notes(app: &mut App) -> Result<(), Box<dyn Error>> {
        handle_app_key(app, key(KeyCode::Tab)).await?;
        handle_app_key(app, key(KeyCode::Tab)).await?;
        Ok(())
    }

    #[tokio::test]
    async fn notes_tab_switches_navigates_scrolls_and_quits() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\n---\n\n# Alpha\n".to_owned(),
            )
            .await?;
        store
            .put_note(
                &note_id("Beta"),
                "---\ntitle: Beta\n---\n\n- beta\n".to_owned(),
            )
            .await?;
        let (mut app, _db) = opened_app(store, notes_root).await?;
        assert_eq!(
            app.workspace.notes().state().selected,
            Some(note_id("Alpha"))
        );

        enter_notes(&mut app).await?;
        assert_eq!(app.view, View::Notes);
        assert!(!handle_app_key(&mut app, key(KeyCode::Down)).await?);
        assert_eq!(
            app.workspace.notes().state().selected,
            Some(note_id("Beta"))
        );
        assert!(!handle_app_key(&mut app, key(KeyCode::PageDown)).await?);
        assert_eq!(app.notes_scroll, 5);
        assert!(!handle_app_key(&mut app, key(KeyCode::PageUp)).await?);
        assert_eq!(app.notes_scroll, 0);

        assert!(!handle_app_key(&mut app, key(KeyCode::Tab)).await?);
        assert_eq!(app.view, View::Tables);

        assert!(!handle_app_key(&mut app, key(KeyCode::Tab)).await?);
        assert!(handle_app_key(&mut app, key(KeyCode::Char('q'))).await?);
        Ok(())
    }

    #[tokio::test]
    async fn entering_the_notes_tab_refreshes_from_the_store() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\n---\n\n# Alpha\n".to_owned(),
            )
            .await?;
        let store_arc = Arc::new(RwLock::new(sheetah_model::frontend::AnyNoteStore::File(
            store,
        )));
        let notes = NotesSession::opened(Arc::clone(&store_arc)).await?;
        let (spreadsheet, _db) = opened_session().await?;
        let workspace = sheetah_model::frontend::WorkspaceSession::new(spreadsheet, notes);
        let mut app = App {
            view: View::Tables,
            pane: Pane::Grid,
            workspace,
            notes_scroll: 0,
            notes_pending_g: false,
            notes_trash_confirm: None,
            show_table_trash: false,
            table_trash: Vec::new(),
            table_trash_selected: 0,
            table_trash_confirm: None,
            workspace_dir: None,
            note_store_kind: sheetah_model::frontend::NoteStoreKind::File,
            vault_watch: None,
            tree_view: TreeView::new(&WorkspaceTree::new()),
            tree_prompt: None,
            palette: crate::theme::Palette::default(),
            locale: "en".to_owned(),
            last_recorded_note: None,
        };
        let alpha_uid = app
            .workspace
            .notes()
            .state()
            .selected
            .expect("alpha selected")
            .uid;

        // Rename the note behind the session's back, then enter the notes tab.
        let alpha_id = note_id("Alpha");
        store_arc
            .write()
            .await
            .put_note(
                &alpha_id.with_name("Gamma")?,
                "---\ntitle: Gamma\n---\n\n# Gamma\n".to_owned(),
            )
            .await?;
        enter_notes(&mut app).await?;

        assert_eq!(app.view, View::Notes);
        let state = app.workspace.notes().state();
        assert_eq!(state.selected.as_ref().map(|id| id.uid), Some(alpha_uid));
        assert_eq!(state.selected.as_ref().map(|id| id.as_str()), Some("gamma"));
        assert_eq!(state.title(), "Gamma");
        std::fs::remove_dir_all(&notes_root).ok();
        Ok(())
    }

    #[tokio::test]
    async fn switching_workspace_reroots_notes_and_records_it() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let (mut app, _db) = opened_app(FileNoteStore::new(&notes_root), notes_root).await?;

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let ws_dir = std::env::temp_dir().join(format!("sheetah-tui-switch-{unique}"));
        std::fs::create_dir_all(ws_dir.join("notes"))?;
        std::fs::write(
            ws_dir.join("notes/alpha.md"),
            "---\ntitle: Alpha\n---\n\n# Alpha\n",
        )?;

        app.workspace
            .spreadsheet()
            .switch_workspace(&ws_dir)
            .await?;
        sync_workspace_notes(&mut app).await;

        assert_eq!(app.workspace_dir, Some(ws_dir.clone()));
        assert_eq!(
            app.workspace
                .notes()
                .state()
                .selected
                .as_ref()
                .map(|id| id.as_str()),
            Some("alpha"),
            "notes reopened from the new workspace vault"
        );

        std::fs::remove_dir_all(&ws_dir).ok();
        Ok(())
    }

    #[tokio::test]
    async fn notes_tab_filters_by_tag_and_deletes_with_confirmation() -> Result<(), Box<dyn Error>>
    {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\ntags: [travel]\n---\n\nAlpha\n".to_owned(),
            )
            .await?;
        store
            .put_note(
                &note_id("Beta"),
                "---\ntitle: Beta\n---\n\nBeta\n".to_owned(),
            )
            .await?;
        let (mut app, _db) = opened_app(store, notes_root).await?;
        enter_notes(&mut app).await?;

        handle_app_key(&mut app, key(KeyCode::Char('t'))).await?;
        for character in "#travel".chars() {
            handle_app_key(&mut app, key(KeyCode::Char(character))).await?;
        }
        handle_app_key(&mut app, key(KeyCode::Enter)).await?;
        assert_eq!(
            app.workspace.notes().state().tag_filter.as_deref(),
            Some("travel")
        );
        assert_eq!(app.workspace.notes().state().visible_notes().len(), 1);

        // d deletes immediately; undo restores the note.
        handle_app_key(&mut app, key(KeyCode::Char('d'))).await?;
        assert_eq!(app.workspace.notes().state().notes.len(), 1);
        assert!(app.workspace.notes().undo().await);
        assert_eq!(app.workspace.notes().state().notes.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn notes_list_f_follows_the_first_link() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\n---\n\nSee [[Beta]].\n".to_owned(),
            )
            .await?;
        store
            .put_note(
                &note_id("Beta"),
                "---\ntitle: Beta\n---\n\nbeta\n".to_owned(),
            )
            .await?;
        let (mut app, _db) = opened_app(store, notes_root).await?;
        enter_notes(&mut app).await?;

        // Non-vim follow binding: `f` in the list (Enter still edits).
        handle_app_key(&mut app, key(KeyCode::Char('f'))).await?;
        assert_eq!(
            app.workspace
                .notes()
                .state()
                .selected
                .map(|id| id.as_str().to_string()),
            Some("beta".to_string())
        );
        Ok(())
    }

    #[tokio::test]
    async fn notes_list_vim_keys_navigate_and_follow_links() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        for (name, source) in [
            ("Alpha", "---\ntitle: Alpha\n---\n\nSee [[Beta]].\n"),
            ("Beta", "---\ntitle: Beta\n---\n\nbeta\n"),
            ("Gamma", "---\ntitle: Gamma\n---\n\ngamma\n"),
        ] {
            store.put_note(&note_id(name), source.to_owned()).await?;
        }
        let (mut app, _db) = opened_app(store, notes_root).await?;
        enter_notes(&mut app).await?;
        let mut vim = Settings::default();
        vim.keybindings.vim_mode = true;
        async fn press(
            app: &mut App,
            code: KeyCode,
            vim: &Settings,
        ) -> Result<bool, Box<dyn Error>> {
            super::handle_app_key(app, key(code), vim).await
        }
        let selected = |app: &App| {
            app.workspace
                .notes()
                .state()
                .selected
                .map(|id| id.as_str().to_string())
        };

        press(&mut app, KeyCode::Char('j'), &vim).await?;
        assert_eq!(selected(&app).as_deref(), Some("beta"));
        press(&mut app, KeyCode::Char('G'), &vim).await?;
        assert_eq!(selected(&app).as_deref(), Some("gamma"));
        press(&mut app, KeyCode::Char('g'), &vim).await?;
        press(&mut app, KeyCode::Char('g'), &vim).await?;
        assert_eq!(selected(&app).as_deref(), Some("alpha"));
        press(&mut app, KeyCode::Char('g'), &vim).await?;
        press(&mut app, KeyCode::Char('f'), &vim).await?;
        assert_eq!(
            selected(&app).as_deref(),
            Some("beta"),
            "gf follows alpha's link"
        );
        press(&mut app, KeyCode::Char('k'), &vim).await?;
        assert_eq!(selected(&app).as_deref(), Some("alpha"));
        // Like ArrowUp, `k` wraps past the top (shared select_adjacent_note).
        press(&mut app, KeyCode::Char('k'), &vim).await?;
        assert_eq!(selected(&app).as_deref(), Some("gamma"));
        Ok(())
    }

    #[tokio::test]
    async fn notes_editor_keys_type_move_save_and_cancel() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\n---\n\nhello\n".to_owned(),
            )
            .await?;
        let (mut app, _db) = opened_app(store, notes_root).await?;

        enter_notes(&mut app).await?;
        handle_app_key(&mut app, key(KeyCode::Enter)).await?;
        assert!(app.workspace.notes().state().editing);

        // Enter lands at the first body line (live preview), so `X` inserts
        // at the start of the body, not the draft.
        handle_app_key(&mut app, key(KeyCode::Char('X'))).await?;
        assert!(app.workspace.notes().state().draft_body().starts_with('X'));
        handle_app_key(&mut app, key(KeyCode::Backspace)).await?;
        assert!(!app.workspace.notes().state().draft_body().starts_with('X'));

        handle_app_key(&mut app, key(KeyCode::Right)).await?;
        handle_app_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        )
        .await?;
        assert!(!app.workspace.notes().state().editing);
        assert_eq!(app.workspace.notes().state().status, "saved");

        handle_app_key(&mut app, key(KeyCode::Enter)).await?;
        handle_app_key(&mut app, key(KeyCode::Char('Y'))).await?;
        handle_app_key(&mut app, key(KeyCode::Esc)).await?;
        assert!(!app.workspace.notes().state().editing);
        assert!(!app.workspace.notes().state().draft.contains('Y'));
        Ok(())
    }

    #[tokio::test]
    async fn notes_list_key_n_creates_and_selects_a_note() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\n---\n\nhello\n".to_owned(),
            )
            .await?;
        let (mut app, _db) = opened_app(store, notes_root).await?;
        enter_notes(&mut app).await?;
        let before = app.workspace.notes().state().notes.len();

        handle_app_key(&mut app, key(KeyCode::Char('n'))).await?;
        let state = app.workspace.notes().state();
        assert_eq!(state.notes.len(), before + 1);
        assert_eq!(state.title(), "Note");
        assert!(!state.editing, "a fresh note opens unedited, like GPUI");

        handle_app_key(&mut app, key(KeyCode::Char('n'))).await?;
        assert_eq!(app.workspace.notes().state().title(), "Note 2");
        Ok(())
    }

    #[tokio::test]
    async fn notes_list_bookmark_pin_and_random_keys() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\n---\n\nhello\n".to_owned(),
            )
            .await?;
        store
            .put_note(
                &note_id("Beta"),
                "---\ntitle: Beta\n---\n\n- beta\n".to_owned(),
            )
            .await?;
        store
            .put_note(
                &note_id("Gamma"),
                "---\ntitle: Gamma\n---\n\n- gamma\n".to_owned(),
            )
            .await?;
        let (mut app, mut db) = opened_app(store, notes_root).await?;
        enter_notes(&mut app).await?;
        assert_eq!(
            app.workspace.notes().state().selected,
            Some(note_id("Alpha"))
        );

        // `p`/`b`/`r` route through the model key mapping (`keys.notes.*` chords) and
        // the shell persists toggles to the workspace config. Point the scratch
        // workspace dir at each press so the config write lands there.
        let ws_dir = temp_notes_dir();
        std::fs::create_dir_all(&ws_dir)?;
        db.0.push(ws_dir.clone());
        let alpha_uid = note_id("Alpha").uid;

        app.workspace_dir = Some(ws_dir.clone());
        handle_app_key(&mut app, key(KeyCode::Char('p'))).await?;
        assert!(app.workspace.notes().state().pinned.contains(&alpha_uid));

        app.workspace_dir = Some(ws_dir.clone());
        handle_app_key(&mut app, key(KeyCode::Char('b'))).await?;
        assert!(
            app.workspace
                .notes()
                .state()
                .bookmarked
                .contains(&alpha_uid)
        );
        let config = std::fs::read_to_string(ws_dir.join("sheetah.workspace.json"))?;
        assert!(
            config.contains(&alpha_uid.to_string()),
            "toggle persists to the workspace config"
        );

        handle_app_key(&mut app, key(KeyCode::Char('r'))).await?;
        assert_ne!(
            app.workspace.notes().state().selected,
            Some(note_id("Alpha")),
            "random note leaves the current selection"
        );
        Ok(())
    }

    #[tokio::test]
    async fn notes_tab_opens_quick_switch_and_full_text_search() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\n---\n\ntent\n".to_owned(),
            )
            .await?;
        let (mut app, _db) = opened_app(store, notes_root).await?;
        enter_notes(&mut app).await?;

        handle_app_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        )
        .await?;
        assert_eq!(
            app.workspace.notes().state().search_mode,
            Some(NotesSearchMode::Search)
        );
        handle_app_key(&mut app, key(KeyCode::Char('a'))).await?;
        assert_eq!(app.workspace.notes().state().search_query, "a");
        assert!(!app.workspace.notes().state().search_results.is_empty());
        handle_app_key(&mut app, key(KeyCode::Esc)).await?;
        assert_eq!(app.workspace.notes().state().search_mode, None);

        handle_app_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL),
        )
        .await?;
        assert_eq!(
            app.workspace.notes().state().search_mode,
            Some(NotesSearchMode::Search)
        );
        handle_app_key(&mut app, key(KeyCode::Char('t'))).await?;
        handle_app_key(&mut app, key(KeyCode::Char('e'))).await?;
        assert_eq!(app.workspace.notes().state().search_query, "te");
        handle_app_key(&mut app, key(KeyCode::Backspace)).await?;
        assert_eq!(app.workspace.notes().state().search_query, "t");
        handle_app_key(&mut app, key(KeyCode::Esc)).await?;
        Ok(())
    }

    #[tokio::test]
    async fn notes_choose_vault_live_reloads_tui_store() -> Result<(), Box<dyn Error>> {
        let old_root = temp_notes_dir();
        let mut old_store = FileNoteStore::new(old_root.clone());
        old_store
            .create_note("Old", "---\ntitle: Old\n---\n\nold body\n".to_string())
            .await?;
        let (mut app, _db) = opened_app(old_store, old_root).await?;

        let new_root = temp_notes_dir();
        let mut new_store = FileNoteStore::new(new_root.clone());
        new_store
            .create_note("New", "---\ntitle: New\n---\n\nnew body\n".to_string())
            .await?;

        app.workspace
            .spreadsheet()
            .dispatch(Command::BeginMultiStep("notes.choose_vault"))
            .await?;
        app.workspace
            .spreadsheet()
            .dispatch(Command::InsertText(new_root.to_string_lossy().to_string()))
            .await?;
        app.workspace
            .spreadsheet()
            .dispatch(Command::Commit)
            .await?;

        sync_notes_vault_request(&mut app).await;

        let state = app.workspace.notes().state();
        assert_eq!(state.notes.len(), 1);
        assert_eq!(state.notes[0].title, "New");
        assert_eq!(
            app.workspace.spreadsheet().state().status,
            "notes vault updated"
        );
        Ok(())
    }

    #[tokio::test]
    async fn notes_choose_vault_rejects_content_uri_on_non_android_tui()
    -> Result<(), Box<dyn Error>> {
        let old_root = temp_notes_dir();
        let mut old_store = FileNoteStore::new(old_root.clone());
        old_store
            .create_note("Old", "---\ntitle: Old\n---\n\nold body\n".to_string())
            .await?;
        let (mut app, _db) = opened_app(old_store, old_root).await?;

        app.workspace
            .spreadsheet()
            .dispatch(Command::BeginMultiStep("notes.choose_vault"))
            .await?;
        app.workspace
            .spreadsheet()
            .dispatch(Command::InsertText(
                "content://com.example/tree/abc".to_string(),
            ))
            .await?;
        app.workspace
            .spreadsheet()
            .dispatch(Command::Commit)
            .await?;

        sync_notes_vault_request(&mut app).await;

        let state = app.workspace.notes().state();
        assert_eq!(state.notes.len(), 1);
        assert_eq!(state.notes[0].title, "Old");
        assert!(
            app.workspace
                .spreadsheet()
                .state()
                .status
                .contains("content:// vault URIs are only supported on Android")
        );
        Ok(())
    }

    #[tokio::test]
    async fn notes_keybindings_respect_configured_quick_switch() -> Result<(), Box<dyn Error>> {
        let notes_root = temp_notes_dir();
        let mut store = FileNoteStore::new(&notes_root);
        store
            .put_note(
                &note_id("Alpha"),
                "---\ntitle: Alpha\n---\n\nBody\n".to_owned(),
            )
            .await?;
        let (mut app, _db) = opened_app(store, notes_root).await?;

        let mut settings = Settings::default();
        settings.keybindings.notes.quick_switch = sheetah_model::frontend::KeyChord::ctrl("o");

        // Enter notes view (grid -> tree -> notes).
        super::handle_app_key(&mut app, key(KeyCode::Tab), &settings).await?;
        super::handle_app_key(&mut app, key(KeyCode::Tab), &settings).await?;
        assert_eq!(app.view, View::Notes);

        // Default Ctrl+P should no longer trigger quick switch.
        super::handle_app_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
            &settings,
        )
        .await?;
        assert_eq!(app.workspace.notes().state().search_mode, None);

        // Rebound Ctrl+O should trigger quick switch.
        super::handle_app_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &settings,
        )
        .await?;
        assert_eq!(
            app.workspace.notes().state().search_mode,
            Some(NotesSearchMode::Search)
        );
        Ok(())
    }

    #[test]
    fn vault_watcher_ticks_on_markdown_changes_only() {
        let vault = temp_notes_dir();
        std::fs::create_dir_all(&vault).expect("create vault");
        let (tx, rx) = std::sync::mpsc::channel::<AppEvent>();
        let _watch = spawn_vault_watcher(vault.clone(), tx);

        // Non-Markdown writes do not tick.
        std::fs::write(vault.join("image.png"), b"png").expect("write png");
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(800))
                .is_err(),
            "non-markdown changes must not tick"
        );

        // An external editor-style save (write + rename over) ticks once.
        let tmp = vault.join(".alpha.md.tmp");
        std::fs::write(&tmp, "# Alpha\n").expect("write tmp note");
        std::fs::rename(&tmp, vault.join("alpha.md")).expect("rename note into place");
        let tick = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("markdown change ticks");
        assert!(matches!(tick, AppEvent::VaultChanged));

        std::fs::remove_dir_all(&vault).ok();
    }
}
