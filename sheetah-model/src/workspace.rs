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
        let backend_name = options.name.to_owned();
        if self.backends.contains_key(&backend_name) {
            return Err(SheetahError::InternalError(format!(
                "Backend named '{}' already exists",
                backend_name
            )));
        }
        // Kinds resolve by stable id or legacy display name; configs always
        // store the canonical id.
        let Some(backend_kind) = self
            .backend_kinds
            .values()
            .find(|kind| kind.id == backend_kind_name || kind.name == backend_kind_name)
        else {
            return Err(SheetahError::NoBackendKindError(backend_kind_name));
        };
        let backend_kind = backend_kind.clone();

        // Create the backend data.
        let config = BackendConfig {
            name: options.name.clone(),
            kind: backend_kind.id.to_string(),
            version: options.version.clone(),
            relative_path: options.relative_path.clone(),
            connection: options.connection.clone(),
            sync: None,
            cache: None,
        };
        let backend = (backend_kind.create)(options);

        // Setup the backend on disk/remote before registering it, so a failed
        // setup does not leave an unusable backend in the workspace.
        backend.write().await.setup().await?;
        self.backends.insert(backend_name, backend);
        self.configs.push(config);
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
    /// Remote backend configs are validated (no secrets, cache path/mode
    /// required) but cannot be mounted without a remote driver in this build.
    pub async fn open_config(config: &WorkspaceConfig) -> Result<Self> {
        let mut workspace = Self::new();
        for backend in &config.backends {
            let backend = backend.clone().normalized()?;
            if backend.is_remote() {
                return Err(SheetahError::SettingsError(format!(
                    "backend '{}': remote backend kind '{}' is configured but cannot be mounted in this build (remote driver unavailable)",
                    backend.name, backend.kind
                )));
            }
            workspace
                .create_backend(backend.kind.clone(), backend.options())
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
        }
        Ok(())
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
