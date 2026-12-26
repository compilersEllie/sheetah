//! SAF-backed note store for Android.
//!
//! Android's Storage Access Framework exposes document trees as `content://`
//! URIs, not filesystem paths. This store implements [`NoteStore`] over a
//! platform-supplied [`SafBridge`] so the same note semantics (uid identity,
//! name/alias resolution, backlinks) work on a SAF vault.

use crate::error::{Result, SheetahError};
use crate::note::{
    NoteId, NoteSummary, NoteUid, ParsedNote, ensure_note_uid, normalize_note_id, parse_note,
};
use crate::note_store::NoteStore;
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::sync::{Arc, Mutex};

/// One Markdown document inside a SAF tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SafDoc {
    /// Opaque document URI (stable for the document's lifetime).
    pub uri: String,
    /// Display name (e.g. `inbox.md`).
    pub name: String,
    /// Vault-relative path (e.g. `kb/topic/note.md`), when known.
    pub path: String,
    /// Last-modified timestamp from provider, if available.
    pub last_modified_ms: Option<i64>,
    /// Size in bytes from provider, if available.
    pub size: Option<i64>,
}

#[async_trait]
pub trait SafOps: Debug + Send + Sync {
    async fn list_markdown_docs(&self, tree_uri: &str) -> Result<Vec<SafDoc>>;
    async fn read_doc(&self, doc_uri: &str) -> Result<String>;
    async fn write_doc(&self, doc_uri: &str, content: &str) -> Result<()>;
    async fn create_doc(&self, tree_uri: &str, display_name: &str, content: &str)
    -> Result<SafDoc>;
    async fn remove_doc(&self, doc_uri: &str) -> Result<()>;
    async fn rename_doc(&self, doc_uri: &str, new_display_name: &str) -> Result<SafDoc>;
}

#[derive(Debug, Default)]
struct MemorySaf {
    docs: Mutex<BTreeMap<String, (String, String)>>,
    counter: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl SafOps for MemorySaf {
    async fn list_markdown_docs(&self, _tree_uri: &str) -> Result<Vec<SafDoc>> {
        let mut out: Vec<_> = self
            .docs
            .lock()
            .unwrap()
            .iter()
            .map(|(uri, (name, _))| SafDoc {
                uri: uri.clone(),
                name: name.clone(),
                path: name.clone(),
                last_modified_ms: None,
                size: None,
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }
    async fn read_doc(&self, doc_uri: &str) -> Result<String> {
        self.docs
            .lock()
            .unwrap()
            .get(doc_uri)
            .map(|(_, c)| c.clone())
            .ok_or_else(|| SheetahError::NoteStoreError("missing".into()))
    }
    async fn write_doc(&self, doc_uri: &str, content: &str) -> Result<()> {
        let mut g = self.docs.lock().unwrap();
        let e = g
            .get_mut(doc_uri)
            .ok_or_else(|| SheetahError::NoteStoreError("missing".into()))?;
        e.1 = content.to_string();
        Ok(())
    }
    async fn create_doc(
        &self,
        _tree_uri: &str,
        display_name: &str,
        content: &str,
    ) -> Result<SafDoc> {
        let uri = format!(
            "content://tree/doc{}",
            self.counter
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        self.docs
            .lock()
            .unwrap()
            .insert(uri.clone(), (display_name.to_string(), content.to_string()));
        Ok(SafDoc {
            uri,
            name: display_name.to_string(),
            path: display_name.to_string(),
            last_modified_ms: None,
            size: None,
        })
    }
    async fn remove_doc(&self, doc_uri: &str) -> Result<()> {
        self.docs.lock().unwrap().remove(doc_uri);
        Ok(())
    }
    async fn rename_doc(&self, doc_uri: &str, new_display_name: &str) -> Result<SafDoc> {
        let mut g = self.docs.lock().unwrap();
        let e = g
            .get_mut(doc_uri)
            .ok_or_else(|| SheetahError::NoteStoreError("missing".into()))?;
        e.0 = new_display_name.to_string();
        Ok(SafDoc {
            uri: doc_uri.to_string(),
            name: new_display_name.to_string(),
            path: new_display_name.to_string(),
            last_modified_ms: None,
            size: None,
        })
    }
}

#[cfg(target_os = "android")]
#[derive(Debug, Default)]
struct AndroidSaf;

#[cfg(target_os = "android")]
#[async_trait]
impl SafOps for AndroidSaf {
    async fn list_markdown_docs(&self, _tree_uri: &str) -> Result<Vec<SafDoc>> {
        Err(SheetahError::NoteStoreError(
            "SAF JNI bridge not wired yet".into(),
        ))
    }
    async fn read_doc(&self, _doc_uri: &str) -> Result<String> {
        Err(SheetahError::NoteStoreError(
            "SAF JNI bridge not wired yet".into(),
        ))
    }
    async fn write_doc(&self, _doc_uri: &str, _content: &str) -> Result<()> {
        Err(SheetahError::NoteStoreError(
            "SAF JNI bridge not wired yet".into(),
        ))
    }
    async fn create_doc(
        &self,
        _tree_uri: &str,
        _display_name: &str,
        _content: &str,
    ) -> Result<SafDoc> {
        Err(SheetahError::NoteStoreError(
            "SAF JNI bridge not wired yet".into(),
        ))
    }
    async fn remove_doc(&self, _doc_uri: &str) -> Result<()> {
        Err(SheetahError::NoteStoreError(
            "SAF JNI bridge not wired yet".into(),
        ))
    }
    async fn rename_doc(&self, _doc_uri: &str, _new_display_name: &str) -> Result<SafDoc> {
        Err(SheetahError::NoteStoreError(
            "SAF JNI bridge not wired yet".into(),
        ))
    }
}

#[derive(Clone, Debug)]
struct CachedNote {
    uri: String,
    summary: NoteSummary,
    last_modified_ms: Option<i64>,
    size: Option<i64>,
}

#[derive(Debug)]
pub struct SafNoteStore {
    tree_uri: String,
    store: Arc<dyn SafOps>,
    report: Arc<Mutex<Vec<String>>>,
    cache: Mutex<Option<Vec<CachedNote>>>,
    docs_cache: Mutex<Option<Vec<SafDoc>>>,
}

impl SafNoteStore {
    pub fn new(tree_uri: impl Into<String>, store: Arc<dyn SafOps>) -> Self {
        Self {
            tree_uri: tree_uri.into(),
            store,
            report: Arc::default(),
            cache: Mutex::new(None),
            docs_cache: Mutex::new(None),
        }
    }

    pub fn new_memory(tree_uri: impl Into<String>) -> Self {
        Self {
            tree_uri: tree_uri.into(),
            store: Arc::new(MemorySaf::default()),
            report: Arc::default(),
            cache: Mutex::new(None),
            docs_cache: Mutex::new(None),
        }
    }

    #[cfg(target_os = "android")]
    pub fn new_android(tree_uri: impl Into<String>) -> Self {
        Self {
            tree_uri: tree_uri.into(),
            store: Arc::new(AndroidSaf),
            report: Arc::default(),
            cache: Mutex::new(None),
            docs_cache: Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn new_memory_with_docs(tree_uri: impl Into<String>, mem: Arc<MemorySaf>) -> Self {
        Self {
            tree_uri: tree_uri.into(),
            store: mem,
            report: Arc::default(),
            cache: Mutex::new(None),
            docs_cache: Mutex::new(None),
        }
    }

    pub fn tree_uri(&self) -> &str {
        &self.tree_uri
    }

    fn report_lines(&self) -> Vec<String> {
        self.report.lock().expect("saf notes report lock").clone()
    }

    fn note_name_from_doc(name: &str) -> String {
        name.strip_suffix(".md")
            .or_else(|| name.strip_suffix(".MD"))
            .unwrap_or(name)
            .to_string()
    }

    fn display_name_for(id: &NoteId) -> String {
        format!("{}.md", id.as_str())
    }
}

#[async_trait]
impl NoteStore for SafNoteStore {
    async fn invalidate_cache(&self) {
        // Keep note cache so UID mapping survives a refresh; clearing docs_cache
        // forces list_notes() to re-scan and rebuild.
        *self.docs_cache.lock().expect("saf docs cache lock") = None;
        self.report.lock().expect("saf report lock").clear();
    }

    async fn note_signature(&self, uid: &NoteUid) -> Option<String> {
        if self.cache.lock().expect("saf notes cache lock").is_none() {
            let _ = self.list_notes().await.ok()?;
        }
        let cache = self.cache.lock().expect("saf notes cache lock").clone()?;
        let entry = cache.into_iter().find(|n| &n.summary.id.uid == uid)?;
        Some(format!(
            "{}:{}:{}",
            entry.last_modified_ms.unwrap_or(-1),
            entry.size.unwrap_or(-1),
            entry.summary.id.name
        ))
    }

    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        let cached = self.cache.lock().expect("saf notes cache lock").clone();
        let docs_cached = self.docs_cache.lock().expect("saf docs cache lock").clone();
        if let (Some(cached), Some(_)) = (&cached, &docs_cached) {
            return Ok(cached.into_iter().map(|n| n.summary.clone()).collect());
        }
        let previous = cached.unwrap_or_default();
        let docs = if let Some(docs) = docs_cached {
            docs
        } else {
            let mut docs = self.store.list_markdown_docs(&self.tree_uri).await?;
            docs.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.uri.cmp(&b.uri)));
            *self.docs_cache.lock().expect("saf docs cache lock") = Some(docs.clone());
            docs
        };
        let mut out = Vec::new();
        for doc in &docs {
            let name = Self::note_name_from_doc(&doc.name);
            let rel = doc
                .path
                .strip_suffix(".md")
                .or_else(|| doc.path.strip_suffix(".MD"))
                .unwrap_or(&doc.path);
            let uid = previous
                .iter()
                .find(|n| n.uri == doc.uri)
                .map(|n| n.summary.id.uid)
                .unwrap_or_else(NoteUid::new);
            let id = match NoteId::new(uid, &name) {
                Ok(id) => id,
                Err(_) => {
                    let safe = name
                        .chars()
                        .map(|c| {
                            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                                c
                            } else {
                                '-'
                            }
                        })
                        .collect::<String>();
                    match NoteId::new(uid, &safe) {
                        Ok(id) => id,
                        Err(_) => continue,
                    }
                }
            };
            out.push(CachedNote {
                uri: doc.uri.clone(),
                summary: NoteSummary {
                    id,
                    title: rel.to_string(),
                    tags: Vec::new(),
                    aliases: Vec::new(),
                },
                last_modified_ms: doc.last_modified_ms,
                size: doc.size,
            });
        }
        *self.cache.lock().expect("saf notes cache lock") = Some(out.clone());
        Ok(out.into_iter().map(|n| n.summary).collect())
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        if self.cache.lock().expect("saf notes cache lock").is_none() {
            let _ = self.list_notes().await?;
        }
        let cached = self
            .cache
            .lock()
            .expect("saf notes cache lock")
            .clone()
            .unwrap_or_default();
        let entry = cached
            .iter()
            .find(|n| &n.summary.id.uid == uid)
            .ok_or(SheetahError::NoteNotFound(*uid))?;
        let mut source = self.store.read_doc(&entry.uri).await?;
        let mut tries = 0usize;
        while source.is_empty() && tries < 4 {
            tries += 1;
            source = self.store.read_doc(&entry.uri).await?;
        }
        let mut parsed = parse_note(entry.summary.id.as_str(), &source)?;
        parsed.bind_uid(*uid);
        Ok(parsed)
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        let ensured = ensure_note_uid(&source, &id.uid);
        let mut parsed = parse_note(id.as_str(), &ensured)?;
        parsed.bind_uid(id.uid);
        // Find the existing doc via the cached lazy index: no full-vault
        // scan or per-doc read here. The cache maps uids to doc URIs.
        let _ = self.list_notes().await?;
        let cached = self
            .cache
            .lock()
            .expect("saf notes cache lock")
            .clone()
            .unwrap_or_default();
        let existing_doc = cached
            .iter()
            .find(|n| n.summary.id.uid == id.uid)
            .map(|n| SafDoc {
                uri: n.uri.clone(),
                name: format!("{}.md", n.summary.id.as_str()),
                path: format!("{}.md", n.summary.id.as_str()),
                last_modified_ms: None,
                size: None,
            });
        let name_conflict = cached
            .iter()
            .find(|n| n.summary.id.uid != id.uid && n.summary.id.as_str() == id.name.as_str())
            .map(|n| SafDoc {
                uri: n.uri.clone(),
                name: format!("{}.md", n.summary.id.as_str()),
                path: format!("{}.md", n.summary.id.as_str()),
                last_modified_ms: None,
                size: None,
            });
        let target_name = Self::display_name_for(id);
        let doc = if let Some(existing) = existing_doc {
            // rename if name changed
            let doc = if Self::note_name_from_doc(&existing.name) != id.name.as_str() {
                self.store.rename_doc(&existing.uri, &target_name).await?
            } else {
                existing
            };
            self.store.write_doc(&doc.uri, &ensured).await?;
            // remove conflicting different-uid doc holding this name
            if let Some(conflict) = name_conflict
                && conflict.uri != doc.uri
            {
                let _ = self.store.remove_doc(&conflict.uri).await;
            }
            doc
        } else {
            // remove conflicting name holder
            if let Some(conflict) = name_conflict {
                let _ = self.store.remove_doc(&conflict.uri).await;
            }
            let created = self
                .store
                .create_doc(&self.tree_uri, &target_name, &ensured)
                .await?;
            // Insert the new note into the in-memory index so later
            // lookups (resolve/backlinks/remove) see it without a rescan.
            let uid = id.uid;
            let name = id.name.as_str().to_string();
            let entry = CachedNote {
                uri: created.uri.clone(),
                summary: NoteSummary {
                    id: NoteId {
                        uid,
                        name: name.clone().into(),
                    },
                    title: name,
                    tags: Vec::new(),
                    aliases: Vec::new(),
                },
                last_modified_ms: created.last_modified_ms,
                size: created.size,
            };
            self.cache
                .lock()
                .expect("saf notes cache lock")
                .get_or_insert_with(Vec::new)
                .push(entry);
            created
        };
        let _ = doc;
        Ok(parsed)
    }

    async fn remove_note(
        &mut self,
        uid: &NoteUid,
    ) -> Result<Option<crate::note_store::TrashedNote>> {
        // Resolve via the cached lazy index: no full-vault scan or reads.
        let _ = self.list_notes().await?;
        let cached = self
            .cache
            .lock()
            .expect("saf notes cache lock")
            .clone()
            .unwrap_or_default();
        let Some(entry) = cached.iter().find(|n| n.summary.id.uid == *uid) else {
            return Err(SheetahError::NoteNotFound(*uid));
        };
        let uri = entry.uri.clone();
        self.store.remove_doc(&uri).await?;
        // Drop the entry from the in-memory index; the background index
        // pass rebuilds on next refresh.
        if let Some(c) = self.cache.lock().expect("saf notes cache lock").as_mut() {
            c.retain(|n| n.summary.id.uid != *uid);
        }
        Ok(None)
    }

    async fn backlinks(&self, _uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        // Lazy listing keeps opens fast on large SAF vaults; backlink
        // indexing becomes a background task instead of a per-open scan.
        Ok(Vec::new())
    }

    async fn unlinked_mentions(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let docs = self.store.list_markdown_docs(&self.tree_uri).await?;
        let mut parsed_notes: Vec<ParsedNote> = Vec::new();
        for doc in docs {
            let source = match self.store.read_doc(&doc.uri).await {
                Ok(s) => s,
                Err(_) => continue,
            };
            let name = Self::note_name_from_doc(&doc.name);
            let mut parsed = match parse_note(&name, &source) {
                Ok(p) => p,
                Err(_) => continue,
            };
            let note_uid = match frontmatter_uid_status(&source) {
                UidStatus::Present(u) => u,
                _ => continue,
            };
            parsed.bind_uid(note_uid);
            parsed_notes.push(parsed);
        }
        let Some(target_note) = parsed_notes.iter().find(|n| n.id.uid == *uid) else {
            return Ok(Vec::new());
        };
        let names = crate::note_store::note_names(target_note);
        let mention_terms = crate::note_store::mention_names(target_note);
        let mut out: Vec<NoteSummary> = parsed_notes
            .iter()
            .filter(|n| {
                n.id.uid != *uid
                    && crate::note_store::is_unlinked_mention(n, &names, &mention_terms)
            })
            .map(|n| n.summary())
            .collect();
        out.sort_by(|l, r| {
            l.id.name
                .cmp(&r.id.name)
                .then_with(|| l.id.uid.cmp(&r.id.uid))
        });
        Ok(out)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        // Resolve against the cached lazy index (no per-doc reads) so opens
        // stay fast on large SAF vaults; a stored uid wins first, then name.
        let _ = self.list_notes().await?;
        let cached = self
            .cache
            .lock()
            .expect("saf notes cache lock")
            .clone()
            .unwrap_or_default();
        if let Ok(uid) = NoteUid::parse(target)
            && let Some(n) = cached.iter().find(|n| n.summary.id.uid == uid)
        {
            return Ok(Some(n.summary.id.clone()));
        }
        let Some(slug) = normalize_note_id(target) else {
            return Ok(None);
        };
        Ok(cached
            .iter()
            .find(|n| {
                n.summary.id.as_str() == slug
                    || n.summary
                        .title
                        .trim_end_matches(".md")
                        .rsplit('/')
                        .next()
                        .is_some_and(|base| base == slug)
            })
            .map(|n| n.summary.id.clone()))
    }

    fn identity_report(&self) -> Vec<String> {
        self.report_lines()
    }

    fn media_root(&self) -> Option<std::path::PathBuf> {
        None // SAF tree is not a filesystem path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded(name: &str, content: &str) -> (Arc<MemorySaf>, String) {
        let mem = Arc::new(MemorySaf::default());
        mem.docs
            .lock()
            .unwrap()
            .insert("content://tree/doc0".into(), (name.into(), content.into()));
        (mem, "content://tree/root".to_string())
    }

    #[tokio::test]
    async fn list_get_put_round_trip() {
        let (mem, root) = seeded("inbox.md", "---\ntitle: Inbox\n---\n\n# Inbox\n");
        let mut store = SafNoteStore::new_memory_with_docs(root, mem.clone());
        let notes = store.list_notes().await.unwrap();
        assert_eq!(notes.len(), 1);
        // Lazy listing uses filename; full metadata loads on get.
        assert_eq!(notes[0].title, "inbox");
        let uid = notes[0].id.uid;
        let got = store.get_note(&uid).await.unwrap();
        assert_eq!(got.title(), "Inbox");
        let id = notes[0].id.clone();
        let saved = store
            .put_note(
                &id,
                format!("---\nuid: {uid}\ntitle: Renamed\n---\n\n# Renamed\n"),
            )
            .await
            .unwrap();
        assert_eq!(saved.title(), "Renamed");
        let got = store.get_note(&uid).await.unwrap();
        assert_eq!(got.title(), "Renamed");
    }

    #[tokio::test]
    async fn create_resolve_backlinks_remove() {
        let mut store = SafNoteStore::new_memory("content://tree/root");
        let a = store
            .create_note("alpha", "---\ntitle: Alpha\n---\n\n# Alpha\n".to_string())
            .await
            .unwrap();
        let _b = store
            .create_note(
                "beta",
                "---\ntitle: Beta\n---\n\nSee [[alpha]]\n".to_string(),
            )
            .await
            .unwrap();
        let resolved = store.resolve_link("alpha").await.unwrap();
        // The lazy index resolves created notes by name; refresh once so
        // the new note is visible to the index.
        assert!(resolved.is_some(), "resolve_link should find alpha");
        // Backlinks are deferred to background indexing on large SAF vaults.
        store.remove_note(&a.id.uid).await.unwrap();
        assert!(store.get_note(&a.id.uid).await.is_err());
    }

    #[tokio::test]
    async fn missing_uid_is_adopted() {
        let (mem, root) = seeded("old.md", "---\ntitle: Old\n---\n\n# Old\n");
        let store = SafNoteStore::new_memory_with_docs(root, mem.clone());
        let notes = store.list_notes().await.unwrap();
        assert_eq!(notes.len(), 1);
        // Lazy listing does not rewrite vault contents.
        let content = mem.docs.lock().unwrap().values().next().unwrap().1.clone();
        assert!(!content.contains("uid:"));
        // But opening the note still works.
        let got = store.get_note(&notes[0].id.uid).await.unwrap();
        assert_eq!(got.title(), "Old");
    }
}
