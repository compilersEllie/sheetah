//! Note persistence seam shared by every frontend.
//!
//! Stores receive and return raw Markdown sources; parsing stays in [`crate::note`] so every
//! adapter applies the same frontmatter and link rules.

use crate::error::{Result, SheetahError};
use crate::note::{LinkKind, NoteId, NoteSummary, ParsedNote, normalize_note_id, parse_note};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

#[async_trait]
pub trait NoteStore: Debug + Send + Sync {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>>;
    async fn get_note(&self, id: &NoteId) -> Result<ParsedNote>;
    async fn put_note(&mut self, id: NoteId, source: String) -> Result<ParsedNote>;
    async fn remove_note(&mut self, id: &NoteId) -> Result<()>;
    async fn backlinks(&self, id: &NoteId) -> Result<Vec<NoteSummary>>;
    /// Resolve a normalized link target to the note it points at, matching note ids and
    /// frontmatter aliases.
    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>>;
    /// Root directory media embeds resolve against, for stores backed by a vault directory.
    fn media_root(&self) -> Option<PathBuf> {
        None
    }
}

/// Volatile note store used by tests and previews.
#[derive(Clone, Debug, Default)]
pub struct InMemoryNoteStore {
    notes: BTreeMap<NoteId, String>,
}

impl InMemoryNoteStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl NoteStore for InMemoryNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        self.notes
            .iter()
            .map(|(id, source)| parse_note(id.as_str(), source).map(|note| note.summary()))
            .collect()
    }

    async fn get_note(&self, id: &NoteId) -> Result<ParsedNote> {
        let source = self
            .notes
            .get(id)
            .ok_or_else(|| SheetahError::NoteNotFound(id.clone()))?;
        parse_note(id.as_str(), source)
    }

    async fn put_note(&mut self, id: NoteId, source: String) -> Result<ParsedNote> {
        let parsed = parse_note(id.as_str(), &source)?;
        self.notes.insert(parsed.id.clone(), source);
        Ok(parsed)
    }

    async fn remove_note(&mut self, id: &NoteId) -> Result<()> {
        self.notes
            .remove(id)
            .map(|_| ())
            .ok_or_else(|| SheetahError::NoteNotFound(id.clone()))
    }

    async fn backlinks(&self, id: &NoteId) -> Result<Vec<NoteSummary>> {
        let names = match self.notes.get(id) {
            Some(source) => note_names(&parse_note(id.as_str(), source)?),
            None => vec![id.as_str().to_owned()],
        };
        let mut backlinks = Vec::new();
        for (source_id, source) in &self.notes {
            let note = parse_note(source_id.as_str(), source)?;
            if is_backlink(&note, &names) {
                backlinks.push(note.summary());
            }
        }
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        for (source_id, source) in &self.notes {
            let note = parse_note(source_id.as_str(), source)?;
            if note_names(&note).iter().any(|name| name == target) {
                return Ok(Some(note.id.clone()));
            }
        }
        Ok(None)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
struct CachedNotes {
    files: BTreeMap<PathBuf, FileStamp>,
    notes: Vec<ParsedNote>,
}

/// Markdown files in a directory. The files remain the source of truth; the store only applies the
/// shared note parser and naming rules.
#[derive(Clone, Debug)]
pub struct FileNoteStore {
    root: PathBuf,
    cache: Arc<std::sync::Mutex<Option<CachedNotes>>>,
}

impl FileNoteStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            cache: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    fn invalidate_cache(&self) {
        *self.cache.lock().expect("note cache lock") = None;
    }

    fn path_for(&self, id: &NoteId) -> PathBuf {
        self.root.join(format!("{}.md", id.as_str()))
    }

    async fn scan_note_files(&self) -> Result<BTreeMap<PathBuf, FileStamp>> {
        let mut entries = match tokio::fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(store_error(error)),
        };

        let mut files = BTreeMap::new();
        while let Some(entry) = entries.next_entry().await.map_err(store_error)? {
            let path = entry.path();
            let is_markdown = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("md"));
            if !is_markdown {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if NoteId::new(stem).is_err() {
                continue;
            }
            let metadata = entry.metadata().await.map_err(store_error)?;
            files.insert(
                path,
                FileStamp {
                    len: metadata.len(),
                    modified: metadata.modified().ok(),
                },
            );
        }
        Ok(files)
    }

    async fn read_all_notes(
        &self,
        files: &BTreeMap<PathBuf, FileStamp>,
    ) -> Result<Vec<ParsedNote>> {
        let mut notes = Vec::new();
        for path in files.keys() {
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let Ok(id) = NoteId::new(stem) else {
                continue;
            };
            let source = tokio::fs::read_to_string(path).await.map_err(store_error)?;
            notes.push(parse_note(id.as_str(), &source)?);
        }
        Ok(notes)
    }

    async fn all_notes(&self) -> Result<Vec<ParsedNote>> {
        let current_files = self.scan_note_files().await?;
        if let Some(cached) = self.cache.lock().expect("note cache lock").as_ref()
            && cached.files == current_files
        {
            return Ok(cached.notes.clone());
        }

        let notes = self.read_all_notes(&current_files).await?;
        *self.cache.lock().expect("note cache lock") = Some(CachedNotes {
            files: current_files,
            notes: notes.clone(),
        });
        Ok(notes)
    }
}

#[async_trait]
impl NoteStore for FileNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        let mut summaries: Vec<_> = self
            .all_notes()
            .await?
            .iter()
            .map(ParsedNote::summary)
            .collect();
        summaries.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(summaries)
    }

    async fn get_note(&self, id: &NoteId) -> Result<ParsedNote> {
        let path = self.path_for(id);
        let metadata = match tokio::fs::metadata(&path).await {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(SheetahError::NoteNotFound(id.clone()));
            }
            Err(error) => return Err(store_error(error)),
        };
        let current_stamp = FileStamp {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        };
        if let Some(cached) = self.cache.lock().expect("note cache lock").as_ref()
            && cached.files.get(&path) == Some(&current_stamp)
            && let Some(note) = cached.notes.iter().find(|note| &note.id == id)
        {
            return Ok(note.clone());
        }

        let source = match tokio::fs::read_to_string(&path).await {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(SheetahError::NoteNotFound(id.clone()));
            }
            Err(error) => return Err(store_error(error)),
        };
        parse_note(id.as_str(), &source)
    }

    async fn put_note(&mut self, id: NoteId, source: String) -> Result<ParsedNote> {
        let parsed = parse_note(id.as_str(), &source)?;
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(store_error)?;
        tokio::fs::write(self.path_for(&parsed.id), source)
            .await
            .map_err(store_error)?;
        self.invalidate_cache();
        Ok(parsed)
    }

    async fn remove_note(&mut self, id: &NoteId) -> Result<()> {
        match tokio::fs::remove_file(self.path_for(id)).await {
            Ok(()) => {
                self.invalidate_cache();
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(SheetahError::NoteNotFound(id.clone()))
            }
            Err(error) => Err(store_error(error)),
        }
    }

    async fn backlinks(&self, id: &NoteId) -> Result<Vec<NoteSummary>> {
        let all = self.all_notes().await?;
        let names = all
            .iter()
            .find(|note| &note.id == id)
            .map(note_names)
            .unwrap_or_else(|| vec![id.as_str().to_owned()]);
        let mut backlinks: Vec<_> = all
            .iter()
            .filter(|note| is_backlink(note, &names))
            .map(ParsedNote::summary)
            .collect();
        backlinks.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        Ok(self
            .all_notes()
            .await?
            .iter()
            .find(|note| note_names(note).iter().any(|name| name == target))
            .map(|note| note.id.clone()))
    }

    fn media_root(&self) -> Option<PathBuf> {
        Some(self.root.clone())
    }
}

/// Every normalized name a note answers to: its id plus each normalized frontmatter alias.
fn note_names(note: &ParsedNote) -> Vec<String> {
    let mut names = vec![note.id.as_str().to_owned()];
    for alias in &note.frontmatter.aliases {
        if let Some(slug) = normalize_note_id(alias) {
            names.push(slug);
        }
    }
    names
}

fn is_backlink(note: &ParsedNote, names: &[String]) -> bool {
    note.links
        .iter()
        .any(|link| link.kind == LinkKind::Note && names.contains(&link.target))
}

fn store_error(error: impl std::fmt::Display) -> SheetahError {
    SheetahError::NoteStoreError(error.to_string())
}
