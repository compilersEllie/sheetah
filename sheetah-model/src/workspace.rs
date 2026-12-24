//! Workspace composition: backends, tables, and persisted workspace configuration.
//!
//! [`Workspace`] owns the configured backends and loaded tables and coordinates persistence.

use crate::backend::{Backend, BackendKind, BackendOptions};
use crate::error::{Result, SheetahError};
use crate::settings::{BackendConfig, WorkspaceConfig};
use crate::shape::FieldId;
use crate::table::{Table, TableId, TableName};
use futures::future::join_all;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

/// A mounted remote backend: local cache is the working backend, remote config
/// is preserved for sync. (Backend can't be wrapped by delegation because it
/// returns borrowed references from `get/get_mut`.)
#[derive(Clone)]
pub struct RemoteMount {
    pub config: BackendConfig,
    pub cache: Arc<RwLock<dyn Backend>>,
}

impl RemoteMount {
    /// Pull a whole-backend snapshot from `remote` into the local cache.
    /// v0 policy: keep both on row-level conflicts.
    pub async fn pull_from<R: crate::sync::ReplicationSync>(
        &self,
        remote: &R,
    ) -> Result<crate::sync::SyncReport> {
        let snapshot = remote.export_snapshot().await?;
        let mut cache = self.cache.write().await;
        crate::cached_remote::apply_snapshot_keep_both(&mut *cache, snapshot).await
    }

    /// Push the local cache snapshot to `remote`.
    pub async fn push_to<R: crate::sync::ReplicationSync>(
        &self,
        remote: &mut R,
    ) -> Result<crate::sync::SyncReport> {
        let snapshot = {
            let cache = self.cache.read().await;
            crate::sync::export_backend_snapshot(&*cache).await?
        };
        remote.import_snapshot(snapshot).await
    }
}

#[derive(Default)]
pub struct Workspace {
    /// A set of initialised backends that hold tables.
    named_tables: HashMap<TableName, TableId>,
    /// Where each table is stored.
    table_to_backend: HashMap<TableId, String>,
    /// A map of stores for the workspace to use.
    backends: HashMap<String, Arc<RwLock<dyn Backend>>>,
    /// A map of store types the workspace can create and use.
    backend_kinds: HashMap<String, BackendKind>,
    /// Config entries for the live backends, in creation order: the
    /// serializable form of `backends`/`backend_kinds` a workspace file
    /// persists (see `WorkspaceConfig`).
    configs: Vec<BackendConfig>,
    /// Remote mounts (0..N) backed by a local cache backend.
    remote_mounts: HashMap<String, RemoteMount>,
    /// The next available field ID to be used.
    next_field_id: FieldId,
}

impl Workspace {
    pub fn new() -> Self {
        let mut this = Self::default();
        // Register the backends using inventory.
        for kind in inventory::iter::<BackendKind> {
            this.backend_kinds
                .insert(kind.name.to_string(), kind.clone());
        }
        this
    }

    pub fn next_field_id(&mut self) -> FieldId {
        // TODO(perf): Reuse unused values. #4
        // TODO(bug): Check for overflow. #3
        let new = self.next_field_id;
        self.next_field_id += 1;
        new
    }

    pub async fn list_backend_kinds(&self) -> Vec<String> {
        let mut backends = Vec::new();
        for k in self.backend_kinds.keys() {
            backends.push(k.to_string());
        }
        backends
    }

    pub async fn list_backends(&self) -> HashMap<String, String> {
        let backends: Vec<_> = self
            .backends
            .iter()
            .map(async |(k, v)| (k.to_string(), v.read().await.kind().to_string()))
            .collect();
        let mut map = HashMap::new();
        for (k, v) in join_all(backends).await {
            map.insert(k, v);
        }
        map
    }

    pub async fn flush(&mut self) -> Result<()> {
        let flushes: Vec<_> = self
            .backends
            .values_mut()
            .map(async |v| v.write().await.flush().await)
            .collect();
        for res in join_all(flushes).await {
            res?;
        }
        Ok(())
    }

    pub async fn destroy(&mut self) -> Result<()> {
        let destroys: Vec<_> = self
            .backends
            .values_mut()
            .map(async |v| v.write().await.destroy().await)
            .collect();
        for res in join_all(destroys).await {
            res?;
        }
        Ok(())
    }

    pub async fn create_backend(
        &mut self,
        backend_kind_name: String,
        options: BackendOptions,
    ) -> Result<()> {
        self.create_backend_from_config(BackendConfig {
            name: options.name,
            kind: backend_kind_name,
            version: options.version,
            relative_path: options.relative_path,
            connection: None,
            sync: None,
            cache: None,
        })
        .await
    }

    /// Mount a backend described by a workspace config entry.
    ///
    /// Local backends are created directly. Remote backends (0..N) are
    /// validated and mounted through their local SQLite cache when configured;
    /// the original remote config is preserved for sync metadata.
    pub async fn create_backend_from_config(&mut self, config: BackendConfig) -> Result<()> {
        let backend_name = config.name.to_owned();
        if self.backends.contains_key(&backend_name) {
            return Err(SheetahError::InternalError(format!(
                "Backend named '{}' already exists",
                backend_name
            )));
        }
        config.validate()?;

        let known_kind = self
            .backend_kinds
            .values()
            .find(|kind| kind.id == config.kind || kind.name == config.kind);
        let canonical_kind = known_kind
            .map(|kind| kind.id.to_string())
            .unwrap_or_else(|| config.kind.clone());

        let (mount_kind, mount_options, stored_config) =
            if let Some(cache_config) = config.mounted_cache_backend_config()? {
                // Remote backends mount through their local cache. The remote kind
                // may be a spike/not registered in this build; the cache mount kind
                // must be available.
                let mount_kind = cache_config.kind.clone();
                let mount_options = cache_config.options();
                let mut stored = config.clone();
                stored.kind = canonical_kind;
                (mount_kind, mount_options, stored)
            } else {
                if known_kind.is_none() {
                    return Err(SheetahError::NoBackendKindError(config.kind.clone()));
                }
                let mount_options = config.options();
                let mut stored = config.clone();
                stored.kind = canonical_kind;
                (config.kind.clone(), mount_options, stored)
            };

        let Some(mount_kind_info) = self
            .backend_kinds
            .values()
            .find(|kind| kind.id == mount_kind || kind.name == mount_kind)
        else {
            return Err(SheetahError::NoBackendKindError(mount_kind));
        };
        let backend = (mount_kind_info.create)(mount_options);

        // Setup the backend on disk/remote before registering it, so a failed
        // setup does not leave an unusable backend in the workspace.
        backend.write().await.setup().await?;
        if stored_config.is_remote() {
            self.remote_mounts.insert(
                backend_name.clone(),
                RemoteMount {
                    config: stored_config.clone(),
                    cache: backend.clone(),
                },
            );
        }
        self.backends.insert(backend_name, backend);
        self.configs.push(stored_config);
        Ok(())
    }

    /// Config entries for the live backends, in creation order.
    pub fn backend_configs(&self) -> Vec<BackendConfig> {
        self.configs.clone()
    }

    /// The workspace config describing the live backends. Settings are the
    /// defaults; callers persisting to an existing workspace file should
    /// replace only `backends` on the loaded config to preserve its settings.
    pub fn config(&self) -> WorkspaceConfig {
        WorkspaceConfig {
            settings: Default::default(),
            backends: self.backend_configs(),
        }
    }

    /// Open a workspace containing exactly the backends listed in `config`,
    /// each created through the registered backend kinds and set up before the
    /// workspace is returned. An unknown kind or duplicate name is an error.
    ///
    /// Remote backends (0..N) are validated and mounted via their local SQLite
    /// cache when configured (offline-first mount); the remote config is kept
    /// for sync.
    pub async fn open_config(config: &WorkspaceConfig) -> Result<Self> {
        config.validate()?;
        let mut workspace = Self::new();
        for backend in &config.backends {
            workspace
                .create_backend_from_config(backend.clone())
                .await?;
        }
        Ok(workspace)
    }

    pub async fn remove_backend(&mut self, backend_name: String, destroy: bool) -> Result<()> {
        let backend = self.backends.remove(&backend_name);
        let was_present = backend.is_some();
        if destroy && let Some(backend) = backend {
            let mut handle = backend.write().await;
            handle.destroy().await?;
        }
        if was_present {
            self.configs.retain(|config| config.name != backend_name);
            self.remote_mounts.remove(&backend_name);
        }
        Ok(())
    }

    /// Remote mounts (0..N) configured for this workspace. Each mount's local
    /// cache is also registered as a normal backend.
    pub fn remote_mounts(&self) -> &HashMap<String, RemoteMount> {
        &self.remote_mounts
    }

    pub fn get_backend(&self, backend_name: &str) -> Result<Arc<RwLock<dyn Backend>>> {
        let Some(backend) = self.backends.get(backend_name).cloned() else {
            return Err(SheetahError::NoBackendError(backend_name.to_string()));
        };
        Ok(backend)
    }

    /// Add a backend by registry kind and path. Frontends use this instead of naming
    /// `BackendOptions`.
    pub async fn add_backend(
        &mut self,
        kind: &str,
        name: &str,
        relative_path: impl Into<PathBuf>,
    ) -> Result<()> {
        self.create_backend(
            kind.to_string(),
            BackendOptions {
                name: name.to_string(),
                version: "0".to_string(),
                relative_path: relative_path.into(),
                connection: None,
            },
        )
        .await
    }

    /// Number of tables stored by `backend_name`, or zero when it is not registered.
    pub async fn table_count(&self, backend_name: &str) -> Result<usize> {
        match self.get_backend(backend_name) {
            Ok(handle) => Ok(handle.read().await.list_tables().await?.len()),
            Err(_) => Ok(0),
        }
    }

    pub async fn create_table(&mut self, backend_name: &str, table: Table) -> Result<()> {
        let table_name = table.name().clone();
        if let Some(name) = &table_name
            && self.named_tables.contains_key(name)
        {
            return Err(SheetahError::InternalError(format!(
                "Cannot create table with duplicate name: {:?}",
                name
            )));
        }
        let id = table.id();
        let backend = self.get_backend(backend_name)?;
        let mut handle = backend.write().await;
        handle.insert(id, table).await?;
        self.table_to_backend.insert(id, backend_name.to_string());
        if let Some(name) = table_name {
            self.named_tables.insert(name, id);
        }
        Ok(())
    }

    pub fn get_backend_for_table_id(&self, id: &TableId) -> Result<Arc<RwLock<dyn Backend>>> {
        let Some(backend_name) = self.table_to_backend.get(id).cloned() else {
            return Err(SheetahError::InternalError(format!(
                "No table with id: {:?}",
                id
            )));
        };
        self.get_backend(&backend_name)
    }

    pub fn get_backend_for_table_name(&self, name: &TableName) -> Result<Arc<RwLock<dyn Backend>>> {
        let Some(table_id) = self.named_tables.get(name).cloned() else {
            return Err(SheetahError::InternalError(format!(
                "No table named: {:?}",
                name
            )));
        };
        self.get_backend_for_table_id(&table_id)
    }
}

#[cfg(test)]
#[path = "workspace_test.rs"]
mod tests;
