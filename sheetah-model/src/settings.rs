//! Layered application settings.
//!
//! Settings resolve from three layers, each overriding the one before it:
//!
//! 1. Built-in defaults ([`Settings::default`]).
//! 2. The user's global file: `<config dir>/sheetah/settings.json`
//!    (`~/.config/sheetah/settings.json` on Linux).
//! 3. The workspace file: `sheetah.settings.json` in the working directory.
//!
//! Both files are partial JSON overlays: only the keys present are overridden, objects merge
//! recursively, and a `null` removes a value so the lower layer (or the default) applies again.
//! Unknown keys are rejected so a typo fails loudly instead of being silently ignored.

use crate::backend::{BackendOptions, DEFAULT_DATABASE_PATH};
use crate::command::{Command, Key, command_for_key};
use crate::error::{Result, SheetahError};
use crate::session::{InputMode, SpreadsheetState};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Directory under the platform config root that holds global settings.
pub const APP_CONFIG_DIR: &str = "sheetah";
/// File name of the global settings overlay.
pub const GLOBAL_SETTINGS_FILE: &str = "settings.json";
/// File name of the per-workspace settings overlay.
pub const WORKSPACE_SETTINGS_FILE: &str = "sheetah.settings.json";
/// File name of the single-file workspace config (settings plus backend list).
pub const WORKSPACE_CONFIG_FILE: &str = "sheetah.workspace.json";
/// Default notes vault, relative to the working directory.
pub const DEFAULT_NOTES_ROOT: &str = "notes";

/// Fully resolved settings for one run of a frontend.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub database: DatabaseSettings,
    pub notes: NotesSettings,
    pub appearance: AppearanceSettings,
    pub files: FilesSettings,
    pub editor: EditorSettings,
    pub keybindings: Keybindings,
    pub replace: ReplaceSettings,
    pub debug: DebugSettings,
    pub i18n: I18nSettings,
    /// Workspace directory chosen in settings, if any. The
    /// `SHEETAH_WORKSPACE_DIR` environment variable overrides it; with
    /// neither set, the working directory is the workspace.
    pub active_workspace: Option<PathBuf>,
    /// Most-recently opened workspace directories, newest first.
    pub recent_workspaces: Vec<PathBuf>,
    /// Command palette history/favorites.
    pub command_palette: CommandPaletteSettings,
}

impl Settings {
    /// Platform config directory for this application, if one can be determined.
    pub fn config_dir() -> Option<PathBuf> {
        config_dir_in(dirs::config_dir())
    }

    /// Path of the global settings file, if a config directory is available.
    pub fn global_path() -> Option<PathBuf> {
        Self::config_dir().map(|dir| dir.join(GLOBAL_SETTINGS_FILE))
    }

    /// Path of the workspace settings file (relative to the working directory).
    pub fn workspace_path() -> PathBuf {
        PathBuf::from(WORKSPACE_SETTINGS_FILE)
    }

    /// Load the global file and then the workspace file over the defaults.
    pub fn load() -> Result<Self> {
        let global = Self::global_path();
        let workspace = Self::workspace_path();
        Self::load_from(global.as_deref(), Some(workspace.as_path()))
    }

    /// Load `global` then `workspace` over the defaults. Missing files are skipped; a file that
    /// exists but cannot be read, parsed, or validated is an error naming the file.
    pub fn load_from(global: Option<&Path>, workspace: Option<&Path>) -> Result<Self> {
        let mut value = serde_json::to_value(Self::default())
            .map_err(|error| settings_error(format!("cannot encode default settings: {error}")))?;
        for path in [global, workspace].into_iter().flatten() {
            let Some(overlay) = read_overlay(path)? else {
                continue;
            };
            merge_json(&mut value, overlay);
            // Validate after each layer so an error points at the file that introduced it.
            let parsed: Self = serde_json::from_value(value.clone())
                .map_err(|error| settings_error(format!("{}: {error}", path.display())))?;
            value = serde_json::to_value(parsed)
                .map_err(|error| settings_error(format!("{}: {error}", path.display())))?;
        }
        serde_json::from_value(value).map_err(|error| settings_error(error.to_string()))
    }

    /// Write the resolved settings as pretty JSON, creating parent directories.
    pub fn write_to(&self, path: &Path) -> Result<()> {
        write_pretty_json(self, path)
    }

    /// Environment variable that overrides the configured workspace directory.
    pub const WORKSPACE_ENV: &str = "SHEETAH_WORKSPACE_DIR";

    /// The explicitly chosen workspace directory, if any: the
    /// `SHEETAH_WORKSPACE_DIR` environment variable wins over
    /// [`Self::active_workspace`]. No working-directory fallback.
    pub fn chosen_workspace(&self) -> Option<PathBuf> {
        Self::chosen_workspace_from(
            std::env::var(Self::WORKSPACE_ENV)
                .ok()
                .filter(|v| !v.is_empty()),
            &self.active_workspace,
        )
    }

    pub(crate) fn chosen_workspace_from(
        env: Option<String>,
        configured: &Option<PathBuf>,
    ) -> Option<PathBuf> {
        match env {
            Some(value) => Some(PathBuf::from(value)),
            None => configured.clone(),
        }
    }

    /// The workspace directory for this run: the explicit choice when set,
    /// otherwise the working directory.
    pub fn workspace_dir(&self) -> PathBuf {
        self.chosen_workspace()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    /// Resolve `path` against the workspace directory unless it is absolute.
    /// Relative database and vault paths are workspace-relative; with no
    /// explicit workspace choice this is exactly today's cwd-relative behaviour.
    pub fn resolve_in_workspace(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.workspace_dir().join(path)
        }
    }

    /// Remember `dir` as the active workspace and the newest recent entry
    /// (deduplicated, most-recent-first, capped at eight).
    pub fn record_workspace(&mut self, dir: &Path) {
        let absolute = if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(dir)
        };
        self.active_workspace = Some(absolute.clone());
        self.recent_workspaces.retain(|recent| recent != &absolute);
        self.recent_workspaces.insert(0, absolute);
        self.recent_workspaces.truncate(8);
    }

    /// Recent workspaces recorded in the global settings file (empty when
    /// there is no global file or it cannot be read).
    pub fn global_recents() -> Vec<PathBuf> {
        let Some(path) = Self::global_path() else {
            return Vec::new();
        };
        Self::load_from(Some(&path), None)
            .map(|settings| settings.recent_workspaces)
            .unwrap_or_default()
    }

    /// Overlay the settings embedded in `dir`'s workspace config (when the
    /// file exists) on top of these settings: keys present in the file win,
    /// absent keys keep their current values — so a config written with
    /// defaults does not clobber global preferences. This is the migration
    /// path from the legacy `sheetah.settings.json` overlay: once a
    /// workspace file exists, it is the top settings layer.
    pub fn overlay_workspace_config(&mut self, dir: &Path) -> Result<()> {
        let path = dir.join(WORKSPACE_CONFIG_FILE);
        if !path.exists() {
            return Ok(());
        }
        let source = std::fs::read_to_string(&path)
            .map_err(|error| settings_error(format!("cannot read workspace config: {error}")))?;
        let value: serde_json::Value = serde_json::from_str(&source)
            .map_err(|error| settings_error(format!("{}: {error}", path.display())))?;
        let Some(ws_settings) = value.get("settings") else {
            return Ok(());
        };
        let mut merged = serde_json::to_value(&*self)
            .map_err(|error| settings_error(format!("cannot encode settings: {error}")))?;
        merge_json(&mut merged, ws_settings.clone());
        *self = serde_json::from_value(merged)
            .map_err(|error| settings_error(format!("{}: {error}", path.display())))?;
        Ok(())
    }

    /// Record `dir` in the global settings file (best-effort persistence for
    /// shells): loads only the global layer, records the workspace, writes it
    /// back. Workspace-overlay values are never baked into the global file.
    pub fn record_workspace_in_global(dir: &Path) -> Result<()> {
        let Some(path) = Self::global_path() else {
            return Ok(());
        };
        let mut settings = Self::load_from(Some(&path), None)?;
        settings.record_workspace(dir);
        settings.write_to(&path)
    }

    /// Remember `uid` as the last-opened note (restored on the next launch
    /// when it still exists in the vault).
    pub fn record_last_opened(&mut self, uid: &str) {
        self.notes.last_opened = Some(uid.to_owned());
    }

    /// Record `uid` as the last-opened note in the global settings file
    /// (best-effort persistence for shells, mirroring
    /// [`Self::record_workspace_in_global`]): loads only the global layer,
    /// records the note, writes it back.
    pub fn record_last_opened_in_global(uid: &str) -> Result<()> {
        let Some(path) = Self::global_path() else {
            return Ok(());
        };
        let mut settings = Self::load_from(Some(&path), None)?;
        settings.record_last_opened(uid);
        settings.write_to(&path)
    }

    /// Apply one change to the global settings layer and write it back
    /// (best-effort, like `record_workspace_in_global`): loads only the global
    /// layer, mutates it, and writes it back, so workspace-overlay values are
    /// never baked into the global file. A missing config directory is a no-op.
    pub fn update_global(update: impl FnOnce(&mut Settings)) {
        let Some(path) = Self::global_path() else {
            return;
        };
        let mut settings = Self::load_from(Some(&path), None).unwrap_or_default();
        update(&mut settings);
        let _ = settings.write_to(&path);
    }
}

fn write_pretty_json<T: Serialize>(value: &T, path: &Path) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            settings_error(format!("cannot create {}: {error}", parent.display()))
        })?;
    }
    let mut json = serde_json::to_string_pretty(value)
        .map_err(|error| settings_error(format!("cannot encode settings: {error}")))?;
    json.push('\n');
    std::fs::write(path, json)
        .map_err(|error| settings_error(format!("cannot write {}: {error}", path.display())))
}

/// One configured backend instance inside a workspace: a registry `kind` id
/// (see `BackendKind`) plus the instance `name` and storage path. Kind ids are
/// stable once shipped; display names are accepted on load for compatibility.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendConfig {
    pub name: String,
    pub kind: String,
    #[serde(default = "default_backend_version")]
    pub version: String,
    /// Storage location, relative to the workspace directory unless absolute.
    /// For cached remote backends this points at the local SQLite cache file.
    pub relative_path: PathBuf,
    /// Non-secret connection reference for remote backends. Never stores
    /// passwords/tokens/inline secrets; use environment-variable or secret-ref
    /// names instead. `None` for local backends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<RemoteConnectionConfig>,
    /// Sync policy for remote/cached backends. `None` means local-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<SyncPolicy>,
    /// Local cache policy. Mounted remotes require a local SQLite cache
    /// (`CacheMode::Sqlite`) so offline reads and sync staging always work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<CacheConfig>,
}

pub use crate::backend::RemoteConnectionConfig;

impl RemoteConnectionConfig {
    /// Validate that the connection config contains no inline secrets.
    ///
    /// Credentials must be referenced indirectly (e.g. `password_env` naming an
    /// environment variable). Secret-like parameter keys are rejected.
    pub fn validate_no_secrets(&self) -> Result<()> {
        if self.host.trim().is_empty() {
            return Err(settings_error(
                "remote connection host must not be empty".to_string(),
            ));
        }
        if self.database.trim().is_empty() {
            return Err(settings_error(
                "remote connection database must not be empty".to_string(),
            ));
        }
        if self.user.trim().is_empty() {
            return Err(settings_error(
                "remote connection user must not be empty".to_string(),
            ));
        }
        if let Some(env) = &self.password_env {
            validate_env_name(env, "password_env")?;
        }
        if let Some(ssl_mode) = &self.ssl_mode {
            if ssl_mode.trim().is_empty() {
                return Err(settings_error(
                    "remote connection ssl_mode must not be empty".to_string(),
                ));
            }
            if ssl_mode.chars().any(|c| c.is_control() || c == '=') {
                return Err(settings_error(
                    "remote connection ssl_mode contains invalid characters".to_string(),
                ));
            }
        }
        for (key, value) in &self.params {
            let lowered = key.trim().to_ascii_lowercase();
            if is_secret_param_key(&lowered) {
                return Err(settings_error(format!(
                    "remote connection param '{key}' is not allowed; secrets must not be stored in workspace config (use an env var reference)"
                )));
            }
            if value.chars().any(char::is_control) {
                return Err(settings_error(format!(
                    "remote connection param '{key}' contains control characters"
                )));
            }
        }
        Ok(())
    }
}

fn validate_env_name(value: &str, field: &str) -> Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(settings_error(format!(
            "remote connection {field} must not be empty"
        )));
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return Err(settings_error(format!(
            "remote connection {field} must not be empty"
        )));
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(settings_error(format!(
            "remote connection {field} must be a valid environment variable name"
        )));
    }
    Ok(())
}

fn is_secret_param_key(lowered: &str) -> bool {
    matches!(
        lowered,
        "password"
            | "pass"
            | "secret"
            | "token"
            | "api_key"
            | "apikey"
            | "access_token"
            | "refresh_token"
            | "private_key"
            | "credential"
            | "credentials"
            | "bearer"
            | "auth"
            | "authorization"
    ) || lowered.contains("password")
        || lowered.contains("secret")
        || lowered.contains("token")
        || lowered.contains("credential")
        || lowered.contains("private_key")
}

/// How a remote backend synchronizes with its local cache.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncPolicy {
    #[serde(default)]
    pub mode: SyncMode,
    #[serde(default)]
    pub pull_on_open: bool,
    #[serde(default)]
    pub push_on_flush: bool,
    #[serde(default)]
    pub conflict: ConflictPolicy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    /// Local SQLite cache is always present; sync is explicit/configured.
    #[default]
    Cached,
    /// Read-only remote view through a local cache.
    ReadOnlyMirror,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    /// Keep both versions as conflict copies (never silently overwrite).
    #[default]
    KeepBoth,
    /// Prefer the remote version on conflict.
    PreferRemote,
    /// Prefer the local version on conflict.
    PreferLocal,
}

/// Local cache configuration for a remote backend mount.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheConfig {
    #[serde(default)]
    pub mode: CacheMode,
    /// Cache file path, relative to the workspace directory unless absolute.
    /// When absent, callers derive a default from the backend name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheMode {
    /// Required for mounted remotes: a local SQLite cache file.
    #[default]
    Sqlite,
}

impl CacheConfig {
    /// Default cache file for a remote backend, relative to the workspace dir.
    pub fn default_path_for(backend_name: &str) -> PathBuf {
        let safe = sanitize_backend_name(backend_name);
        PathBuf::from(format!(".sheetah/cache/{safe}.sqlite"))
    }

    /// The configured cache path, or the default derived from `backend_name`.
    pub fn resolved_path(&self, backend_name: &str) -> PathBuf {
        self.path
            .clone()
            .unwrap_or_else(|| Self::default_path_for(backend_name))
    }

    pub fn validate(&self, backend_name: &str) -> Result<()> {
        if !matches!(self.mode, CacheMode::Sqlite) {
            return Err(settings_error(format!(
                "backend '{backend_name}': unsupported cache mode (only sqlite is supported)"
            )));
        }
        let path = self.resolved_path(backend_name);
        if path.as_os_str().is_empty() {
            return Err(settings_error(format!(
                "backend '{backend_name}': cache path must not be empty"
            )));
        }
        Ok(())
    }
}

fn sanitize_backend_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "remote".to_string()
    } else {
        trimmed.to_string()
    }
}

fn default_backend_version() -> String {
    "0".to_string()
}

impl BackendConfig {
    /// The single local backend a fresh workspace starts with. The kind follows
    /// the compiled backend features: SQLite where available, in-memory otherwise
    /// (the Android shell's feature set).
    pub fn local_default() -> Self {
        #[cfg(feature = "backend-sqlite")]
        let (kind, relative_path) = ("sqlite", PathBuf::from(DEFAULT_DATABASE_PATH));
        #[cfg(not(feature = "backend-sqlite"))]
        let (kind, relative_path) = ("memory", PathBuf::from("memory"));
        Self {
            name: "local".to_string(),
            kind: kind.to_string(),
            version: default_backend_version(),
            relative_path,
            connection: None,
            sync: None,
            cache: None,
        }
    }

    /// The runtime options this entry creates its backend with.
    pub fn options(&self) -> BackendOptions {
        BackendOptions {
            name: self.name.clone(),
            version: self.version.clone(),
            relative_path: self.relative_path.clone(),
            connection: self.connection.clone(),
        }
    }

    /// Whether this config describes a remote/cached backend mount.
    pub fn is_remote(&self) -> bool {
        self.connection.is_some() || self.sync.is_some() || self.cache.is_some()
    }

    /// Default local cache path for this backend when used as a cached remote.
    pub fn default_cache_path(&self) -> PathBuf {
        CacheConfig::default_path_for(&self.name)
    }

    /// Resolved local cache path for this backend.
    ///
    /// For remote configs, a missing cache path defaults to
    /// `.sheetah/cache/<backend-name>.sqlite`.
    pub fn resolved_cache_path(&self) -> Option<PathBuf> {
        if !self.is_remote() {
            return None;
        }
        Some(
            self.cache
                .as_ref()
                .and_then(|cache| cache.path.clone())
                .unwrap_or_else(|| self.default_cache_path()),
        )
    }

    /// Validate backend config invariants.
    ///
    /// Remote configs must not contain inline secrets and must declare a local
    /// SQLite cache (path may be omitted to use the default).
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(settings_error("backend name must not be empty".to_string()));
        }
        if self.kind.trim().is_empty() {
            return Err(settings_error(format!(
                "backend '{}': kind must not be empty",
                self.name
            )));
        }
        if self.version.trim().is_empty() {
            return Err(settings_error(format!(
                "backend '{}': version must not be empty",
                self.name
            )));
        }

        if self.is_remote() {
            let connection = self.connection.as_ref().ok_or_else(|| {
                settings_error(format!(
                    "backend '{}': remote backend config requires a connection",
                    self.name
                ))
            })?;
            connection.validate_no_secrets()?;

            let cache = self.cache.as_ref().ok_or_else(|| {
                settings_error(format!(
                    "backend '{}': cached remote requires a cache config (mode=sqlite)",
                    self.name
                ))
            })?;
            cache.validate(&self.name)?;
        }
        Ok(())
    }

    /// Validate and normalize defaults for remote configs.
    ///
    /// Fills in a default cache path when omitted so mounted remotes always have
    /// an explicit local cache location after normalization.
    pub fn normalized(mut self) -> Result<Self> {
        self.validate()?;
        if self.is_remote() {
            let cache = self.cache.get_or_insert(CacheConfig {
                mode: CacheMode::Sqlite,
                path: None,
            });
            if cache.path.is_none() {
                cache.path = Some(CacheConfig::default_path_for(&self.name));
            }
        }
        Ok(self)
    }

    /// For a remote+cached backend, return the local SQLite cache backend config
    /// that should be mounted as the workspace's working backend. The original
    /// remote config remains the source of truth for sync metadata.
    pub fn mounted_cache_backend_config(&self) -> Result<Option<Self>> {
        if !self.is_remote() {
            return Ok(None);
        }
        self.validate()?;
        let path = self
            .resolved_cache_path()
            .unwrap_or_else(|| self.default_cache_path());
        Ok(Some(Self {
            name: self.name.clone(),
            kind: "sqlite".to_string(),
            version: self.version.clone(),
            relative_path: path,
            connection: None,
            sync: None,
            cache: None,
        }))
    }
}

/// Per-workspace command palette history and favorites.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CommandPaletteSettings {
    /// Pinned command ids, in pin order.
    pub pinned: Vec<String>,
    /// Recently run command ids, most recent first.
    pub recent: Vec<String>,
}

impl CommandPaletteSettings {
    pub fn record_recent(&mut self, id: &str) {
        self.recent.retain(|existing| existing != id);
        self.recent.insert(0, id.to_string());
        self.recent.truncate(20);
    }

    pub fn toggle_pin(&mut self, id: &str) {
        if let Some(pos) = self.pinned.iter().position(|existing| existing == id) {
            self.pinned.remove(pos);
        } else {
            self.pinned.push(id.to_string());
        }
    }
}

/// The single-file configuration of one workspace: the resolved settings plus
/// the list of backends the workspace opens. One `sheetah.workspace.json` per
/// workspace directory; switching workspaces means loading a different file.
/// See `docs/workspace_backends_plan.md` for the phased plan (filesystem
/// backends, mirroring and sync build on this file).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspaceConfig {
    pub settings: Settings,
    pub backends: Vec<BackendConfig>,
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            backends: vec![BackendConfig::local_default()],
        }
    }
}

impl WorkspaceConfig {
    /// Validate workspace config invariants (backend names unique, remote
    /// backends have required cache/connection config, 0..N backends allowed).
    pub fn validate(&self) -> Result<()> {
        let mut names = std::collections::BTreeSet::new();
        for backend in &self.backends {
            if !names.insert(backend.name.clone()) {
                return Err(settings_error(format!(
                    "duplicate backend name '{}'",
                    backend.name
                )));
            }
            backend.validate()?;
        }
        Ok(())
    }

    /// Path of the workspace config (relative to the working directory).
    pub fn path() -> PathBuf {
        PathBuf::from(WORKSPACE_CONFIG_FILE)
    }

    /// Load the workspace config at `path`. A missing or invalid file is an
    /// error naming the file.
    pub fn load_from(path: &Path) -> Result<Self> {
        let source = std::fs::read_to_string(path).map_err(|error| {
            settings_error(format!(
                "{}: cannot read workspace config: {error}",
                path.display()
            ))
        })?;
        let config: Self = serde_json::from_str(&source)
            .map_err(|error| settings_error(format!("{}: {error}", path.display())))?;
        config.validate()?;
        Ok(config)
    }

    /// Load the workspace config at `path`, or the local default when the file
    /// does not exist yet (a brand-new workspace).
    pub fn load_or_default(path: &Path) -> Result<Self> {
        if path.exists() {
            Self::load_from(path)
        } else {
            Ok(Self::default())
        }
    }

    /// Write this config as pretty JSON to `path`, creating parent directories.
    pub fn write_to(&self, path: &Path) -> Result<()> {
        write_pretty_json(self, path)
    }

    /// Load the workspace config at `dir`'s standard path (or the default for
    /// a brand-new workspace), apply one settings change, and write it back.
    pub fn update_at(dir: &Path, update: impl FnOnce(&mut Settings)) -> Result<()> {
        let path = dir.join(WORKSPACE_CONFIG_FILE);
        let mut config = Self::load_or_default(&path)?;
        update(&mut config.settings);
        config.write_to(&path)
    }
}

/// Storage location for the spreadsheet database.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DatabaseSettings {
    /// SQLite file, relative to the working directory unless absolute.
    pub path: PathBuf,
}

impl Default for DatabaseSettings {
    fn default() -> Self {
        Self {
            path: PathBuf::from(DEFAULT_DATABASE_PATH),
        }
    }
}

/// Where notes are stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteStoreKind {
    /// Plain Markdown files in a vault directory (default).
    #[default]
    File,
    /// Notes in the active backend's reserved table, sharing the database.
    Backend,
}

impl NoteStoreKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "File vault",
            Self::Backend => "Database",
        }
    }
}

/// Per-user bookmark/pin state stored in the workspace config file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NoteUserState {
    pub bookmarked: Vec<String>,
    pub pinned: Vec<String>,
    pub unpinned_bookmarks: Vec<String>,
}

/// Notes vault location and the last-opened note within it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotesSettings {
    /// Where notes are stored.
    #[serde(default)]
    pub store: NoteStoreKind,
    /// Markdown vault directory, relative to the working directory unless absolute.
    pub vault_path: PathBuf,
    /// Uid (hyphenated UUID string) of the last selected note, restored on
    /// launch when it still exists in the vault. `None` until a note is opened.
    pub last_opened: Option<String>,
    /// Per-user note bookmark/pin state keyed by local user name. Stored in
    /// the workspace config file so bookmark state syncs across devices.
    #[serde(default)]
    pub user_state: std::collections::BTreeMap<String, NoteUserState>,
    /// `time` crate format for daily note names (default: YYYY-MM-DD).
    #[serde(default = "default_daily_note_format")]
    pub daily_note_format: String,
    /// Optional path to a note template file used for new daily notes. Relative
    /// paths resolve from the workspace directory. Supports {{title}} and {{date}}.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_note_template_path: Option<PathBuf>,
}

fn default_daily_note_format() -> String {
    "[year]-[month]-[day]".to_owned()
}

impl Default for NotesSettings {
    fn default() -> Self {
        Self {
            store: NoteStoreKind::default(),
            vault_path: PathBuf::from(DEFAULT_NOTES_ROOT),
            last_opened: None,
            user_state: std::collections::BTreeMap::new(),
            daily_note_format: default_daily_note_format(),
            daily_note_template_path: None,
        }
    }
}

impl NotesSettings {
    /// Local user key for per-user workspace note state.
    pub fn local_user_key() -> String {
        std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "user".to_owned())
    }

    pub fn note_user_state(&self, user: &str) -> NoteUserState {
        self.user_state.get(user).cloned().unwrap_or_default()
    }

    pub fn set_note_user_state(&mut self, user: String, state: NoteUserState) {
        if state.bookmarked.is_empty()
            && state.pinned.is_empty()
            && state.unpinned_bookmarks.is_empty()
        {
            self.user_state.remove(&user);
        } else {
            self.user_state.insert(user, state);
        }
    }
}

/// Theme and light/dark selection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppearanceSettings {
    /// Theme name or theme file stem. `None` picks the first theme matching `color_mode`.
    pub theme: Option<String>,
    pub color_mode: ColorMode,
}

/// Whether the UI should use a light or dark palette.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    /// Follow the operating system's light/dark appearance. Frontends with no OS
    /// detection yet resolve this to a fixed fallback instead (see
    /// [`ColorMode::resolved`]); the Parallax shell subscribes to OS changes.
    Auto,
    Light,
    #[default]
    Dark,
}

impl ColorMode {
    /// Every mode, in settings-UI order.
    pub const ALL: [Self; 3] = [Self::Auto, Self::Light, Self::Dark];

    /// The settings-UI label for this mode.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    /// The concrete mode to render with, given whether the system appearance is dark.
    /// Forced modes ignore the system; `Auto` follows it.
    pub fn resolved(self, system_is_dark: bool) -> Self {
        match self {
            Self::Auto if system_is_dark => Self::Dark,
            Self::Auto => Self::Light,
            forced => forced,
        }
    }
}

/// File and directory choosing preferences shared by the frontends.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilesSettings {
    /// How path answers (workspace directory, CSV import/export) are picked.
    pub file_picker: FilePickerMode,
}

/// Find/replace defaults shared by the frontends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReplaceSettings {
    /// Expand capture groups in regex replacements (`$1`, `${name}`).
    /// Default is enabled (Perl-style replacement semantics on Rust regex).
    pub regex_capture_groups: bool,
}

impl Default for ReplaceSettings {
    fn default() -> Self {
        Self {
            regex_capture_groups: true,
        }
    }
}

/// Debug/developer settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DebugSettings {
    /// Show advanced/debug-only commands in palettes.
    pub show_advanced_commands: bool,
}

/// Localisation settings shared by the frontends.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct I18nSettings {
    /// UI locale preference: `"auto"` follows the system locale, or an explicit
    /// BCP 47-style tag such as `"en-GB"`.
    pub locale: LocalePreference,
}

/// UI locale preference.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum LocalePreference {
    /// Follow the operating system / environment locale.
    #[default]
    Auto,
    /// Use an explicit locale tag (normalized, e.g. `en-GB`).
    Tag(String),
}

impl LocalePreference {
    /// Whether this follows the system locale.
    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    /// The explicit locale tag, if any.
    pub fn tag(&self) -> Option<&str> {
        match self {
            Self::Auto => None,
            Self::Tag(tag) => Some(tag),
        }
    }

    /// Resolve to a concrete locale tag. `Auto` uses `detected` (system locale)
    /// when provided, otherwise English (`en`).
    pub fn resolve<'a>(&'a self, detected: Option<&'a str>) -> &'a str {
        match self {
            Self::Auto => detected.filter(|v| !v.is_empty()).unwrap_or("en"),
            Self::Tag(tag) => tag.as_str(),
        }
    }
}

impl fmt::Display for LocalePreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => f.write_str("auto"),
            Self::Tag(tag) => f.write_str(tag),
        }
    }
}

impl FromStr for LocalePreference {
    type Err = LocaleParseError;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        let raw = s.trim();
        if raw.is_empty() {
            return Err(LocaleParseError("locale must not be empty".to_owned()));
        }
        if raw.eq_ignore_ascii_case("auto") {
            return Ok(Self::Auto);
        }
        let normalized = raw.replace('_', "-");
        let mut parts = normalized.split('-');
        let Some(first) = parts.next() else {
            return Err(LocaleParseError(format!(
                "invalid locale '{raw}': expected 'auto' or a BCP 47 tag like 'en-GB'"
            )));
        };
        if first.is_empty()
            || !(2..=8).contains(&first.len())
            || !first.chars().all(|c| c.is_ascii_alphabetic())
        {
            return Err(LocaleParseError(format!(
                "invalid locale '{raw}': expected 'auto' or a BCP 47 tag like 'en-GB'"
            )));
        }
        let mut out = Vec::new();
        out.push(first.to_ascii_lowercase());
        for part in parts {
            if part.is_empty() || part.len() > 8 || !part.chars().all(|c| c.is_ascii_alphanumeric())
            {
                return Err(LocaleParseError(format!(
                    "invalid locale '{raw}': expected 'auto' or a BCP 47 tag like 'en-GB'"
                )));
            }
            let canon = if part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) {
                let mut chars = part.chars();
                let first = chars.next().unwrap().to_ascii_uppercase();
                let rest: String = chars.map(|c| c.to_ascii_lowercase()).collect();
                format!("{first}{rest}")
            } else if part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic())
                || (part.len() == 3 && part.chars().all(|c| c.is_ascii_digit()))
            {
                part.to_ascii_uppercase()
            } else {
                part.to_ascii_lowercase()
            };
            out.push(canon);
        }
        Ok(Self::Tag(out.join("-")))
    }
}

impl Serialize for LocalePreference {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for LocalePreference {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        raw.parse().map_err(serde::de::Error::custom)
    }
}

/// Error returned when a locale preference cannot be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocaleParseError(pub String);

impl fmt::Display for LocaleParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LocaleParseError {}

/// How a frontend asks the user for a file or folder path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FilePickerMode {
    /// The operating system's file/folder dialog.
    #[default]
    System,
    /// The shell's own in-app filesystem browser (or typed prompt where no
    /// browser exists).
    InApp,
}

impl FilePickerMode {
    /// The chooser label used in settings UIs.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::InApp => "In-app",
        }
    }

    /// Every mode, in settings-UI order.
    pub const ALL: [Self; 2] = [Self::System, Self::InApp];
}

/// Grid and layout preferences shared by the frontends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EditorSettings {
    /// Horizontal pixels per character when sizing a spreadsheet column.
    pub column_width_per_char: f32,
    /// Width in pixels of the navigation sidebar.
    pub sidebar_width: f32,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            column_width_per_char: 8.0,
            sidebar_width: 220.0,
        }
    }
}

/// Modifiers carried by one key press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Remappable command keys for the spreadsheet grid. Navigation keys (arrows, and
/// Enter/Escape while a draft is open) stay fixed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GridKeybindings {
    pub quit: KeyChord,
    pub save: KeyChord,
    pub edit_cell: KeyChord,
    pub column_editor: KeyChord,
    pub cycle_sort: KeyChord,
    pub filter: KeyChord,
    pub tag_filter: KeyChord,
    pub import_csv: KeyChord,
    pub export_csv: KeyChord,
    pub new_table: KeyChord,
    pub rename_table: KeyChord,
    pub delete_table: KeyChord,
    pub add_row: KeyChord,
    pub add_column: KeyChord,
    pub next_table: KeyChord,
    pub previous_table: KeyChord,
    pub next_view: KeyChord,
    pub delete_row: KeyChord,
    pub delete_column: KeyChord,
    pub insert_row: KeyChord,
    pub insert_column: KeyChord,
    pub move_column_left: KeyChord,
    pub move_column_right: KeyChord,
    pub command_palette: KeyChord,
    pub show_shortcuts: KeyChord,
    pub undo: KeyChord,
    pub redo: KeyChord,
}

impl Default for GridKeybindings {
    fn default() -> Self {
        Self {
            quit: KeyChord::plain("q"),
            save: KeyChord::plain("s"),
            edit_cell: KeyChord::plain("enter"),
            column_editor: KeyChord::plain("e"),
            cycle_sort: KeyChord::plain("o"),
            filter: KeyChord::plain("/"),
            tag_filter: KeyChord::plain("t"),
            import_csv: KeyChord::plain("i"),
            export_csv: KeyChord::plain("w"),
            new_table: KeyChord::plain("n"),
            rename_table: KeyChord::plain("r"),
            delete_table: KeyChord::plain("d"),
            add_row: KeyChord::plain("a"),
            add_column: KeyChord::plain("c"),
            next_table: KeyChord::plain("]"),
            previous_table: KeyChord::plain("["),
            next_view: KeyChord::plain("v"),
            delete_row: KeyChord::plain("x"),
            delete_column: KeyChord::plain("X"),
            insert_row: KeyChord::plain("A"),
            insert_column: KeyChord::plain("C"),
            move_column_left: KeyChord::plain("<"),
            move_column_right: KeyChord::plain(">"),
            command_palette: KeyChord::plain(":"),
            show_shortcuts: KeyChord::plain("?"),
            undo: KeyChord::ctrl("z"),
            redo: KeyChord::ctrl_shift("z"),
        }
    }
}

/// One keybinding entry: command/action name and its chord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeybindingEntry {
    pub scope: &'static str,
    pub action: &'static str,
    pub chord: KeyChord,
}

/// A conflict where the same chord is bound to more than one action in a scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeybindingConflict {
    pub scope: &'static str,
    pub chord: String,
    pub actions: Vec<&'static str>,
}

impl GridKeybindings {
    /// All grid bindings as (action name, chord, command).
    pub fn entries(&self) -> Vec<(&'static str, &KeyChord, Command)> {
        vec![
            ("quit", &self.quit, Command::Quit),
            ("save", &self.save, Command::Save),
            ("edit_cell", &self.edit_cell, Command::StartEdit),
            (
                "column_editor",
                &self.column_editor,
                Command::BeginColumnEditor,
            ),
            ("cycle_sort", &self.cycle_sort, Command::CycleSort),
            ("filter", &self.filter, Command::BeginFilter),
            ("tag_filter", &self.tag_filter, Command::BeginTagFilter),
            ("import_csv", &self.import_csv, Command::BeginImportCsv),
            ("export_csv", &self.export_csv, Command::BeginExportCsv),
            ("new_table", &self.new_table, Command::CreateTable),
            ("rename_table", &self.rename_table, Command::BeginRename),
            ("delete_table", &self.delete_table, Command::DeleteTable),
            ("add_row", &self.add_row, Command::AddRow),
            ("add_column", &self.add_column, Command::AddColumn),
            (
                "next_table",
                &self.next_table,
                Command::SelectAdjacentTable(1),
            ),
            (
                "previous_table",
                &self.previous_table,
                Command::SelectAdjacentTable(-1),
            ),
            ("next_view", &self.next_view, Command::SelectAdjacentView(1)),
            ("delete_row", &self.delete_row, Command::DeleteRow),
            ("delete_column", &self.delete_column, Command::DeleteColumn),
            ("insert_row", &self.insert_row, Command::InsertRowAt),
            (
                "insert_column",
                &self.insert_column,
                Command::InsertColumnAt,
            ),
            (
                "move_column_left",
                &self.move_column_left,
                Command::MoveColumn(-1),
            ),
            (
                "move_column_right",
                &self.move_column_right,
                Command::MoveColumn(1),
            ),
            (
                "command_palette",
                &self.command_palette,
                Command::BeginCommandPalette,
            ),
            (
                "show_shortcuts",
                &self.show_shortcuts,
                Command::ShowShortcutReference,
            ),
            ("undo", &self.undo, Command::Undo),
            ("redo", &self.redo, Command::Redo),
        ]
    }

    pub fn set_binding(&mut self, action: &str, chord: KeyChord) -> Result<()> {
        match action {
            "quit" => self.quit = chord,
            "save" => self.save = chord,
            "edit_cell" => self.edit_cell = chord,
            "column_editor" => self.column_editor = chord,
            "cycle_sort" => self.cycle_sort = chord,
            "filter" => self.filter = chord,
            "tag_filter" => self.tag_filter = chord,
            "import_csv" => self.import_csv = chord,
            "export_csv" => self.export_csv = chord,
            "new_table" => self.new_table = chord,
            "rename_table" => self.rename_table = chord,
            "delete_table" => self.delete_table = chord,
            "add_row" => self.add_row = chord,
            "add_column" => self.add_column = chord,
            "next_table" => self.next_table = chord,
            "previous_table" => self.previous_table = chord,
            "next_view" => self.next_view = chord,
            "delete_row" => self.delete_row = chord,
            "delete_column" => self.delete_column = chord,
            "insert_row" => self.insert_row = chord,
            "insert_column" => self.insert_column = chord,
            "move_column_left" => self.move_column_left = chord,
            "move_column_right" => self.move_column_right = chord,
            "command_palette" => self.command_palette = chord,
            "show_shortcuts" => self.show_shortcuts = chord,
            "undo" => self.undo = chord,
            "redo" => self.redo = chord,
            _ => {
                return Err(settings_error(format!(
                    "unknown grid keybinding action: {action}"
                )));
            }
        }
        Ok(())
    }
    /// The command bound to `key` under `modifiers`, if any.
    pub fn command_for(&self, key: &Key, modifiers: KeyModifiers) -> Option<Command> {
        let name = key_name(key)?;
        self.entries()
            .into_iter()
            .find(|(_, chord, _)| {
                chord.matches(&name, modifiers.ctrl, modifiers.shift, modifiers.alt)
            })
            .map(|(_, _, command)| command)
    }

    pub fn chord_for_action(&self, action: &str) -> Option<&KeyChord> {
        self.entries()
            .into_iter()
            .find(|(name, _, _)| *name == action)
            .map(|(_, chord, _)| chord)
    }
}

/// Remappable shortcuts for the notes view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotesKeybindings {
    pub save: KeyChord,
    pub quick_switch: KeyChord,
    pub full_text_search: KeyChord,
    pub new_note: KeyChord,
    /// Open a random visible note (notes list mode).
    #[serde(default = "NotesKeybindings::default_random_note")]
    pub random_note: KeyChord,
    /// Toggle the bookmarked tag on the selected note (notes list mode).
    #[serde(default = "NotesKeybindings::default_toggle_bookmark")]
    pub toggle_bookmark: KeyChord,
    /// Toggle pin for the selected note on this device (notes list mode).
    #[serde(default = "NotesKeybindings::default_toggle_pin")]
    pub toggle_pin: KeyChord,
}

impl NotesKeybindings {
    fn default_random_note() -> KeyChord {
        KeyChord::plain("r")
    }

    fn default_toggle_bookmark() -> KeyChord {
        KeyChord::plain("b")
    }

    fn default_toggle_pin() -> KeyChord {
        KeyChord::plain("p")
    }
}

impl Default for NotesKeybindings {
    fn default() -> Self {
        Self {
            save: KeyChord::ctrl("s"),
            quick_switch: KeyChord::ctrl("p"),
            full_text_search: KeyChord::ctrl("f"),
            new_note: KeyChord::plain("n"),
            random_note: Self::default_random_note(),
            toggle_bookmark: Self::default_toggle_bookmark(),
            toggle_pin: Self::default_toggle_pin(),
        }
    }
}

impl NotesKeybindings {
    pub fn entries(&self) -> Vec<(&'static str, &KeyChord)> {
        vec![
            ("save", &self.save),
            ("quick_switch", &self.quick_switch),
            ("full_text_search", &self.full_text_search),
            ("new_note", &self.new_note),
        ]
    }

    pub fn chord_for_action(&self, action: &str) -> Option<&KeyChord> {
        self.entries()
            .into_iter()
            .find(|(name, _)| *name == action)
            .map(|(_, chord)| chord)
    }

    pub fn set_binding(&mut self, action: &str, chord: KeyChord) -> Result<()> {
        match action {
            "save" => self.save = chord,
            "quick_switch" => self.quick_switch = chord,
            "full_text_search" => self.full_text_search = chord,
            "new_note" => self.new_note = chord,
            _ => {
                return Err(settings_error(format!(
                    "unknown notes keybinding action: {action}"
                )));
            }
        }
        Ok(())
    }
}

/// Stable identifier for one remappable grid binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GridBindingId {
    Quit,
    Save,
    EditCell,
    ColumnEditor,
    CycleSort,
    Filter,
    TagFilter,
    ImportCsv,
    ExportCsv,
    NewTable,
    RenameTable,
    DeleteTable,
    AddRow,
    AddColumn,
    NextTable,
    PreviousTable,
    NextView,
    DeleteRow,
    DeleteColumn,
    InsertRow,
    InsertColumn,
    MoveColumnLeft,
    MoveColumnRight,
    CommandPalette,
    ShowShortcuts,
    Undo,
    Redo,
}

impl GridBindingId {
    pub const ALL: [Self; 27] = [
        Self::Quit,
        Self::Save,
        Self::EditCell,
        Self::ColumnEditor,
        Self::CycleSort,
        Self::Filter,
        Self::TagFilter,
        Self::ImportCsv,
        Self::ExportCsv,
        Self::NewTable,
        Self::RenameTable,
        Self::DeleteTable,
        Self::AddRow,
        Self::AddColumn,
        Self::NextTable,
        Self::PreviousTable,
        Self::NextView,
        Self::DeleteRow,
        Self::DeleteColumn,
        Self::InsertRow,
        Self::InsertColumn,
        Self::MoveColumnLeft,
        Self::MoveColumnRight,
        Self::CommandPalette,
        Self::ShowShortcuts,
        Self::Undo,
        Self::Redo,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Quit => "Quit",
            Self::Save => "Save",
            Self::EditCell => "Edit cell",
            Self::ColumnEditor => "Column editor",
            Self::CycleSort => "Cycle sort",
            Self::Filter => "Filter",
            Self::TagFilter => "Tag filter",
            Self::ImportCsv => "Import CSV",
            Self::ExportCsv => "Export CSV",
            Self::NewTable => "New table",
            Self::RenameTable => "Rename table",
            Self::DeleteTable => "Delete table",
            Self::AddRow => "Add row",
            Self::AddColumn => "Add column",
            Self::NextTable => "Next table",
            Self::PreviousTable => "Previous table",
            Self::NextView => "Next view",
            Self::DeleteRow => "Delete row",
            Self::DeleteColumn => "Delete column",
            Self::InsertRow => "Insert row",
            Self::InsertColumn => "Insert column",
            Self::MoveColumnLeft => "Move column left",
            Self::MoveColumnRight => "Move column right",
            Self::CommandPalette => "Command palette",
            Self::ShowShortcuts => "Keyboard shortcuts",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
        }
    }

    pub fn command_id(self) -> Option<&'static str> {
        match self {
            Self::Quit => Some("app.quit"),
            Self::Save => Some("file.save"),
            Self::EditCell => Some("cell.edit"),
            Self::ColumnEditor => Some("column.edit"),
            Self::CycleSort => Some("column.sort"),
            Self::Filter => Some("column.filter"),
            Self::TagFilter => None,
            Self::ImportCsv => Some("file.import_csv"),
            Self::ExportCsv => Some("file.export_csv"),
            Self::NewTable => Some("table.new"),
            Self::RenameTable => Some("table.rename"),
            Self::DeleteTable => Some("table.delete"),
            Self::AddRow => Some("row.add"),
            Self::AddColumn => Some("column.add"),
            Self::NextTable => Some("table.next"),
            Self::PreviousTable => Some("table.previous"),
            Self::NextView => Some("view.next"),
            Self::DeleteRow => Some("row.delete"),
            Self::DeleteColumn => Some("column.delete"),
            Self::InsertRow => Some("row.insert"),
            Self::InsertColumn => Some("column.insert"),
            Self::MoveColumnLeft => Some("column.move_left"),
            Self::MoveColumnRight => Some("column.move_right"),
            Self::CommandPalette => Some("app.command_palette"),
            Self::ShowShortcuts => Some("app.shortcuts"),
            Self::Undo => Some("edit.undo"),
            Self::Redo => Some("edit.redo"),
        }
    }
}

/// Stable identifier for one remappable notes binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotesBindingId {
    Save,
    QuickSwitch,
    FullTextSearch,
    NewNote,
}

impl NotesBindingId {
    pub const ALL: [Self; 4] = [
        Self::Save,
        Self::QuickSwitch,
        Self::FullTextSearch,
        Self::NewNote,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Save => "Save note",
            Self::QuickSwitch => "Quick switch",
            Self::FullTextSearch => "Full-text search",
            Self::NewNote => "New note",
        }
    }

    pub fn command_id(self) -> &'static str {
        match self {
            Self::Save => "notes.save",
            Self::QuickSwitch => "notes.quick_switch",
            Self::FullTextSearch => "notes.search",
            Self::NewNote => "notes.new",
        }
    }
}

/// One remappable binding (grid or notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BindingId {
    Grid(GridBindingId),
    Notes(NotesBindingId),
}

impl BindingId {
    pub fn scope(self) -> &'static str {
        match self {
            Self::Grid(_) => "grid",
            Self::Notes(_) => "notes",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Grid(id) => id.name(),
            Self::Notes(id) => id.name(),
        }
    }

    pub fn command_id(self) -> Option<&'static str> {
        match self {
            Self::Grid(id) => id.command_id(),
            Self::Notes(id) => Some(id.command_id()),
        }
    }
}

/// A resolved keybinding row, used by settings UIs and shortcut references.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingRow {
    pub id: BindingId,
    pub scope: &'static str,
    pub action: &'static str,
    pub chord: KeyChord,
    pub default_chord: KeyChord,
    pub command_id: Option<&'static str>,
}

impl GridKeybindings {
    pub fn chord(&self, id: GridBindingId) -> &KeyChord {
        match id {
            GridBindingId::Quit => &self.quit,
            GridBindingId::Save => &self.save,
            GridBindingId::EditCell => &self.edit_cell,
            GridBindingId::ColumnEditor => &self.column_editor,
            GridBindingId::CycleSort => &self.cycle_sort,
            GridBindingId::Filter => &self.filter,
            GridBindingId::TagFilter => &self.tag_filter,
            GridBindingId::ImportCsv => &self.import_csv,
            GridBindingId::ExportCsv => &self.export_csv,
            GridBindingId::NewTable => &self.new_table,
            GridBindingId::RenameTable => &self.rename_table,
            GridBindingId::DeleteTable => &self.delete_table,
            GridBindingId::AddRow => &self.add_row,
            GridBindingId::AddColumn => &self.add_column,
            GridBindingId::NextTable => &self.next_table,
            GridBindingId::PreviousTable => &self.previous_table,
            GridBindingId::NextView => &self.next_view,
            GridBindingId::DeleteRow => &self.delete_row,
            GridBindingId::DeleteColumn => &self.delete_column,
            GridBindingId::InsertRow => &self.insert_row,
            GridBindingId::InsertColumn => &self.insert_column,
            GridBindingId::MoveColumnLeft => &self.move_column_left,
            GridBindingId::MoveColumnRight => &self.move_column_right,
            GridBindingId::CommandPalette => &self.command_palette,
            GridBindingId::ShowShortcuts => &self.show_shortcuts,
            GridBindingId::Undo => &self.undo,
            GridBindingId::Redo => &self.redo,
        }
    }

    pub fn set_chord(&mut self, id: GridBindingId, chord: KeyChord) {
        match id {
            GridBindingId::Quit => self.quit = chord,
            GridBindingId::Save => self.save = chord,
            GridBindingId::EditCell => self.edit_cell = chord,
            GridBindingId::ColumnEditor => self.column_editor = chord,
            GridBindingId::CycleSort => self.cycle_sort = chord,
            GridBindingId::Filter => self.filter = chord,
            GridBindingId::TagFilter => self.tag_filter = chord,
            GridBindingId::ImportCsv => self.import_csv = chord,
            GridBindingId::ExportCsv => self.export_csv = chord,
            GridBindingId::NewTable => self.new_table = chord,
            GridBindingId::RenameTable => self.rename_table = chord,
            GridBindingId::DeleteTable => self.delete_table = chord,
            GridBindingId::AddRow => self.add_row = chord,
            GridBindingId::AddColumn => self.add_column = chord,
            GridBindingId::NextTable => self.next_table = chord,
            GridBindingId::PreviousTable => self.previous_table = chord,
            GridBindingId::NextView => self.next_view = chord,
            GridBindingId::DeleteRow => self.delete_row = chord,
            GridBindingId::DeleteColumn => self.delete_column = chord,
            GridBindingId::InsertRow => self.insert_row = chord,
            GridBindingId::InsertColumn => self.insert_column = chord,
            GridBindingId::MoveColumnLeft => self.move_column_left = chord,
            GridBindingId::MoveColumnRight => self.move_column_right = chord,
            GridBindingId::CommandPalette => self.command_palette = chord,
            GridBindingId::ShowShortcuts => self.show_shortcuts = chord,
            GridBindingId::Undo => self.undo = chord,
            GridBindingId::Redo => self.redo = chord,
        }
    }

    pub fn reset_chord(&mut self, id: GridBindingId) {
        let defaults = Self::default();
        self.set_chord(id, defaults.chord(id).clone());
    }
}

impl NotesKeybindings {
    pub fn chord(&self, id: NotesBindingId) -> &KeyChord {
        match id {
            NotesBindingId::Save => &self.save,
            NotesBindingId::QuickSwitch => &self.quick_switch,
            NotesBindingId::FullTextSearch => &self.full_text_search,
            NotesBindingId::NewNote => &self.new_note,
        }
    }

    pub fn set_chord(&mut self, id: NotesBindingId, chord: KeyChord) {
        match id {
            NotesBindingId::Save => self.save = chord,
            NotesBindingId::QuickSwitch => self.quick_switch = chord,
            NotesBindingId::FullTextSearch => self.full_text_search = chord,
            NotesBindingId::NewNote => self.new_note = chord,
        }
    }

    pub fn reset_chord(&mut self, id: NotesBindingId) {
        let defaults = Self::default();
        self.set_chord(id, defaults.chord(id).clone());
    }
}

/// All remappable keys, grouped by the view that owns them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keybindings {
    pub grid: GridKeybindings,
    pub notes: NotesKeybindings,
    /// Vim-style navigation keys in addition to the defaults: `h`/`j`/`k`/`l`
    /// move the grid selection and `g`/`G` jump to the first/last row (grid
    /// command mode only — typing them in a draft still inserts text), plus
    /// shell-side notes keys (`j`/`k`/`gg`/`G`/`gf`) where a frontend maps
    /// them. User-rebound grid chords win over the vim fallback.
    #[serde(default)]
    pub vim_mode: bool,
}

/// Where a settings change should be persisted by the frontend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsScope {
    /// Global (user) settings: separate small local undo stack, not backed up,
    /// not collaborator-synced; may sync across the same user's devices.
    Global,
    /// Workspace settings: recorded in workspace undo history and shared/synced
    /// as part of the workspace.
    Workspace,
}

/// A settings mutation. The scope controls persistence/undo/sync routing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsCommand {
    pub scope: SettingsScope,
    pub action: SettingsAction,
}

/// Settings mutation action (scope is carried by [`SettingsCommand`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    SetBinding { id: BindingId, chord: KeyChord },
    ResetBinding { id: BindingId },
    ResetAllBindings,
}

impl Settings {
    /// Apply a settings mutation in-memory. Routing/persistence/undo is decided
    /// by the caller from `command.scope` (workspace => workspace history/sync;
    /// global => local global settings undo stack, user-device sync only).
    pub fn apply_settings_command(&mut self, command: &SettingsCommand) {
        match &command.action {
            SettingsAction::SetBinding { id, chord } => {
                self.keybindings.set_binding_by_id(*id, chord.clone())
            }
            SettingsAction::ResetBinding { id } => self.keybindings.reset_binding_by_id(*id),
            SettingsAction::ResetAllBindings => self.keybindings = Keybindings::default(),
        }
    }
}

/// Small local-only undo stack for global settings edits (misclick/cat recovery).
/// Not backed up and not collaborator-synced.
#[derive(Clone, Debug)]
pub struct SettingsUndoHistory {
    undo: Vec<Keybindings>,
    redo: Vec<Keybindings>,
    limit: usize,
}

impl Default for SettingsUndoHistory {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: 50,
        }
    }
}

impl SettingsUndoHistory {
    pub fn push(&mut self, before: Keybindings) {
        self.redo.clear();
        self.undo.push(before);
        if self.undo.len() > self.limit {
            let drop = self.undo.len() - self.limit;
            self.undo.drain(0..drop);
        }
    }

    pub fn undo(&mut self, current: &mut Keybindings) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        let now = std::mem::replace(current, previous);
        self.redo.push(now);
        true
    }

    pub fn redo(&mut self, current: &mut Keybindings) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        let now = std::mem::replace(current, next);
        self.undo.push(now);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn len(&self) -> usize {
        self.undo.len()
    }

    pub fn is_empty(&self) -> bool {
        self.undo.is_empty()
    }
}

impl Keybindings {
    /// All bindings across scopes for display/lookup.
    pub fn entries(&self) -> Vec<KeybindingEntry> {
        let mut entries: Vec<KeybindingEntry> = self
            .grid
            .entries()
            .into_iter()
            .map(|(action, chord, _)| KeybindingEntry {
                scope: "grid",
                action,
                chord: chord.clone(),
            })
            .collect();
        entries.extend(
            self.notes
                .entries()
                .into_iter()
                .map(|(action, chord)| KeybindingEntry {
                    scope: "notes",
                    action,
                    chord: chord.clone(),
                }),
        );
        entries
    }

    /// Conflicts where the same chord is bound to more than one action within the same scope.
    pub fn conflicts(&self) -> Vec<KeybindingConflict> {
        fn conflicts_for(
            scope: &'static str,
            entries: Vec<(&'static str, String)>,
        ) -> Vec<KeybindingConflict> {
            let mut out = Vec::new();
            for (_action, chord) in &entries {
                if out
                    .iter()
                    .any(|c: &KeybindingConflict| c.scope == scope && c.chord == *chord)
                {
                    continue;
                }
                let actions: Vec<&'static str> = entries
                    .iter()
                    .filter(|(_, c)| c == chord)
                    .map(|(a, _)| *a)
                    .collect();
                if actions.len() > 1 {
                    out.push(KeybindingConflict {
                        scope,
                        chord: chord.clone(),
                        actions,
                    });
                }
            }
            out
        }
        let mut out = conflicts_for(
            "grid",
            self.grid
                .entries()
                .into_iter()
                .map(|(a, c, _)| (a, c.to_string()))
                .collect(),
        );
        out.extend(conflicts_for(
            "notes",
            self.notes
                .entries()
                .into_iter()
                .map(|(a, c)| (a, c.to_string()))
                .collect(),
        ));
        out
    }

    pub fn set_binding(&mut self, scope: &str, action: &str, chord: KeyChord) -> Result<()> {
        match scope {
            "grid" => self.grid.set_binding(action, chord),
            "notes" => self.notes.set_binding(action, chord),
            _ => Err(settings_error(format!("unknown keybinding scope: {scope}"))),
        }
    }

    /// Actions bound to `chord` in `scope` (reverse lookup).
    pub fn actions_for_chord(&self, scope: &str, chord: &KeyChord) -> Vec<&'static str> {
        let needle = chord.to_string();
        self.entries()
            .into_iter()
            .filter(|entry| entry.scope == scope && entry.chord.to_string() == needle)
            .map(|entry| entry.action)
            .collect()
    }

    pub fn binding_rows(&self) -> Vec<BindingRow> {
        let mut rows = Vec::new();
        let grid_defaults = GridKeybindings::default();
        for id in GridBindingId::ALL {
            let chord = self.grid.chord(id).clone();
            rows.push(BindingRow {
                id: BindingId::Grid(id),
                scope: "grid",
                action: id.name(),
                chord: chord.clone(),
                default_chord: grid_defaults.chord(id).clone(),
                command_id: id.command_id(),
            });
        }
        let notes_defaults = NotesKeybindings::default();
        for id in NotesBindingId::ALL {
            let chord = self.notes.chord(id).clone();
            rows.push(BindingRow {
                id: BindingId::Notes(id),
                scope: "notes",
                action: id.name(),
                chord: chord.clone(),
                default_chord: notes_defaults.chord(id).clone(),
                command_id: Some(id.command_id()),
            });
        }
        rows
    }

    pub fn lookup_by_command_id(&self, command_id: &str) -> Vec<BindingRow> {
        self.binding_rows()
            .into_iter()
            .filter(|row| row.command_id == Some(command_id))
            .collect()
    }

    pub fn lookup_by_chord(&self, chord: &KeyChord) -> Vec<BindingRow> {
        self.binding_rows()
            .into_iter()
            .filter(|row| &row.chord == chord)
            .collect()
    }

    pub fn set_binding_by_id(&mut self, id: BindingId, chord: KeyChord) {
        match id {
            BindingId::Grid(id) => self.grid.set_chord(id, chord),
            BindingId::Notes(id) => self.notes.set_chord(id, chord),
        }
    }

    pub fn reset_binding_by_id(&mut self, id: BindingId) {
        match id {
            BindingId::Grid(id) => self.grid.reset_chord(id),
            BindingId::Notes(id) => self.notes.reset_chord(id),
        }
    }

    /// Resolve a key press to a command. In the grid's command mode the configured bindings are
    /// authoritative (so rebinding a command frees its old key); navigation keys and every other
    /// mode keep the shared default keymap. Modified keys outside the grid's command mode are
    /// ignored, matching the frontends' modifier policy.
    pub fn command_for(
        &self,
        state: &SpreadsheetState,
        key: &Key,
        modifiers: KeyModifiers,
    ) -> Option<Command> {
        let remappable = state.input_mode() == InputMode::Grid
            && state.filter_draft.is_none()
            && !state.tag_filter_editing
            && state.command_palette.is_none();
        if remappable {
            if matches!(
                key,
                Key::Up | Key::Down | Key::Left | Key::Right | Key::Escape
            ) {
                return command_for_key(state, key);
            }
            // Shift is already baked into the typed text (`:` from Shift+;), so only named keys
            // distinguish it — except on ctrl chords, where it must stay visible so
            // `ctrl+shift+z` (redo) differs from `ctrl+z` (undo). Terminals report that
            // chord as either `z` with the shift modifier or as an uppercase `Z`; fold the
            // letter so both forms match the lowercase chord key.
            let ctrl_key = if modifiers.ctrl {
                match key {
                    Key::Text(text) if text.chars().count() == 1 => text
                        .chars()
                        .next()
                        .map(|character| Key::char(character.to_ascii_lowercase())),
                    _ => None,
                }
            } else {
                None
            };
            let key = ctrl_key.as_ref().unwrap_or(key);
            let shift = modifiers.shift && (!matches!(key, Key::Text(_)) || modifiers.ctrl);
            if let Some(command) = self
                .grid
                .command_for(key, KeyModifiers { shift, ..modifiers })
            {
                return Some(command);
            }
            // Vim fallback (plain keys only, and only after user bindings
            // miss): `hjkl` moves, `g`/`G` jump within the current column.
            if self.vim_mode && !modifiers.ctrl && !modifiers.alt {
                return vim_grid_command(state, key);
            }
            return None;
        }
        if modifiers.ctrl || modifiers.alt {
            return None;
        }
        command_for_key(state, key)
    }
}

/// Vim navigation for the grid's command mode (see [`Keybindings::vim_mode`]).
/// Only ever consulted in grid command mode, so the same letters type text
/// while a draft is open. `g`/`G` are single-key jumps (no pending-prefix
/// state in the shared keymap): first row / last visible row, same column.
fn vim_grid_command(state: &SpreadsheetState, key: &Key) -> Option<Command> {
    let Key::Text(text) = key else {
        return None;
    };
    let column = state.selected.column.raw();
    match text.as_str() {
        "h" => Some(Command::MoveSelection {
            columns: -1,
            rows: 0,
        }),
        "j" => Some(Command::MoveSelection {
            columns: 0,
            rows: 1,
        }),
        "k" => Some(Command::MoveSelection {
            columns: 0,
            rows: -1,
        }),
        "l" => Some(Command::MoveSelection {
            columns: 1,
            rows: 0,
        }),
        "g" => Some(Command::SelectCell { column, row: 0 }),
        "G" => Some(Command::SelectCell {
            column,
            row: state.row_order.len().saturating_sub(1) as u32,
        }),
        _ => None,
    }
}

/// The normalized chord name for a platform-neutral key.
fn key_name(key: &Key) -> Option<String> {
    match key {
        // Case is preserved: a shifted letter is different text, matching the default keymap.
        Key::Text(text) if text.chars().count() == 1 => Some(text.clone()),
        Key::Text(_) => None,
        Key::Enter => Some("enter".to_owned()),
        Key::Escape => Some("escape".to_owned()),
        Key::Backspace => Some("backspace".to_owned()),
        Key::Delete => Some("delete".to_owned()),
        Key::Up => Some("up".to_owned()),
        Key::Down => Some("down".to_owned()),
        Key::Left => Some("left".to_owned()),
        Key::Right => Some("right".to_owned()),
        Key::Home => Some("home".to_owned()),
        Key::End => Some("end".to_owned()),
        Key::Tab => Some("tab".to_owned()),
    }
}

/// One key press: a normalized key name plus its modifiers.
///
/// Serialized as a chord string such as `"ctrl+s"`, `"shift+up"`, or `"enter"`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyChord {
    /// Normalized key name: a single lowercase character, or `enter`, `escape`, `up`, ...
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyChord {
    /// A chord with no modifiers.
    pub fn plain(key: impl Into<String>) -> Self {
        Self {
            key: normalize_key(&key.into()).unwrap_or_default(),
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    /// A `ctrl+<key>` chord.
    pub fn ctrl(key: impl Into<String>) -> Self {
        Self {
            ctrl: true,
            ..Self::plain(key)
        }
    }

    /// A `ctrl+shift+<key>` chord (for example the redo default `ctrl+shift+z`).
    pub fn ctrl_shift(key: impl Into<String>) -> Self {
        Self {
            ctrl: true,
            shift: true,
            ..Self::plain(key)
        }
    }

    /// Whether this chord describes the given normalized key and modifiers.
    pub fn matches(&self, key: &str, ctrl: bool, shift: bool, alt: bool) -> bool {
        let Some(key) = normalize_key(key) else {
            return false;
        };
        let key = if shift { key.to_ascii_lowercase() } else { key };
        self.key == key && self.ctrl == ctrl && self.shift == shift && self.alt == alt
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            formatter.write_str("ctrl+")?;
        }
        if self.alt {
            formatter.write_str("alt+")?;
        }
        if self.shift {
            formatter.write_str("shift+")?;
        }
        formatter.write_str(&self.key)
    }
}

impl FromStr for KeyChord {
    type Err = KeyChordParseError;

    fn from_str(input: &str) -> std::result::Result<Self, Self::Err> {
        let mut ctrl = false;
        let mut shift = false;
        let mut alt = false;
        let mut parts = input.split('+').map(str::trim).collect::<Vec<_>>();
        let Some(raw_key) = parts.pop() else {
            return Err(KeyChordParseError("empty key chord".to_owned()));
        };
        if raw_key.is_empty() {
            return Err(KeyChordParseError(format!(
                "key chord '{input}' has no key"
            )));
        }
        for modifier in parts {
            let modifier = modifier.to_ascii_lowercase();
            let flag = match modifier.as_str() {
                "ctrl" | "control" => &mut ctrl,
                "shift" => &mut shift,
                "alt" | "option" => &mut alt,
                "" => {
                    return Err(KeyChordParseError(format!(
                        "key chord '{input}' has an empty modifier"
                    )));
                }
                other => {
                    return Err(KeyChordParseError(format!(
                        "unknown modifier '{other}' in '{input}'"
                    )));
                }
            };
            if *flag {
                return Err(KeyChordParseError(format!(
                    "duplicate modifier '{modifier}' in '{input}'"
                )));
            }
            *flag = true;
        }
        // With an explicit shift modifier the letter case is folded (`ctrl+shift+S` is the
        // `s` key held with shift), matching how modified chords have always behaved.
        // Unmodified single-character chords keep their case (`x` vs `X`).
        let folded = if shift {
            raw_key.trim().to_ascii_lowercase()
        } else {
            raw_key.trim().to_owned()
        };
        let key = normalize_key(&folded)
            .ok_or_else(|| KeyChordParseError(format!("key chord '{input}' has an empty key")))?;
        Ok(Self {
            key,
            ctrl,
            shift,
            alt,
        })
    }
}

impl Serialize for KeyChord {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for KeyChord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let chord = String::deserialize(deserializer)?;
        chord.parse().map_err(serde::de::Error::custom)
    }
}

/// Error from parsing a [`KeyChord`] string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyChordParseError(String);

impl fmt::Display for KeyChordParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for KeyChordParseError {}

fn normalize_key(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    // Single-character keys keep their case: `x` and `X` are different
    // commands (delete row vs. request column deletion), and shift is
    // already baked into the typed text for character keys.
    if key.chars().count() == 1 {
        return Some(key.to_owned());
    }
    let key = key.to_ascii_lowercase();
    let key = match key.as_str() {
        "esc" => "escape",
        "return" => "enter",
        "space" | "spacebar" => "space",
        other => other,
    };
    Some(key.to_owned())
}

/// Compose the global settings path from a platform config root.
pub(crate) fn config_dir_in(config_dir: Option<PathBuf>) -> Option<PathBuf> {
    config_dir.map(|dir| dir.join(APP_CONFIG_DIR))
}

fn read_overlay(path: &Path) -> Result<Option<serde_json::Value>> {
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(settings_error(format!(
                "cannot read {}: {error}",
                path.display()
            )));
        }
    };
    // An empty file is a deliberate no-op overlay rather than a parse error.
    if source.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&source)
        .map(Some)
        .map_err(|error| settings_error(format!("{}: {error}", path.display())))
}

/// Recursively merge `overlay` into `base`: objects merge key by key, `null` removes a key, and
/// everything else replaces the base value.
fn merge_json(base: &mut serde_json::Value, overlay: serde_json::Value) {
    match (base, overlay) {
        (serde_json::Value::Object(base), serde_json::Value::Object(overlay)) => {
            for (key, value) in overlay {
                if value.is_null() {
                    base.remove(&key);
                } else if let Some(existing) = base.get_mut(&key) {
                    merge_json(existing, value);
                } else {
                    base.insert(key, value);
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}

fn settings_error(message: impl fmt::Display) -> SheetahError {
    SheetahError::SettingsError(message.to_string())
}
