use crate::command::{Command, Key};
use crate::error::SheetahError;
use crate::session::{ColumnFilterDraft, SpreadsheetState};
use crate::settings::{
    AppearanceSettings, BackendConfig, CacheConfig, CacheMode, ColorMode, FilePickerMode, KeyChord,
    KeyModifiers, Keybindings, RemoteConnectionConfig, Settings, SyncPolicy, WORKSPACE_CONFIG_FILE,
    WORKSPACE_SETTINGS_FILE, WorkspaceConfig, config_dir_in,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "sheetah-settings-{label}-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(&path, contents).expect("write temp file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn settings_error(error: SheetahError) -> String {
    match error {
        SheetahError::SettingsError(message) => message,
        other => panic!("expected a settings error, got {other:?}"),
    }
}

#[test]
fn defaults_are_the_shipped_values() {
    let settings = Settings::default();
    assert_eq!(settings.database.path, PathBuf::from("sheetah.sqlite"));
    assert_eq!(settings.notes.vault_path, PathBuf::from("notes"));
    assert_eq!(settings.appearance.color_mode, ColorMode::Dark);
    assert_eq!(settings.appearance.theme, None);
    assert_eq!(settings.editor.column_width_per_char, 8.0);
    assert_eq!(settings.editor.sidebar_width, 220.0);
    assert_eq!(settings.keybindings.grid.save, KeyChord::plain("s"));
    assert_eq!(settings.keybindings.grid.quit, KeyChord::plain("q"));
    assert_eq!(settings.keybindings.grid.next_table, KeyChord::plain("]"));
    assert_eq!(settings.keybindings.notes.save, KeyChord::ctrl("s"));
    assert_eq!(
        settings.i18n.locale,
        crate::settings::LocalePreference::Auto
    );
}

#[test]
fn workspace_choice_precedence_and_recents() {
    let configured = Some(PathBuf::from("/configured/ws"));
    assert_eq!(
        Settings::chosen_workspace_from(Some("/env/ws".to_string()), &configured),
        Some(PathBuf::from("/env/ws"))
    );
    assert_eq!(
        Settings::chosen_workspace_from(None, &configured),
        configured
    );
    assert_eq!(Settings::chosen_workspace_from(None, &None), None);

    let mut settings = Settings::default();
    settings.record_workspace(Path::new("/tmp/ws-a"));
    settings.record_workspace(Path::new("/tmp/ws-b"));
    settings.record_workspace(Path::new("/tmp/ws-a"));
    assert_eq!(settings.active_workspace, Some(PathBuf::from("/tmp/ws-a")));
    assert_eq!(
        settings.recent_workspaces,
        vec![PathBuf::from("/tmp/ws-a"), PathBuf::from("/tmp/ws-b")]
    );

    // Absolute paths pass through untouched regardless of the choice.
    assert_eq!(
        settings.resolve_in_workspace(Path::new("/abs/db.sqlite")),
        PathBuf::from("/abs/db.sqlite")
    );
    if std::env::var(Settings::WORKSPACE_ENV).is_err() {
        assert_eq!(
            settings.resolve_in_workspace(Path::new("sheetah.sqlite")),
            PathBuf::from("/tmp/ws-a/sheetah.sqlite")
        );
    }

    // Settings documents written before workspace fields existed still load.
    let parsed: Settings = serde_json::from_str("{}").expect("empty document loads");
    assert_eq!(parsed.active_workspace, None);
    assert!(parsed.recent_workspaces.is_empty());
}

#[test]
fn workspace_config_settings_overlay_wins_when_present() {
    let dir = TempDir::new("overlay");
    // No workspace file: overlay is a no-op.
    let mut settings = Settings::default();
    settings
        .overlay_workspace_config(dir.path())
        .expect("missing config overlays nothing");
    assert_eq!(settings.database.path, PathBuf::from("sheetah.sqlite"));

    // Keys present in the workspace file win; absent keys keep loaded values.
    dir.write(
        WORKSPACE_CONFIG_FILE,
        r#"{"settings":{"database":{"path":"/tmp/overlay-db.sqlite"}},"backends":[]}"#,
    );
    let mut settings = Settings {
        database: crate::settings::DatabaseSettings {
            path: PathBuf::from("/tmp/loaded-db.sqlite"),
        },
        notes: crate::settings::NotesSettings {
            store: crate::settings::NoteStoreKind::default(),
            vault_path: PathBuf::from("/tmp/loaded-vault"),
            last_opened: None,
            user_state: std::collections::BTreeMap::new(),
            daily_note_format: "[year]-[month]-[day]".to_owned(),
            daily_note_template_path: None,
        },
        ..Settings::default()
    };
    settings
        .overlay_workspace_config(dir.path())
        .expect("overlay applies");
    assert_eq!(
        settings.database.path,
        PathBuf::from("/tmp/overlay-db.sqlite")
    );
    assert_eq!(
        settings.notes.vault_path,
        PathBuf::from("/tmp/loaded-vault")
    );
}

#[test]
fn last_opened_note_defaults_to_none_and_round_trips() {
    let dir = TempDir::new("last-opened");
    let global = dir.write("settings.json", "{}");

    let mut settings = Settings::load_from(Some(&global), None).expect("settings load");
    // Files written before the field existed load with no last-opened note.
    assert_eq!(settings.notes.last_opened, None);

    settings.record_last_opened("11111111-1111-1111-1111-111111111111");
    settings.write_to(&global).expect("settings write");

    let reloaded = Settings::load_from(Some(&global), None).expect("settings reload");
    assert_eq!(
        reloaded.notes.last_opened.as_deref(),
        Some("11111111-1111-1111-1111-111111111111")
    );
}

#[test]
fn defaults_serialize_as_a_complete_document() {
    let value = serde_json::to_value(Settings::default()).expect("defaults serialize");
    assert_eq!(value["database"]["path"], "sheetah.sqlite");
    assert_eq!(value["notes"]["vault_path"], "notes");
    assert_eq!(value["appearance"]["color_mode"], "dark");
    assert_eq!(value["files"]["file_picker"], "system");
    assert_eq!(value["keybindings"]["grid"]["save"], "s");
    assert_eq!(value["keybindings"]["notes"]["quick_switch"], "ctrl+p");
    assert_eq!(value["i18n"]["locale"], "auto");
}

#[test]
fn partial_file_overrides_only_given_fields() {
    let dir = TempDir::new("partial");
    let global = dir.write(
        "settings.json",
        r#"{"editor": {"column_width_per_char": 10.5}, "appearance": {"color_mode": "light"}}"#,
    );

    let settings = Settings::load_from(Some(&global), None).expect("partial settings load");
    assert_eq!(settings.editor.column_width_per_char, 10.5);
    assert_eq!(settings.editor.sidebar_width, 220.0);
    assert_eq!(settings.appearance.color_mode, ColorMode::Light);
    assert_eq!(settings.notes.vault_path, PathBuf::from("notes"));
}

#[test]
fn auto_color_mode_parses_and_resolves_against_the_system() {
    let dir = TempDir::new("auto");
    let global = dir.write("settings.json", r#"{"appearance": {"color_mode": "auto"}}"#);

    let settings = Settings::load_from(Some(&global), None).expect("auto settings load");
    assert_eq!(settings.appearance.color_mode, ColorMode::Auto);
    assert_eq!(ColorMode::Auto.resolved(true), ColorMode::Dark);
    assert_eq!(ColorMode::Auto.resolved(false), ColorMode::Light);
    // Forced modes ignore the system appearance.
    assert_eq!(ColorMode::Light.resolved(true), ColorMode::Light);
    assert_eq!(ColorMode::Dark.resolved(false), ColorMode::Dark);
}

#[test]
fn file_picker_mode_defaults_to_system_and_overlays() {
    assert_eq!(
        Settings::default().files.file_picker,
        FilePickerMode::System
    );
    assert_eq!(FilePickerMode::System.label(), "System");
    assert_eq!(FilePickerMode::InApp.label(), "In-app");

    let dir = TempDir::new("picker");
    let global = dir.write("settings.json", r#"{"files": {"file_picker": "in-app"}}"#);
    let settings = Settings::load_from(Some(&global), None).expect("picker settings load");
    assert_eq!(settings.files.file_picker, FilePickerMode::InApp);
    // Serializes back in kebab-case for the settings files.
    let value = serde_json::to_value(&settings).expect("picker settings serialize");
    assert_eq!(value["files"]["file_picker"], "in-app");
}

#[test]
fn workspace_config_roundtrips_through_one_file() {
    let dir = TempDir::new("workspace-config");
    let path = dir.path().join(WORKSPACE_CONFIG_FILE);
    let mut config = WorkspaceConfig::default();
    config.settings.appearance.color_mode = ColorMode::Auto;
    config.backends = vec![
        BackendConfig {
            name: "local".to_string(),
            kind: "SQLite".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from("sheetah.sqlite"),
            connection: None,
            sync: None,
            cache: None,
        },
        BackendConfig {
            name: "scratch".to_string(),
            kind: "In Memory (volatile)".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from("scratch"),
            connection: None,
            sync: None,
            cache: None,
        },
    ];

    config.write_to(&path).expect("write workspace config");
    let loaded = WorkspaceConfig::load_from(&path).expect("load workspace config");
    assert_eq!(loaded, config);
    assert_eq!(loaded.backends.len(), 2);
    assert_eq!(loaded.backends[1].options().name, "scratch");
}

#[test]
fn workspace_config_roundtrips_remote_backend_config() {
    let dir = TempDir::new("workspace-config-remote");
    let path = dir.path().join(WORKSPACE_CONFIG_FILE);
    let mut config = WorkspaceConfig::default();
    config.backends.push(BackendConfig {
        name: "team".to_string(),
        kind: "postgres".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from(".sheetah/cache/team.sqlite"),
        connection: Some(crate::settings::RemoteConnectionConfig {
            host: "db.example.internal".to_string(),
            port: 5432,
            database: "sheetah".to_string(),
            user: "sheetah_app".to_string(),
            password_env: Some("SHEETAH_TEAM_DB_PASSWORD".to_string()),
            ssl_mode: Some("prefer".to_string()),
            params: std::collections::BTreeMap::new(),
        }),
        sync: Some(crate::settings::SyncPolicy {
            mode: crate::settings::SyncMode::Cached,
            pull_on_open: true,
            push_on_flush: false,
            conflict: crate::settings::ConflictPolicy::KeepBoth,
        }),
        cache: Some(crate::settings::CacheConfig {
            mode: crate::settings::CacheMode::Sqlite,
            path: Some(PathBuf::from(".sheetah/cache/team.sqlite")),
        }),
    });

    config.write_to(&path).expect("write workspace config");
    let loaded = WorkspaceConfig::load_from(&path).expect("load workspace config");
    assert_eq!(loaded, config);
    let json = std::fs::read_to_string(&path).expect("read config");
    // The config stores an env-var *name* (reference), never a secret value.
    assert!(json.contains("\"password_env\""));
    assert!(
        !json.contains("\"password\":"),
        "no secret-bearing password field: {json}"
    );
    assert!(!json.contains("\"dsn\""), "no inline dsn field: {json}");
}

#[test]
fn workspace_config_missing_file_loads_the_local_default() {
    let dir = TempDir::new("workspace-config-missing");
    let path = dir.path().join(WORKSPACE_CONFIG_FILE);

    let loaded = WorkspaceConfig::load_or_default(&path).expect("default workspace config");
    assert_eq!(loaded.backends.len(), 1);
    assert_eq!(loaded.backends[0].name, "local");
    assert!(WorkspaceConfig::load_from(&path).is_err());
}

#[test]
fn workspace_overrides_global() {
    let dir = TempDir::new("precedence");
    let global = dir.write(
        "global.json",
        r#"{
            "appearance": {"theme": "latte", "color_mode": "light"},
            "notes": {"vault_path": "global-notes"},
            "database": {"path": "global.sqlite"}
        }"#,
    );
    let workspace = dir.write(
        "workspace.json",
        r#"{
            "appearance": {"theme": "mocha"},
            "notes": {"vault_path": "workspace-notes"}
        }"#,
    );

    let settings =
        Settings::load_from(Some(&global), Some(&workspace)).expect("layered settings load");
    assert_eq!(settings.appearance.theme.as_deref(), Some("mocha"));
    assert_eq!(settings.appearance.color_mode, ColorMode::Light);
    assert_eq!(settings.notes.vault_path, PathBuf::from("workspace-notes"));
    assert_eq!(settings.database.path, PathBuf::from("global.sqlite"));
}

#[test]
fn nested_objects_merge_and_keep_siblings() {
    let dir = TempDir::new("merge");
    let global = dir.write(
        "global.json",
        r#"{"editor": {"column_width_per_char": 10.0, "sidebar_width": 300.0}}"#,
    );
    let workspace = dir.write(
        "workspace.json",
        r#"{"editor": {"column_width_per_char": 12.0}}"#,
    );

    let settings =
        Settings::load_from(Some(&global), Some(&workspace)).expect("merged settings load");
    assert_eq!(settings.editor.column_width_per_char, 12.0);
    assert_eq!(settings.editor.sidebar_width, 300.0);
}

#[test]
fn null_removes_a_lower_layer_value() {
    let dir = TempDir::new("null");
    let global = dir.write(
        "global.json",
        r#"{"appearance": {"theme": "latte", "color_mode": "light"}}"#,
    );
    let workspace = dir.write(
        "workspace.json",
        r#"{"appearance": {"theme": null, "color_mode": null}}"#,
    );

    let settings =
        Settings::load_from(Some(&global), Some(&workspace)).expect("null reset settings load");
    assert_eq!(settings.appearance.theme, None);
    assert_eq!(settings.appearance.color_mode, ColorMode::Dark);
}

#[test]
fn missing_and_empty_files_are_ignored() {
    let dir = TempDir::new("missing");
    let empty = dir.write("empty.json", "  \n");
    let missing = dir.path().join("does-not-exist.json");

    let settings = Settings::load_from(Some(&missing), Some(&empty)).expect("missing files skip");
    assert_eq!(settings, Settings::default());
}

#[test]
fn unknown_fields_are_rejected_with_the_file_path() {
    let dir = TempDir::new("unknown");
    let global = dir.write("settings.json", r#"{"database": {"pth": "oops.sqlite"}}"#);

    let message = settings_error(
        Settings::load_from(Some(&global), None).expect_err("unknown field should fail"),
    );
    assert!(
        message.contains(global.to_str().expect("utf-8 path")),
        "{message}"
    );
    assert!(message.contains("pth"), "{message}");
}

#[test]
fn invalid_json_is_rejected_with_the_file_path() {
    let dir = TempDir::new("invalid-json");
    let global = dir.write("settings.json", r#"{"database": "#);

    let message = settings_error(
        Settings::load_from(Some(&global), None).expect_err("invalid JSON should fail"),
    );
    assert!(
        message.contains(global.to_str().expect("utf-8 path")),
        "{message}"
    );
}

#[test]
fn unreadable_path_is_an_error() {
    let dir = TempDir::new("unreadable");
    // A directory cannot be read as a settings file.
    let message = settings_error(
        Settings::load_from(Some(dir.path()), None).expect_err("directory should fail"),
    );
    assert!(
        message.contains(dir.path().to_str().expect("utf-8 path")),
        "{message}"
    );
}

#[test]
fn absolute_database_paths_are_kept() {
    let dir = TempDir::new("absolute");
    let global = dir.write(
        "settings.json",
        r#"{"database": {"path": "/srv/sheetah/sheetah.sqlite"}}"#,
    );
    let settings = Settings::load_from(Some(&global), None).expect("absolute path load");
    assert_eq!(
        settings.database.path,
        PathBuf::from("/srv/sheetah/sheetah.sqlite")
    );
}

#[test]
fn key_chords_parse_display_and_match() {
    let chord: KeyChord = "ctrl+shift+S".parse().expect("chord parses");
    assert_eq!(
        chord,
        KeyChord {
            key: "s".to_owned(),
            ctrl: true,
            shift: true,
            alt: false,
        }
    );
    assert_eq!(chord.to_string(), "ctrl+shift+s");
    assert!(chord.matches("S", true, true, false));
    assert!(!chord.matches("s", true, false, false));
    assert!(!chord.matches("s", false, true, false));

    let escape: KeyChord = "esc".parse().expect("alias parses");
    assert_eq!(escape, KeyChord::plain("escape"));
    assert!(escape.matches("escape", false, false, false));
}

#[test]
fn plain_chords_keep_letter_case() {
    // Unmodified character chords are case-sensitive (`x` deletes a row, `X` asks to delete
    // a column); explicit shift modifiers still fold case as before.
    assert!(KeyChord::plain("X").matches("X", false, false, false));
    assert!(!KeyChord::plain("X").matches("x", false, false, false));
    assert!(KeyChord::plain("x").matches("x", false, false, false));
    assert!(!KeyChord::plain("x").matches("X", false, false, false));
    let shifted: KeyChord = "ctrl+shift+S".parse().expect("chord parses");
    assert!(shifted.matches("S", true, true, false));
    assert!(shifted.matches("s", true, true, false));
}

#[test]
fn key_chords_reject_malformed_input() {
    for input in ["", "ctrl+", "+s", "ctrl+ctrl+s", "hyper+s"] {
        assert!(input.parse::<KeyChord>().is_err(), "'{input}' should fail");
    }
}

#[test]
fn key_chords_round_trip_through_serde() {
    let json = serde_json::to_string(&KeyChord::ctrl("p")).expect("chord serializes");
    assert_eq!(json, "\"ctrl+p\"");
    let chord: KeyChord = serde_json::from_str(&json).expect("chord deserializes");
    assert_eq!(chord, KeyChord::ctrl("p"));
    assert!(serde_json::from_str::<KeyChord>("\"ctrl+ctrl+x\"").is_err());
}

#[test]
fn keybindings_can_be_overridden_individually() {
    let dir = TempDir::new("keybindings");
    let global = dir.write(
        "settings.json",
        r#"{"keybindings": {"grid": {"save": "ctrl+shift+s", "quit": "escape"}}}"#,
    );

    let settings = Settings::load_from(Some(&global), None).expect("keybinding load");
    assert_eq!(
        settings.keybindings.grid.save,
        KeyChord {
            key: "s".to_owned(),
            ctrl: true,
            shift: true,
            alt: false,
        }
    );
    assert_eq!(settings.keybindings.grid.quit, KeyChord::plain("escape"));
    assert_eq!(settings.keybindings.grid.add_row, KeyChord::plain("a"));
    assert_eq!(settings.keybindings.notes.save, KeyChord::ctrl("s"));
}

#[test]
fn grid_keybindings_resolve_commands_and_rebinding_frees_the_old_key() {
    let state = SpreadsheetState::default();
    let mut keys = Keybindings::default();
    let none = KeyModifiers::default();

    assert_eq!(
        keys.command_for(&state, &Key::char('e'), none),
        Some(Command::BeginColumnEditor)
    );
    assert_eq!(
        keys.command_for(&state, &Key::Up, none),
        Some(Command::MoveSelection {
            columns: 0,
            rows: -1
        })
    );

    keys.grid.column_editor = KeyChord::plain("x");
    assert_eq!(
        keys.command_for(&state, &Key::char('x'), none),
        Some(Command::BeginColumnEditor)
    );
    // The old key is freed instead of falling back to the default keymap.
    assert_eq!(keys.command_for(&state, &Key::char('e'), none), None);
}

#[test]
fn vim_mode_adds_grid_hjkl_and_gg_only_in_grid_mode() {
    let state = SpreadsheetState {
        selected: crate::editor::Pos {
            column: crate::editor::Index::new(1),
            row: crate::editor::Index::new(1),
        },
        row_order: vec![0, 1, 2],
        ..SpreadsheetState::default()
    };
    let mut keys = Keybindings::default();
    let none = KeyModifiers::default();

    // Off by default: `j` is unbound in grid mode.
    assert!(!keys.vim_mode);
    assert_eq!(keys.command_for(&state, &Key::char('j'), none), None);

    keys.vim_mode = true;
    assert_eq!(
        keys.command_for(&state, &Key::char('j'), none),
        Some(Command::MoveSelection {
            columns: 0,
            rows: 1
        })
    );
    assert_eq!(
        keys.command_for(&state, &Key::char('k'), none),
        Some(Command::MoveSelection {
            columns: 0,
            rows: -1
        })
    );
    assert_eq!(
        keys.command_for(&state, &Key::char('h'), none),
        Some(Command::MoveSelection {
            columns: -1,
            rows: 0
        })
    );
    assert_eq!(
        keys.command_for(&state, &Key::char('l'), none),
        Some(Command::MoveSelection {
            columns: 1,
            rows: 0
        })
    );
    assert_eq!(
        keys.command_for(&state, &Key::char('g'), none),
        Some(Command::SelectCell { column: 1, row: 0 })
    );
    assert_eq!(
        keys.command_for(&state, &Key::char('G'), none),
        Some(Command::SelectCell { column: 1, row: 2 })
    );

    // Modified keys never fall through to vim.
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    assert_eq!(keys.command_for(&state, &Key::char('j'), ctrl), None);

    // A user rebinding of the same key wins over the vim fallback.
    keys.grid.save = KeyChord::plain("j");
    assert_eq!(
        keys.command_for(&state, &Key::char('j'), none),
        Some(Command::Save)
    );
    keys.grid.save = KeyChord::plain("s");

    // Contextual: while editing a cell, `j` types instead of moving.
    let editing = SpreadsheetState {
        editing: true,
        ..state.clone()
    };
    assert_eq!(
        keys.command_for(&editing, &Key::char('j'), none),
        Some(Command::InsertText("j".to_string()))
    );

    // The setting round-trips through JSON and defaults off when absent.
    let parsed: Keybindings =
        serde_json::from_str(r#"{"vim_mode":true}"#).expect("vim_mode parses");
    assert!(parsed.vim_mode);
    let absent: Keybindings = serde_json::from_str("{}").expect("empty keybindings parse");
    assert!(!absent.vim_mode);
}

#[test]
fn modifier_bindings_resolve_in_grid_mode_only() {
    let state = SpreadsheetState::default();
    let mut keys = Keybindings::default();
    keys.grid.save = KeyChord::ctrl("s");
    let ctrl_s = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    assert_eq!(
        keys.command_for(&state, &Key::char('s'), ctrl_s),
        Some(Command::Save)
    );

    // Shift is already part of the typed symbol, so `:` still opens the palette.
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::default()
    };
    assert_eq!(
        keys.command_for(&state, &Key::text(":"), shift),
        Some(Command::BeginCommandPalette)
    );

    // Outside grid command mode ctrl keys stay blocked.
    let filtering = SpreadsheetState {
        filter_draft: Some(ColumnFilterDraft {
            column: 0,
            text: String::new(),
        }),
        ..SpreadsheetState::default()
    };
    assert_eq!(keys.command_for(&filtering, &Key::char('s'), ctrl_s), None);
}

#[test]
fn undo_redo_defaults_are_ctrl_z_and_ctrl_shift_z() {
    let keys = Keybindings::default();
    assert_eq!(keys.grid.undo, KeyChord::ctrl("z"));
    assert_eq!(keys.grid.redo, KeyChord::ctrl_shift("z"));
    assert_eq!(
        keys.grid.redo,
        "ctrl+shift+z"
            .parse::<KeyChord>()
            .expect("redo chord parses")
    );

    let state = SpreadsheetState::default();
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::default()
    };
    let ctrl_shift = KeyModifiers {
        ctrl: true,
        shift: true,
        ..KeyModifiers::default()
    };
    assert_eq!(
        keys.command_for(&state, &Key::char('z'), ctrl),
        Some(Command::Undo)
    );
    assert_eq!(
        keys.command_for(&state, &Key::char('z'), ctrl_shift),
        Some(Command::Redo)
    );
    // Terminals that report the shifted letter as text still resolve by chord.
    assert_eq!(
        keys.command_for(&state, &Key::char('Z'), ctrl_shift),
        Some(Command::Redo)
    );
    assert_eq!(
        keys.command_for(&state, &Key::char('Z'), ctrl),
        Some(Command::Undo)
    );

    // Ctrl chords stay out of draft-entry modes, where text entry owns the keys.
    let editing = SpreadsheetState {
        editing: true,
        ..SpreadsheetState::default()
    };
    assert_eq!(keys.command_for(&editing, &Key::char('z'), ctrl), None);
}

#[test]
fn text_entry_modes_ignore_command_bindings() {
    let state = SpreadsheetState {
        filter_draft: Some(ColumnFilterDraft {
            column: 0,
            text: String::new(),
        }),
        ..SpreadsheetState::default()
    };
    let keys = Keybindings::default();
    assert_eq!(
        keys.command_for(&state, &Key::char('e'), KeyModifiers::default()),
        Some(Command::InsertText("e".to_owned()))
    );
}

#[test]
fn color_mode_uses_lowercase_names() {
    assert_eq!(
        serde_json::to_string(&ColorMode::Light).expect("color mode serializes"),
        "\"light\""
    );
    assert_eq!(
        serde_json::from_str::<ColorMode>("\"dark\"").expect("color mode parses"),
        ColorMode::Dark
    );
    assert!(serde_json::from_str::<ColorMode>("\"system\"").is_err());
}

#[test]
fn write_to_round_trips_and_creates_parents() {
    let dir = TempDir::new("write");
    let path = dir.path().join("nested").join("settings.json");
    let settings = Settings {
        appearance: AppearanceSettings {
            theme: Some("latte".to_owned()),
            color_mode: ColorMode::Light,
        },
        ..Settings::default()
    };

    settings.write_to(&path).expect("settings write");
    let source = std::fs::read_to_string(&path).expect("read written settings");
    assert!(source.ends_with('\n'));
    assert_eq!(
        Settings::load_from(Some(&path), None).expect("reload"),
        settings
    );
}

#[test]
fn config_dir_joins_the_application_directory() {
    assert_eq!(
        config_dir_in(Some(PathBuf::from("/home/ellie/.config"))),
        Some(PathBuf::from("/home/ellie/.config/sheetah"))
    );
    assert_eq!(config_dir_in(None), None);
}

#[test]
fn workspace_file_name_is_stable() {
    assert_eq!(WORKSPACE_SETTINGS_FILE, "sheetah.settings.json");
    assert_eq!(
        Settings::workspace_path(),
        PathBuf::from("sheetah.settings.json")
    );
}

#[test]
fn key_chord_edge_cases_are_defensive() {
    // An empty key never matches a chord.
    assert!(!KeyChord::plain("a").matches("", false, false, false));
    // Alt is part of the chord identity and its display form.
    let alt = KeyChord {
        key: "x".to_string(),
        ctrl: false,
        shift: false,
        alt: true,
    };
    assert_eq!(alt.to_string(), "alt+x");
    assert_eq!("alt+x".parse::<KeyChord>(), Ok(alt));
    // Multi-character text is not a chord key, so no command resolves.
    assert_eq!(
        Keybindings::default().command_for(
            &SpreadsheetState::default(),
            &Key::Text("ab".to_string()),
            KeyModifiers::default()
        ),
        None
    );
}

#[test]
fn color_modes_list_every_mode_with_its_label() {
    assert_eq!(
        ColorMode::ALL,
        [ColorMode::Auto, ColorMode::Light, ColorMode::Dark]
    );
    assert_eq!(ColorMode::Auto.label(), "Auto");
    assert_eq!(ColorMode::Light.label(), "Light");
    assert_eq!(ColorMode::Dark.label(), "Dark");
    for (ix, mode) in ColorMode::ALL.iter().enumerate() {
        assert_eq!(ColorMode::ALL[ix], *mode);
    }
}

#[test]
fn workspace_config_update_at_persists_settings_changes() {
    let dir = TempDir::new("update-at");
    WorkspaceConfig::update_at(dir.path(), |settings| {
        settings.notes.last_opened = Some("abc".to_string());
    })
    .expect("update workspace config");
    let config =
        WorkspaceConfig::load_from(&dir.path().join(WORKSPACE_CONFIG_FILE)).expect("reload config");
    assert_eq!(config.settings.notes.last_opened.as_deref(), Some("abc"));
    // The overlay applies the recorded value over defaults at startup.
    let mut settings = Settings::default();
    settings
        .overlay_workspace_config(dir.path())
        .expect("overlay workspace config");
    assert_eq!(settings.notes.last_opened.as_deref(), Some("abc"));
}

#[test]
fn keybinding_overrides_apply_from_global_and_workspace_layers() {
    let dir = std::env::temp_dir().join(format!("sheetah-keys-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let global = dir.join("global.json");
    let workspace = dir.join("workspace.json");
    std::fs::write(
        &global,
        r#"{"keybindings":{"grid":{"save":"ctrl+s"},"notes":{"quick_switch":"ctrl+k"}}}"#,
    )
    .unwrap();
    std::fs::write(
        &workspace,
        r#"{"keybindings":{"grid":{"save":"ctrl+shift+s"}}}"#,
    )
    .unwrap();

    let settings = crate::settings::Settings::load_from(Some(&global), Some(&workspace)).unwrap();
    assert_eq!(settings.keybindings.grid.save.to_string(), "ctrl+shift+s");
    assert_eq!(
        settings.keybindings.notes.quick_switch.to_string(),
        "ctrl+k"
    );
    assert_eq!(settings.keybindings.grid.quit.to_string(), "q");

    let conflicts = settings.keybindings.conflicts();
    assert!(
        conflicts.is_empty(),
        "default+overrides should not conflict: {conflicts:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keybinding_lookup_and_settings_command() {
    use crate::settings::{
        BindingId, GridBindingId, NotesBindingId, NotesKeybindings, SettingsAction,
        SettingsCommand, SettingsScope,
    };

    let mut settings = Settings::default();
    let save_rows = settings.keybindings.lookup_by_command_id("file.save");
    assert_eq!(save_rows.len(), 1);
    assert_eq!(save_rows[0].action, "Save");
    assert_eq!(save_rows[0].chord, KeyChord::plain("s"));

    let by_chord = settings.keybindings.lookup_by_chord(&KeyChord::ctrl("p"));
    assert!(by_chord.iter().any(|row| row.action == "Quick switch"));

    settings.apply_settings_command(&SettingsCommand {
        scope: SettingsScope::Global,
        action: SettingsAction::SetBinding {
            id: BindingId::Grid(GridBindingId::Save),
            chord: KeyChord::ctrl("s"),
        },
    });
    let save_rows = settings.keybindings.lookup_by_command_id("file.save");
    assert_eq!(save_rows[0].chord, KeyChord::ctrl("s"));
    assert_eq!(save_rows[0].default_chord, KeyChord::plain("s"));

    settings.apply_settings_command(&SettingsCommand {
        scope: SettingsScope::Workspace,
        action: SettingsAction::ResetBinding {
            id: BindingId::Grid(GridBindingId::Save),
        },
    });
    let save_rows = settings.keybindings.lookup_by_command_id("file.save");
    assert_eq!(save_rows[0].chord, KeyChord::plain("s"));

    settings.apply_settings_command(&SettingsCommand {
        scope: SettingsScope::Global,
        action: SettingsAction::SetBinding {
            id: BindingId::Notes(NotesBindingId::Save),
            chord: KeyChord::ctrl("shift+s"),
        },
    });
    settings.apply_settings_command(&SettingsCommand {
        scope: SettingsScope::Global,
        action: SettingsAction::ResetAllBindings,
    });
    assert_eq!(
        settings.keybindings.notes.save,
        NotesKeybindings::default().save
    );
}

#[test]
fn locale_preference_parses_auto_and_tags() {
    use crate::settings::LocalePreference;
    assert_eq!(
        "auto".parse::<LocalePreference>().unwrap(),
        LocalePreference::Auto
    );
    assert_eq!(
        "AUTO".parse::<LocalePreference>().unwrap(),
        LocalePreference::Auto
    );
    assert_eq!(
        "en-GB".parse::<LocalePreference>().unwrap(),
        LocalePreference::Tag("en-GB".to_owned())
    );
    assert_eq!(
        "pt_br".parse::<LocalePreference>().unwrap(),
        LocalePreference::Tag("pt-BR".to_owned())
    );
    assert_eq!(
        "zh-hant-tw".parse::<LocalePreference>().unwrap(),
        LocalePreference::Tag("zh-Hant-TW".to_owned())
    );
    assert_eq!(LocalePreference::Auto.to_string(), "auto");
    assert_eq!(
        LocalePreference::Tag("en-GB".to_owned()).to_string(),
        "en-GB"
    );
}

#[test]
fn locale_preference_rejects_invalid_values() {
    use crate::settings::LocalePreference;
    for bad in [
        "",
        " ",
        "en_GB!",
        "123",
        "en-",
        "-en",
        "en--GB",
        "not a locale!",
    ] {
        assert!(
            bad.parse::<LocalePreference>().is_err(),
            "{bad} should fail"
        );
    }
}

#[test]
fn locale_setting_loads_from_partial_overlay_and_null_resets() {
    use crate::settings::LocalePreference;
    let dir = TempDir::new("locale");
    let global = dir.write("settings.json", r#"{"i18n":{"locale":"en-GB"}}"#);
    let settings = Settings::load_from(Some(&global), None).expect("locale settings load");
    assert_eq!(
        settings.i18n.locale,
        LocalePreference::Tag("en-GB".to_owned())
    );

    let workspace = dir.write("workspace.json", r#"{"i18n":{"locale":"fr"}}"#);
    let merged = Settings::load_from(Some(&global), Some(&workspace)).expect("locale merge");
    assert_eq!(merged.i18n.locale, LocalePreference::Tag("fr".to_owned()));

    let reset = dir.write("reset.json", r#"{"i18n":{"locale":null}}"#);
    let reset = Settings::load_from(Some(&global), Some(&reset)).expect("locale reset");
    assert_eq!(reset.i18n.locale, LocalePreference::Auto);

    let bad = dir.write("bad.json", r#"{"i18n":{"locale":"bad locale!"}}"#);
    let err = Settings::load_from(Some(&bad), None).expect_err("invalid locale should fail");
    let msg = settings_error(err);
    assert!(msg.contains("bad.json"));
}

#[test]
fn global_settings_undo_history_tracks_keybinding_changes() {
    use crate::settings::{
        BindingId, GridBindingId, SettingsAction, SettingsCommand, SettingsScope,
        SettingsUndoHistory,
    };

    let mut settings = Settings::default();
    let mut history = SettingsUndoHistory::default();
    let before = settings.keybindings.clone();
    settings.apply_settings_command(&SettingsCommand {
        scope: SettingsScope::Global,
        action: SettingsAction::SetBinding {
            id: BindingId::Grid(GridBindingId::Save),
            chord: KeyChord::ctrl("s"),
        },
    });
    history.push(before);
    assert!(history.can_undo());
    assert_eq!(settings.keybindings.grid.save, KeyChord::ctrl("s"));

    assert!(history.undo(&mut settings.keybindings));
    assert_eq!(settings.keybindings.grid.save, KeyChord::plain("s"));
    assert!(history.can_redo());

    assert!(history.redo(&mut settings.keybindings));
    assert_eq!(settings.keybindings.grid.save, KeyChord::ctrl("s"));
}

#[test]
fn remote_backend_config_validates_and_defaults_cache_path() {
    let config = BackendConfig {
        name: "remote".to_string(),
        kind: "postgres".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("remote-cache.sqlite"),
        connection: Some(RemoteConnectionConfig {
            host: "db.example.internal".to_string(),
            port: 5432,
            database: "sheetah".to_string(),
            user: "sheetah_app".to_string(),
            password_env: Some("SHEETAH_DB_PASSWORD".to_string()),
            ssl_mode: Some("require".to_string()),
            params: std::collections::BTreeMap::new(),
        }),
        sync: Some(SyncPolicy {
            mode: Default::default(),
            pull_on_open: false,
            push_on_flush: false,
            conflict: Default::default(),
        }),
        cache: Some(CacheConfig {
            mode: CacheMode::Sqlite,
            path: None,
        }),
    };
    config.validate().expect("remote config validates");
    assert_eq!(
        config.resolved_cache_path(),
        Some(PathBuf::from(".sheetah/cache/remote.sqlite"))
    );
    let normalized = config.clone().normalized().expect("normalizes");
    assert_eq!(
        normalized.cache.as_ref().and_then(|c| c.path.clone()),
        Some(PathBuf::from(".sheetah/cache/remote.sqlite"))
    );

    let local = BackendConfig::local_default();
    assert!(!local.is_remote());
    assert_eq!(local.resolved_cache_path(), None);
    local.validate().expect("local config validates");
}

#[test]
fn remote_backend_config_rejects_inline_secrets_and_missing_cache() {
    let base = BackendConfig {
        name: "remote".to_string(),
        kind: "postgres".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("remote-cache.sqlite"),
        connection: Some(RemoteConnectionConfig {
            host: "localhost".to_string(),
            port: 5432,
            database: "sheetah".to_string(),
            user: "sheetah".to_string(),
            password_env: Some("SHEETAH_DB_PASSWORD".to_string()),
            ssl_mode: None,
            params: std::collections::BTreeMap::new(),
        }),
        sync: Some(SyncPolicy {
            mode: Default::default(),
            pull_on_open: false,
            push_on_flush: false,
            conflict: Default::default(),
        }),
        cache: Some(CacheConfig {
            mode: CacheMode::Sqlite,
            path: Some(PathBuf::from(".sheetah/cache/remote.sqlite")),
        }),
    };

    let mut secret_param = base.clone();
    secret_param
        .connection
        .as_mut()
        .unwrap()
        .params
        .insert("password".to_string(), "oops".to_string());
    let err = settings_error(secret_param.validate().unwrap_err());
    assert!(err.contains("secrets must not be stored"));

    let mut bad_env = base.clone();
    bad_env.connection.as_mut().unwrap().password_env = Some("not an env name".to_string());
    let err = settings_error(bad_env.validate().unwrap_err());
    assert!(err.contains("environment variable name"));

    let mut missing_cache = base.clone();
    missing_cache.cache = None;
    let err = settings_error(missing_cache.validate().unwrap_err());
    assert!(err.contains("requires a cache config"));

    let mut missing_connection = base.clone();
    missing_connection.connection = None;
    let err = settings_error(missing_connection.validate().unwrap_err());
    assert!(err.contains("requires a connection"));
}
