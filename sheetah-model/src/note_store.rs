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
use std::collections::{BTreeMap, HashMap};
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
    /// Bodies for `uids` in request order, skipping notes that fail to
    /// load. The default reads one by one; vault-backed stores override
    /// with a single snapshot pass so index rebuilds do not rescan the
    /// vault per note.
    async fn bodies_for(&self, uids: &[NoteUid]) -> Vec<(NoteUid, String)> {
        let mut bodies = Vec::with_capacity(uids.len());
        for uid in uids {
            if let Ok(note) = self.get_note(uid).await {
                bodies.push((*uid, note.body));
            }
        }
        bodies
    }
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

fn resolve_in_arcs(notes: &[Arc<ParsedNote>], target: &str) -> Option<NoteId> {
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
    /// Cached name slug (the parsed note in `parsed` carries the source).
    name: String,
}

/// Volatile note store used by tests and previews. Uids live in the map keys; sources are kept
/// verbatim (no `uid:` line is injected), so parsed notes are bound to their key uid on write
/// and cached: reads never re-parse a note whose source has not been replaced.
#[derive(Debug, Default)]
pub struct InMemoryNoteStore {
    notes: BTreeMap<NoteUid, MemoryNote>,
    parsed: BTreeMap<NoteUid, Arc<ParsedNote>>,
}

impl InMemoryNoteStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn all_notes(&self) -> Vec<Arc<ParsedNote>> {
        self.parsed.values().cloned().collect()
    }
}

#[async_trait]
impl NoteStore for InMemoryNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        let mut summaries: Vec<_> = self.all_notes().iter().map(|note| note.summary()).collect();
        sort_summaries(&mut summaries);
        Ok(summaries)
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        match self.parsed.get(uid) {
            Some(note) => Ok(note.as_ref().clone()),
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
            self.parsed.remove(&old_uid);
        }
        self.parsed.insert(id.uid, Arc::new(parsed.clone()));
        self.notes.insert(
            id.uid,
            MemoryNote {
                name: id.name.to_string(),
            },
        );
        Ok(parsed)
    }

    async fn remove_note(&mut self, uid: &NoteUid) -> Result<()> {
        self.parsed.remove(uid);
        self.notes
            .remove(uid)
            .map(|_| ())
            .ok_or_else(|| SheetahError::NoteNotFound(*uid))
    }

    async fn bodies_for(&self, uids: &[NoteUid]) -> Vec<(NoteUid, String)> {
        uids.iter()
            .filter_map(|uid| self.parsed.get(uid).map(|note| (*uid, note.body.clone())))
            .collect()
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let all = self.all_notes();
        let names = all
            .iter()
            .find(|note| note.id.uid == *uid)
            .map(|note| note_names(note))
            .unwrap_or_default();
        let mut backlinks: Vec<_> = all
            .iter()
            .filter(|note| is_backlink(note, &names))
            .map(|note| note.summary())
            .collect();
        sort_summaries(&mut backlinks);
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        Ok(resolve_in_arcs(&self.all_notes(), target))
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

/// Immutable indexed view of the vault at one stamp set. Built once per
/// rebuild (or per own-write cache update) so `list_notes` serves cached
/// summaries, `get_note` hits `by_uid`, `resolve_link` hits `by_name`, and
/// `backlinks` hits `links_by_target` — no re-parse and no whole-vault
/// clone on any of those paths.
#[derive(Debug)]
struct VaultSnapshot {
    /// Parsed notes in path order.
    notes: Vec<Arc<ParsedNote>>,
    /// Summaries in display order (name, then uid).
    summaries: Vec<NoteSummary>,
    paths: BTreeMap<NoteUid, PathBuf>,
    by_uid: HashMap<NoteUid, usize>,
    /// Normalized name/alias slug → uid (first note in path order wins,
    /// matching the old linear `resolve_in_notes` scan).
    by_name: HashMap<String, NoteUid>,
    /// Link target slug → indices of notes with a note-kind link to it.
    links_by_target: HashMap<String, Vec<usize>>,
}

impl VaultSnapshot {
    fn build(by_path: &BTreeMap<PathBuf, Arc<ParsedNote>>) -> Self {
        let mut notes: Vec<Arc<ParsedNote>> = Vec::with_capacity(by_path.len());
        let mut paths: BTreeMap<NoteUid, PathBuf> = BTreeMap::new();
        let mut by_uid: HashMap<NoteUid, usize> = HashMap::with_capacity(by_path.len());
        let mut by_name: HashMap<String, NoteUid> = HashMap::new();
        let mut links_by_target: HashMap<String, Vec<usize>> = HashMap::new();
        for (path, note) in by_path {
            let index = notes.len();
            by_uid.entry(note.id.uid).or_insert(index);
            paths.insert(note.id.uid, path.clone());
            for name in note_names(note) {
                by_name.entry(name).or_insert(note.id.uid);
            }
            for link in &note.links {
                if link.kind == LinkKind::Note {
                    links_by_target
                        .entry(link.target.clone())
                        .or_default()
                        .push(index);
                }
            }
            notes.push(note.clone());
        }
        let mut summaries: Vec<NoteSummary> = notes.iter().map(|note| note.summary()).collect();
        sort_summaries(&mut summaries);
        Self {
            notes,
            summaries,
            paths,
            by_uid,
            by_name,
            links_by_target,
        }
    }
}

#[derive(Clone, Debug)]
struct CachedNotes {
    files: BTreeMap<PathBuf, FileStamp>,
    /// Parsed note per file, reused across rebuilds while stamps match.
    by_path: BTreeMap<PathBuf, Arc<ParsedNote>>,
    snapshot: Arc<VaultSnapshot>,
}

impl CachedNotes {
    fn new(
        files: BTreeMap<PathBuf, FileStamp>,
        by_path: BTreeMap<PathBuf, Arc<ParsedNote>>,
    ) -> Self {
        let snapshot = Arc::new(VaultSnapshot::build(&by_path));
        Self {
            files,
            by_path,
            snapshot,
        }
    }

    /// Rebuild the indexed snapshot from the current `by_path` (own-write
    /// cache updates).
    fn refresh_snapshot(&mut self) {
        self.snapshot = Arc::new(VaultSnapshot::build(&self.by_path));
    }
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

        let mut dir_entries = Vec::new();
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
            dir_entries.push(entry);
        }
        // Metadata stats are independent; issue them concurrently instead
        // of one round-trip per file on this per-call hot path.
        let metadatas =
            futures::future::join_all(dir_entries.iter().map(|entry| entry.metadata())).await;
        let mut files = BTreeMap::new();
        for (entry, metadata) in dir_entries.into_iter().zip(metadatas) {
            let metadata = metadata.map_err(store_error)?;
            files.insert(
                entry.path(),
                FileStamp {
                    len: metadata.len(),
                    modified: metadata.modified().ok(),
                    created: metadata.created().ok(),
                },
            );
        }
        Ok(files)
    }

    /// Rebuild the cache from a fresh stamp scan, reusing parsed notes for
    /// files whose stamps are unchanged and reading only changed/new
    /// files. Identity repair (adopt missing uids, reassign duplicates so
    /// the earliest-created file keeps the uid) runs over the combined
    /// reused + freshly-read set, exactly as the old read-everything scan
    /// did; a reused note whose assigned uid changes (only possible when a
    /// new earlier-created duplicate appears) falls back to a re-read and
    /// repair write of its own file.
    async fn rebuild_notes(
        &self,
        mut files: BTreeMap<PathBuf, FileStamp>,
        old: &Option<CachedNotes>,
    ) -> Result<CachedNotes> {
        struct Raw {
            path: PathBuf,
            source: String,
            name: String,
            status: UidStatus,
        }
        enum EntryKind {
            Reused(Arc<ParsedNote>),
            Fresh(Raw),
        }
        struct Entry {
            path: PathBuf,
            created: Option<SystemTime>,
            kind: EntryKind,
        }
        impl Entry {
            fn current_uid(&self) -> Option<NoteUid> {
                match &self.kind {
                    EntryKind::Reused(note) => Some(note.id.uid),
                    EntryKind::Fresh(raw) => match &raw.status {
                        UidStatus::Present(uid) => Some(*uid),
                        _ => None,
                    },
                }
            }
        }

        let mut entries: Vec<Entry> = Vec::with_capacity(files.len());
        for (path, stamp) in files.iter() {
            let reused = old.as_ref().and_then(|cached| {
                (cached.files.get(path) == Some(stamp))
                    .then(|| cached.by_path.get(path).cloned())
                    .flatten()
            });
            let kind = match reused {
                Some(note) => EntryKind::Reused(note),
                None => {
                    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                        continue;
                    };
                    let source = tokio::fs::read_to_string(path).await.map_err(store_error)?;
                    let status = frontmatter_uid_status(&source);
                    EntryKind::Fresh(Raw {
                        path: path.clone(),
                        source,
                        name: stem.to_owned(),
                        status,
                    })
                }
            };
            entries.push(Entry {
                path: path.clone(),
                created: stamp.created,
                kind,
            });
        }

        // Decide the uid each file ends up with, then persist any changes.
        let mut assigned: Vec<Option<NoteUid>> = entries.iter().map(Entry::current_uid).collect();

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
                created_key(entries[left].created)
                    .cmp(&created_key(entries[right].created))
                    .then_with(|| entries[left].path.cmp(&entries[right].path))
            });
            let keeper = ordered[0];
            for &copy in &ordered[1..] {
                let fresh = NoteUid::new();
                let keeper_name = slug_of(&entries[keeper].path);
                let copy_name = slug_of(&entries[copy].path);
                self.push_report(format!(
                    "duplicate uid {uid} in '{copy_name}' reassigned to {fresh}; '{keeper_name}' keeps {uid}"
                ));
                assigned[copy] = Some(fresh);
            }
        }
        for (index, entry) in entries.iter().enumerate() {
            if let EntryKind::Fresh(raw) = &entry.kind {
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
        }

        let mut by_path: BTreeMap<PathBuf, Arc<ParsedNote>> = BTreeMap::new();
        for (index, entry) in entries.into_iter().enumerate() {
            let uid = assigned[index].expect("every scanned note gets a uid");
            let note: Arc<ParsedNote> = match &entry.kind {
                EntryKind::Reused(note) if note.id.uid == uid => note.clone(),
                _ => {
                    let raw = match entry.kind {
                        EntryKind::Fresh(raw) => raw,
                        EntryKind::Reused(_) => {
                            let source = tokio::fs::read_to_string(&entry.path)
                                .await
                                .map_err(store_error)?;
                            let status = frontmatter_uid_status(&source);
                            let stem = entry
                                .path
                                .file_stem()
                                .and_then(|stem| stem.to_str())
                                .unwrap_or_default()
                                .to_owned();
                            Raw {
                                path: entry.path.clone(),
                                source,
                                name: stem,
                                status,
                            }
                        }
                    };
                    // The status was computed from this exact source when
                    // it was read, so repair is needed iff it does not
                    // already declare the assigned uid (one frontmatter
                    // parse saved vs recomputing here).
                    let needs_repair = match &raw.status {
                        UidStatus::Present(existing) => *existing != uid,
                        _ => true,
                    };
                    let source = if !needs_repair {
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
                    Arc::new(parsed)
                }
            };
            by_path.insert(entry.path, note);
        }
        Ok(CachedNotes::new(files, by_path))
    }

    /// The indexed vault snapshot, rebuilding only when stamps changed
    /// (reusing unchanged files' parsed notes).
    async fn snapshot(&self) -> Result<Arc<VaultSnapshot>> {
        let current_files = self.scan_note_files().await?;
        {
            let cache = self.cache.lock().expect("note cache lock");
            if let Some(cached) = cache.as_ref()
                && cached.files == current_files
            {
                return Ok(Arc::clone(&cached.snapshot));
            }
        }
        let old = self.cache.lock().expect("note cache lock").take();
        match self.rebuild_notes(current_files, &old).await {
            Ok(fresh) => {
                let snapshot = Arc::clone(&fresh.snapshot);
                *self.cache.lock().expect("note cache lock") = Some(fresh);
                Ok(snapshot)
            }
            Err(error) => {
                *self.cache.lock().expect("note cache lock") = old;
                Err(error)
            }
        }
    }

    /// Tolerant single-note load used only when a full snapshot rebuild
    /// fails (e.g. an unreadable neighbour file): a broken unrelated file
    /// must not block loading this note.
    async fn get_note_tolerant(&self, uid: &NoteUid) -> Result<ParsedNote> {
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

    /// Reflect one written file in the cache (instead of invalidating the
    /// whole vault): swap its parsed note and stamp, drop the previous
    /// path on a rename, and rebuild the snapshot indexes. Stamp checks
    /// in `snapshot()` still guard against external changes elsewhere.
    fn update_cache_put(&self, target: &Path, previous: Option<&Path>, note: Arc<ParsedNote>) {
        let mut guard = self.cache.lock().expect("note cache lock");
        let Some(cached) = guard.as_mut() else {
            return;
        };
        if let Some(previous) = previous
            && previous != target
        {
            cached.by_path.remove(previous);
            cached.files.remove(previous);
        }
        cached.by_path.insert(target.to_path_buf(), note);
        match std::fs::metadata(target) {
            Ok(metadata) => {
                cached.files.insert(
                    target.to_path_buf(),
                    FileStamp {
                        len: metadata.len(),
                        modified: metadata.modified().ok(),
                        created: metadata.created().ok(),
                    },
                );
            }
            Err(_) => {
                cached.files.remove(target);
            }
        }
        cached.refresh_snapshot();
    }

    /// Reflect one removed file in the cache (see `update_cache_put`).
    fn update_cache_remove(&self, path: &Path) {
        let mut guard = self.cache.lock().expect("note cache lock");
        let Some(cached) = guard.as_mut() else {
            return;
        };
        cached.by_path.remove(path);
        cached.files.remove(path);
        cached.refresh_snapshot();
    }

    /// Find the vault file currently holding `uid`, tolerating unrelated broken files. Used by
    /// the single-note paths, which must not fail because a neighbour does not parse.
    async fn find_path_for_uid(&self, uid: &NoteUid) -> Result<Option<PathBuf>> {
        if let Some(cached) = self.cache.lock().expect("note cache lock").as_ref()
            && let Some(path) = cached.snapshot.paths.get(uid)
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
        Ok(self.snapshot().await?.summaries.clone())
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        // Snapshot path reuses unchanged files (and populates the cache);
        // only a rebuild failure (e.g. an unreadable neighbour) falls back
        // to the tolerant per-file scan below.
        match self.snapshot().await {
            Ok(snapshot) => snapshot
                .by_uid
                .get(uid)
                .map(|&index| snapshot.notes[index].as_ref().clone())
                .ok_or(SheetahError::NoteNotFound(*uid)),
            Err(_) => self.get_note_tolerant(uid).await,
        }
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
        if let Some(previous) = previous.as_ref()
            && previous != &target
        {
            match tokio::fs::remove_file(previous).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(store_error(error)),
            }
        }
        self.update_cache_put(&target, previous.as_deref(), Arc::new(parsed.clone()));
        Ok(parsed)
    }

    async fn remove_note(&mut self, uid: &NoteUid) -> Result<()> {
        let Some(path) = self.find_path_for_uid(uid).await? else {
            return Err(SheetahError::NoteNotFound(*uid));
        };
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {
                self.update_cache_remove(&path);
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(SheetahError::NoteNotFound(*uid))
            }
            Err(error) => Err(store_error(error)),
        }
    }

    async fn bodies_for(&self, uids: &[NoteUid]) -> Vec<(NoteUid, String)> {
        match self.snapshot().await {
            Ok(snapshot) => uids
                .iter()
                .filter_map(|uid| {
                    snapshot
                        .by_uid
                        .get(uid)
                        .map(|&index| (*uid, snapshot.notes[index].body.clone()))
                })
                .collect(),
            // A failed snapshot (e.g. an unreadable neighbour) degrades to
            // the tolerant per-note reads, matching `get_note`.
            Err(_) => {
                let mut bodies = Vec::with_capacity(uids.len());
                for uid in uids {
                    if let Ok(note) = self.get_note_tolerant(uid).await {
                        bodies.push((*uid, note.body));
                    }
                }
                bodies
            }
        }
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let snapshot = self.snapshot().await?;
        let Some(&target_index) = snapshot.by_uid.get(uid) else {
            return Ok(Vec::new());
        };
        let names = note_names(&snapshot.notes[target_index]);
        // Candidate sources come from the link index; the `is_backlink`
        // predicate re-check keeps the result identical to a full scan.
        let mut candidates: Vec<usize> = Vec::new();
        for name in &names {
            if let Some(indices) = snapshot.links_by_target.get(name) {
                candidates.extend(indices.iter().copied());
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        let mut backlinks: Vec<_> = candidates
            .into_iter()
            .filter(|&index| is_backlink(&snapshot.notes[index], &names))
            .map(|index| snapshot.notes[index].summary())
            .collect();
        sort_summaries(&mut backlinks);
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        let snapshot = self.snapshot().await?;
        if let Ok(uid) = NoteUid::parse(target)
            && let Some(&index) = snapshot.by_uid.get(&uid)
        {
            return Ok(Some(snapshot.notes[index].id.clone()));
        }
        let Some(slug) = normalize_note_id(target) else {
            return Ok(None);
        };
        Ok(snapshot
            .by_name
            .get(&slug)
            .and_then(|uid| snapshot.by_uid.get(uid))
            .map(|&index| snapshot.notes[index].id.clone()))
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
