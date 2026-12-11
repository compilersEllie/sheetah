//! One navigable workspace tree over every backend, directory, file and link.
//!
//! The tree owns *structure*: which nodes exist, where they live, and which nodes link to each
//! other. Table and note contents stay with `SpreadsheetSession` / `NotesSession`. Every
//! mutation is a [`TreeCommand`], and [`TreeView`] turns the resulting [`TreeDelta`] into
//! incremental visible-row updates. See `docs/workspace_tree.md`.

use crate::backend::TableSummary;
use crate::error::{Result, SheetahError};
use crate::note::NoteUid;
use crate::note_store::NoteStore;
use crate::table::TableId;
use crate::workspace::Workspace;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

/// Identity of a directory or attachment allocated by the tree.
macro_rules! tree_id {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name(u64);

        impl $name {
            pub fn new(raw: u64) -> Self {
                Self(raw)
            }

            pub fn raw(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

tree_id!(DirectoryId);
tree_id!(FileId);

/// Stable identity of one workspace node.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum NodeId {
    /// A backend, keyed by its workspace name.
    Backend(String),
    /// A note vault root, keyed by its display name.
    Vault(String),
    /// A virtual directory owned by the tree.
    Directory(DirectoryId),
    /// A spreadsheet/database table.
    Table(TableId),
    /// A Markdown note.
    Note(NoteUid),
    /// An attachment or plain file.
    File(FileId),
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backend(name) => write!(f, "backend:{name}"),
            Self::Vault(name) => write!(f, "vault:{name}"),
            Self::Directory(id) => write!(f, "directory:{id}"),
            Self::Table(id) => write!(f, "table:{}", id.raw()),
            Self::Note(uid) => write!(f, "note:{uid}"),
            Self::File(id) => write!(f, "file:{id}"),
        }
    }
}

/// The kind of a node. Table and note nodes are leaves; files are leaves with content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NodeKind {
    Backend,
    Vault,
    Directory,
    Table,
    Note,
    File(FileKind),
}

/// What a file node contains.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    Csv,
    Image,
    Pdf,
    Other,
}

impl FileKind {
    /// Classify a file by its extension.
    pub fn from_path(path: &std::path::Path) -> Self {
        match path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("csv") => Self::Csv,
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg") => Self::Image,
            Some("pdf") => Self::Pdf,
            _ => Self::Other,
        }
    }
}

impl NodeKind {
    fn is_container(self) -> bool {
        matches!(self, Self::Backend | Self::Vault | Self::Directory)
    }
}

/// Where a file node's bytes live. Slice 1 reads them from a path or URL; a later slice can add a
/// backend blob reference.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContentRef {
    File(PathBuf),
    Url(String),
}

/// One directed link from a node to another.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodeLink {
    pub target: NodeId,
    pub kind: NodeLinkKind,
    pub label: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NodeLinkKind {
    Link,
    Embed,
    Attachment,
}

/// One node in the tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub name: String,
    pub kind: NodeKind,
    pub children: Vec<NodeId>,
    pub links: Vec<NodeLink>,
    pub content: Option<ContentRef>,
}

/// The in-memory tree arena plus a reverse-link index.
#[derive(Debug, Default)]
pub struct WorkspaceTree {
    nodes: BTreeMap<NodeId, TreeNode>,
    backlinks: BTreeMap<NodeId, BTreeSet<NodeId>>,
    next_directory: u64,
    next_file: u64,
    revision: u64,
}

impl WorkspaceTree {
    pub fn new() -> Self {
        Self::default()
    }

    /// Monotonic revision, bumped by every applied command.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn node(&self, id: &NodeId) -> Option<&TreeNode> {
        self.nodes.get(id)
    }

    pub fn children(&self, id: &NodeId) -> &[NodeId] {
        self.nodes
            .get(id)
            .map_or(&[], |node| node.children.as_slice())
    }

    /// Root nodes in stable id order (backends today).
    pub fn roots(&self) -> Vec<NodeId> {
        self.nodes
            .values()
            .filter(|node| node.parent.is_none())
            .map(|node| node.id.clone())
            .collect()
    }

    /// Every node that links to `target`, in stable order.
    pub fn backlinks(&self, target: &NodeId) -> impl Iterator<Item = &NodeId> {
        self.backlinks.get(target).into_iter().flatten()
    }

    /// Reconcile the tree with the workspace's live backends and tables.
    ///
    /// Each backend is read once; the tree then receives the minimal set of [`TreeCommand`]s.
    /// Directories and non-table nodes are preserved: only backend roots and their table
    /// children are reconciled.
    pub async fn sync_workspace(&mut self, workspace: &Workspace) -> Result<TreeDelta> {
        let mut snapshot: BTreeMap<String, Vec<TableSummary>> = BTreeMap::new();
        for name in workspace.list_backends().await.into_keys() {
            let backend = workspace.get_backend(&name)?;
            let guard = backend.read().await;
            snapshot.insert(name, guard.list_tables().await?);
        }
        self.sync_snapshot(&snapshot)
    }

    /// Reconcile one note vault into the tree. The vault becomes a root node and every note a
    /// child keyed by its stable uid; stale note children are removed.
    pub async fn sync_notes<S: NoteStore>(&mut self, vault: &str, store: &S) -> Result<TreeDelta> {
        let notes = store.list_notes().await?;
        let mut commands = Vec::new();
        let root = NodeId::Vault(vault.to_string());
        if self.node(&root).is_none() {
            commands.push(TreeCommand::AddVault {
                name: vault.to_string(),
            });
        }
        let existing: Vec<NodeId> = self.children(&root).to_vec();
        let desired: BTreeSet<NodeId> =
            notes.iter().map(|note| NodeId::Note(note.id.uid)).collect();
        for child in existing {
            if matches!(child, NodeId::Note(_)) && !desired.contains(&child) {
                commands.push(TreeCommand::Remove { node: child });
            }
        }
        for note in notes {
            let id = NodeId::Note(note.id.uid);
            let name = if note.title.trim().is_empty() {
                note.id.as_str().to_string()
            } else {
                note.title.clone()
            };
            match self.node(&id) {
                None => commands.push(TreeCommand::AttachNote {
                    parent: root.clone(),
                    note: note.id.uid,
                    name,
                }),
                Some(node) => {
                    if node.parent.as_ref() != Some(&root) {
                        commands.push(TreeCommand::Move {
                            node: id.clone(),
                            parent: root.clone(),
                        });
                    }
                    if node.name != name {
                        commands.push(TreeCommand::Rename { node: id, name });
                    }
                }
            }
        }
        let mut events = Vec::new();
        for command in commands {
            events.extend(command.apply(self)?.events);
        }
        Ok(TreeDelta {
            revision: self.revision,
            events,
        })
    }

    /// Reconcile one backend root with a flat table list, leaving other backends alone. The
    /// TUI and GPUI shells use this with `SpreadsheetState::tables`.
    pub fn sync_tables(&mut self, backend: &str, tables: &[TableSummary]) -> Result<TreeDelta> {
        let mut commands = Vec::new();
        let backend_id = NodeId::Backend(backend.to_string());
        if self.node(&backend_id).is_none() {
            commands.push(TreeCommand::AddBackend {
                name: backend.to_string(),
            });
        }
        self.reconcile_tables(&backend_id, tables, &mut commands);
        self.run_commands(commands)
    }

    fn sync_snapshot(
        &mut self,
        snapshot: &BTreeMap<String, Vec<TableSummary>>,
    ) -> Result<TreeDelta> {
        let mut commands = Vec::new();
        for root in self.roots() {
            if let NodeId::Backend(name) = root
                && !snapshot.contains_key(&name)
            {
                commands.push(TreeCommand::RemoveBackend { name });
            }
        }
        for (backend_name, tables) in snapshot {
            let backend_id = NodeId::Backend(backend_name.clone());
            if self.node(&backend_id).is_none() {
                commands.push(TreeCommand::AddBackend {
                    name: backend_name.clone(),
                });
            }
            self.reconcile_tables(&backend_id, tables, &mut commands);
        }
        self.run_commands(commands)
    }

    fn reconcile_tables(
        &self,
        backend_id: &NodeId,
        tables: &[TableSummary],
        commands: &mut Vec<TreeCommand>,
    ) {
        let existing: Vec<NodeId> = self.children(backend_id).to_vec();
        let desired: BTreeSet<NodeId> =
            tables.iter().map(|table| NodeId::Table(table.id)).collect();
        for child in &existing {
            if matches!(child, NodeId::Table(_)) && !desired.contains(child) {
                commands.push(TreeCommand::Remove {
                    node: child.clone(),
                });
            }
        }
        for table in tables {
            let id = NodeId::Table(table.id);
            match self.node(&id) {
                None => commands.push(TreeCommand::AttachTable {
                    parent: backend_id.clone(),
                    table: table.id,
                    name: table.name.clone(),
                }),
                Some(node) => {
                    if node.parent.as_ref() != Some(backend_id) {
                        commands.push(TreeCommand::Move {
                            node: id.clone(),
                            parent: backend_id.clone(),
                        });
                    }
                    if node.name != table.name {
                        commands.push(TreeCommand::Rename {
                            node: id,
                            name: table.name.clone(),
                        });
                    }
                }
            }
        }
    }

    fn run_commands(&mut self, commands: Vec<TreeCommand>) -> Result<TreeDelta> {
        let mut events = Vec::new();
        for command in commands {
            events.extend(command.apply(self)?.events);
        }
        Ok(TreeDelta {
            revision: self.revision,
            events,
        })
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    fn allocate_directory(&mut self) -> DirectoryId {
        let id = DirectoryId::new(self.next_directory);
        self.next_directory += 1;
        id
    }

    fn allocate_file(&mut self) -> FileId {
        let id = FileId::new(self.next_file);
        self.next_file += 1;
        id
    }

    fn insert(
        &mut self,
        parent: Option<NodeId>,
        name: String,
        kind: NodeKind,
        id: NodeId,
        content: Option<ContentRef>,
    ) -> Result<TreeEvent> {
        validate_name(&name)?;
        if self.nodes.contains_key(&id) {
            return Err(SheetahError::TreeNodeExists(id.to_string()));
        }
        if let Some(parent_id) = &parent {
            let parent_node = self
                .nodes
                .get(parent_id)
                .ok_or_else(|| SheetahError::TreeNodeNotFound(parent_id.to_string()))?;
            if !parent_node.kind.is_container() {
                return Err(SheetahError::InvalidTreeOperation(format!(
                    "{} cannot contain children",
                    parent_id
                )));
            }
            if self
                .nodes
                .values()
                .any(|node| node.parent.as_ref() == Some(parent_id) && node.name == name)
            {
                return Err(SheetahError::TreeNodeExists(format!("{parent_id}/{name}")));
            }
        } else if !matches!(kind, NodeKind::Backend | NodeKind::Vault) {
            return Err(SheetahError::InvalidTreeOperation(
                "only a backend or vault can be a root node".to_string(),
            ));
        }
        let node = TreeNode {
            id: id.clone(),
            parent: parent.clone(),
            name,
            kind,
            children: Vec::new(),
            links: Vec::new(),
            content,
        };
        if let Some(parent_id) = &parent {
            self.nodes
                .get_mut(parent_id)
                .expect("validated parent")
                .children
                .push(id.clone());
        }
        self.nodes.insert(id.clone(), node);
        Ok(TreeEvent::Added { node: id, parent })
    }

    fn rename(&mut self, node: &NodeId, name: String) -> Result<TreeEvent> {
        validate_name(&name)?;
        if matches!(node, NodeId::Backend(_)) {
            return Err(SheetahError::InvalidTreeOperation(
                "backend roots are renamed by the workspace, not the tree".to_string(),
            ));
        }
        let (parent, old_name) = {
            let current = self
                .nodes
                .get(node)
                .ok_or_else(|| SheetahError::TreeNodeNotFound(node.to_string()))?;
            (current.parent.clone(), current.name.clone())
        };
        if old_name == name {
            return Ok(TreeEvent::Changed { node: node.clone() });
        }
        if let Some(parent_id) = &parent
            && self.nodes.values().any(|sibling| {
                sibling.parent.as_ref() == Some(parent_id)
                    && sibling.id != *node
                    && sibling.name == name
            })
        {
            return Err(SheetahError::TreeNodeExists(format!("{parent_id}/{name}")));
        }
        self.nodes.get_mut(node).expect("validated node").name = name;
        Ok(TreeEvent::Changed { node: node.clone() })
    }

    fn move_node(&mut self, node: &NodeId, parent: &NodeId) -> Result<Vec<TreeEvent>> {
        if matches!(node, NodeId::Backend(_)) {
            return Err(SheetahError::InvalidTreeOperation(
                "backend roots cannot be moved".to_string(),
            ));
        }
        if node == parent {
            return Err(SheetahError::InvalidTreeOperation(
                "cannot move a node into itself".to_string(),
            ));
        }
        let parent_node = self
            .nodes
            .get(parent)
            .ok_or_else(|| SheetahError::TreeNodeNotFound(parent.to_string()))?;
        if !parent_node.kind.is_container() {
            return Err(SheetahError::InvalidTreeOperation(format!(
                "{parent} cannot contain children"
            )));
        }
        if self.is_descendant(parent, node) {
            return Err(SheetahError::InvalidTreeOperation(
                "cannot move a node into its own subtree".to_string(),
            ));
        }
        let (old_parent, name) = {
            let current = self
                .nodes
                .get(node)
                .ok_or_else(|| SheetahError::TreeNodeNotFound(node.to_string()))?;
            (current.parent.clone(), current.name.clone())
        };
        if old_parent.as_ref() == Some(parent) {
            return Ok(vec![TreeEvent::Changed { node: node.clone() }]);
        }
        if self.nodes.values().any(|sibling| {
            sibling.parent.as_ref() == Some(parent) && sibling.id != *node && sibling.name == name
        }) {
            return Err(SheetahError::TreeNodeExists(format!("{parent}/{name}")));
        }
        if let Some(old) = &old_parent {
            self.nodes
                .get_mut(old)
                .expect("old parent")
                .children
                .retain(|child| child != node);
        }
        self.nodes
            .get_mut(parent)
            .expect("validated parent")
            .children
            .push(node.clone());
        self.nodes.get_mut(node).expect("validated node").parent = Some(parent.clone());

        let mut events = vec![TreeEvent::Changed { node: node.clone() }];
        if let Some(old) = old_parent {
            events.push(TreeEvent::Changed { node: old });
        }
        events.push(TreeEvent::Changed {
            node: parent.clone(),
        });
        Ok(events)
    }

    fn is_descendant(&self, candidate: &NodeId, ancestor: &NodeId) -> bool {
        let mut current = Some(candidate.clone());
        while let Some(id) = current {
            if &id == ancestor {
                return true;
            }
            current = self.nodes.get(&id).and_then(|node| node.parent.clone());
        }
        false
    }

    fn remove_subtree(&mut self, node: &NodeId) -> Result<TreeEvent> {
        let root = self
            .nodes
            .get(node)
            .ok_or_else(|| SheetahError::TreeNodeNotFound(node.to_string()))?;
        let parent = root.parent.clone();
        let mut subtree = Vec::new();
        self.collect_subtree(node, &mut subtree);
        let removed: BTreeSet<NodeId> = subtree.iter().cloned().collect();

        if let Some(parent_id) = &parent {
            self.nodes
                .get_mut(parent_id)
                .expect("parent exists")
                .children
                .retain(|child| child != node);
        }

        // Drop outgoing links from the removed nodes and incoming links from survivors.
        for id in &subtree {
            if let Some(removed_node) = self.nodes.get(id) {
                for link in &removed_node.links {
                    if let Some(sources) = self.backlinks.get_mut(&link.target) {
                        sources.remove(id);
                    }
                }
            }
        }
        let surviving: Vec<NodeId> = self
            .nodes
            .keys()
            .filter(|id| !removed.contains(id))
            .cloned()
            .collect();
        for id in surviving {
            let node = self.nodes.get_mut(&id).expect("surviving node");
            let before = node.links.len();
            node.links.retain(|link| !removed.contains(&link.target));
            if node.links.len() != before {
                for target in &removed {
                    if let Some(sources) = self.backlinks.get_mut(target) {
                        sources.remove(&id);
                    }
                }
            }
        }
        for id in &subtree {
            self.nodes.remove(id);
            self.backlinks.remove(id);
        }
        Ok(TreeEvent::Removed {
            node: node.clone(),
            parent,
            subtree,
        })
    }

    fn collect_subtree(&self, node: &NodeId, out: &mut Vec<NodeId>) {
        out.push(node.clone());
        if let Some(entry) = self.nodes.get(node) {
            for child in &entry.children {
                self.collect_subtree(child, out);
            }
        }
    }

    fn link(&mut self, from: &NodeId, to: &NodeId, kind: NodeLinkKind) -> Result<Vec<TreeEvent>> {
        if from == to {
            return Err(SheetahError::InvalidTreeOperation(
                "cannot link a node to itself".to_string(),
            ));
        }
        for id in [from, to] {
            if !self.nodes.contains_key(id) {
                return Err(SheetahError::TreeNodeNotFound(id.to_string()));
            }
        }
        let node = self.nodes.get_mut(from).expect("validated node");
        if node
            .links
            .iter()
            .any(|link| link.target == *to && link.kind == kind)
        {
            return Err(SheetahError::TreeNodeExists(format!("link {from} -> {to}")));
        }
        node.links.push(NodeLink {
            target: to.clone(),
            kind,
            label: None,
        });
        self.backlinks
            .entry(to.clone())
            .or_default()
            .insert(from.clone());
        Ok(vec![
            TreeEvent::Changed { node: from.clone() },
            TreeEvent::Changed { node: to.clone() },
        ])
    }

    fn unlink(&mut self, from: &NodeId, to: &NodeId) -> Result<Vec<TreeEvent>> {
        let node = self
            .nodes
            .get_mut(from)
            .ok_or_else(|| SheetahError::TreeNodeNotFound(from.to_string()))?;
        let before = node.links.len();
        node.links.retain(|link| link.target != *to);
        if node.links.len() == before {
            return Err(SheetahError::TreeNodeNotFound(format!(
                "link {from} -> {to}"
            )));
        }
        if let Some(sources) = self.backlinks.get_mut(to) {
            sources.remove(from);
        }
        Ok(vec![
            TreeEvent::Changed { node: from.clone() },
            TreeEvent::Changed { node: to.clone() },
        ])
    }
}

fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(SheetahError::InvalidTreeOperation(
            "node name cannot be empty".to_string(),
        ));
    }
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err(SheetahError::InvalidTreeOperation(format!(
            "invalid node name {name:?}"
        )));
    }
    Ok(())
}

/// One structural mutation. Every `WorkspaceTree` change goes through this enum.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TreeCommand {
    AddBackend {
        name: String,
    },
    RemoveBackend {
        name: String,
    },
    AddVault {
        name: String,
    },
    RemoveVault {
        name: String,
    },
    CreateDirectory {
        parent: NodeId,
        name: String,
    },
    AttachTable {
        parent: NodeId,
        table: TableId,
        name: String,
    },
    AttachNote {
        parent: NodeId,
        note: NoteUid,
        name: String,
    },
    AttachFile {
        parent: NodeId,
        name: String,
        kind: FileKind,
        content: ContentRef,
    },
    Rename {
        node: NodeId,
        name: String,
    },
    Move {
        node: NodeId,
        parent: NodeId,
    },
    Remove {
        node: NodeId,
    },
    Link {
        from: NodeId,
        to: NodeId,
        kind: NodeLinkKind,
    },
    Unlink {
        from: NodeId,
        to: NodeId,
    },
}

impl TreeCommand {
    /// Apply the command. This is the only way to mutate a `WorkspaceTree`.
    pub fn apply(self, tree: &mut WorkspaceTree) -> Result<TreeDelta> {
        let events = match self {
            Self::AddBackend { name } => {
                let id = NodeId::Backend(name.clone());
                vec![tree.insert(None, name, NodeKind::Backend, id, None)?]
            }
            Self::RemoveBackend { name } => {
                vec![tree.remove_subtree(&NodeId::Backend(name))?]
            }
            Self::AddVault { name } => {
                let id = NodeId::Vault(name.clone());
                vec![tree.insert(None, name, NodeKind::Vault, id, None)?]
            }
            Self::RemoveVault { name } => {
                vec![tree.remove_subtree(&NodeId::Vault(name))?]
            }
            Self::CreateDirectory { parent, name } => {
                let id = NodeId::Directory(tree.allocate_directory());
                vec![tree.insert(Some(parent), name, NodeKind::Directory, id, None)?]
            }
            Self::AttachTable {
                parent,
                table,
                name,
            } => {
                vec![tree.insert(
                    Some(parent),
                    name,
                    NodeKind::Table,
                    NodeId::Table(table),
                    None,
                )?]
            }
            Self::AttachNote { parent, note, name } => {
                vec![tree.insert(Some(parent), name, NodeKind::Note, NodeId::Note(note), None)?]
            }
            Self::AttachFile {
                parent,
                name,
                kind,
                content,
            } => {
                let id = NodeId::File(tree.allocate_file());
                vec![tree.insert(Some(parent), name, NodeKind::File(kind), id, Some(content))?]
            }
            Self::Rename { node, name } => vec![tree.rename(&node, name)?],
            Self::Move { node, parent } => tree.move_node(&node, &parent)?,
            Self::Remove { node } => vec![tree.remove_subtree(&node)?],
            Self::Link { from, to, kind } => tree.link(&from, &to, kind)?,
            Self::Unlink { from, to } => tree.unlink(&from, &to)?,
        };
        tree.revision = tree.revision.saturating_add(1);
        Ok(TreeDelta {
            revision: tree.revision,
            events,
        })
    }
}

/// What one command changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeDelta {
    pub revision: u64,
    pub events: Vec<TreeEvent>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TreeEvent {
    Added {
        node: NodeId,
        parent: Option<NodeId>,
    },
    Changed {
        node: NodeId,
    },
    Removed {
        node: NodeId,
        parent: Option<NodeId>,
        subtree: Vec<NodeId>,
    },
}

/// One visible row of the flattened tree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VisibleNode {
    pub id: NodeId,
    pub depth: usize,
}

/// Incremental flattening cache for a shell.
///
/// A delta only dirties the nodes it touched; `refresh` recomputes the visible subtree under
/// each dirty node and splices it into the row cache. Root-level changes rebuild the flat list
/// because there is no stable position to splice at.
#[derive(Debug, Default)]
pub struct TreeView {
    expanded: BTreeSet<NodeId>,
    rows: Vec<VisibleNode>,
    dirty: BTreeSet<NodeId>,
    selected: Option<NodeId>,
}

impl TreeView {
    pub fn new(tree: &WorkspaceTree) -> Self {
        let mut view = Self::default();
        for root in tree.roots() {
            view.expanded.insert(root);
        }
        view.rebuild(tree);
        view
    }

    pub fn rows(&self) -> &[VisibleNode] {
        &self.rows
    }

    pub fn selected(&self) -> Option<&NodeId> {
        self.selected.as_ref()
    }

    pub fn selected_row(&self) -> Option<&VisibleNode> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().find(|row| &row.id == selected)
    }

    /// Select `node` when it is visible; returns whether it was.
    pub fn select(&mut self, node: &NodeId) -> bool {
        if self.rows.iter().any(|row| &row.id == node) {
            self.selected = Some(node.clone());
            true
        } else {
            false
        }
    }

    /// Move the selection by `delta` rows, clamped to the visible list.
    pub fn move_selection(&mut self, delta: i32) {
        if self.rows.is_empty() {
            self.selected = None;
            return;
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|selected| self.rows.iter().position(|row| &row.id == selected))
            .unwrap_or(0) as i32;
        let next = (current + delta).clamp(0, self.rows.len() as i32 - 1) as usize;
        self.selected = Some(self.rows[next].id.clone());
    }

    fn ensure_selection(&mut self) {
        let visible = self
            .selected
            .as_ref()
            .is_some_and(|selected| self.rows.iter().any(|row| &row.id == selected));
        if !visible {
            self.selected = self.rows.first().map(|row| row.id.clone());
        }
    }

    pub fn is_expanded(&self, node: &NodeId) -> bool {
        self.expanded.contains(node)
    }

    pub fn toggle(&mut self, tree: &WorkspaceTree, node: NodeId) {
        if !self.expanded.remove(&node) {
            self.expanded.insert(node.clone());
        }
        self.dirty.insert(node);
        self.refresh(tree);
    }

    /// Apply a command's delta without re-flattening the whole tree.
    pub fn apply(&mut self, tree: &WorkspaceTree, delta: &TreeDelta) {
        let mut rebuild = false;
        for event in &delta.events {
            match event {
                TreeEvent::Added { parent, node } => match parent {
                    Some(parent) => {
                        self.dirty.insert(parent.clone());
                    }
                    None => {
                        self.expanded.insert(node.clone());
                        rebuild = true;
                    }
                },
                TreeEvent::Changed { node } => {
                    if self.rows.iter().any(|row| row.id == *node) {
                        self.dirty.insert(node.clone());
                    }
                }
                TreeEvent::Removed { parent, node, .. } => match parent {
                    Some(parent) => {
                        self.dirty.insert(parent.clone());
                    }
                    None => {
                        self.expanded.remove(node);
                        rebuild = true;
                    }
                },
            }
        }
        if rebuild {
            self.rebuild(tree);
            self.dirty.clear();
        } else {
            self.refresh(tree);
        }
    }

    fn rebuild(&mut self, tree: &WorkspaceTree) {
        let mut rows = Vec::new();
        for root in tree.roots() {
            self.collect(tree, root, 0, &mut rows);
        }
        self.rows = rows;
        self.ensure_selection();
    }

    fn refresh(&mut self, tree: &WorkspaceTree) {
        if self.dirty.is_empty() {
            return;
        }
        let dirty: Vec<NodeId> = std::mem::take(&mut self.dirty).into_iter().collect();
        for node in dirty {
            let Some(position) = self.rows.iter().position(|row| row.id == node) else {
                continue;
            };
            let depth = self.rows[position].depth;
            let end = self.rows[position + 1..]
                .iter()
                .position(|row| row.depth <= depth)
                .map_or(self.rows.len(), |offset| position + 1 + offset);
            let mut fresh = Vec::new();
            self.collect(tree, node, depth, &mut fresh);
            self.rows.splice(position..end, fresh);
        }
        self.ensure_selection();
    }

    fn collect(
        &self,
        tree: &WorkspaceTree,
        node: NodeId,
        depth: usize,
        out: &mut Vec<VisibleNode>,
    ) {
        out.push(VisibleNode {
            id: node.clone(),
            depth,
        });
        if self.expanded.contains(&node) {
            for child in tree.children(&node) {
                self.collect(tree, child.clone(), depth + 1, out);
            }
        }
    }
}
