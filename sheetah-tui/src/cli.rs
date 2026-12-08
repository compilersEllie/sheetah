//! Headless command-line frontend over the shared spreadsheet session.
//!
//! The interactive TUI, the CLI, and the GPUI shell all drive the same
//! `SpreadsheetSession`; the CLI takes its arguments from `argv` instead of a terminal or a
//! window. Without a command, `main` opens the interactive TUI.

use sheetah_model::{
    backend::{BackendOptions, TableSummary},
    backends::sqlite::SqliteBackend,
    command::palette_entries,
    csv,
    session::SpreadsheetSession,
    settings::Settings,
    table::TableId,
};
use std::{error::Error, io, sync::Arc};
use tokio::sync::RwLock;

pub const HELP: &str = "\
Usage: sheetah-tui [COMMAND]

Without a command, opens the interactive spreadsheet TUI.

Commands:
  commands              List the commands shared by the palette and the CLI
  tables                List stored tables
  show [TABLE]          Print a table as CSV (the active table by default)
  new                   Create a table and make it active
  delete TABLE          Delete a table
  import CSV            Import a CSV file as a new table
  export TABLE CSV      Export a table to a CSV file
  completions SHELL     Print shell completion (bash, zsh, fish, powershell)
  help                  Show this help
";

/// One parsed command-line invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CliCommand {
    Help,
    Commands,
    Tables,
    Show { table: Option<String> },
    New,
    Delete { table: String },
    Import { csv: String },
    Export { table: String, csv: String },
    Completions { shell: CompletionShell },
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
pub fn parse(args: &[String]) -> Result<CliCommand, String> {
    let Some((command, rest)) = args.split_first() else {
        return Err("missing command".to_string());
    };
    match command.as_str() {
        "help" | "--help" | "-h" => Ok(CliCommand::Help),
        "commands" => no_args(rest, CliCommand::Commands),
        "tables" => no_args(rest, CliCommand::Tables),
        "show" => match rest {
            [] => Ok(CliCommand::Show { table: None }),
            [table] => Ok(CliCommand::Show {
                table: Some(table.clone()),
            }),
            _ => Err("show takes at most one table name".to_string()),
        },
        "new" => no_args(rest, CliCommand::New),
        "delete" => match rest {
            [table] => Ok(CliCommand::Delete {
                table: table.clone(),
            }),
            _ => Err("delete takes exactly one table name".to_string()),
        },
        "import" => match rest {
            [csv] => Ok(CliCommand::Import { csv: csv.clone() }),
            _ => Err("import takes exactly one CSV path".to_string()),
        },
        "export" => match rest {
            [table, csv] => Ok(CliCommand::Export {
                table: table.clone(),
                csv: csv.clone(),
            }),
            _ => Err("export takes a table name and a CSV path".to_string()),
        },
        "completions" => match rest {
            [shell] => CompletionShell::parse(shell)
                .map(|shell| CliCommand::Completions { shell })
                .ok_or_else(|| {
                    format!("unknown shell '{shell}'; expected bash, zsh, fish, or powershell")
                }),
            _ => Err("completions takes exactly one shell".to_string()),
        },
        other => Err(format!("unknown command '{other}'")),
    }
}

fn no_args(rest: &[String], command: CliCommand) -> Result<CliCommand, String> {
    if rest.is_empty() {
        Ok(command)
    } else {
        Err("unexpected arguments".to_string())
    }
}

/// Run one CLI command against the local SQLite database.
pub async fn run(command: CliCommand) -> Result<(), Box<dyn Error>> {
    if command == CliCommand::Help {
        print!("{HELP}");
        return Ok(());
    }
    if let CliCommand::Completions { shell } = command {
        print!("{}", shell.script());
        return Ok(());
    }
    let settings = Settings::load().unwrap_or_else(|error| {
        eprintln!("sheetah: {error}; using default settings");
        Settings::default()
    });
    let backend = Arc::new(RwLock::new(SqliteBackend::new(
        BackendOptions::local_sqlite_at(settings.database.path.clone()),
    )));
    let session = SpreadsheetSession::opened(backend).await?;
    match command {
        CliCommand::Help => unreachable!("handled above"),
        CliCommand::Completions { .. } => unreachable!("handled above"),
        CliCommand::Commands => {
            for entry in palette_entries(&session.state()) {
                println!("{:<20} {}", entry.id, entry.label);
            }
        }
        CliCommand::Tables => {
            for table in session.state().tables {
                println!("{}\t{}", table.id.raw(), table.name);
            }
        }
        CliCommand::Show { table } => {
            select(&session, table.as_deref()).await?;
            let state = session.state();
            print!("{}", csv::write(&state.cells));
        }
        CliCommand::New => {
            session.create_table().await?;
            println!("{}", session.state().active_table_name());
        }
        CliCommand::Delete { table } => {
            select(&session, Some(&table)).await?;
            session.request_delete();
            session.confirm_delete().await?;
        }
        CliCommand::Import { csv } => {
            session.import_csv(csv).await?;
            println!("{}", session.state().active_table_name());
        }
        CliCommand::Export { table, csv } => {
            select(&session, Some(&table)).await?;
            session.export_csv(csv).await?;
        }
    }
    Ok(())
}

/// Select a table by display name or numeric id. `None` keeps the active table.
async fn select(
    session: &SpreadsheetSession<SqliteBackend>,
    needle: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let Some(needle) = needle else {
        return Ok(());
    };
    let id = resolve_table(&session.state().tables, needle).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("no table named or numbered '{needle}'"),
        )
    })?;
    session.select_table(id).await?;
    Ok(())
}

/// Match a table by numeric id first, then by display name.
fn resolve_table(tables: &[TableSummary], needle: &str) -> Option<TableId> {
    needle
        .parse::<u128>()
        .ok()
        .and_then(|id| {
            tables
                .iter()
                .find(|table| table.id.raw() == id)
                .map(|table| table.id)
        })
        .or_else(|| {
            tables
                .iter()
                .find(|table| table.name == needle)
                .map(|table| table.id)
        })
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
        assert_eq!(resolve_table(&tables, "Leads"), Some(TableId::new(2)));
        assert_eq!(resolve_table(&tables, "1"), Some(TableId::new(1)));
        assert_eq!(resolve_table(&tables, "99"), None);
        assert_eq!(resolve_table(&tables, "Missing"), None);
        assert_eq!(resolve_table(&[], "1"), None);
    }

    #[test]
    fn rejects_missing_extra_and_unknown_arguments() {
        assert_eq!(parse(&[]), Err("missing command".to_string()));
        assert_eq!(
            parse(&args(&["tables", "extra"])),
            Err("unexpected arguments".to_string())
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
}
