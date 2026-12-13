//! Note persistence seam shared by every frontend.
//!
//! Stores receive and return raw Markdown sources; parsing stays in [`crate::note`] so every
//! adapter applies the same frontmatter and link rules. Notes are keyed by their [`NoteUid`];
//! the cached name label on [`NoteId`] (and frontmatter aliases) form the name index that
//! [`NoteStore::resolve_link`] searches. Implementations must return the same uid for a note
//! across calls — the file store persists it in frontmatter, the in-memory store as its map key.

use crate::error::{Result, SheetahError};
use crate::note::{
    LinkKind, NoteId, NoteSummary, NoteUid, ParsedNote, UidStatus, ensure_note_uid,
    frontmatter_uid_status, normalize_note_id, parse_note,
};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// Whether `path` names a Markdown note file (case-insensitive `.md`), the
/// predicate vault watchers use to decide whether a filesystem event matters.
pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
}

#[async_trait]
pub trait NoteStore: Debug + Send + Sync {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>>;
    /// Load the note with this uid, whatever name it currently has.
    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote>;
    /// Insert or replace the note identified by `id`. The uid is the identity: saving under the
    /// same uid with a different name is a rename (the file/index entry moves, the uid stays).
    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote>;
    /// Create a note under `name` (normalized to a slug) with a freshly generated uid.
    /// A note already answering to that name is kept: its uid is the identity, so the
    /// source is overwritten through the existing id.
    async fn create_note(&mut self, name: &str, source: String) -> Result<ParsedNote> {
        if let Ok(Some(existing)) = self.resolve_link(name).await {
            return self.put_note(&existing, source).await;
        }
        let id = NoteId::new(NoteUid::new(), name)?;
        self.put_note(&id, source).await
    }
    async fn remove_note(&mut self, uid: &NoteUid) -> Result<()>;
    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>>;
    /// Resolve a link target to the note it points at. A parseable uid string wins first
    /// (stored-id resolution order), then the normalized name and frontmatter aliases.
    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>>;
    /// Human-readable lines about identity repairs made while scanning (duplicate uids
    /// reassigned to copies, invalid uids replaced). Empty for stores that never repair.
    fn identity_report(&self) -> Vec<String> {
        Vec::new()
    }
    /// Root directory media embeds resolve against, for stores backed by a vault directory.
    fn media_root(&self) -> Option<PathBuf> {
        None
    }
}

/// Every normalized name a note answers to: its cached name plus each normalized alias.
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

/// Sort summaries by cached name (then uid), the order note lists have always shown.
fn sort_summaries(summaries: &mut [NoteSummary]) {
    summaries.sort_by(|left, right| {
        left.id
            .name
            .cmp(&right.id.name)
            .then_with(|| left.id.uid.cmp(&right.id.uid))
    });
}

fn resolve_in_notes(notes: &[&ParsedNote], target: &str) -> Option<NoteId> {
    if let Ok(uid) = NoteUid::parse(target)
        && let Some(note) = notes.iter().find(|note| note.id.uid == uid)
    {
        return Some(note.id.clone());
    }
    let slug = normalize_note_id(target)?;
    notes
        .iter()
        .find(|note| note_names(note).iter().any(|name| name == &slug))
        .map(|note| note.id.clone())
}

// ---------------------------------------------------------------------------
// In-memory store

#[derive(Debug)]
struct MemoryNote {
    /// Cached name slug.
    name: String,
    source: String,
}

/// Volatile note store used by tests and previews. Uids live in the map keys; sources are kept
/// verbatim (no `uid:` line is injected), so parsed notes are bound to their key uid on read.
#[derive(Debug, Default)]
pub struct InMemoryNoteStore {
    notes: BTreeMap<NoteUid, MemoryNote>,
}

impl InMemoryNoteStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn parse_bound(uid: &NoteUid, record: &MemoryNote) -> Result<ParsedNote> {
        let mut note = parse_note(&record.name, &record.source)?;
        note.bind_uid(*uid);
        Ok(note)
    }

    fn all_notes(&self) -> Result<Vec<ParsedNote>> {
        self.notes
            .iter()
            .map(|(uid, record)| Self::parse_bound(uid, record))
            .collect()
    }
}

#[async_trait]
impl NoteStore for InMemoryNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        let mut summaries: Vec<_> = self.all_notes()?.iter().map(ParsedNote::summary).collect();
        sort_summaries(&mut summaries);
        Ok(summaries)
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        match self.notes.get(uid) {
            Some(record) => Self::parse_bound(uid, record),
            None => Err(SheetahError::NoteNotFound(*uid)),
        }
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        let mut parsed = parse_note(id.as_str(), &source)?;
        parsed.bind_uid(id.uid);
        // Names stay unique across the store, as they were when the slug was the key: saving
        // under a name another uid holds replaces that note.
        if let Some(old_uid) = self
            .notes
            .iter()
            .find(|(uid, record)| **uid != id.uid && record.name == id.name.as_str())
            .map(|(uid, _)| *uid)
        {
            self.notes.remove(&old_uid);
        }
        self.notes.insert(
            id.uid,
            MemoryNote {
                name: id.name.to_string(),
                source,
            },
        );
        Ok(parsed)
    }

    async fn remove_note(&mut self, uid: &NoteUid) -> Result<()> {
        self.notes
            .remove(uid)
            .map(|_| ())
            .ok_or_else(|| SheetahError::NoteNotFound(*uid))
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let all = self.all_notes()?;
        let names = all
            .iter()
            .find(|note| note.id.uid == *uid)
            .map(note_names)
            .unwrap_or_default();
        let mut backlinks: Vec<_> = all
            .iter()
            .filter(|note| is_backlink(note, &names))
            .map(ParsedNote::summary)
            .collect();
        sort_summaries(&mut backlinks);
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        let all = self.all_notes()?;
        let refs: Vec<&ParsedNote> = all.iter().collect();
        Ok(resolve_in_notes(&refs, target))
    }
}

// ---------------------------------------------------------------------------
// File store

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

#[derive(Clone, Debug)]
struct CachedNotes {
    files: BTreeMap<PathBuf, FileStamp>,
    /// Shared so a cache snapshot is a refcount bump per note, not a deep
    /// clone of every parsed note (perf slice 4).
    notes: Vec<Arc<ParsedNote>>,
    paths: BTreeMap<NoteUid, PathBuf>,
}

/// Markdown files in a directory. The files remain the source of truth; the store only applies the
/// shared note parser and naming rules.
///
/// Identity: a note's uid is persisted in its frontmatter. Scanning adopts notes that lack a
/// valid uid (fresh uid written back, silently for a missing key) and repairs duplicates: when
/// two files carry the same uid (a copied file), the file created first — by filesystem creation
/// time, then path order — keeps it, and each later copy receives a fresh uid, is rewritten, and
/// is named in [`FileNoteStore::identity_report`].
#[derive(Clone, Debug)]
pub struct FileNoteStore {
    root: PathBuf,
    cache: Arc<std::sync::Mutex<Option<CachedNotes>>>,
    report: Arc<std::sync::Mutex<Vec<String>>>,
}

impl FileNoteStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            cache: Arc::new(std::sync::Mutex::new(None)),
            report: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    fn invalidate_cache(&self) {
        *self.cache.lock().expect("note cache lock") = None;
    }

    /// Fold an own write into the cache instead of invalidating it: the next
    /// scan's stamps still match, so listing does not re-read the vault.
    /// A populated cache stays path-ordered like a fresh scan; an absent
    /// cache stays absent (the next scan builds it). Falls back to full
    /// invalidation when the written file cannot be stamped.
    async fn update_cache_after_put(
        &self,
        id: &NoteId,
        target: &Path,
        previous: Option<&Path>,
        parsed: Arc<ParsedNote>,
    ) {
        let stamp = match tokio::fs::metadata(target).await {
            Ok(metadata) => FileStamp {
                len: metadata.len(),
                modified: metadata.modified().ok(),
                created: metadata.created().ok(),
            },
            Err(_) => {
                self.invalidate_cache();
                return;
            }
        };
        let mut guard = self.cache.lock().expect("note cache lock");
        let Some(cached) = guard.as_mut() else {
            return;
        };
        if let Some(previous) = previous {
            cached.files.remove(previous);
        }
        // Saving under a name another uid holds overwrites that note's file;
        // evict the overwritten note from the cache with the file.
        let evicted: Vec<NoteUid> = cached
            .paths
            .iter()
            .filter(|(uid, path)| **uid != id.uid && *path == target)
            .map(|(uid, _)| *uid)
            .collect();
        for uid in &evicted {
            cached.paths.remove(uid);
        }
        cached
            .notes
            .retain(|note| note.id.uid != id.uid && !evicted.contains(&note.id.uid));
        cached.files.insert(target.to_path_buf(), stamp);
        cached.paths.insert(id.uid, target.to_path_buf());
        cached.notes.push(parsed);
        // Restore fresh-scan order (by path) after the in-place update.
        let mut by_uid: std::collections::HashMap<NoteUid, Arc<ParsedNote>> = cached
            .notes
            .iter()
            .map(|note| (note.id.uid, Arc::clone(note)))
            .collect();
        let mut by_path: Vec<(&PathBuf, &NoteUid)> =
            cached.paths.iter().map(|(uid, path)| (path, uid)).collect();
        by_path.sort();
        cached.notes = by_path
            .into_iter()
            .filter_map(|(_, uid)| by_uid.remove(uid))
            .collect();
    }

    /// Evict a removed note (and its stamp/path) from the cache in place.
    fn update_cache_after_remove(&self, uid: &NoteUid, path: &Path) {
        let mut guard = self.cache.lock().expect("note cache lock");
        let Some(cached) = guard.as_mut() else {
            return;
        };
        cached.files.remove(path);
        cached.paths.remove(uid);
        cached.notes.retain(|note| note.id.uid != *uid);
    }

    fn push_report(&self, line: String) {
        let mut report = self.report.lock().expect("note report lock");
        if !report.contains(&line) {
            report.push(line);
        }
    }

    fn path_for_name(&self, slug: &str) -> PathBuf {
        self.root.join(format!("{slug}.md"))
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
            if normalize_note_id(stem).is_none() {
                continue;
            }
            let metadata = entry.metadata().await.map_err(store_error)?;
            files.insert(
                path,
                FileStamp {
                    len: metadata.len(),
                    modified: metadata.modified().ok(),
                    created: metadata.created().ok(),
                },
            );
        }
        Ok(files)
    }

    /// Read and parse every scanned file, adopting uids where needed and writing repairs back.
    /// Returns the notes with their paths and the (possibly refreshed) file stamps.
    async fn read_all_notes(
        &self,
        files: &mut BTreeMap<PathBuf, FileStamp>,
    ) -> Result<Vec<(PathBuf, ParsedNote)>> {
        struct Raw {
            path: PathBuf,
            created: Option<SystemTime>,
            source: String,
            name: String,
            status: UidStatus,
        }

        let mut raws = Vec::new();
        for (path, stamp) in files.iter() {
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let source = tokio::fs::read_to_string(path).await.map_err(store_error)?;
            let status = frontmatter_uid_status(&source);
            raws.push(Raw {
                path: path.clone(),
                created: stamp.created,
                source,
                name: stem.to_owned(),
                status,
            });
        }

        // Decide the uid each file ends up with, then persist any changes.
        let mut assigned: Vec<Option<NoteUid>> = raws
            .iter()
            .map(|raw| match &raw.status {
                UidStatus::Present(uid) => Some(*uid),
                _ => None,
            })
            .collect();

        let mut by_uid: BTreeMap<NoteUid, Vec<usize>> = BTreeMap::new();
        for (index, uid) in assigned.iter().enumerate() {
            if let Some(uid) = uid {
                by_uid.entry(*uid).or_default().push(index);
            }
        }
        for (uid, indices) in &by_uid {
            if indices.len() < 2 {
                continue;
            }
            // The earliest-created file is the original; later copies are the duplicates.
            let mut ordered = indices.clone();
            ordered.sort_by(|&left, &right| {
                created_key(raws[left].created)
                    .cmp(&created_key(raws[right].created))
                    .then_with(|| raws[left].path.cmp(&raws[right].path))
            });
            let keeper = ordered[0];
            for &copy in &ordered[1..] {
                let fresh = NoteUid::new();
                let keeper_name = slug_of(&raws[keeper].path);
                let copy_name = slug_of(&raws[copy].path);
                self.push_report(format!(
                    "duplicate uid {uid} in '{copy_name}' reassigned to {fresh}; '{keeper_name}' keeps {uid}"
                ));
                assigned[copy] = Some(fresh);
            }
        }
        for (index, raw) in raws.iter().enumerate() {
            match &raw.status {
                UidStatus::Present(_) if assigned[index].is_some() => {}
                _ => {
                    let fresh = assigned[index].unwrap_or_default();
                    if let UidStatus::Invalid(value) = &raw.status {
                        self.push_report(format!(
                            "invalid uid '{value}' in '{}' replaced with {fresh}",
                            slug_of(&raw.path)
                        ));
                    }
                    assigned[index] = Some(fresh);
                }
            }
        }

        let mut notes = Vec::new();
        for (index, raw) in raws.into_iter().enumerate() {
            let uid = assigned[index].expect("every scanned note gets a uid");
            let source = if frontmatter_uid_status(&raw.source) == UidStatus::Present(uid) {
                raw.source
            } else {
                let repaired = ensure_note_uid(&raw.source, &uid);
                tokio::fs::write(&raw.path, &repaired)
                    .await
                    .map_err(store_error)?;
                if let Ok(metadata) = tokio::fs::metadata(&raw.path).await
                    && let Some(stamp) = files.get_mut(&raw.path)
                {
                    stamp.len = metadata.len();
                    stamp.modified = metadata.modified().ok();
                }
                repaired
            };
            let mut parsed = parse_note(&raw.name, &source)?;
            parsed.bind_uid(uid);
            notes.push((raw.path, parsed));
        }
        Ok(notes)
    }

    async fn all_notes(&self) -> Result<Vec<Arc<ParsedNote>>> {
        let mut current_files = self.scan_note_files().await?;
        if let Some(cached) = self.cache.lock().expect("note cache lock").as_ref()
            && cached.files == current_files
        {
            return Ok(cached.notes.clone());
        }

        let located = self.read_all_notes(&mut current_files).await?;
        let paths = located
            .iter()
            .map(|(path, note)| (note.id.uid, path.clone()))
            .collect();
        let notes: Vec<Arc<ParsedNote>> = located
            .into_iter()
            .map(|(_, note)| Arc::new(note))
            .collect();
        *self.cache.lock().expect("note cache lock") = Some(CachedNotes {
            files: current_files,
            notes: notes.clone(),
            paths,
        });
        Ok(notes)
    }

    /// Find the vault file currently holding `uid`, tolerating unrelated broken files. Used by
    /// the single-note paths, which must not fail because a neighbour does not parse.
    async fn find_path_for_uid(&self, uid: &NoteUid) -> Result<Option<PathBuf>> {
        if let Some(cached) = self.cache.lock().expect("note cache lock").as_ref()
            && let Some(path) = cached.paths.get(uid)
            && path.is_file()
        {
            return Ok(Some(path.clone()));
        }
        Ok(self
            .scan_uid_locations()
            .await?
            .into_iter()
            .find(|(_, found)| found.as_ref() == Some(uid))
            .map(|(path, _)| path))
    }

    /// Every vault file with the uid its frontmatter declares, if any, earliest-created first.
    async fn scan_uid_locations(&self) -> Result<Vec<(PathBuf, Option<NoteUid>)>> {
        let files = self.scan_note_files().await?;
        let mut located = Vec::new();
        for (path, stamp) in &files {
            let Ok(source) = tokio::fs::read_to_string(path).await else {
                continue;
            };
            let uid = match frontmatter_uid_status(&source) {
                UidStatus::Present(uid) => Some(uid),
                _ => None,
            };
            located.push((stamp.created, path.clone(), uid));
        }
        located.sort_by(|left, right| {
            created_key(left.0)
                .cmp(&created_key(right.0))
                .then_with(|| left.1.cmp(&right.1))
        });
        Ok(located
            .into_iter()
            .map(|(_, path, uid)| (path, uid))
            .collect())
    }
}

#[async_trait]
impl NoteStore for FileNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        let mut summaries: Vec<_> = self
            .all_notes()
            .await?
            .iter()
            .map(|note| note.summary())
            .collect();
        sort_summaries(&mut summaries);
        Ok(summaries)
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        // Cached fast path when the vault stamps still match the scan.
        let current_files = self.scan_note_files().await?;
        {
            let cache = self.cache.lock().expect("note cache lock");
            if let Some(cached) = cache.as_ref()
                && cached.files == current_files
                && let Some(note) = cached.notes.iter().find(|note| note.id.uid == *uid)
            {
                return Ok(note.as_ref().clone());
            }
        }

        // Scan tolerantly: a broken unrelated file must not block loading this note.
        let mut located = Vec::new();
        for (path, _) in self.scan_uid_locations().await? {
            let Ok(source) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            if frontmatter_uid_status(&source) != UidStatus::Present(*uid) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if let Ok(mut note) = parse_note(stem, &source) {
                note.bind_uid(*uid);
                located.push(note);
            }
        }
        // scan_uid_locations is earliest-created first, so duplicates resolve to the original.
        located
            .into_iter()
            .next()
            .ok_or(SheetahError::NoteNotFound(*uid))
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        let ensured = ensure_note_uid(&source, &id.uid);
        let mut parsed = parse_note(id.as_str(), &ensured)?;
        parsed.bind_uid(id.uid);
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(store_error)?;
        let target = self.path_for_name(id.as_str());
        // A known uid saved under a new name moves the file; the uid itself never changes.
        let previous = self.find_path_for_uid(&id.uid).await?;
        tokio::fs::write(&target, ensured)
            .await
            .map_err(store_error)?;
        if let Some(previous) = &previous
            && *previous != target
        {
            match tokio::fs::remove_file(previous).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(store_error(error)),
            }
        }
        let parsed = Arc::new(parsed);
        self.update_cache_after_put(id, &target, previous.as_deref(), Arc::clone(&parsed))
            .await;
        Ok(parsed.as_ref().clone())
    }

    async fn remove_note(&mut self, uid: &NoteUid) -> Result<()> {
        let Some(path) = self.find_path_for_uid(uid).await? else {
            return Err(SheetahError::NoteNotFound(*uid));
        };
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {
                self.update_cache_after_remove(uid, &path);
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(SheetahError::NoteNotFound(*uid))
            }
            Err(error) => Err(store_error(error)),
        }
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let all = self.all_notes().await?;
        let names = all
            .iter()
            .find(|note| note.id.uid == *uid)
            .map(|note| note_names(note.as_ref()))
            .unwrap_or_default();
        let mut backlinks: Vec<_> = all
            .iter()
            .filter(|note| is_backlink(note.as_ref(), &names))
            .map(|note| note.summary())
            .collect();
        sort_summaries(&mut backlinks);
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        let all = self.all_notes().await?;
        let refs: Vec<&ParsedNote> = all.iter().map(|note| note.as_ref()).collect();
        Ok(resolve_in_notes(&refs, target))
    }

    fn identity_report(&self) -> Vec<String> {
        self.report.lock().expect("note report lock").clone()
    }

    fn media_root(&self) -> Option<PathBuf> {
        Some(self.root.clone())
    }
}

/// Sort key for filesystem creation times: known times first (earliest wins), unknown last.
fn created_key(created: Option<SystemTime>) -> (bool, Option<SystemTime>) {
    (created.is_none(), created)
}

fn slug_of(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(normalize_note_id)
        .unwrap_or_default()
}

fn store_error(error: impl std::fmt::Display) -> SheetahError {
    SheetahError::NoteStoreError(error.to_string())
}
