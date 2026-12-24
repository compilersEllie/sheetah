//! SAF-backed note store for Android.
//!
//! Android's Storage Access Framework exposes document trees as `content://`
//! URIs, not filesystem paths. This store implements [`NoteStore`] over a
//! platform-supplied [`SafBridge`] so the same note semantics (uid identity,
//! name/alias resolution, backlinks) work on a SAF vault.

use crate::error::{Result, SheetahError};
use crate::note::{
    LinkKind, NoteId, NoteSummary, NoteUid, ParsedNote, UidStatus, ensure_note_uid,
    frontmatter_uid_status, normalize_note_id, parse_note,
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
}

#[derive(Debug)]
pub struct SafNoteStore {
    tree_uri: String,
    store: Arc<dyn SafOps>,
    report: Arc<Mutex<Vec<String>>>,
    cache: Mutex<Option<Vec<CachedNote>>>,
}

impl SafNoteStore {
    pub fn new(tree_uri: impl Into<String>, store: Arc<dyn SafOps>) -> Self {
        Self {
            tree_uri: tree_uri.into(),
            store,
            report: Arc::default(),
            cache: Mutex::new(None),
        }
    }

    pub fn new_memory(tree_uri: impl Into<String>) -> Self {
        Self {
            tree_uri: tree_uri.into(),
            store: Arc::new(MemorySaf::default()),
            report: Arc::default(),
            cache: Mutex::new(None),
        }
    }

    #[cfg(target_os = "android")]
    pub fn new_android(tree_uri: impl Into<String>) -> Self {
        Self {
            tree_uri: tree_uri.into(),
            store: Arc::new(AndroidSaf),
            report: Arc::default(),
            cache: Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn new_memory_with_docs(tree_uri: impl Into<String>, mem: Arc<MemorySaf>) -> Self {
        Self {
            tree_uri: tree_uri.into(),
            store: mem,
            report: Arc::default(),
            cache: Mutex::new(None),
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

    fn names_for(parsed: &ParsedNote) -> Vec<String> {
        let mut names = vec![parsed.id.as_str().to_owned()];
        for alias in &parsed.frontmatter.aliases {
            if let Some(a) = normalize_note_id(alias) {
                names.push(a);
            }
        }
        names
    }
}

#[async_trait]
impl NoteStore for SafNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        if let Some(cached) = self.cache.lock().expect("saf notes cache lock").clone() {
            return Ok(cached.into_iter().map(|n| n.summary).collect());
        }
        let mut docs = self.store.list_markdown_docs(&self.tree_uri).await?;
        docs.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.uri.cmp(&b.uri)));
        let mut by_uid: BTreeMap<NoteUid, CachedNote> = BTreeMap::new();
        let mut report = Vec::new();
        for doc in &docs {
            let source = match self.store.read_doc(&doc.uri).await {
                Ok(s) => s,
                Err(e) => {
                    report.push(format!("{}: {e}", doc.name));
                    continue;
                }
            };
            let name = Self::note_name_from_doc(&doc.name);
            let status = frontmatter_uid_status(&source);
            let (uid, final_source, changed) = match status {
                UidStatus::Present(uid) => {
                    if by_uid.contains_key(&uid) {
                        let fresh = NoteUid::new();
                        report.push(format!("{}: duplicate uid, reassigned", doc.name));
                        (fresh, ensure_note_uid(&source, &fresh), true)
                    } else {
                        (uid, source.clone(), false)
                    }
                }
                UidStatus::Missing => {
                    let uid = NoteUid::new();
                    (uid, ensure_note_uid(&source, &uid), true)
                }
                UidStatus::Invalid(raw) => {
                    let uid = NoteUid::new();
                    report.push(format!("{}: invalid uid '{raw}', reassigned", doc.name));
                    (uid, ensure_note_uid(&source, &uid), true)
                }
            };
            if changed && let Err(e) = self.store.write_doc(&doc.uri, &final_source).await {
                report.push(format!("{}: {e}", doc.name));
            }
            let mut parsed = match parse_note(&name, &final_source) {
                Ok(p) => p,
                Err(e) => {
                    report.push(format!("{}: {e}", doc.name));
                    continue;
                }
            };
            parsed.bind_uid(uid);
            by_uid.insert(uid, CachedNote { uri: doc.uri.clone(), summary: parsed.summary() });
        }
        *self.report.lock().expect("saf notes report lock") = report;
        let mut out: Vec<_> = by_uid.into_values().collect();
        out.sort_by(|l, r| {
            l.summary.id.name
                .cmp(&r.summary.id.name)
                .then_with(|| l.summary.id.uid.cmp(&r.summary.id.uid))
        });
        *self.cache.lock().expect("saf notes cache lock") = Some(out.clone());
        Ok(out.into_iter().map(|n| n.summary).collect())
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        if self.cache.lock().expect("saf notes cache lock").is_none() {
            let _ = self.list_notes().await?;
        }
        let cached = self.cache.lock().expect("saf notes cache lock").clone().unwrap_or_default();
        let entry = cached
            .iter()
            .find(|n| &n.summary.id.uid == uid)
            .ok_or(SheetahError::NoteNotFound(*uid))?;
        let source = self.store.read_doc(&entry.uri).await?;
        let mut parsed = parse_note(entry.summary.id.as_str(), &source)?;
        parsed.bind_uid(*uid);
        Ok(parsed)
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        *self.cache.lock().expect("saf notes cache lock") = None;
        let ensured = ensure_note_uid(&source, &id.uid);
        let mut parsed = parse_note(id.as_str(), &ensured)?;
        parsed.bind_uid(id.uid);
        // Find existing doc by uid.
        let mut existing_doc: Option<SafDoc> = None;
        let mut name_conflict: Option<SafDoc> = None;
        let docs = self.store.list_markdown_docs(&self.tree_uri).await?;
        for doc in docs {
            let src = match self.store.read_doc(&doc.uri).await {
                Ok(s) => s,
                Err(_) => continue,
            };
            match frontmatter_uid_status(&src) {
                UidStatus::Present(u) if u == id.uid => {
                    existing_doc = Some(doc.clone());
                }
                _ => {
                    let n = Self::note_name_from_doc(&doc.name);
                    if n == id.name.as_str() {
                        name_conflict = Some(doc.clone());
                    }
                }
            }
        }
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
            self.store
                .create_doc(&self.tree_uri, &target_name, &ensured)
                .await?
        };
        let _ = doc;
        Ok(parsed)
    }

    async fn remove_note(
        &mut self,
        uid: &NoteUid,
    ) -> Result<Option<crate::note_store::TrashedNote>> {
        *self.cache.lock().expect("saf notes cache lock") = None;
        let docs = self.store.list_markdown_docs(&self.tree_uri).await?;
        for doc in docs {
            let src = match self.store.read_doc(&doc.uri).await {
                Ok(s) => s,
                Err(_) => continue,
            };
            if matches!(frontmatter_uid_status(&src), UidStatus::Present(u) if u == *uid) {
                self.store.remove_doc(&doc.uri).await?;
                return Ok(None);
            }
        }
        Err(SheetahError::NoteNotFound(*uid))
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let summaries = self.list_notes().await?;
        // Need full notes to inspect links. Build name set for target.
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
        let names = parsed_notes
            .iter()
            .find(|n| n.id.uid == *uid)
            .map(Self::names_for)
            .unwrap_or_default();
        let mut out: Vec<NoteSummary> = parsed_notes
            .iter()
            .filter(|n| {
                n.links
                    .iter()
                    .any(|l| l.kind == LinkKind::Note && names.contains(&l.target))
            })
            .map(|n| n.summary())
            .collect();
        out.sort_by(|l, r| {
            l.id.name
                .cmp(&r.id.name)
                .then_with(|| l.id.uid.cmp(&r.id.uid))
        });
        let _ = summaries;
        Ok(out)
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
        if let Ok(uid) = NoteUid::parse(target)
            && let Some(n) = parsed_notes.iter().find(|n| n.id.uid == uid)
        {
            return Ok(Some(n.id.clone()));
        }
        let Some(slug) = normalize_note_id(target) else {
            return Ok(None);
        };
        Ok(parsed_notes
            .iter()
            .find(|n| Self::names_for(n).iter().any(|name| name == &slug))
            .map(|n| n.id.clone()))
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
        assert_eq!(notes[0].title, "Inbox");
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
        let resolved = store.resolve_link("alpha").await.unwrap().unwrap();
        assert_eq!(resolved.uid, a.id.uid);
        let bl = store.backlinks(&a.id.uid).await.unwrap();
        assert_eq!(bl.len(), 1);
        assert_eq!(bl[0].id.as_str(), "beta");
        store.remove_note(&a.id.uid).await.unwrap();
        assert!(store.get_note(&a.id.uid).await.is_err());
    }

    #[tokio::test]
    async fn missing_uid_is_adopted() {
        let (mem, root) = seeded("old.md", "---\ntitle: Old\n---\n\n# Old\n");
        let store = SafNoteStore::new_memory_with_docs(root, mem.clone());
        let notes = store.list_notes().await.unwrap();
        assert_eq!(notes.len(), 1);
        let content = mem.docs.lock().unwrap().values().next().unwrap().1.clone();
        assert!(content.contains("uid:"));
    }
}
