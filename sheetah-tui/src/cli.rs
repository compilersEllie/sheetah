//! Headless command-line frontend over the shared spreadsheet session.
//!
//! The interactive TUI, the CLI, and the GPUI shell all drive the same
//! `SpreadsheetSession`; the CLI takes its arguments from `argv` instead of a terminal or a
//! window. Without a command, `main` opens the interactive TUI.

#[cfg(test)]
use sheetah_model::frontend::TableId;
use sheetah_model::frontend::i18n;
use sheetah_model::frontend::{
    self, Command, LinkKind, Settings, WORKSPACE_CONFIG_FILE, Workspace, WorkspaceConfig, csv,
    palette_entries,
};
use sheetah_model::frontend::{SpreadsheetState, TableSummary};
use std::{error::Error, io, path::PathBuf};

pub const HELP: &str = "\
Usage: sheetah-tui [COMMAND]

Without a command, opens the interactive spreadsheet TUI.

Global options (before the command):
  --workspace DIR       Workspace directory (default: the settings choice or
                        the current directory; SHEETAH_WORKSPACE_DIR also works)
  --vault DIR           Notes vault directory for the interactive TUI
                        (default: notes.vault_path from settings, resolved
                        in the workspace)

Commands:
  commands              List the commands shared by the palette and the CLI
  workspace [show]      Show the active workspace and recent workspaces
  workspace create DIR  Create a workspace directory and its config
  workspace switch DIR  Switch the active workspace (records it globally)
  backends              List workspace backends with table counts
  backends add KIND NAME [PATH]
                      Add a backend (persisted to the workspace config)
  backends remove NAME [--destroy] --yes
                      Remove a backend (confirmation required)
  tables                List stored tables
  tables trash          List trashed tables
  tables restore ENTRY  Restore a trashed table by trash name
  tables purge [ENTRY]  Permanently delete one trashed table or all table trash
  show [TABLE]          Print a table as CSV (the active table by default)
  new                   Create a table and make it active
  delete TABLE          Delete a table
  import CSV            Import a CSV file as a new table
  export TABLE CSV      Export a table to a CSV file
  undo                  Undo the last spreadsheet change in this session
  redo                  Redo the last undone spreadsheet change in this session
  notes [list]          List vault notes (slug, title, tags)
  notes show NAME       Print a note's Markdown source
  notes search QUERY    Full-text search notes (slug, line, snippet)
  notes links NAME      List a note's outgoing links (target, kind, label)
  notes backlinks NAME  List notes linking to NAME (slug, title, tags)
  notes trash [list]    List trashed vault notes
  notes restore ENTRY   Restore a trashed note by trash entry name
  notes purge [ENTRY]   Permanently delete one trashed note or the whole trash
  completions SHELL     Print shell completion (bash, zsh, fish, powershell)
  help                  Show this help
";

/// One parsed command-line invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CliCommand {
    Help,
    Commands,
    Keybindings,
    Tables,
    Show {
        table: Option<String>,
    },
    New,
    Delete {
        table: String,
    },
    Import {
        csv: String,
    },
    Export {
        table: String,
        csv: String,
    },
    Undo,
    Redo,
    NotesList,
    NotesShow {
        name: String,
    },
    NotesSearch {
        query: String,
    },
    NotesLinks {
        name: String,
    },
    NotesBacklinks {
        name: String,
    },
    NotesTrash,
    NotesTrashRestore {
        entry: String,
    },
    NotesTrashPurge {
        entry: Option<String>,
    },
    TablesTrash,
    TablesTrashRestore {
        entry: String,
    },
    TablesTrashPurge {
        entry: Option<String>,
    },
    Backends,
    BackendsAdd {
        kind: String,
        name: String,
        path: Option<String>,
    },
    BackendsRemove {
        name: String,
        destroy: bool,
        yes: bool,
    },
    WorkspaceShow,
    WorkspaceCreate {
        dir: String,
    },
    WorkspaceSwitch {
        dir: String,
    },
    Completions {
        shell: CompletionShell,
    },
}

/// Shells supported by `sheetah-tui completions`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    PowerShell,
}

impl CompletionShell {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "fish" => Some(Self::Fish),
            "powershell" | "pwsh" | "ps" => Some(Self::PowerShell),
            _ => None,
        }
    }

    pub fn script(self) -> &'static str {
        match self {
            Self::Bash => include_str!("../completions/sheetah-tui.bash"),
            Self::Zsh => include_str!("../completions/_sheetah-tui"),
            Self::Fish => include_str!("../completions/sheetah-tui.fish"),
            Self::PowerShell => include_str!("../completions/sheetah-tui.ps1"),
        }
    }
}

/// Parse `args` (everything after the binary name). Pure so the grammar is testable without a
/// database.
/// Format the command palette entries for the current state as stable CLI output.
pub fn format_commands(state: &SpreadsheetState) -> String {
    let mut out = String::new();
    for entry in palette_entries(state) {
        let key = format!("cmd.{}.label", entry.id);
        let label = i18n::t("en", &key);
        out.push_str(&format!("{:<20} {}\n", entry.id, label));
    }
    out
}

/// Format table summaries as stable CLI output (`id<TAB>name` per line).
pub fn format_tables(tables: &[TableSummary]) -> String {
    let mut out = String::new();
    for table in tables {
        out.push_str(&format!("{}\t{}\n", table.id.raw(), table.name));
    }
    out
}

pub fn parse(args: &[String]) -> Result<CliCommand, String> {
    let Some((command, rest)) = args.split_first() else {
        return Err(i18n::t("en", i18n::keys::KEY_CLI_MISSING_COMMAND).to_string());
    };
    match command.as_str() {
        "help" | "--help" | "-h" => Ok(CliCommand::Help),
        "commands" => no_args(rest, CliCommand::Commands),
        "keybindings" => no_args(rest, CliCommand::Keybindings),
        "tables" => parse_tables(rest),
        "show" => match rest {
            [] => Ok(CliCommand::Show { table: None }),
            [table] => Ok(CliCommand::Show {
                table: Some(table.clone()),
            }),
            _ => Err(i18n::t("en", i18n::keys::KEY_CLI_SHOW_TAKES_AT_MOST_ONE_TABLE).to_string()),
        },
        "new" => no_args(rest, CliCommand::New),
        "delete" => match rest {
            [table] => Ok(CliCommand::Delete {
                table: table.clone(),
            }),
            _ => Err(i18n::t("en", i18n::keys::KEY_CLI_DELETE_TAKES_EXACTLY_ONE_TABLE).to_string()),
        },
        "import" => match rest {
            [csv] => Ok(CliCommand::Import { csv: csv.clone() }),
            _ => Err(i18n::t("en", i18n::keys::KEY_CLI_IMPORT_TAKES_EXACTLY_ONE_CSV).to_string()),
        },
        "export" => match rest {
            [table, csv] => Ok(CliCommand::Export {
                table: table.clone(),
                csv: csv.clone(),
            }),
            _ => Err(i18n::t("en", i18n::keys::KEY_CLI_EXPORT_TAKES_TABLE_AND_CSV).to_string()),
        },
        "undo" => no_args(rest, CliCommand::Undo),
        "redo" => no_args(rest, CliCommand::Redo),
        "notes" => parse_notes(rest),
        "workspace" => parse_workspace(rest),
        "backends" => parse_backends(rest),
        "completions" => match rest {
            [shell] => CompletionShell::parse(shell)
                .map(|shell| CliCommand::Completions { shell })
                .ok_or_else(|| {
                    i18n::tf(
                        "en",
                        i18n::keys::KEY_CLI_COMPLETIONS_UNKNOWN_SHELL,
                        &[("shell", shell)],
                    )
                }),
            _ => Err(i18n::t("en", i18n::keys::KEY_CLI_COMPLETIONS_TAKES_ONE_SHELL).to_string()),
        },
        other => Err(i18n::tf(
            "en",
            i18n::keys::KEY_CLI_UNKNOWN_COMMAND,
            &[("name", other)],
        )),
    }
}

fn parse_tables(rest: &[String]) -> Result<CliCommand, String> {
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    match rest.as_slice() {
        [] => Ok(CliCommand::Tables),
        ["trash"] | ["trash", "list"] => Ok(CliCommand::TablesTrash),
        ["trash", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_TABLES_TRASH_TAKES_NO_ARGS).to_string())
        }
        ["restore", entry] => Ok(CliCommand::TablesTrashRestore {
            entry: entry.to_string(),
        }),
        ["restore", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_TABLES_RESTORE_TAKES_ONE_ENTRY).to_string())
        }
        ["purge"] => Ok(CliCommand::TablesTrashPurge { entry: None }),
        ["purge", entry] => Ok(CliCommand::TablesTrashPurge {
            entry: Some(entry.to_string()),
        }),
        ["purge", ..] => Err(i18n::t(
            "en",
            i18n::keys::KEY_CLI_TABLES_PURGE_TAKES_AT_MOST_ONE_ENTRY,
        )
        .to_string()),
        [other, ..] => Err(i18n::tf(
            "en",
            i18n::keys::KEY_CLI_UNKNOWN_TABLES_SUBCOMMAND,
            &[("other", other)],
        )),
    }
}

fn parse_notes(rest: &[String]) -> Result<CliCommand, String> {
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    match rest.as_slice() {
        [] | ["list"] => Ok(CliCommand::NotesList),
        ["show", name] => Ok(CliCommand::NotesShow {
            name: name.to_string(),
        }),
        ["show", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_NOTES_SHOW_TAKES_ONE_NAME).to_string())
        }
        ["links", name] => Ok(CliCommand::NotesLinks {
            name: name.to_string(),
        }),
        ["links", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_NOTES_LINKS_TAKES_ONE_NAME).to_string())
        }
        ["backlinks", name] => Ok(CliCommand::NotesBacklinks {
            name: name.to_string(),
        }),
        ["backlinks", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_NOTES_BACKLINKS_TAKES_ONE_NAME).to_string())
        }
        ["search", ..] => {
            let query = rest[1..].join(" ");
            if query.trim().is_empty() {
                Err(i18n::t("en", i18n::keys::KEY_CLI_NOTES_SEARCH_TAKES_QUERY).to_string())
            } else {
                Ok(CliCommand::NotesSearch { query })
            }
        }
        ["trash"] | ["trash", "list"] => Ok(CliCommand::NotesTrash),
        ["trash", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_NOTES_TRASH_TAKES_NO_ARGS).to_string())
        }
        ["restore", entry] => Ok(CliCommand::NotesTrashRestore {
            entry: entry.to_string(),
        }),
        ["restore", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_NOTES_RESTORE_TAKES_ONE_ENTRY).to_string())
        }
        ["purge"] => Ok(CliCommand::NotesTrashPurge { entry: None }),
        ["purge", entry] => Ok(CliCommand::NotesTrashPurge {
            entry: Some(entry.to_string()),
        }),
        ["purge", ..] => Err(i18n::t(
            "en",
            i18n::keys::KEY_CLI_NOTES_PURGE_TAKES_AT_MOST_ONE_ENTRY,
        )
        .to_string()),
        [other, ..] => Err(i18n::tf(
            "en",
            i18n::keys::KEY_CLI_UNKNOWN_NOTES_SUBCOMMAND,
            &[("other", other)],
        )),
    }
}

fn parse_workspace(rest: &[String]) -> Result<CliCommand, String> {
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    match rest.as_slice() {
        [] | ["show"] => Ok(CliCommand::WorkspaceShow),
        ["create", dir] => Ok(CliCommand::WorkspaceCreate {
            dir: dir.to_string(),
        }),
        ["create", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_WORKSPACE_CREATE_TAKES_ONE_DIR).to_string())
        }
        ["switch", dir] => Ok(CliCommand::WorkspaceSwitch {
            dir: dir.to_string(),
        }),
        ["switch", ..] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_WORKSPACE_SWITCH_TAKES_ONE_DIR).to_string())
        }
        [other, ..] => Err(i18n::tf(
            "en",
            i18n::keys::KEY_CLI_UNKNOWN_WORKSPACE_SUBCOMMAND,
            &[("other", other)],
        )),
    }
}

fn parse_backends(rest: &[String]) -> Result<CliCommand, String> {
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    match rest.as_slice() {
        [] => Ok(CliCommand::Backends),
        ["add", kind, name] => Ok(CliCommand::BackendsAdd {
            kind: kind.to_string(),
            name: name.to_string(),
            path: None,
        }),
        ["add", kind, name, path] => Ok(CliCommand::BackendsAdd {
            kind: kind.to_string(),
            name: name.to_string(),
            path: Some(path.to_string()),
        }),
        ["add", ..] => Err(i18n::t("en", i18n::keys::KEY_CLI_BACKENDS_ADD_ARGS).to_string()),
        ["remove", name, flags @ ..] => {
            let mut destroy = false;
            let mut yes = false;
            for flag in flags {
                match *flag {
                    "--destroy" => destroy = true,
                    "--yes" | "-y" => yes = true,
                    other => {
                        return Err(i18n::tf(
                            "en",
                            i18n::keys::KEY_CLI_UNKNOWN_BACKENDS_REMOVE_FLAG,
                            &[("other", other)],
                        ));
                    }
                }
            }
            Ok(CliCommand::BackendsRemove {
                name: name.to_string(),
                destroy,
                yes,
            })
        }
        ["remove"] => {
            Err(i18n::t("en", i18n::keys::KEY_CLI_BACKENDS_REMOVE_TAKES_ONE_NAME).to_string())
        }
        [other, ..] => Err(i18n::tf(
            "en",
            i18n::keys::KEY_CLI_UNKNOWN_BACKENDS_SUBCOMMAND,
            &[("other", other)],
        )),
    }
}

fn no_args(rest: &[String], command: CliCommand) -> Result<CliCommand, String> {
    if rest.is_empty() {
        Ok(command)
    } else {
        Err(i18n::t("en", i18n::keys::KEY_CLI_UNEXPECTED_ARGUMENTS).to_string())
    }
}

/// Split a leading `--workspace DIR` / `--workspace=DIR` global flag from the
/// argument list. Only a flag before the subcommand is recognized; anything
/// else is left for [`parse`] to handle (and reject).
pub fn split_workspace_flag(args: &[String]) -> (Option<PathBuf>, Vec<String>) {
    if let Some(first) = args.first() {
        if first == "--workspace" {
            if let Some(dir) = args.get(1) {
                return (Some(PathBuf::from(dir)), args[2..].to_vec());
            }
        } else if let Some(dir) = first
            .strip_prefix("--workspace=")
            .filter(|dir| !dir.is_empty())
        {
            return (Some(PathBuf::from(dir)), args[1..].to_vec());
        }
    }
    (None, args.to_vec())
}

/// Split a leading `--vault DIR` / `--vault=DIR` global flag from the
/// argument list, mirroring [`split_workspace_flag`]. Only a flag before
/// the subcommand is recognized.
pub fn split_vault_flag(args: &[String]) -> (Option<PathBuf>, Vec<String>) {
    if let Some(first) = args.first() {
        if first == "--vault" {
            if let Some(dir) = args.get(1) {
                return (Some(PathBuf::from(dir)), args[2..].to_vec());
            }
        } else if let Some(dir) = first.strip_prefix("--vault=").filter(|dir| !dir.is_empty()) {
            return (Some(PathBuf::from(dir)), args[1..].to_vec());
        }
    }
    (None, args.to_vec())
}

/// Run one CLI command against the workspace at `workspace` when given,
/// otherwise the settings-chosen workspace, otherwise the plain local
/// database flow.
pub async fn run_in(command: CliCommand, workspace: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    if command == CliCommand::Help {
        print!("{HELP}");
        return Ok(());
    }
    if let CliCommand::Completions { shell } = command {
        print!("{}", shell.script());
        return Ok(());
    }
    if matches!(
        command,
        CliCommand::Backends | CliCommand::BackendsAdd { .. } | CliCommand::BackendsRemove { .. }
    ) {
        return run_backends_in(command, workspace).await;
    }
    if matches!(
        command,
        CliCommand::WorkspaceShow
            | CliCommand::WorkspaceCreate { .. }
            | CliCommand::WorkspaceSwitch { .. }
    ) {
        return run_workspace_in(command, workspace).await;
    }
    if matches!(
        command,
        CliCommand::NotesList
            | CliCommand::NotesShow { .. }
            | CliCommand::NotesSearch { .. }
            | CliCommand::NotesLinks { .. }
            | CliCommand::NotesBacklinks { .. }
            | CliCommand::NotesTrash
            | CliCommand::NotesTrashRestore { .. }
            | CliCommand::NotesTrashPurge { .. }
    ) {
        return run_notes_in(command, workspace).await;
    }
    let mut settings = Settings::load().unwrap_or_else(|error| {
        log::warn!(
            "{}",
            i18n::tf(
                "en",
                i18n::keys::KEY_CLI_USING_DEFAULT_SETTINGS,
                &[("error", &error.to_string())]
            )
        );
        Settings::default()
    });
    let chosen = workspace.or_else(|| settings.chosen_workspace());
    if let Some(dir) = &chosen
        && let Err(error) = settings.overlay_workspace_config(dir)
    {
        log::warn!(
            "{}",
            i18n::tf(
                "en",
                i18n::keys::KEY_CLI_IGNORING_WORKSPACE_OVERLAY,
                &[("error", &error.to_string())]
            )
        );
    }
    let session = match chosen {
        Some(dir) => {
            let session = frontend::local_workspace_at(&dir).await?;
            let _ = Settings::record_workspace_in_global(&dir);
            session
        }
        None => frontend::open_local_at(settings.database.path.clone()).await?,
    };
    match command {
        CliCommand::Help => unreachable!("handled above"),
        CliCommand::Completions { .. } => unreachable!("handled above"),
        CliCommand::Backends
        | CliCommand::BackendsAdd { .. }
        | CliCommand::BackendsRemove { .. } => {
            unreachable!("handled above")
        }
        CliCommand::NotesList
        | CliCommand::NotesShow { .. }
        | CliCommand::NotesSearch { .. }
        | CliCommand::NotesLinks { .. }
        | CliCommand::NotesBacklinks { .. }
        | CliCommand::NotesTrash
        | CliCommand::NotesTrashRestore { .. }
        | CliCommand::NotesTrashPurge { .. } => {
            unreachable!("handled above")
        }
        CliCommand::Commands => {
            print!("{}", format_commands(&session.state()));
        }
        CliCommand::Keybindings => {
            let settings = sheetah_model::frontend::Settings::load().unwrap_or_default();
            println!("{}", i18n::t("en", i18n::keys::KEY_CLI_GRID_KEYBINDINGS));
            for (action, chord, _) in settings.keybindings.grid.entries() {
                println!("  {:<24} {}", action, chord);
            }
            println!("{}", i18n::t("en", i18n::keys::KEY_CLI_NOTES_KEYBINDINGS));
            for (action, chord) in settings.keybindings.notes.entries() {
                println!("  {:<24} {}", action, chord);
            }
            let conflicts = settings.keybindings.conflicts();
            if conflicts.is_empty() {
                println!("{}", i18n::t("en", i18n::keys::KEY_CLI_CONFLICTS_NONE));
            } else {
                println!("{}", i18n::t("en", i18n::keys::KEY_CLI_CONFLICTS));
                for conflict in conflicts {
                    println!(
                        "  {}: {} -> {}",
                        conflict.scope,
                        conflict.chord,
                        conflict.actions.join(", ")
                    );
                }
            }
        }
        CliCommand::Tables => {
            print!("{}", format_tables(&session.state().tables));
        }
        CliCommand::TablesTrash => {
            for entry in session.list_table_trash().await? {
                println!(
                    "{}\t{}\t{}",
                    entry.trash_name, entry.table_name, entry.deleted_at_ms
                );
            }
        }
        CliCommand::TablesTrashRestore { entry } => {
            session.restore_table_trash(&entry).await?;
            println!("restored\t{entry}");
        }
        CliCommand::TablesTrashPurge { entry } => {
            let removed = session.purge_table_trash(entry.as_deref()).await?;
            println!("purged\t{removed}");
        }
        CliCommand::Show { table } => {
            select(&session, table.as_deref()).await?;
            let state = session.state();
            print!("{}", csv::write(&state.cells));
        }
        CliCommand::New => {
            session.dispatch(Command::CreateTable).await?;
            println!("{}", session.state().active_table_name());
        }
        CliCommand::Delete { table } => {
            select(&session, Some(&table)).await?;
            session.dispatch(Command::DeleteTable).await?;
        }
        CliCommand::Import { csv } => {
            session.dispatch(Command::BeginImportCsv).await?;
            session.dispatch(Command::InsertText(csv.clone())).await?;
            session.dispatch(Command::Commit).await?;
            println!("{}", session.state().active_table_name());
        }
        CliCommand::Export { table, csv } => {
            select(&session, Some(&table)).await?;
            session.dispatch(Command::BeginExportCsv).await?;
            session.dispatch(Command::InsertText(csv.clone())).await?;
            session.dispatch(Command::Commit).await?;
        }
        CliCommand::Undo => {
            // Spreadsheet history is per-session, so a fresh CLI process
            // reports `nothing to undo`; the command still goes through the
            // shared dispatch path like every interactive frontend.
            session.dispatch(Command::Undo).await?;
            println!("{}", session.state().status);
        }
        CliCommand::Redo => {
            session.dispatch(Command::Redo).await?;
            println!("{}", session.state().status);
        }
        _ => unreachable!("handled before opening the spreadsheet session"),
    }
    Ok(())
}

/// List, show, and search notes in the workspace vault (the settings
/// `notes.vault_path`, layered global + workspace like the interactive
/// shells). Notes commands never open the spreadsheet database.
async fn run_notes_in(
    command: CliCommand,
    workspace: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let mut settings = Settings::load().unwrap_or_else(|error| {
        log::warn!(
            "{}",
            i18n::tf(
                "en",
                i18n::keys::KEY_CLI_USING_DEFAULT_SETTINGS,
                &[("error", &error.to_string())]
            )
        );
        Settings::default()
    });
    let chosen = workspace.or_else(|| settings.chosen_workspace());
    if let Some(dir) = &chosen
        && let Err(error) = settings.overlay_workspace_config(dir)
    {
        log::warn!(
            "{}",
            i18n::tf(
                "en",
                i18n::keys::KEY_CLI_IGNORING_WORKSPACE_OVERLAY,
                &[("error", &error.to_string())]
            )
        );
    }
    if let Some(dir) = &chosen {
        let _ = Settings::record_workspace_in_global(dir);
    }
    let vault = if settings.notes.vault_path.is_absolute() {
        settings.notes.vault_path.clone()
    } else {
        let dir = chosen
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        dir.join(&settings.notes.vault_path)
    };
    let session = frontend::local_notes(vault);
    session.open().await?;
    match command {
        CliCommand::NotesList => {
            for note in &session.state().notes {
                println!(
                    "{}\t{}\t{}",
                    note.id.as_str(),
                    note.title,
                    note.tags.join(",")
                );
            }
        }
        CliCommand::NotesShow { name } => {
            session.select_note_by_name(&name).await?;
            let state = session.state();
            let id = state.selected.expect("show selected a note");
            print!("{}", session.note_source(&id).await?);
        }
        CliCommand::NotesSearch { query } => {
            session.begin_full_text_search();
            session.set_search_query(&query);
            session.run_search().await?;
            for hit in &session.state().search_results {
                println!(
                    "{}\t{}\t{}",
                    hit.id.as_str(),
                    hit.line,
                    hit.detail.replace('\n', " ")
                );
            }
        }
        CliCommand::NotesLinks { name } => {
            session.select_note_by_name(&name).await?;
            for link in &session.state().links {
                let kind = match link.kind {
                    LinkKind::Note => "note",
                    LinkKind::Media => "media",
                };
                let kind = if link.embed {
                    format!("{kind}/embed")
                } else {
                    kind.to_string()
                };
                println!(
                    "{}\t{}\t{}",
                    link.target,
                    kind,
                    link.label.clone().unwrap_or_else(|| link.target.clone())
                );
            }
        }
        CliCommand::NotesBacklinks { name } => {
            session.select_note_by_name(&name).await?;
            for backlink in &session.state().backlinks {
                println!(
                    "{}\t{}\t{}",
                    backlink.id.as_str(),
                    backlink.title,
                    backlink.tags.join(",")
                );
            }
        }
        CliCommand::NotesTrash => {
            for entry in session.list_trash().await? {
                println!(
                    "{}\t{}\t{}",
                    entry.trash_name,
                    entry.note_name.unwrap_or_else(|| "?".to_owned()),
                    entry.title.unwrap_or_default()
                );
            }
        }
        CliCommand::NotesTrashRestore { entry } => {
            session.restore_trashed(&entry).await?;
            let state = session.state();
            if let Some(id) = &state.selected {
                println!("restored\t{}\t{}", id.as_str(), state.title());
            } else {
                println!("restored\t{entry}");
            }
        }
        CliCommand::NotesTrashPurge { entry } => {
            let removed = session.purge_trash(entry.as_deref()).await?;
            println!("purged\t{removed}");
        }
        _ => unreachable!("run_notes only handles notes commands"),
    }
    Ok(())
}

/// Show, create, or switch the active workspace (the workspace config and
/// global recents). Create/switch record the workspace in global settings so
/// the next launch and other shells see it.
async fn run_workspace_in(
    command: CliCommand,
    workspace: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let settings = Settings::load().unwrap_or_default();
    let active = workspace
        .clone()
        .or_else(|| settings.chosen_workspace())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    match command {
        CliCommand::WorkspaceShow => {
            let active = active.canonicalize().unwrap_or(active);
            println!("workspace\t{}", active.display());
            println!("config\t{}", active.join(WORKSPACE_CONFIG_FILE).display());
            let config = WorkspaceConfig::load_or_default(&active.join(WORKSPACE_CONFIG_FILE))?;
            if config.backends.is_empty() {
                println!(
                    "backends\t{}",
                    i18n::t("en", i18n::keys::KEY_CLI_DEFAULT_BACKEND)
                );
            } else {
                for backend in &config.backends {
                    println!(
                        "backend\t{}\t{}\t{}",
                        backend.name,
                        backend.kind,
                        backend.relative_path.display()
                    );
                }
            }
            let recents = Settings::global_path()
                .and_then(|path| Settings::load_from(Some(&path), None).ok())
                .map(|s| s.recent_workspaces)
                .unwrap_or_default();
            for dir in recents {
                let marker = if dir == active {
                    i18n::t("en", i18n::keys::KEY_CLI_ACTIVE_MARKER)
                } else {
                    ""
                };
                println!("recent\t{}{marker}", dir.display());
            }
        }
        CliCommand::WorkspaceCreate { dir } | CliCommand::WorkspaceSwitch { dir } => {
            let dir = PathBuf::from(&dir);
            std::fs::create_dir_all(&dir)?;
            let dir = dir.canonicalize().unwrap_or(dir);
            let config_path = dir.join(WORKSPACE_CONFIG_FILE);
            let _config = WorkspaceConfig::load_or_default(&config_path)?;
            // Ensure a config file exists so the workspace is discoverable.
            if !config_path.exists() {
                WorkspaceConfig::default().write_to(&config_path)?;
            }
            Settings::record_workspace_in_global(&dir)?;
            println!("workspace\t{}", dir.display());
            println!("config\t{}", config_path.display());
        }
        _ => unreachable!("run_workspace_in only handles workspace commands"),
    }
    Ok(())
}

/// List/add/remove workspace backends in the workspace directory's config,
/// mirroring the shells' backend manager flows. Removal requires
/// `--yes`; `--destroy` also deletes the backend's data.
async fn run_backends_in(
    command: CliCommand,
    workspace: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let dir = workspace
        .or_else(|| {
            Settings::load()
                .ok()
                .and_then(|settings| settings.chosen_workspace())
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let config_path = dir.join(WORKSPACE_CONFIG_FILE);
    let mut config = WorkspaceConfig::load_or_default(&config_path)?;
    if config.backends.is_empty() {
        config
            .backends
            .push(frontend::BackendConfig::local_default());
    }
    for backend in &mut config.backends {
        if backend.relative_path.is_relative() {
            backend.relative_path = dir.join(&backend.relative_path);
        }
    }
    let mut workspace = Workspace::open_config(&config).await?;
    match &command {
        CliCommand::Backends => {
            for backend in workspace.backend_configs() {
                let count = workspace.table_count(&backend.name).await?;
                println!(
                    "{}\t{}\t{}\t{}",
                    i18n::tf(
                        "en",
                        i18n::keys::KEY_CLI_BACKENDS_TABLE_COUNT,
                        &[("count", &count.to_string())]
                    ),
                    backend.name,
                    backend.kind,
                    backend.relative_path.display()
                );
            }
        }
        CliCommand::BackendsAdd { kind, name, path } => {
            let path = path
                .clone()
                .map(PathBuf::from)
                .unwrap_or_else(|| frontend::default_backend_path(kind, name));
            workspace.add_backend(kind, name, path).await?;
            persist_backend_configs(&mut config, &workspace, &dir);
            config.write_to(&config_path)?;
            println!(
                "{}",
                i18n::tf("en", i18n::keys::KEY_CLI_BACKEND_ADDED, &[("name", name)])
            );
        }
        CliCommand::BackendsRemove { name, destroy, yes } => {
            if !yes {
                println!(
                    "{}",
                    i18n::tf(
                        "en",
                        i18n::keys::KEY_CLI_BACKEND_REMOVE_NEEDS_CONFIRMATION,
                        &[("name", name)]
                    )
                );
                return Ok(());
            }
            if workspace.backend_configs().len() <= 1 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "cannot remove the only backend",
                )
                .into());
            }
            workspace.remove_backend(name.clone(), *destroy).await?;
            persist_backend_configs(&mut config, &workspace, &dir);
            config.write_to(&config_path)?;
            println!(
                "{}",
                i18n::tf("en", i18n::keys::KEY_CLI_BACKEND_REMOVED, &[("name", name)])
            );
        }
        _ => unreachable!("run_backends only handles backend commands"),
    }
    Ok(())
}

/// Replace the config's backend list with the workspace's live entries,
/// relativizing paths that live under the workspace directory.
fn persist_backend_configs(
    config: &mut WorkspaceConfig,
    workspace: &Workspace,
    dir: &std::path::Path,
) {
    config.backends = workspace
        .backend_configs()
        .into_iter()
        .map(|mut backend| {
            if let Ok(relative) = backend.relative_path.strip_prefix(dir) {
                backend.relative_path = relative.to_path_buf();
            }
            backend
        })
        .collect();
}

/// Select a table by display name or numeric id. `None` keeps the active table.
async fn select(
    session: &frontend::LocalSession,
    needle: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let Some(needle) = needle else {
        return Ok(());
    };
    let id = frontend::resolve_table_id(&session.state().tables, needle).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("no table named or numbered '{needle}'"),
        )
    })?;
    session.select_table(id).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn parses_table_management_commands() {
        assert_eq!(parse(&args(&["tables"])), Ok(CliCommand::Tables));
        assert_eq!(parse(&args(&["new"])), Ok(CliCommand::New));
        assert_eq!(
            parse(&args(&["delete", "Budget"])),
            Ok(CliCommand::Delete {
                table: "Budget".to_string()
            })
        );
        assert_eq!(
            parse(&args(&["show"])),
            Ok(CliCommand::Show { table: None })
        );
        assert_eq!(
            parse(&args(&["show", "Budget"])),
            Ok(CliCommand::Show {
                table: Some("Budget".to_string())
            })
        );
        assert_eq!(parse(&args(&["undo"])), Ok(CliCommand::Undo));
        assert_eq!(parse(&args(&["redo"])), Ok(CliCommand::Redo));
        assert!(parse(&args(&["undo", "extra"])).is_err());
    }

    #[test]
    fn parses_notes_commands() {
        assert_eq!(parse(&args(&["notes"])), Ok(CliCommand::NotesList));
        assert_eq!(parse(&args(&["notes", "list"])), Ok(CliCommand::NotesList));
        assert_eq!(
            parse(&args(&["notes", "show", "Trip"])),
            Ok(CliCommand::NotesShow {
                name: "Trip".to_string()
            })
        );
        assert_eq!(
            parse(&args(&["notes", "search", "hello", "world"])),
            Ok(CliCommand::NotesSearch {
                query: "hello world".to_string()
            })
        );
        assert_eq!(
            parse(&args(&["notes", "links", "Trip"])),
            Ok(CliCommand::NotesLinks {
                name: "Trip".to_string()
            })
        );
        assert_eq!(
            parse(&args(&["notes", "backlinks", "Trip"])),
            Ok(CliCommand::NotesBacklinks {
                name: "Trip".to_string()
            })
        );
        assert!(parse(&args(&["notes", "show"])).is_err());
        assert!(parse(&args(&["notes", "show", "a", "b"])).is_err());
        assert!(parse(&args(&["notes", "links"])).is_err());
        assert!(parse(&args(&["notes", "backlinks", "a", "b"])).is_err());
        assert!(parse(&args(&["notes", "search"])).is_err());
        assert!(parse(&args(&["notes", "frobnicate"])).is_err());
    }

    #[test]
    fn splits_leading_workspace_flag() {
        assert_eq!(
            split_workspace_flag(&args(&["--workspace", "/tmp/ws", "tables"])),
            (Some(PathBuf::from("/tmp/ws")), args(&["tables"]))
        );
        assert_eq!(
            split_workspace_flag(&args(&["--workspace=/tmp/ws", "tables"])),
            (Some(PathBuf::from("/tmp/ws")), args(&["tables"]))
        );
        assert_eq!(
            split_workspace_flag(&args(&["tables"])),
            (None, args(&["tables"]))
        );
        // A missing value falls through to parse, which rejects it.
        assert_eq!(
            split_workspace_flag(&args(&["--workspace"])),
            (None, args(&["--workspace"]))
        );
    }

    #[test]
    fn splits_leading_vault_flag() {
        assert_eq!(
            split_vault_flag(&args(&["--vault", "/tmp/vault"])),
            (Some(PathBuf::from("/tmp/vault")), args(&[]))
        );
        assert_eq!(
            split_vault_flag(&args(&["--vault=/tmp/vault", "tables"])),
            (Some(PathBuf::from("/tmp/vault")), args(&["tables"]))
        );
        assert_eq!(
            split_vault_flag(&args(&["tables"])),
            (None, args(&["tables"]))
        );
        // A missing value falls through to parse, which rejects it.
        assert_eq!(
            split_vault_flag(&args(&["--vault"])),
            (None, args(&["--vault"]))
        );
    }

    #[test]
    fn parses_workspace_commands() {
        assert_eq!(parse(&args(&["workspace"])), Ok(CliCommand::WorkspaceShow));
        assert_eq!(
            parse(&args(&["workspace", "show"])),
            Ok(CliCommand::WorkspaceShow)
        );
        assert_eq!(
            parse(&args(&["workspace", "create", "/tmp/ws"])),
            Ok(CliCommand::WorkspaceCreate {
                dir: "/tmp/ws".to_string()
            })
        );
        assert_eq!(
            parse(&args(&["workspace", "switch", "/tmp/ws"])),
            Ok(CliCommand::WorkspaceSwitch {
                dir: "/tmp/ws".to_string()
            })
        );
        assert!(parse(&args(&["workspace", "nope"])).is_err());
        assert!(parse(&args(&["workspace", "create"])).is_err());
        assert!(parse(&args(&["workspace", "switch"])).is_err());
    }

    #[test]
    fn parses_csv_and_registry_commands() {
        assert_eq!(
            parse(&args(&["import", "leads.csv"])),
            Ok(CliCommand::Import {
                csv: "leads.csv".to_string()
            })
        );
        assert_eq!(
            parse(&args(&["export", "Budget", "out.csv"])),
            Ok(CliCommand::Export {
                table: "Budget".to_string(),
                csv: "out.csv".to_string()
            })
        );
        assert_eq!(parse(&args(&["commands"])), Ok(CliCommand::Commands));
        assert_eq!(parse(&args(&["help"])), Ok(CliCommand::Help));
        assert_eq!(parse(&args(&["--help"])), Ok(CliCommand::Help));
    }

    #[test]
    fn parses_backend_commands() {
        assert_eq!(parse(&args(&["backends"])), Ok(CliCommand::Backends));
        assert_eq!(
            parse(&args(&["backends", "add", "SQLite", "archive"])),
            Ok(CliCommand::BackendsAdd {
                kind: "SQLite".to_string(),
                name: "archive".to_string(),
                path: None,
            })
        );
        assert_eq!(
            parse(&args(&["backends", "add", "SQLite", "archive", "a.db"])),
            Ok(CliCommand::BackendsAdd {
                kind: "SQLite".to_string(),
                name: "archive".to_string(),
                path: Some("a.db".to_string()),
            })
        );
        assert_eq!(
            parse(&args(&["backends", "remove", "archive", "--yes"])),
            Ok(CliCommand::BackendsRemove {
                name: "archive".to_string(),
                destroy: false,
                yes: true,
            })
        );
        assert_eq!(
            parse(&args(&[
                "backends",
                "remove",
                "archive",
                "--destroy",
                "--yes"
            ])),
            Ok(CliCommand::BackendsRemove {
                name: "archive".to_string(),
                destroy: true,
                yes: true,
            })
        );
        assert!(parse(&args(&["backends", "add", "SQLite"])).is_err());
        assert!(parse(&args(&["backends", "remove"])).is_err());
        assert!(parse(&args(&["backends", "remove", "x", "--bogus"])).is_err());
        assert!(parse(&args(&["backends", "frobnicate"])).is_err());
    }

    #[test]
    fn parses_shell_completions() {
        assert_eq!(
            parse(&args(&["completions", "bash"])),
            Ok(CliCommand::Completions {
                shell: CompletionShell::Bash
            })
        );
        assert_eq!(
            parse(&args(&["completions", "zsh"])),
            Ok(CliCommand::Completions {
                shell: CompletionShell::Zsh
            })
        );
        assert_eq!(
            parse(&args(&["completions", "fish"])),
            Ok(CliCommand::Completions {
                shell: CompletionShell::Fish
            })
        );
        assert_eq!(
            parse(&args(&["completions", "powershell"])),
            Ok(CliCommand::Completions {
                shell: CompletionShell::PowerShell
            })
        );
        assert!(parse(&args(&["completions", "tcsh"])).is_err());
        assert!(parse(&args(&["completions"])).is_err());
    }

    #[test]
    fn completion_scripts_include_sheetah_tui_commands() {
        for shell in [
            CompletionShell::Bash,
            CompletionShell::Zsh,
            CompletionShell::Fish,
            CompletionShell::PowerShell,
        ] {
            let script = shell.script();
            assert!(script.contains("sheetah-tui"), "{shell:?}");
            assert!(script.contains("completions"), "{shell:?}");
            assert!(script.contains("export"), "{shell:?}");
            assert!(script.contains("import"), "{shell:?}");
            assert!(script.contains("notes"), "{shell:?}");
        }
    }

    #[test]
    fn resolves_tables_by_name_or_numeric_id() {
        let tables = vec![
            TableSummary {
                id: TableId::new(1),
                name: "Budget".to_string(),
            },
            TableSummary {
                id: TableId::new(2),
                name: "Leads".to_string(),
            },
        ];
        assert_eq!(
            frontend::resolve_table_id(&tables, "Leads"),
            Some(TableId::new(2))
        );
        assert_eq!(
            frontend::resolve_table_id(&tables, "1"),
            Some(TableId::new(1))
        );
        assert_eq!(frontend::resolve_table_id(&tables, "99"), None);
        assert_eq!(frontend::resolve_table_id(&tables, "Missing"), None);
        assert_eq!(frontend::resolve_table_id(&[], "1"), None);
    }

    #[test]
    fn rejects_missing_extra_and_unknown_arguments() {
        assert_eq!(parse(&[]), Err("missing command".to_string()));
        assert_eq!(
            parse(&args(&["tables", "extra"])),
            Err(
                "unknown tables subcommand 'extra'; expected list, trash, restore, or purge"
                    .to_string()
            )
        );
        assert_eq!(
            parse(&args(&["delete"])),
            Err("delete takes exactly one table name".to_string())
        );
        assert_eq!(
            parse(&args(&["show", "a", "b"])),
            Err("show takes at most one table name".to_string())
        );
        assert_eq!(
            parse(&args(&["import"])),
            Err("import takes exactly one CSV path".to_string())
        );
        assert_eq!(
            parse(&args(&["export", "only-one"])),
            Err("export takes a table name and a CSV path".to_string())
        );
        assert_eq!(
            parse(&args(&["frobnicate"])),
            Err("unknown command 'frobnicate'".to_string())
        );
    }

    fn assert_golden(name: &str, actual: &str) {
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

    #[test]
    fn golden_help_text() {
        assert_golden("cli_help.txt", HELP);
    }

    #[test]
    fn golden_commands_empty_state() {
        let state = SpreadsheetState::default();
        assert_golden("cli_commands_empty.txt", &format_commands(&state));
    }

    #[test]
    fn golden_commands_active_table_state() {
        let state = SpreadsheetState {
            tables: vec![TableSummary {
                id: TableId::new(1),
                name: "Budget".to_string(),
            }],
            table_id: Some(TableId::new(1)),
            column_names: vec!["A".to_string()],
            cells: vec![vec![String::new()]],
            row_order: vec![0],
            ..Default::default()
        };
        assert_golden("cli_commands_active_table.txt", &format_commands(&state));
    }

    #[test]
    fn golden_tables_format() {
        let tables = vec![
            TableSummary {
                id: TableId::new(1),
                name: "Budget".to_string(),
            },
            TableSummary {
                id: TableId::new(2),
                name: "Notes".to_string(),
            },
        ];
        assert_golden("cli_tables.txt", &format_tables(&tables));
    }
}
