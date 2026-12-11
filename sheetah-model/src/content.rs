//! Attachment content storage for file nodes in the workspace tree.
//!
//! [`ContentRef::File`] paths are interpreted relative to a store root, so a tree node never
//! contains an absolute path that could escape the attachment directory. [`FileContentStore`]
//! is content-addressed: writing the same bytes twice returns the same reference.

#![allow(dead_code)] // Attachment content is in place ahead of the shell preview slices.
use crate::error::{Result, SheetahError};
use crate::tree::ContentRef;
use async_trait::async_trait;
use std::path::{Component, Path, PathBuf};

/// Read, write and remove the bytes behind a [`ContentRef`].
#[async_trait]
pub trait ContentStore: std::fmt::Debug + Send + Sync {
    async fn read(&self, reference: &ContentRef) -> Result<Vec<u8>>;
    /// Store `bytes` and return the reference that reads them back.
    async fn write(&mut self, bytes: &[u8]) -> Result<ContentRef>;
    /// Remove the content. Removing missing content succeeds.
    async fn remove(&mut self, reference: &ContentRef) -> Result<()>;
}

/// A content-addressed store rooted at one directory.
#[derive(Debug)]
pub struct FileContentStore {
    root: PathBuf,
}

impl FileContentStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve a store-relative path, rejecting absolute paths and `..` components.
    fn resolve(&self, path: &Path) -> Result<PathBuf> {
        let mut resolved = self.root.clone();
        for component in path.components() {
            match component {
                Component::Normal(part) => resolved.push(part),
                Component::CurDir => {}
                _ => {
                    return Err(SheetahError::UnsupportedContent(format!(
                        "content path must stay inside the store root: {}",
                        path.display()
                    )));
                }
            }
        }
        Ok(resolved)
    }
}

#[async_trait]
impl ContentStore for FileContentStore {
    async fn read(&self, reference: &ContentRef) -> Result<Vec<u8>> {
        match reference {
            ContentRef::File(path) => {
                let full = self.resolve(path)?;
                tokio::fs::read(&full).await.map_err(|error| {
                    SheetahError::ContentNotFound(format!("{}: {error}", full.display()))
                })
            }
            ContentRef::Url(url) => Err(SheetahError::UnsupportedContent(format!(
                "remote content is not fetched: {url}"
            ))),
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<ContentRef> {
        let name = format!("{}.bin", blake3::hash(bytes).to_hex());
        let full = self.resolve(Path::new(&name))?;
        if !full.exists() {
            tokio::fs::create_dir_all(&self.root)
                .await
                .map_err(|error| SheetahError::BackendError(error.to_string()))?;
            tokio::fs::write(&full, bytes)
                .await
                .map_err(|error| SheetahError::BackendError(error.to_string()))?;
        }
        Ok(ContentRef::File(PathBuf::from(name)))
    }

    async fn remove(&mut self, reference: &ContentRef) -> Result<()> {
        match reference {
            ContentRef::File(path) => {
                let full = self.resolve(path)?;
                match tokio::fs::remove_file(&full).await {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(SheetahError::BackendError(error.to_string())),
                }
            }
            ContentRef::Url(url) => Err(SheetahError::UnsupportedContent(format!(
                "remote content cannot be removed: {url}"
            ))),
        }
    }
}
