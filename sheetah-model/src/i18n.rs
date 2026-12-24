//! Minimal localisation scaffolding.
//!
//! Off-the-shelf locale *detection* is provided by `sys-locale` in frontends; this module owns
//! the model-side locale preference resolution and a small key -> string catalog. The default
//! catalog is English (`assets/i18n/en.json`). Missing keys fall back to English, then to the key
//! itself (so lookups never panic) and are caught by tests/lint.

use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// Embedded English catalog (source of truth for the key set).
pub const EN_JSON: &str = include_str!("../../assets/i18n/en.json");

/// A flat string catalog for one locale.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    locale: String,
    messages: BTreeMap<String, String>,
}

impl Catalog {
    /// Parse a flat JSON object (`{"key": "value"}`) into a catalog.
    pub fn from_json(locale: impl Into<String>, json: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let obj = value
            .as_object()
            .ok_or_else(|| "i18n catalog must be a JSON object".to_owned())?;
        let mut messages = BTreeMap::new();
        for (key, value) in obj {
            let text = value
                .as_str()
                .ok_or_else(|| format!("i18n key '{key}' must have a string value"))?;
            messages.insert(key.clone(), text.to_owned());
        }
        Ok(Self {
            locale: locale.into(),
            messages,
        })
    }

    /// The locale tag for this catalog.
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// Look up a key, returning `None` when missing.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.messages.get(key).map(String::as_str)
    }

    /// All keys in this catalog.
    pub fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.messages.keys().map(String::as_str)
    }

    /// Number of messages.
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    /// Whether the catalog is empty.
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }
}

/// The embedded English catalog.
pub fn english_catalog() -> &'static Catalog {
    static EN: OnceLock<Catalog> = OnceLock::new();
    EN.get_or_init(|| {
        Catalog::from_json("en", EN_JSON).expect("embedded en.json i18n catalog must be valid")
    })
}

/// Resolve the best catalog for a locale tag.
///
/// Scaffolding: only the embedded English catalog is registered; unknown locales fall back to
/// English. Future locales can be added as `assets/i18n/<tag>.json` and registered here.
pub fn catalog_for(locale: &str) -> &'static Catalog {
    let _ = locale;
    english_catalog()
}

/// Look up a key for `locale`, falling back to English, then to the key itself.
pub fn t<'a>(locale: &str, key: &'a str) -> &'a str {
    if let Some(value) = catalog_for(locale).get(key) {
        return value;
    }
    if let Some(value) = english_catalog().get(key) {
        return value;
    }
    key
}

/// Look up a key and interpolate `{name}` placeholders from `args`.
pub fn tf(locale: &str, key: &str, args: &[(&str, &str)]) -> String {
    let mut out = t(locale, key).to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Resolve an explicit/auto locale preference using an optional detected system locale.
///
/// `detected` should come from an off-the-shelf detector such as `sys-locale`.
pub fn resolve_locale(
    preference: &crate::settings::LocalePreference,
    detected: Option<&str>,
) -> String {
    preference.resolve(detected).to_owned()
}

/// Known UI message keys used by the TUI pilot.
pub mod keys {
    pub const TUI_STATUS_HELP: &str = "tui.status.help";
    pub const TUI_STATUS_NOTES: &str = "tui.status.notes";
    pub const TUI_STATUS_TABLES: &str = "tui.status.tables";
    pub const TUI_STATUS_TREE: &str = "tui.status.tree";
    pub const TUI_STATUS_GRID: &str = "tui.status.grid";
    pub const TUI_PROMPT_NEW_FOLDER: &str = "tui.prompt.new_folder";
    pub const TUI_PROMPT_RENAME: &str = "tui.prompt.rename";
    pub const TUI_PROMPT_LINK_TARGET: &str = "tui.prompt.link_target";
    pub const TUI_LABEL_WORKSPACE: &str = "tui.label.workspace";
    pub const TUI_LABEL_WORKSPACE_DEFAULT: &str = "tui.label.workspace_default";
    pub const TUI_LABEL_GRID: &str = "tui.label.grid";
    pub const TUI_LABEL_COLUMN: &str = "tui.label.column";
    pub const TUI_LABEL_COMMANDS: &str = "tui.label.commands";
    pub const TUI_LABEL_NO_MATCHING_COMMANDS: &str = "tui.label.no_matching_commands";
    pub const TUI_LABEL_NO_MATCHING_CHOICES: &str = "tui.label.no_matching_choices";
    pub const TUI_LABEL_TYPE_TO_FILTER: &str = "tui.label.type_to_filter";
    pub const TUI_LABEL_TYPE_TO_ANSWER: &str = "tui.label.type_to_answer";
    pub const TUI_LABEL_TREE_EMPTY: &str = "tui.label.tree_empty";
    pub const TUI_HELP_LINE: &str = "tui.help.line";
    pub const TUI_PROMPT_PATH_HINT: &str = "tui.prompt.path_hint";
    pub const TUI_NOTES_LOADING: &str = "tui.notes.loading";
    pub const TUI_NOTES_READY: &str = "tui.notes.ready";
    pub const TUI_NOTES_NONE: &str = "tui.notes.none";
    pub const NOTES_STATUS_SAVED: &str = "notes.status.saved";
    pub const NOTES_STATUS_READY: &str = "notes.status.ready";
    pub const NOTES_STATUS_RESTORED: &str = "notes.status.restored";
    pub const NOTES_STATUS_BOOKMARKED: &str = "notes.status.bookmarked";
    pub const NOTES_STATUS_BOOKMARK_REMOVED: &str = "notes.status.bookmark_removed";
    pub const NOTES_STATUS_PINNED: &str = "notes.status.pinned";
    pub const NOTES_STATUS_UNPINNED: &str = "notes.status.unpinned";
    pub const MODEL_SEARCH_PLACEHOLDER: &str = "model.search.placeholder";
    pub const MODEL_SEARCH_NO_MATCHES: &str = "model.search.no_matches";
    pub const MODEL_SEARCH_QUICK_SWITCH_PLACEHOLDER: &str = "model.search.quick_switch_placeholder";
    pub const MODEL_NOTE_DEFAULT: &str = "model.note.default";
    pub const MODEL_CELL_EMPTY: &str = "model.cell.empty";
    pub const UI_SETTINGS: &str = "ui.settings";
    pub const UI_FILES: &str = "ui.files";
    pub const UI_NOTES: &str = "ui.notes";
    pub const UI_TABLES: &str = "ui.tables";
    pub const UI_SAVE: &str = "ui.save";
    pub const UI_CANCEL: &str = "ui.cancel";
    pub const UI_RECORD: &str = "ui.record";
    pub const UI_SEARCH: &str = "ui.search";
    pub const UI_CLOSE: &str = "ui.close";
    pub const UI_DELETE: &str = "ui.delete";
    pub const UI_RENAME: &str = "ui.rename";
    pub const UI_OPEN: &str = "ui.open";
    pub const UI_BACK: &str = "ui.back";
    pub const UI_NEW_NOTE: &str = "ui.new_note";
    pub const UI_WORKSPACE: &str = "ui.workspace";
    pub const UI_TABLE: &str = "ui.table";
    pub const UI_COLUMN: &str = "ui.column";
    pub const UI_VIEW: &str = "ui.view";
    pub const UI_FILTER: &str = "ui.filter";
    pub const UI_SORT: &str = "ui.sort";
    pub const UI_NAME: &str = "ui.name";
    pub const UI_TYPE: &str = "ui.type";
    pub const UI_ROW: &str = "ui.row";
    pub const UI_ROWS: &str = "ui.rows";
    pub const UI_VALUE: &str = "ui.value";
    pub const UI_IMPORT_CSV: &str = "ui.import_csv";
    pub const UI_EXPORT_CSV: &str = "ui.export_csv";
    pub const UI_IMPORT: &str = "ui.import";
    pub const UI_EXPORT: &str = "ui.export";
    pub const UI_LINKS: &str = "ui.links";
    pub const UI_BACKLINKS: &str = "ui.backlinks";
    pub const UI_UNDO: &str = "ui.undo";
    pub const UI_REDO: &str = "ui.redo";
    pub const UI_APPEARANCE: &str = "ui.appearance";
    pub const UI_THEME: &str = "ui.theme";
    pub const UI_FILE_PICKER: &str = "ui.file_picker";
    pub const UI_KEYBINDINGS: &str = "ui.keybindings";
    pub const UI_CONFLICTS: &str = "ui.conflicts";
    pub const UI_STORAGE: &str = "ui.storage";
    pub const UI_FIND: &str = "ui.find";
    pub const UI_NEXT: &str = "ui.next";
    pub const UI_REPLACE: &str = "ui.replace";
    pub const UI_RESET: &str = "ui.reset";
    pub const UI_GLOBAL: &str = "ui.global";
    pub const UI_NEW_VIEW: &str = "ui.new_view";
    pub const UI_NO_WORKSPACE: &str = "ui.no_workspace";
    pub const UI_NO_MATCHING_COMMANDS: &str = "ui.no_matching_commands";
    pub const UI_NO_MATCHING_CHOICES: &str = "ui.no_matching_choices";
    pub const UI_KEYBOARD_SHORTCUTS: &str = "ui.keyboard_shortcuts";
    pub const UI_RANDOM_FILE: &str = "ui.random_file";
    pub const UI_TAG_RESULTS: &str = "ui.tag_results";
    pub const UI_SEARCH_TAGS: &str = "ui.search_tags";
    pub const UI_CHOOSE_VAULT: &str = "ui.choose_vault";
    pub const UI_CHOOSE_NOTES_VAULT: &str = "ui.choose_notes_vault";
    pub const UI_INSERT_ROW: &str = "ui.insert_row";
    pub const UI_INSERT_COLUMN: &str = "ui.insert_column";
    pub const UI_DELETE_ROW: &str = "ui.delete_row";
    pub const UI_DELETE_COLUMN: &str = "ui.delete_column";
    pub const UI_MOVE_COL: &str = "ui.move_col";
    pub const UI_RANDOM_TABLE: &str = "ui.random_table";
    pub const UI_QUERY: &str = "ui.query";
    pub const UI_REPLACEMENT: &str = "ui.replacement";
    pub const UI_SCOPE: &str = "ui.scope";
    pub const UI_BACK_TO_SETTINGS: &str = "ui.back_to_settings";
    pub const UI_OPEN_PANEL: &str = "ui.open_panel";
    pub const UI_LOOK_UP: &str = "ui.look_up";
    pub const UI_SET: &str = "ui.set";
    pub const UI_CREATE_WORKSPACE: &str = "ui.create_workspace";
    pub const UI_SWITCH_WORKSPACE: &str = "ui.switch_workspace";
    pub const UI_ADD_BACKEND: &str = "ui.add_backend";
    pub const UI_WORKSPACE_SWITCH_FAILED: &str = "ui.workspace_switch_failed";
    pub const UI_IMPORTED: &str = "ui.imported";
    pub const UI_IMPORT_FAILED: &str = "ui.import_failed";
    pub const UI_EXPORTED_TO: &str = "ui.exported_to";
    pub const UI_EXPORT_FAILED: &str = "ui.export_failed";
    pub const UI_BACKEND_ADDED: &str = "ui.backend_added";
    pub const UI_ADD_BACKEND_FAILED: &str = "ui.add_backend_failed";
    pub const UI_MODE: &str = "ui.mode";
    pub const UI_VALUES: &str = "ui.values";
    pub const UI_FORMULAS: &str = "ui.formulas";
    pub const UI_BOTH: &str = "ui.both";
    pub const UI_FIND_NEXT: &str = "ui.find_next";
    pub const UI_SKIP: &str = "ui.skip";
    pub const UI_REPLACE_ALL: &str = "ui.replace_all";
    pub const UI_RANDOM: &str = "ui.random";
    pub const UI_BOOKMARK: &str = "ui.bookmark";
    pub const UI_PIN: &str = "ui.pin";
    pub const UI_TRASH: &str = "ui.trash";
    pub const UI_RESTORE: &str = "ui.restore";
    pub const UI_PURGE: &str = "ui.purge";
    pub const UI_PURGE_ALL: &str = "ui.purge_all";
    pub const UI_TRASH_EMPTY: &str = "ui.trash_empty";
    pub const UI_TABLE_TRASH: &str = "ui.table_trash";
    pub const UI_NO_TRASHED_TABLES: &str = "ui.no_trashed_tables";
    pub const UI_RESTORE_TABLE: &str = "ui.restore_table";
    pub const UI_PURGE_TABLE: &str = "ui.purge_table";
    pub const UI_PURGE_ALL_TABLES: &str = "ui.purge_all_tables";
    pub const UI_DELETE_PERMANENTLY: &str = "ui.delete_permanently";
    pub const UI_CONFIRM_PERMANENT_DELETE: &str = "ui.confirm_permanent_delete";
    pub const UI_PROPERTIES: &str = "ui.properties";
    pub const UI_FILE: &str = "ui.file";
    pub const UI_USE_THIS_FOLDER: &str = "ui.use_this_folder";
    pub const UI_OPENING_WORKSPACE: &str = "ui.opening_workspace";
    pub const UI_WORKSPACE_TREE: &str = "ui.workspace_tree";
    pub const UI_MOVE: &str = "ui.move";
    pub const UI_RENAME_TO: &str = "ui.rename_to";
    pub const UI_NEW_FOLDER: &str = "ui.new_folder";
    pub const UI_NEW_FOLDER_NAME: &str = "ui.new_folder_name";
    pub const UI_TYPE_YOUR_ANSWER: &str = "ui.type_your_answer";
    pub const UI_HIDE_TRASH: &str = "ui.hide_trash";
    pub const UI_EMPTY_TRASH: &str = "ui.empty_trash";
    pub const UI_TAP_TO_START_WRITING: &str = "ui.tap_to_start_writing";
    pub const UI_NO_MATCHING_NOTES: &str = "ui.no_matching_notes";
    pub const UI_SEARCH_NOTES: &str = "ui.search_notes";
    pub const UI_FILTER_TABLES_BY_TAG: &str = "ui.filter_tables_by_tag";
    pub const UI_APPLY: &str = "ui.apply";
    pub const UI_CLEAR: &str = "ui.clear";
    pub const UI_NO_TAG_FILTER: &str = "ui.no_tag_filter";
    pub const UI_VAULT: &str = "ui.vault";
    pub const UI_TABLE_TAGS: &str = "ui.table_tags";
    pub const UI_FILTER_LABEL: &str = "ui.filter_label";
    pub const STATUS_READY: &str = "status.ready";
    pub const STATUS_SAVED: &str = "status.saved";
    pub const STATUS_NOTES_VAULT_UNCHANGED: &str = "status.notes_vault_unchanged";
    pub const STATUS_NOTES_VAULT_REQUESTED: &str = "status.notes_vault_requested";
    pub const STATUS_NOTES_MIGRATION_REQUESTED: &str = "status.notes_migration_requested";
    pub const STATUS_SEARCH_NO_MATCHES: &str = "status.search_no_matches";
    pub const STATUS_REPLACE_NO_MORE_MATCHES: &str = "status.replace_no_more_matches";
    pub const STATUS_REPLACE_NO_MATCHES: &str = "status.replace_no_matches";
    pub const STATUS_REPLACE_MATCH_SELECTED: &str = "status.replace_match_selected";
    pub const STATUS_REPLACED_OCCURRENCES: &str = "status.replaced_occurrences";
    pub const ERROR_VIEW_NAME_EMPTY: &str = "error.view_name_empty";
    pub const ERROR_NAME_RESERVED: &str = "error.name_reserved";
    pub const ERROR_VIEW_NAME_EXISTS: &str = "error.view_name_exists";
    pub const ERROR_TABLE_NAME_EMPTY: &str = "error.table_name_empty";
    pub const ERROR_TAG_REQUIRED: &str = "error.tag_required";
    pub const ERROR_FILE_PATH_REQUIRED: &str = "error.file_path_required";
    pub const ERROR_CANNOT_DELETE_LAST_VIEW: &str = "error.cannot_delete_last_view";
    pub const KEY_CLI_UNEXPECTED_ARGUMENTS: &str = "cli.unexpected_arguments";
    pub const KEY_CLI_SHOW_TAKES_AT_MOST_ONE_TABLE: &str = "cli.show_takes_at_most_one_table";
    pub const KEY_CLI_DELETE_TAKES_EXACTLY_ONE_TABLE: &str = "cli.delete_takes_exactly_one_table";
    pub const KEY_CLI_IMPORT_TAKES_EXACTLY_ONE_CSV: &str = "cli.import_takes_exactly_one_csv";
    pub const KEY_CLI_EXPORT_TAKES_TABLE_AND_CSV: &str = "cli.export_takes_table_and_csv";
    pub const KEY_CLI_COMPLETIONS_UNKNOWN_SHELL: &str = "cli.completions_unknown_shell";
    pub const KEY_CLI_COMPLETIONS_TAKES_ONE_SHELL: &str = "cli.completions_takes_one_shell";
    pub const KEY_CLI_TABLES_TRASH_TAKES_NO_ARGS: &str = "cli.tables_trash_takes_no_args";
    pub const KEY_CLI_TABLES_RESTORE_TAKES_ONE_ENTRY: &str = "cli.tables_restore_takes_one_entry";
    pub const KEY_CLI_TABLES_PURGE_TAKES_AT_MOST_ONE_ENTRY: &str =
        "cli.tables_purge_takes_at_most_one_entry";
    pub const KEY_CLI_UNKNOWN_TABLES_SUBCOMMAND: &str = "cli.unknown_tables_subcommand";
    pub const KEY_CLI_NOTES_SHOW_TAKES_ONE_NAME: &str = "cli.notes_show_takes_one_name";
    pub const KEY_CLI_NOTES_LINKS_TAKES_ONE_NAME: &str = "cli.notes_links_takes_one_name";
    pub const KEY_CLI_NOTES_BACKLINKS_TAKES_ONE_NAME: &str = "cli.notes_backlinks_takes_one_name";
    pub const KEY_CLI_NOTES_SEARCH_TAKES_QUERY: &str = "cli.notes_search_takes_query";
    pub const KEY_CLI_NOTES_TRASH_TAKES_NO_ARGS: &str = "cli.notes_trash_takes_no_args";
    pub const KEY_CLI_NOTES_RESTORE_TAKES_ONE_ENTRY: &str = "cli.notes_restore_takes_one_entry";
    pub const KEY_CLI_NOTES_PURGE_TAKES_AT_MOST_ONE_ENTRY: &str =
        "cli.notes_purge_takes_at_most_one_entry";
    pub const KEY_CLI_UNKNOWN_NOTES_SUBCOMMAND: &str = "cli.unknown_notes_subcommand";
    pub const KEY_CLI_WORKSPACE_CREATE_TAKES_ONE_DIR: &str = "cli.workspace_create_takes_one_dir";
    pub const KEY_CLI_WORKSPACE_SWITCH_TAKES_ONE_DIR: &str = "cli.workspace_switch_takes_one_dir";
    pub const KEY_CLI_UNKNOWN_WORKSPACE_SUBCOMMAND: &str = "cli.unknown_workspace_subcommand";
    pub const KEY_CLI_BACKENDS_ADD_ARGS: &str = "cli.backends_add_args";
    pub const KEY_CLI_UNKNOWN_BACKENDS_REMOVE_FLAG: &str = "cli.unknown_backends_remove_flag";
    pub const KEY_CLI_BACKENDS_REMOVE_TAKES_ONE_NAME: &str = "cli.backends_remove_takes_one_name";
    pub const KEY_CLI_UNKNOWN_BACKENDS_SUBCOMMAND: &str = "cli.unknown_backends_subcommand";
    pub const KEY_CLI_IGNORING_WORKSPACE_OVERLAY: &str = "cli.ignoring_workspace_overlay";
    pub const KEY_CLI_WORKSPACE_ATTACH_FAILED: &str = "cli.workspace_attach_failed";
    pub const KEY_CLI_WORKSPACE_TREE_LOAD_FAILED: &str = "cli.workspace_tree_load_failed";
    pub const KEY_CLI_WORKSPACE_TREE_RESYNC_FAILED: &str = "cli.workspace_tree_resync_failed";
    pub const KEY_CLI_VAULT_WATCHER_UNAVAILABLE: &str = "cli.vault_watcher_unavailable";
    pub const KEY_CLI_CANNOT_WATCH_VAULT: &str = "cli.cannot_watch_vault";
    pub const KEY_CLI_VAULT_WATCH_ERROR: &str = "cli.vault_watch_error";
    pub const KEY_CLI_NOTES_REFRESH_FAILED: &str = "cli.notes_refresh_failed";
    pub const KEY_CLI_GRID_KEYBINDINGS: &str = "cli.grid_keybindings";
    pub const KEY_CLI_NOTES_KEYBINDINGS: &str = "cli.notes_keybindings";
    pub const KEY_CLI_CONFLICTS_NONE: &str = "cli.conflicts_none";
    pub const KEY_CLI_CONFLICTS: &str = "cli.conflicts";
    pub const KEY_CLI_BACKENDS_TABLE_COUNT: &str = "cli.backends_table_count";
    pub const KEY_CLI_BACKEND_ADDED: &str = "cli.backend_added";
    pub const KEY_CLI_BACKEND_REMOVE_NEEDS_CONFIRMATION: &str =
        "cli.backend_remove_needs_confirmation";
    pub const KEY_CLI_BACKEND_REMOVED: &str = "cli.backend_removed";
    pub const KEY_CLI_DEFAULT_BACKEND: &str = "cli.default_backend";
    pub const KEY_CLI_ACTIVE_MARKER: &str = "cli.active_marker";
    pub const KEY_CLI_USING_DEFAULT_SETTINGS: &str = "cli.using_default_settings";
    pub const KEY_CLI_UNKNOWN_COMMAND: &str = "cli.unknown_command";
    pub const KEY_CLI_MISSING_COMMAND: &str = "cli.missing_command";
    pub const KEY_ERROR_GENERIC: &str = "error.generic";
    pub const KEY_ERROR_INVALID_REGEX: &str = "error.invalid_regex";
    pub const KEY_ERROR_UNKNOWN_KEYBINDING: &str = "error.unknown_keybinding";
    pub const KEY_ERROR_UNKNOWN_THEME: &str = "error.unknown_theme";
    pub const KEY_ERROR_CSV_NO_RECORDS: &str = "error.csv_no_records";
    pub const KEY_ERROR_CSV_OPERATION: &str = "error.csv_operation";

    /// Keys that must exist in the default English catalog.
    pub const ALL: &[&str] = &[
        TUI_STATUS_HELP,
        TUI_STATUS_NOTES,
        TUI_STATUS_TABLES,
        TUI_STATUS_TREE,
        TUI_STATUS_GRID,
        TUI_PROMPT_NEW_FOLDER,
        TUI_PROMPT_RENAME,
        TUI_PROMPT_LINK_TARGET,
        TUI_LABEL_WORKSPACE,
        TUI_LABEL_WORKSPACE_DEFAULT,
        TUI_LABEL_GRID,
        TUI_LABEL_COLUMN,
        TUI_LABEL_COMMANDS,
        TUI_LABEL_NO_MATCHING_COMMANDS,
        TUI_LABEL_NO_MATCHING_CHOICES,
        TUI_LABEL_TYPE_TO_FILTER,
        TUI_LABEL_TYPE_TO_ANSWER,
        TUI_LABEL_TREE_EMPTY,
        TUI_HELP_LINE,
        TUI_PROMPT_PATH_HINT,
        TUI_NOTES_LOADING,
        TUI_NOTES_READY,
        TUI_NOTES_NONE,
        NOTES_STATUS_SAVED,
        NOTES_STATUS_READY,
        NOTES_STATUS_RESTORED,
        NOTES_STATUS_BOOKMARKED,
        NOTES_STATUS_BOOKMARK_REMOVED,
        NOTES_STATUS_PINNED,
        NOTES_STATUS_UNPINNED,
        MODEL_SEARCH_PLACEHOLDER,
        MODEL_SEARCH_NO_MATCHES,
        MODEL_SEARCH_QUICK_SWITCH_PLACEHOLDER,
        MODEL_NOTE_DEFAULT,
        MODEL_CELL_EMPTY,
        UI_SETTINGS,
        UI_FILES,
        UI_NOTES,
        UI_TABLES,
        UI_SAVE,
        UI_CANCEL,
        UI_RECORD,
        UI_SEARCH,
        UI_CLOSE,
        UI_DELETE,
        UI_RENAME,
        UI_OPEN,
        UI_BACK,
        UI_NEW_NOTE,
        UI_WORKSPACE,
        UI_TABLE,
        UI_COLUMN,
        UI_VIEW,
        UI_FILTER,
        UI_SORT,
        UI_NAME,
        UI_TYPE,
        UI_ROW,
        UI_ROWS,
        UI_VALUE,
        UI_IMPORT_CSV,
        UI_EXPORT_CSV,
        UI_IMPORT,
        UI_EXPORT,
        UI_LINKS,
        UI_BACKLINKS,
        UI_UNDO,
        UI_REDO,
        UI_APPEARANCE,
        UI_THEME,
        UI_FILE_PICKER,
        UI_KEYBINDINGS,
        UI_CONFLICTS,
        UI_STORAGE,
        UI_FIND,
        UI_NEXT,
        UI_REPLACE,
        UI_RESET,
        UI_GLOBAL,
        UI_NEW_VIEW,
        UI_NO_WORKSPACE,
        UI_NO_MATCHING_COMMANDS,
        UI_NO_MATCHING_CHOICES,
        UI_KEYBOARD_SHORTCUTS,
        UI_RANDOM_FILE,
        UI_TAG_RESULTS,
        UI_SEARCH_TAGS,
        UI_CHOOSE_VAULT,
        UI_CHOOSE_NOTES_VAULT,
        UI_INSERT_ROW,
        UI_INSERT_COLUMN,
        UI_DELETE_ROW,
        UI_DELETE_COLUMN,
        UI_MOVE_COL,
        UI_RANDOM_TABLE,
        UI_QUERY,
        UI_REPLACEMENT,
        UI_SCOPE,
        UI_BACK_TO_SETTINGS,
        UI_OPEN_PANEL,
        UI_LOOK_UP,
        UI_SET,
        UI_CREATE_WORKSPACE,
        UI_SWITCH_WORKSPACE,
        UI_ADD_BACKEND,
        UI_WORKSPACE_SWITCH_FAILED,
        UI_IMPORTED,
        UI_IMPORT_FAILED,
        UI_EXPORTED_TO,
        UI_EXPORT_FAILED,
        UI_BACKEND_ADDED,
        UI_ADD_BACKEND_FAILED,
        UI_MODE,
        UI_VALUES,
        UI_FORMULAS,
        UI_BOTH,
        UI_FIND_NEXT,
        UI_SKIP,
        UI_REPLACE_ALL,
        UI_RANDOM,
        UI_BOOKMARK,
        UI_PIN,
        UI_TRASH,
        UI_RESTORE,
        UI_PURGE,
        UI_PURGE_ALL,
        UI_TRASH_EMPTY,
        UI_TABLE_TRASH,
        UI_NO_TRASHED_TABLES,
        UI_RESTORE_TABLE,
        UI_PURGE_TABLE,
        UI_PURGE_ALL_TABLES,
        UI_DELETE_PERMANENTLY,
        UI_CONFIRM_PERMANENT_DELETE,
        UI_PROPERTIES,
        UI_FILE,
        UI_USE_THIS_FOLDER,
        UI_OPENING_WORKSPACE,
        UI_WORKSPACE_TREE,
        UI_MOVE,
        UI_RENAME_TO,
        UI_NEW_FOLDER,
        UI_NEW_FOLDER_NAME,
        UI_TYPE_YOUR_ANSWER,
        UI_HIDE_TRASH,
        UI_EMPTY_TRASH,
        UI_TAP_TO_START_WRITING,
        UI_NO_MATCHING_NOTES,
        UI_SEARCH_NOTES,
        UI_FILTER_TABLES_BY_TAG,
        UI_APPLY,
        UI_CLEAR,
        UI_NO_TAG_FILTER,
        UI_VAULT,
        UI_TABLE_TAGS,
        UI_FILTER_LABEL,
        STATUS_READY,
        STATUS_SAVED,
        STATUS_NOTES_VAULT_UNCHANGED,
        STATUS_NOTES_VAULT_REQUESTED,
        STATUS_NOTES_MIGRATION_REQUESTED,
        STATUS_SEARCH_NO_MATCHES,
        STATUS_REPLACE_NO_MORE_MATCHES,
        STATUS_REPLACE_NO_MATCHES,
        STATUS_REPLACE_MATCH_SELECTED,
        STATUS_REPLACED_OCCURRENCES,
        ERROR_VIEW_NAME_EMPTY,
        ERROR_NAME_RESERVED,
        ERROR_VIEW_NAME_EXISTS,
        ERROR_TABLE_NAME_EMPTY,
        ERROR_TAG_REQUIRED,
        ERROR_FILE_PATH_REQUIRED,
        ERROR_CANNOT_DELETE_LAST_VIEW,
        KEY_CLI_UNEXPECTED_ARGUMENTS,
        KEY_CLI_SHOW_TAKES_AT_MOST_ONE_TABLE,
        KEY_CLI_DELETE_TAKES_EXACTLY_ONE_TABLE,
        KEY_CLI_IMPORT_TAKES_EXACTLY_ONE_CSV,
        KEY_CLI_EXPORT_TAKES_TABLE_AND_CSV,
        KEY_CLI_COMPLETIONS_UNKNOWN_SHELL,
        KEY_CLI_COMPLETIONS_TAKES_ONE_SHELL,
        KEY_CLI_TABLES_TRASH_TAKES_NO_ARGS,
        KEY_CLI_TABLES_RESTORE_TAKES_ONE_ENTRY,
        KEY_CLI_TABLES_PURGE_TAKES_AT_MOST_ONE_ENTRY,
        KEY_CLI_UNKNOWN_TABLES_SUBCOMMAND,
        KEY_CLI_NOTES_SHOW_TAKES_ONE_NAME,
        KEY_CLI_NOTES_LINKS_TAKES_ONE_NAME,
        KEY_CLI_NOTES_BACKLINKS_TAKES_ONE_NAME,
        KEY_CLI_NOTES_SEARCH_TAKES_QUERY,
        KEY_CLI_NOTES_TRASH_TAKES_NO_ARGS,
        KEY_CLI_NOTES_RESTORE_TAKES_ONE_ENTRY,
        KEY_CLI_NOTES_PURGE_TAKES_AT_MOST_ONE_ENTRY,
        KEY_CLI_UNKNOWN_NOTES_SUBCOMMAND,
        KEY_CLI_WORKSPACE_CREATE_TAKES_ONE_DIR,
        KEY_CLI_WORKSPACE_SWITCH_TAKES_ONE_DIR,
        KEY_CLI_UNKNOWN_WORKSPACE_SUBCOMMAND,
        KEY_CLI_BACKENDS_ADD_ARGS,
        KEY_CLI_UNKNOWN_BACKENDS_REMOVE_FLAG,
        KEY_CLI_BACKENDS_REMOVE_TAKES_ONE_NAME,
        KEY_CLI_UNKNOWN_BACKENDS_SUBCOMMAND,
        KEY_CLI_IGNORING_WORKSPACE_OVERLAY,
        KEY_CLI_WORKSPACE_ATTACH_FAILED,
        KEY_CLI_WORKSPACE_TREE_LOAD_FAILED,
        KEY_CLI_WORKSPACE_TREE_RESYNC_FAILED,
        KEY_CLI_VAULT_WATCHER_UNAVAILABLE,
        KEY_CLI_CANNOT_WATCH_VAULT,
        KEY_CLI_VAULT_WATCH_ERROR,
        KEY_CLI_NOTES_REFRESH_FAILED,
        KEY_CLI_GRID_KEYBINDINGS,
        KEY_CLI_NOTES_KEYBINDINGS,
        KEY_CLI_CONFLICTS_NONE,
        KEY_CLI_CONFLICTS,
        KEY_CLI_BACKENDS_TABLE_COUNT,
        KEY_CLI_BACKEND_ADDED,
        KEY_CLI_BACKEND_REMOVE_NEEDS_CONFIRMATION,
        KEY_CLI_BACKEND_REMOVED,
        KEY_CLI_DEFAULT_BACKEND,
        KEY_CLI_ACTIVE_MARKER,
        KEY_CLI_USING_DEFAULT_SETTINGS,
        KEY_CLI_UNKNOWN_COMMAND,
        KEY_CLI_MISSING_COMMAND,
        KEY_ERROR_GENERIC,
        KEY_ERROR_INVALID_REGEX,
        KEY_ERROR_UNKNOWN_KEYBINDING,
        KEY_ERROR_UNKNOWN_THEME,
        KEY_ERROR_CSV_NO_RECORDS,
        KEY_ERROR_CSV_OPERATION,
    ];
}
