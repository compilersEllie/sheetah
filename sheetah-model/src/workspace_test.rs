use super::*;
use crate::backend::TableSummary;
use crate::editor::{Index, Pos, View};
use crate::value::{Values, Values2D, Values2DRef};
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Default)]
struct BackendFlags {
    setup: AtomicBool,
    flush: AtomicBool,
    destroy: AtomicBool,
}

#[derive(Debug)]
struct MockBackend {
    name: String,
    kind: String,
    tables: HashMap<TableId, Table>,
    fail_setup: bool,
    fail_flush: bool,
    fail_destroy: bool,
    fail_insert: bool,
    flags: Arc<BackendFlags>,
}

impl MockBackend {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            kind: "Mock backend".to_string(),
            tables: HashMap::new(),
            fail_setup: false,
            fail_flush: false,
            fail_destroy: false,
            fail_insert: false,
            flags: Arc::new(BackendFlags::default()),
        }
    }
}

fn into_backend(backend: MockBackend) -> (Arc<RwLock<dyn Backend>>, Arc<BackendFlags>) {
    let flags = backend.flags.clone();
    (Arc::new(RwLock::new(backend)), flags)
}

fn create_mock_backend(options: BackendOptions) -> Arc<RwLock<dyn Backend>> {
    let (backend, _) = into_backend(MockBackend::new(&options.name));
    backend
}

fn create_failing_setup_backend(options: BackendOptions) -> Arc<RwLock<dyn Backend>> {
    let mut backend = MockBackend::new(&options.name);
    backend.fail_setup = true;
    let (backend, _) = into_backend(backend);
    backend
}

#[async_trait]
impl Backend for MockBackend {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> &str {
        &self.kind
    }

    async fn get(&self, table_id: &TableId) -> Result<&Table> {
        self.tables
            .get(table_id)
            .ok_or(SheetahError::TableNotFound(*table_id))
    }

    async fn get_mut(&mut self, table_id: &TableId) -> Result<&mut Table> {
        self.tables
            .get_mut(table_id)
            .ok_or(SheetahError::TableNotFound(*table_id))
    }

    async fn insert(&mut self, table_id: TableId, table: Table) -> Result<()> {
        if self.fail_insert {
            return Err(SheetahError::BackendError("insert failed".to_string()));
        }
        self.tables.insert(table_id, table);
        Ok(())
    }

    async fn list_tables(&self) -> Result<Vec<TableSummary>> {
        Ok(self
            .tables
            .iter()
            .map(|(id, table)| TableSummary {
                id: *id,
                name: table.display_name().to_string(),
            })
            .collect())
    }

    async fn rename_table(&mut self, table_id: TableId, name: String) -> Result<()> {
        let table = self
            .tables
            .get_mut(&table_id)
            .ok_or(SheetahError::TableNotFound(table_id))?;
        table.name = Some(crate::table::TableName {
            name: Some(name),
            clash: 0,
        });
        Ok(())
    }

    async fn remove_table(&mut self, table_id: TableId) -> Result<()> {
        self.tables
            .remove(&table_id)
            .map(|_| ())
            .ok_or(SheetahError::TableNotFound(table_id))
    }

    async fn set_column_schema(
        &mut self,
        _table: TableId,
        _field_id: FieldId,
        _schema: crate::schema::ColumnSchema,
    ) -> Result<()> {
        Ok(())
    }

    async fn rename_field(
        &mut self,
        _table: TableId,
        _field_id: FieldId,
        _name: String,
    ) -> Result<()> {
        Ok(())
    }

    async fn active_table(&self) -> Result<Option<TableId>> {
        Ok(None)
    }

    async fn set_active_table(&mut self, _table_id: Option<TableId>) -> Result<()> {
        Ok(())
    }

    async fn snapshot(&self, _table_id: &TableId) -> Result<Vec<Vec<String>>> {
        Ok(Vec::new())
    }
    async fn get_data<'a>(&'a self, _view: &View) -> Result<Values2DRef<'a>> {
        Values2DRef::new(Index::new(0), Index::new(0), Vec::new())
    }

    async fn set_data<'a, 'b>(
        &'a mut self,
        _table: TableId,
        _pos: &Pos,
        _data: Values2D,
    ) -> Result<()> {
        Ok(())
    }

    async fn add_row<'a>(
        &'a mut self,
        _table: TableId,
        _field_id: FieldId,
        _row_index: Index,
        _row: Values,
    ) -> Result<()> {
        Ok(())
    }

    async fn add_column<'a>(
        &'a mut self,
        _table: TableId,
        _field_id: FieldId,
        _column_index: Index,
        _column_transposed: Values,
    ) -> Result<()> {
        Ok(())
    }

    async fn remove_row(&mut self, _table: TableId, _row_index: Index) -> Result<()> {
        Ok(())
    }

    async fn remove_column(&mut self, _table: TableId, _field_id: FieldId) -> Result<()> {
        Ok(())
    }

    async fn move_column(&mut self, _table: TableId, _from: Index, _to: Index) -> Result<()> {
        Ok(())
    }

    async fn setup(&mut self) -> Result<()> {
        self.flags.setup.store(true, Ordering::SeqCst);
        if self.fail_setup {
            return Err(SheetahError::BackendError("setup failed".to_string()));
        }
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        self.flags.flush.store(true, Ordering::SeqCst);
        if self.fail_flush {
            return Err(SheetahError::BackendError("flush failed".to_string()));
        }
        Ok(())
    }

    async fn destroy(&mut self) -> Result<()> {
        self.flags.destroy.store(true, Ordering::SeqCst);
        if self.fail_destroy {
            return Err(SheetahError::BackendError("destroy failed".to_string()));
        }
        Ok(())
    }
}

#[tokio::test]
async fn workspace_management() -> Result<()> {
    let mut workspace = Workspace::new();
    assert_eq!(workspace.list_backends().await, HashMap::new());

    workspace
        .create_backend(
            "In Memory (volatile)".to_string(),
            BackendOptions {
                name: "test".to_string(),
                version: "0.1.0".to_string(),
                relative_path: PathBuf::new().join(".test"),
                connection: None,
            },
        )
        .await?;

    assert_eq!(
        workspace.list_backends().await.get("test"),
        Some(&"In Memory (volatile)".to_string())
    );
    Ok(())
}

#[tokio::test]
async fn workspace_backend_kinds() -> Result<()> {
    let workspace = Workspace::new();
    let mut kinds = workspace.list_backend_kinds().await;
    kinds.sort();
    let mut expected = Vec::new();
    if cfg!(feature = "backend-memory") {
        expected.push("In Memory (volatile)".to_string());
    }
    if cfg!(feature = "backend-sqlite") {
        expected.push("SQLite".to_string());
    }
    assert_eq!(kinds, expected);
    Ok(())
}

#[tokio::test]
async fn workspace_opens_backends_from_config() -> Result<()> {
    use crate::settings::{BackendConfig, WorkspaceConfig};
    use std::path::PathBuf as TestPathBuf;

    let config = WorkspaceConfig {
        backends: vec![
            BackendConfig {
                name: "alpha".to_string(),
                kind: "In Memory (volatile)".to_string(),
                version: "0".to_string(),
                relative_path: TestPathBuf::from("alpha"),
                connection: None,
                sync: None,
                cache: None,
            },
            BackendConfig {
                name: "beta".to_string(),
                kind: "In Memory (volatile)".to_string(),
                version: "0".to_string(),
                relative_path: TestPathBuf::from("beta"),
                connection: None,
                sync: None,
                cache: None,
            },
        ],
        ..WorkspaceConfig::default()
    };

    let workspace = Workspace::open_config(&config).await?;
    let backends = workspace.list_backends().await;
    assert_eq!(backends.len(), 2);
    assert_eq!(
        backends.get("alpha"),
        Some(&"In Memory (volatile)".to_string())
    );
    assert_eq!(
        backends.get("beta"),
        Some(&"In Memory (volatile)".to_string())
    );
    Ok(())
}

#[tokio::test]
async fn workspace_configs_track_live_backends() -> Result<()> {
    use crate::settings::{BackendConfig, WorkspaceConfig};

    let config = WorkspaceConfig {
        backends: vec![
            BackendConfig {
                name: "alpha".to_string(),
                kind: "In Memory (volatile)".to_string(),
                version: "0".to_string(),
                relative_path: PathBuf::from("alpha"),
                connection: None,
                sync: None,
                cache: None,
            },
            BackendConfig {
                name: "beta".to_string(),
                kind: "In Memory (volatile)".to_string(),
                version: "0".to_string(),
                relative_path: PathBuf::from("beta"),
                connection: None,
                sync: None,
                cache: None,
            },
        ],
        ..WorkspaceConfig::default()
    };

    let mut workspace = Workspace::open_config(&config).await?;
    // Stored configs canonicalize legacy display-name kinds to stable ids.
    let mut expected = config.backends.clone();
    for entry in &mut expected {
        entry.kind = "memory".to_string();
    }
    assert_eq!(workspace.backend_configs(), expected);
    assert_eq!(workspace.config().backends, expected);

    workspace.remove_backend("alpha".to_string(), false).await?;
    assert_eq!(workspace.backend_configs(), vec![expected[1].clone()]);

    // Removing a backend that is not live leaves configs untouched.
    workspace
        .remove_backend("missing".to_string(), false)
        .await?;
    assert_eq!(workspace.backend_configs().len(), 1);
    Ok(())
}

#[tokio::test]
async fn workspace_open_config_unknown_kind_is_an_error() {
    use crate::settings::{BackendConfig, WorkspaceConfig};
    use std::path::PathBuf as TestPathBuf;

    let config = WorkspaceConfig {
        backends: vec![BackendConfig {
            name: "mystery".to_string(),
            kind: "Nope".to_string(),
            version: "0".to_string(),
            relative_path: TestPathBuf::from("mystery"),
            connection: None,
            sync: None,
            cache: None,
        }],
        ..WorkspaceConfig::default()
    };

    assert!(Workspace::open_config(&config).await.is_err());
}

#[tokio::test]
async fn workspace_create_backend_duplicate() -> Result<()> {
    let mut workspace = Workspace::new();
    assert!(
        workspace
            .create_backend(
                "In Memory (volatile)".to_string(),
                BackendOptions {
                    name: "test".to_string(),
                    version: "0.1.0".to_string(),
                    relative_path: PathBuf::new().join(".test"),
                    connection: None,
                },
            )
            .await
            .is_ok()
    );
    assert!(
        workspace
            .create_backend(
                "In Memory (volatile)".to_string(),
                BackendOptions {
                    name: "test".to_string(),
                    version: "0.1.0".to_string(),
                    relative_path: PathBuf::new().join(".test"),
                    connection: None,
                },
            )
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn workspace_create_backend_nonexistent() -> Result<()> {
    let mut workspace = Workspace::new();
    assert!(
        workspace
            .create_backend(
                "Nonexistent".to_string(),
                BackendOptions {
                    name: "test".to_string(),
                    version: "0.1.0".to_string(),
                    relative_path: PathBuf::new().join(".test"),
                    connection: None,
                },
            )
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn workspace_create_table_backend_nonexistent() -> Result<()> {
    let mut workspace = Workspace::new();
    assert!(
        workspace
            .create_table("Nonexistent", Table::unnamed(),)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn workspace_create_and_get_table() -> Result<()> {
    let mut workspace = Workspace::new();

    workspace
        .create_backend(
            "In Memory (volatile)".to_string(),
            BackendOptions {
                name: "test".to_string(),
                version: "0.1.0".to_string(),
                relative_path: PathBuf::new().join(".test"),
                connection: None,
            },
        )
        .await?;

    let name = TableName {
        name: Some("test table".to_string()),
        clash: 2,
    };
    let table = Table::named(name);
    let table_id = table.id();
    assert_eq!(workspace.create_table("test", table).await?, ());
    let be = workspace.get_backend("test")?;
    let handle = be.read().await;
    let tbl = handle.get(&table_id).await;
    assert!(tbl.is_ok());
    Ok(())
}

#[tokio::test]
async fn workspace_create_table_duplicate() -> Result<()> {
    let mut workspace = Workspace::new();

    workspace
        .create_backend(
            "In Memory (volatile)".to_string(),
            BackendOptions {
                name: "test".to_string(),
                version: "0.1.0".to_string(),
                relative_path: PathBuf::new().join(".test"),
                connection: None,
            },
        )
        .await?;

    let name = TableName {
        name: Some("test table".to_string()),
        clash: 2,
    };
    let table = Table::named(name);
    assert!(workspace.create_table("test", table.clone()).await.is_ok());
    assert!(workspace.create_table("test", table).await.is_err());
    assert!(workspace.flush().await.is_ok());
    assert!(workspace.destroy().await.is_ok());
    Ok(())
}

fn options(name: &str) -> BackendOptions {
    BackendOptions {
        name: name.to_string(),
        version: "0.1.0".to_string(),
        relative_path: PathBuf::new().join(".test"),
        connection: None,
    }
}

#[test]
fn next_field_id_increments() {
    let mut workspace = Workspace::new();
    assert_eq!(workspace.next_field_id(), 0);
    assert_eq!(workspace.next_field_id(), 1);
    assert_eq!(workspace.next_field_id(), 2);
}

#[test]
fn get_backend_missing_reports_name() {
    let workspace = Workspace::new();
    let error = workspace.get_backend("missing").unwrap_err();
    assert!(matches!(error, SheetahError::NoBackendError(name) if name == "missing"));
}

#[tokio::test]
async fn create_backend_registers_after_successful_setup() -> Result<()> {
    let mut workspace = Workspace::new();
    workspace.backend_kinds.insert(
        "Mock".to_string(),
        BackendKind {
            id: "mock",
            name: "Mock",
            create: &create_mock_backend,
        },
    );

    workspace
        .create_backend("Mock".to_string(), options("primary"))
        .await?;

    let backend = workspace.get_backend("primary")?;
    assert_eq!(backend.read().await.kind(), "Mock backend");
    Ok(())
}

#[tokio::test]
async fn create_backend_does_not_register_after_failed_setup() {
    let mut workspace = Workspace::new();
    workspace.backend_kinds.insert(
        "Failing mock".to_string(),
        BackendKind {
            id: "failing-mock",
            name: "Failing mock",
            create: &create_failing_setup_backend,
        },
    );

    let error = workspace
        .create_backend("Failing mock".to_string(), options("broken"))
        .await
        .unwrap_err();

    assert!(matches!(error, SheetahError::BackendError(_)));
    assert!(workspace.get_backend("broken").is_err());
}

#[tokio::test]
async fn remove_backend_without_destroy() -> Result<()> {
    let mut workspace = Workspace::new();
    let (backend, flags) = into_backend(MockBackend::new("primary"));
    workspace.backends.insert("primary".to_string(), backend);

    workspace
        .remove_backend("primary".to_string(), false)
        .await?;

    assert!(workspace.get_backend("primary").is_err());
    assert!(!flags.destroy.load(Ordering::SeqCst));
    Ok(())
}

#[tokio::test]
async fn remove_backend_with_destroy() -> Result<()> {
    let mut workspace = Workspace::new();
    let (backend, flags) = into_backend(MockBackend::new("primary"));
    workspace.backends.insert("primary".to_string(), backend);

    workspace
        .remove_backend("primary".to_string(), true)
        .await?;

    assert!(workspace.get_backend("primary").is_err());
    assert!(flags.destroy.load(Ordering::SeqCst));
    Ok(())
}

#[tokio::test]
async fn remove_backend_propagates_destroy_error() {
    let mut workspace = Workspace::new();
    let mut mock = MockBackend::new("primary");
    mock.fail_destroy = true;
    let (backend, flags) = into_backend(mock);
    workspace.backends.insert("primary".to_string(), backend);

    let error = workspace
        .remove_backend("primary".to_string(), true)
        .await
        .unwrap_err();

    assert!(matches!(error, SheetahError::BackendError(_)));
    assert!(flags.destroy.load(Ordering::SeqCst));
    assert!(workspace.get_backend("primary").is_err());
}

#[tokio::test]
async fn flush_and_destroy_propagate_backend_errors() {
    let mut workspace = Workspace::new();

    let mut failing = MockBackend::new("failing");
    failing.fail_flush = true;
    failing.fail_destroy = true;
    let (failing_backend, failing_flags) = into_backend(failing);
    workspace
        .backends
        .insert("failing".to_string(), failing_backend);

    let (healthy_backend, healthy_flags) = into_backend(MockBackend::new("healthy"));
    workspace
        .backends
        .insert("healthy".to_string(), healthy_backend);

    assert!(matches!(
        workspace.flush().await.unwrap_err(),
        SheetahError::BackendError(_)
    ));
    assert!(failing_flags.flush.load(Ordering::SeqCst));
    assert!(healthy_flags.flush.load(Ordering::SeqCst));

    assert!(matches!(
        workspace.destroy().await.unwrap_err(),
        SheetahError::BackendError(_)
    ));
    assert!(failing_flags.destroy.load(Ordering::SeqCst));
    assert!(healthy_flags.destroy.load(Ordering::SeqCst));
}

#[tokio::test]
async fn create_table_rejects_duplicate_name_with_different_id() -> Result<()> {
    let mut workspace = Workspace::new();
    let (backend, _) = into_backend(MockBackend::new("primary"));
    workspace.backends.insert("primary".to_string(), backend);

    let name = TableName {
        name: Some("budget".to_string()),
        clash: 0,
    };
    let first = Table::named(name.clone());
    let mut second = Table::named(name);
    second.dependencies.insert(
        TableName {
            name: None,
            clash: 0,
        },
        TableId::new(42),
    );

    workspace.create_table("primary", first).await?;
    let error = workspace.create_table("primary", second).await.unwrap_err();

    assert!(matches!(error, SheetahError::InternalError(_)));
    Ok(())
}

#[tokio::test]
async fn create_table_propagates_insert_error() {
    let mut workspace = Workspace::new();
    let mut mock = MockBackend::new("primary");
    mock.fail_insert = true;
    let (backend, _) = into_backend(mock);
    workspace.backends.insert("primary".to_string(), backend);

    let table = Table::named(TableName {
        name: Some("budget".to_string()),
        clash: 0,
    });
    let error = workspace.create_table("primary", table).await.unwrap_err();

    assert!(matches!(error, SheetahError::BackendError(_)));
    assert!(workspace.named_tables.is_empty());
    assert!(workspace.table_to_backend.is_empty());
}

#[tokio::test]
async fn lookup_table_backend_by_id_and_name() -> Result<()> {
    let mut workspace = Workspace::new();
    let (backend, _) = into_backend(MockBackend::new("primary"));
    workspace.backends.insert("primary".to_string(), backend);

    let name = TableName {
        name: Some("budget".to_string()),
        clash: 0,
    };
    let table = Table::named(name.clone());
    let table_id = table.id();
    workspace.create_table("primary", table).await?;

    let by_id = workspace.get_backend_for_table_id(&table_id)?;
    assert_eq!(by_id.read().await.name(), "primary");

    let by_name = workspace.get_backend_for_table_name(&name)?;
    assert_eq!(by_name.read().await.name(), "primary");
    Ok(())
}

#[test]
fn lookup_table_backend_reports_missing_entries() {
    let workspace = Workspace::new();

    let error = workspace
        .get_backend_for_table_id(&TableId::new(999))
        .unwrap_err();
    assert!(matches!(error, SheetahError::InternalError(_)));

    let name = TableName {
        name: Some("missing".to_string()),
        clash: 0,
    };
    let error = workspace.get_backend_for_table_name(&name).unwrap_err();
    assert!(matches!(error, SheetahError::InternalError(_)));
}

#[test]
fn next_field_id_is_monotonic() {
    let mut workspace = Workspace::new();
    let a = workspace.next_field_id();
    let b = workspace.next_field_id();
    let c = workspace.next_field_id();
    assert!(a < b && b < c);
}

#[tokio::test]
async fn flush_and_destroy_on_empty_workspace_are_ok() -> Result<()> {
    let mut workspace = Workspace::new();
    workspace.flush().await?;
    workspace.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn table_count_returns_zero_for_unknown_backend_and_counts_known() -> Result<()> {
    let mut workspace = Workspace::new();
    assert_eq!(workspace.table_count("missing").await?, 0);

    workspace
        .add_backend("memory", "primary", PathBuf::from("."))
        .await?;
    assert_eq!(workspace.table_count("primary").await?, 0);

    let table = Table::named(TableName {
        name: Some("budget".to_string()),
        clash: 0,
    });
    workspace.create_table("primary", table).await?;
    assert_eq!(workspace.table_count("primary").await?, 1);
    Ok(())
}

#[tokio::test]
async fn add_backend_rejects_duplicate_and_get_backend_reports_missing() -> Result<()> {
    let mut workspace = Workspace::new();
    workspace
        .add_backend("memory", "primary", PathBuf::from("."))
        .await?;
    let err = workspace
        .add_backend("memory", "primary", PathBuf::from("."))
        .await
        .unwrap_err();
    assert!(matches!(err, SheetahError::InternalError(_)));

    let err = workspace.get_backend("missing").unwrap_err();
    assert!(matches!(err, SheetahError::NoBackendError(_)));
    Ok(())
}

#[tokio::test]
async fn remove_backend_removes_config_and_is_ok_when_missing() -> Result<()> {
    let mut workspace = Workspace::new();
    workspace
        .add_backend("memory", "primary", PathBuf::from("."))
        .await?;
    assert!(workspace.get_backend("primary").is_ok());

    workspace
        .remove_backend("primary".to_string(), false)
        .await?;
    assert!(matches!(
        workspace.get_backend("primary").unwrap_err(),
        SheetahError::NoBackendError(_)
    ));
    assert!(workspace.backend_configs().is_empty());

    // Missing backend is not an error (idempotent removal).
    workspace
        .remove_backend("missing".to_string(), false)
        .await?;
    Ok(())
}

#[tokio::test]
async fn config_round_trips_live_backends() -> Result<()> {
    let mut workspace = Workspace::new();
    workspace
        .add_backend("memory", "alpha", PathBuf::from("alpha"))
        .await?;
    workspace
        .add_backend("memory", "beta", PathBuf::from("beta"))
        .await?;

    let config = workspace.config();
    assert_eq!(config.backends.len(), 2);
    assert_eq!(config.backends[0].name, "alpha");
    assert_eq!(config.backends[1].name, "beta");

    let reopened = Workspace::open_config(&config).await?;
    let backends = reopened.list_backends().await;
    assert_eq!(backends.len(), 2);
    assert!(backends.contains_key("alpha"));
    assert!(backends.contains_key("beta"));
    Ok(())
}

#[cfg(feature = "backend-sqlite")]
#[tokio::test]
async fn open_config_mounts_remote_postgres_via_local_sqlite_cache() -> Result<()> {
    use crate::settings::{
        BackendConfig, CacheConfig, CacheMode, ConflictPolicy, RemoteConnectionConfig, SyncMode,
        SyncPolicy, WorkspaceConfig,
    };

    let dir = std::env::temp_dir().join(format!(
        "sheetah-remote-cache-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let cache_path = dir.join("team-cache.sqlite");

    let config = WorkspaceConfig {
        settings: Default::default(),
        backends: vec![BackendConfig {
            name: "team".to_string(),
            kind: "postgres".to_string(),
            version: "0".to_string(),
            relative_path: cache_path.clone(),
            connection: Some(RemoteConnectionConfig {
                host: "db.example.internal".to_string(),
                port: 5432,
                database: "sheetah".to_string(),
                user: "sheetah_app".to_string(),
                password_env: Some("SHEETAH_TEAM_DB_PASSWORD".to_string()),
                ssl_mode: Some("require".to_string()),
                params: std::collections::BTreeMap::new(),
            }),
            sync: Some(SyncPolicy {
                mode: SyncMode::Cached,
                pull_on_open: true,
                push_on_flush: false,
                conflict: ConflictPolicy::KeepBoth,
            }),
            cache: Some(CacheConfig {
                mode: CacheMode::Sqlite,
                path: Some(cache_path.clone()),
            }),
        }],
    };

    let workspace = Workspace::open_config(&config).await?;
    let backend = workspace.get_backend("team")?;
    let name = backend.read().await.name().to_string();
    assert_eq!(name, "team");
    // Original remote config is preserved for sync metadata.
    let configs = workspace.backend_configs();
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0].kind, "postgres");
    assert!(configs[0].connection.is_some());
    assert!(configs[0].cache.is_some());
    let mounts = workspace.remote_mounts();
    assert_eq!(mounts.len(), 1);
    let mount = mounts.get("team").expect("remote mount");
    assert_eq!(mount.config.kind, "postgres");

    let _ = std::fs::remove_file(&cache_path);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn workspace_config_rejects_remote_without_cache() {
    use crate::settings::{
        BackendConfig, RemoteConnectionConfig, SyncMode, SyncPolicy, WorkspaceConfig,
    };

    let config = WorkspaceConfig {
        settings: Default::default(),
        backends: vec![BackendConfig {
            name: "team".to_string(),
            kind: "postgres".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from(".sheetah/cache/team.sqlite"),
            connection: Some(RemoteConnectionConfig {
                host: "db.example.internal".to_string(),
                port: 5432,
                database: "sheetah".to_string(),
                user: "sheetah_app".to_string(),
                password_env: Some("SHEETAH_TEAM_DB_PASSWORD".to_string()),
                ssl_mode: None,
                params: std::collections::BTreeMap::new(),
            }),
            sync: Some(SyncPolicy {
                mode: SyncMode::Cached,
                pull_on_open: false,
                push_on_flush: false,
                conflict: Default::default(),
            }),
            cache: None,
        }],
    };

    let err = config.validate().unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("cache") && (msg.contains("required") || msg.contains("requires")),
        "{msg}"
    );
}

#[test]
fn workspace_config_rejects_duplicate_backend_names() {
    use crate::settings::{BackendConfig, WorkspaceConfig};

    let config = WorkspaceConfig {
        settings: Default::default(),
        backends: vec![
            BackendConfig::local_default(),
            BackendConfig::local_default(),
        ],
    };
    let err = config.validate().unwrap_err();
    assert!(err.to_string().contains("duplicate backend name"));
}

#[test]
fn workspace_config_rejects_secret_connection_params() {
    use crate::settings::{
        BackendConfig, CacheConfig, CacheMode, RemoteConnectionConfig, WorkspaceConfig,
    };

    let mut params = std::collections::BTreeMap::new();
    params.insert("password".to_string(), "oops".to_string());
    let config = WorkspaceConfig {
        settings: Default::default(),
        backends: vec![BackendConfig {
            name: "team".to_string(),
            kind: "postgres".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from("cache.sqlite"),
            connection: Some(RemoteConnectionConfig {
                host: "db.example.internal".to_string(),
                port: 5432,
                database: "sheetah".to_string(),
                user: "sheetah_app".to_string(),
                password_env: None,
                ssl_mode: None,
                params,
            }),
            sync: None,
            cache: Some(CacheConfig {
                mode: CacheMode::Sqlite,
                path: Some(PathBuf::from("cache.sqlite")),
            }),
        }],
    };
    let err = config.validate().unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("secret") || msg.contains("not allowed"),
        "{msg}"
    );
}

#[cfg(feature = "backend-sqlite")]
#[tokio::test]
async fn remote_mount_pull_from_replication_sync_remote() -> Result<()> {
    use crate::backend::BackendOptions;
    use crate::backends::in_memory::InMemoryBackend;
    use crate::editor::Index;
    use crate::settings::{
        BackendConfig, CacheConfig, CacheMode, ConflictPolicy, RemoteConnectionConfig, SyncMode,
        SyncPolicy, WorkspaceConfig,
    };
    use crate::shape::FieldInfo;
    use crate::value::{Value, Values2D};

    let dir = std::env::temp_dir().join(format!(
        "sheetah-remote-mount-pull-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let cache_path = dir.join("team-cache.sqlite");

    let config = WorkspaceConfig {
        settings: Default::default(),
        backends: vec![BackendConfig {
            name: "team".to_string(),
            kind: "postgres".to_string(),
            version: "0".to_string(),
            relative_path: cache_path.clone(),
            connection: Some(RemoteConnectionConfig {
                host: "db.example.internal".to_string(),
                port: 5432,
                database: "sheetah".to_string(),
                user: "sheetah_app".to_string(),
                password_env: Some("SHEETAH_TEAM_DB_PASSWORD".to_string()),
                ssl_mode: None,
                params: std::collections::BTreeMap::new(),
            }),
            sync: Some(SyncPolicy {
                mode: SyncMode::Cached,
                pull_on_open: false,
                push_on_flush: false,
                conflict: ConflictPolicy::KeepBoth,
            }),
            cache: Some(CacheConfig {
                mode: CacheMode::Sqlite,
                path: Some(cache_path.clone()),
            }),
        }],
    };

    let workspace = Workspace::open_config(&config).await?;
    let mount = workspace
        .remote_mounts()
        .get("team")
        .expect("mount")
        .clone();

    let mut remote = InMemoryBackend::new(BackendOptions::local_sqlite());
    let mut table = Table::named(TableName {
        name: Some("Pulled".into()),
        clash: 0,
    });
    let col = 10u32;
    let row = 20u32;
    table
        .shape
        .add_field(FieldInfo::new(col, Some("c".into()), 1i32.make_info()))
        .unwrap();
    table.shape.columns.add(None, col).unwrap();
    table.shape.rows.add(None, row).unwrap();
    let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(9i32)]).unwrap();
    let id = table.id();
    remote.insert_with_data(id, table, data).unwrap();

    let report = mount.pull_from(&remote).await?;
    assert_eq!(report.tables_applied, 1);
    let names = mount.cache.read().await.list_tables().await?;
    assert_eq!(names.len(), 1);
    assert_eq!(names[0].name, "Pulled");

    let _ = std::fs::remove_file(&cache_path);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[cfg(all(feature = "backend-sqlite", feature = "backend-postgres"))]
#[tokio::test]
async fn open_config_mounts_real_postgres_and_roundtrips_via_cache() -> Result<()> {
    use crate::backend::{Backend, BackendOptions};
    use crate::backends::postgres::PostgresBackend;
    use crate::editor::{Index, Pos};
    use crate::settings::{
        BackendConfig, CacheConfig, CacheMode, ConflictPolicy, RemoteConnectionConfig, SyncMode,
        SyncPolicy, WorkspaceConfig,
    };
    use crate::shape::FieldInfo;
    use crate::sync::ReplicationSync;
    use crate::table::{Table, TableName};
    use crate::value::{Value, Values2D};
    use pg_embed::pg_enums::PgAuthMethod;
    use pg_embed::pg_fetch::{PG_V17, PgFetchSettings};
    use pg_embed::postgres::{PgEmbed, PgSettings};
    use std::time::Duration;

    let td = std::env::temp_dir().join(format!("sheetah-ws-realpg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&td);
    std::fs::create_dir_all(&td).unwrap();

    let port = 15433u16;
    let password = "pw";
    let pg_settings = PgSettings {
        database_dir: td.join("pg"),
        port,
        user: "postgres".to_string(),
        password: password.to_string(),
        auth_method: PgAuthMethod::Plain,
        persistent: false,
        timeout: Some(Duration::from_secs(30)),
        migration_dir: None,
    };
    let fetch_settings = PgFetchSettings {
        version: PG_V17,
        ..Default::default()
    };
    let mut pg = PgEmbed::new(pg_settings, fetch_settings)
        .await
        .expect("pg new");
    pg.setup().await.expect("pg setup");
    pg.start_db().await.expect("pg start");
    let admin_url = format!("postgres://postgres:{password}@127.0.0.1:{port}/postgres");
    let admin = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&admin_url)
        .await
        .expect("connect admin db");
    sqlx::query("CREATE DATABASE sheetah_test")
        .execute(&admin)
        .await
        .expect("create db");
    drop(admin);

    unsafe {
        std::env::set_var("SHEETAH_TEST_PG_PASSWORD_WS", password);
    }

    let cache_path = td.join("team-cache.sqlite");
    let connection = RemoteConnectionConfig {
        host: "127.0.0.1".to_string(),
        port,
        database: "sheetah_test".to_string(),
        user: "postgres".to_string(),
        password_env: Some("SHEETAH_TEST_PG_PASSWORD_WS".to_string()),
        ssl_mode: None,
        params: std::collections::BTreeMap::new(),
    };
    let config = WorkspaceConfig {
        settings: Default::default(),
        backends: vec![BackendConfig {
            name: "team".to_string(),
            kind: "postgres".to_string(),
            version: "0".to_string(),
            relative_path: cache_path.clone(),
            connection: Some(connection.clone()),
            sync: Some(SyncPolicy {
                mode: SyncMode::Cached,
                pull_on_open: false,
                push_on_flush: false,
                conflict: ConflictPolicy::KeepBoth,
            }),
            cache: Some(CacheConfig {
                mode: CacheMode::Sqlite,
                path: Some(cache_path.clone()),
            }),
        }],
    };

    let workspace = Workspace::open_config(&config).await?;
    let mount = workspace
        .remote_mounts()
        .get("team")
        .expect("mount")
        .clone();

    // Seed real Postgres remote.
    let mut remote = PostgresBackend::new(BackendOptions {
        name: "team".to_string(),
        version: "0".to_string(),
        relative_path: "unused".into(),
        connection: Some(connection),
    });
    remote.setup().await.expect("remote setup");
    let mut table = Table::named(TableName {
        name: Some("PulledFromPg".into()),
        clash: 0,
    });
    let col = 10u32;
    let row = 20u32;
    table
        .shape
        .add_field(FieldInfo::new(col, Some("c".into()), 1i32.make_info()))
        .unwrap();
    table.shape.columns.add(None, col).unwrap();
    table.shape.rows.add(None, row).unwrap();
    let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(7i32)]).unwrap();
    let id = table.id();
    remote.insert(id, table).await.expect("insert");
    remote
        .set_data(
            id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            data,
        )
        .await
        .expect("set_data");
    remote.flush().await.expect("remote flush");

    let report = mount.pull_from(&remote).await?;
    assert_eq!(report.tables_applied, 1);
    let names = mount.cache.read().await.list_tables().await?;
    assert_eq!(names.len(), 1);
    assert_eq!(names[0].name, "PulledFromPg");

    // Push back into a fresh postgres backend instance and verify.
    let mut remote2 = PostgresBackend::new(mount.config.options());
    remote2.setup().await.expect("remote2 setup");
    // remote2 was loaded from same DB state; pull from cache into remote2 to exercise push path.
    mount.push_to(&mut remote2).await.expect("push_to");
    let snap = remote2.export_snapshot().await.expect("export");
    assert!(
        snap.tables
            .iter()
            .any(|t| t.table.display_name() == "PulledFromPg")
    );

    unsafe {
        std::env::remove_var("SHEETAH_TEST_PG_PASSWORD_WS");
    }
    let _ = std::fs::remove_file(&cache_path);
    let _ = std::fs::remove_dir_all(&td);
    let _ = pg.stop_db().await;
    Ok(())
}
