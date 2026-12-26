//! Markdown note parsing shared by every frontend.
//!
//! Notes keep their source text as the persisted value. This module extracts only the metadata
//! needed for navigation: frontmatter, internal links, and embeds. Both wiki-style `[[Note]]`
//! links and ordinary Markdown links/images are recognized so note files stay readable outside
//! Sheetah.

use crate::error::{Result, SheetahError};
use crate::tags::normalize_tag;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use saphyr::{LoadableYamlNode, Mapping, Scalar, Yaml, YamlEmitter};
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The stable identity of a note: a UUID persisted in the note's frontmatter (`uid: ...`).
///
/// A uid never changes for a note's lifetime, including across renames and file moves, so stored
/// references to a note survive both. Displayed as its canonical hyphenated string.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NoteUid(Uuid);

impl NoteUid {
    /// Generate a fresh random uid. Used when a note is created or adopted on first scan.
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// Build a uid from its 128-bit value. Deterministic callers (test fixtures replaying a
    /// persisted uid) use this instead of [`NoteUid::new`].
    pub const fn from_u128(value: u128) -> Self {
        Self(Uuid::from_u128(value))
    }

    /// Parse a hyphenated UUID string, as written to frontmatter and stored references.
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        Uuid::parse_str(trimmed)
            .map(Self)
            .map_err(|_| SheetahError::InvalidNoteUid(raw.to_owned()))
    }

    pub fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl Default for NoteUid {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for NoteUid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl std::str::FromStr for NoteUid {
    type Err = SheetahError;

    fn from_str(raw: &str) -> Result<Self> {
        Self::parse(raw)
    }
}

/// A note's identity plus its cached display label.
///
/// `uid` is the identity; `name` is the last known normalized slug (see [`normalize_note_id`]),
/// kept only so the note can be shown and addressed by name without a store lookup. Equality,
/// hashing, and ordering use the uid alone, so an id whose label went stale after an external
/// rename still identifies the same note; refresh the label with [`NoteId::with_name`] (the
/// session does this lazily whenever it reloads its lists).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NoteId {
    pub uid: NoteUid,
    pub name: SmolStr,
}

impl NoteId {
    pub fn new(uid: NoteUid, raw_name: impl AsRef<str>) -> Result<Self> {
        let raw_name = raw_name.as_ref();
        let slug = normalize_note_id(raw_name)
            .ok_or_else(|| SheetahError::InvalidNoteId(raw_name.to_owned()))?;
        Ok(Self {
            uid,
            name: SmolStr::from(slug),
        })
    }

    /// The cached name label: the normalized slug the note was last known under.
    pub fn as_str(&self) -> &str {
        &self.name
    }

    /// This identity carrying a fresh cached label (same uid, new name). Used after a rename or
    /// when a reload finds the note under a new name.
    pub fn with_name(&self, raw_name: impl AsRef<str>) -> Result<Self> {
        Self::new(self.uid, raw_name)
    }

    /// Refresh the cached label in place when it still names the same note; returns whether the
    /// label changed. Invalid names leave the label untouched.
    pub fn refresh_name(&mut self, raw_name: impl AsRef<str>) -> bool {
        match Self::new(self.uid, raw_name) {
            Ok(fresh) if fresh.name != self.name => {
                self.name = fresh.name;
                true
            }
            _ => false,
        }
    }
}

impl Eq for NoteId {}

impl PartialEq for NoteId {
    fn eq(&self, other: &Self) -> bool {
        self.uid == other.uid
    }
}

impl PartialOrd for NoteId {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NoteId {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.uid.cmp(&other.uid)
    }
}

impl Hash for NoteId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.uid.hash(state);
    }
}

impl fmt::Display for NoteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Normalize a note name or link target into a stable slug.
pub fn normalize_note_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim().strip_prefix("./").unwrap_or(raw.trim());
    let without_extension = trimmed
        .strip_suffix(".md")
        .or_else(|| trimmed.strip_suffix(".MD"))
        .unwrap_or(trimmed);
    if without_extension.is_empty() {
        return None;
    }

    let mut slug = String::with_capacity(without_extension.len());
    let mut previous_dash = false;
    for ch in without_extension.chars() {
        if ch.is_whitespace() {
            if !previous_dash && !slug.is_empty() {
                slug.push('-');
                previous_dash = true;
            }
            continue;
        }
        let ch = ch.to_ascii_lowercase();
        if !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
            return None;
        }
        previous_dash = ch == '-';
        slug.push(ch);
    }

    if slug.is_empty() || slug.starts_with('-') || slug.ends_with('-') {
        return None;
    }
    Some(slug)
}

/// Metadata parsed from a note's YAML frontmatter.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Frontmatter {
    /// Persisted note identity from the `uid` key; `None` until a store adopts the note.
    pub uid: Option<NoteUid>,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub aliases: Vec<String>,
}

/// Editable frontmatter properties the notes UI exposes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrontmatterKey {
    Title,
    Tags,
    Aliases,
}

impl FrontmatterKey {
    pub const ALL: [Self; 3] = [Self::Title, Self::Tags, Self::Aliases];

    pub fn label(self) -> &'static str {
        match self {
            Self::Title => "Title",
            Self::Tags => "Tags",
            Self::Aliases => "Aliases",
        }
    }

    fn yaml_key(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Tags => "tags",
            Self::Aliases => "aliases",
        }
    }

    /// Current value as panel text: the title itself, or comma-separated lists.
    pub fn display_value(self, frontmatter: &Frontmatter) -> String {
        match self {
            Self::Title => frontmatter.title.clone().unwrap_or_default(),
            Self::Tags => frontmatter.tags.join(", "),
            Self::Aliases => frontmatter.aliases.join(", "),
        }
    }

    /// Parse panel text into the YAML value to store; blank input removes the key.
    fn parse_value(self, value: &str) -> Option<Yaml<'static>> {
        let scalar = |text: &str| Yaml::Value(Scalar::String(Cow::Owned(text.to_owned())));
        match self {
            Self::Title => {
                let value = value.trim();
                (!value.is_empty()).then(|| scalar(value))
            }
            Self::Tags | Self::Aliases => {
                let items: Vec<Yaml<'static>> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(scalar)
                    .collect();
                (!items.is_empty()).then(|| Yaml::Sequence(items))
            }
        }
    }
}

/// Rewrite one frontmatter property in `source`, keeping the note body and unrelated keys.
/// Blank values remove the key; clearing the last key removes the frontmatter block.
pub fn set_frontmatter_property(
    id: &NoteId,
    source: &str,
    key: FrontmatterKey,
    value: &str,
) -> Result<String> {
    let (yaml, body) = split_frontmatter(source);
    let mut mapping = match yaml {
        Some(yaml) => match Yaml::load_from_str(yaml) {
            Ok(documents) => match documents.into_iter().next() {
                Some(Yaml::Mapping(mapping)) => mapping,
                Some(_) | None => return Err(frontmatter_error(id, "expected a YAML mapping")),
            },
            Err(error) => return Err(frontmatter_error(id, &error.to_string())),
        },
        None => Mapping::new(),
    };
    let yaml_key = Yaml::Value(Scalar::String(Cow::Borrowed(key.yaml_key())));
    match key.parse_value(value) {
        Some(value) => {
            mapping.insert(yaml_key, value);
        }
        None => {
            mapping.remove(&yaml_key);
        }
    }
    if mapping.is_empty() {
        return Ok(body.to_owned());
    }
    let mut emitted = String::new();
    YamlEmitter::new(&mut emitted)
        .dump(&Yaml::Mapping(mapping))
        .map_err(|error| frontmatter_error(id, &error.to_string()))?;
    // The emitter always writes a document start marker; the frontmatter
    // delimiters are added below.
    let mut yaml = emitted.strip_prefix("---\n").unwrap_or(&emitted).to_owned();
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    let separator = if body.is_empty() || body.starts_with('\n') {
        ""
    } else {
        "\n"
    };
    Ok(format!("---\n{yaml}---\n{separator}{body}"))
}

fn frontmatter_error(id: &NoteId, reason: &str) -> SheetahError {
    SheetahError::InvalidNoteFrontmatter {
        id: id.clone(),
        reason: reason.to_owned(),
    }
}

/// Whether an internal link points at another note or at a media asset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkKind {
    Note,
    Media,
}

/// One parsed internal link or embed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteLink {
    pub kind: LinkKind,
    pub target: String,
    pub label: Option<String>,
    pub embed: bool,
    pub raw: String,
}

impl NoteLink {
    /// The link's display text: its label when present, otherwise the target.
    pub fn display_text(&self) -> String {
        self.label.clone().unwrap_or_else(|| self.target.clone())
    }
}

/// A Markdown heading extracted from a note body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteHeading {
    /// Heading level (1-6).
    pub level: u8,
    /// Plain heading text.
    pub text: String,
    /// 0-based line index in the full note source (including frontmatter).
    pub line: usize,
}

/// Read-only view of a note source string.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedNote {
    pub id: NoteId,
    pub frontmatter: Frontmatter,
    pub source: String,
    pub body: String,
    pub links: Vec<NoteLink>,
    /// Markdown headings in source order.
    pub headings: Vec<NoteHeading>,
    /// Table references parsed from embeds, `sheetah:` links and fenced blocks.
    pub table_references: Vec<crate::reference::TableReference>,
}

/// A note as shown in navigation lists.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteSummary {
    pub id: NoteId,
    pub title: String,
    pub tags: Vec<String>,
    /// Frontmatter aliases, used by navigation and the quick switcher.
    pub aliases: Vec<String>,
}

impl ParsedNote {
    pub fn title(&self) -> &str {
        self.frontmatter
            .title
            .as_deref()
            .unwrap_or(self.id.as_str())
    }

    /// Bind this parsed note to the uid a store holds for it (the in-memory store keeps uids as
    /// map keys rather than writing them into the source text).
    pub(crate) fn bind_uid(&mut self, uid: NoteUid) {
        self.id.uid = uid;
        self.frontmatter.uid = Some(uid);
    }

    pub fn summary(&self) -> NoteSummary {
        NoteSummary {
            id: self.id.clone(),
            title: self.title().to_owned(),
            tags: self.frontmatter.tags.clone(),
            aliases: self.frontmatter.aliases.clone(),
        }
    }
}

/// Parse a note source into the model-level navigation metadata.
///
/// The note's name is the normalized slug of `raw_name`. Its uid comes from frontmatter; a note
/// without a (valid) `uid` key gets a freshly generated, ephemeral uid here — stores that persist
/// notes adopt the note first (writing the uid to frontmatter where the file is the record) so
/// the identity they return is the persisted one.
pub fn parse_note(raw_name: impl AsRef<str>, source: &str) -> Result<ParsedNote> {
    let provisional = NoteId::new(NoteUid::new(), raw_name.as_ref())?;
    let (yaml, body) = split_frontmatter(source);
    let frontmatter = match yaml {
        Some(yaml) => parse_frontmatter(yaml, &provisional)?,
        None => Frontmatter::default(),
    };
    let id = NoteId {
        uid: frontmatter.uid.unwrap_or(provisional.uid),
        name: provisional.name,
    };
    let links = collect_links(body);
    let headings = extract_headings(source);
    Ok(ParsedNote {
        id,
        frontmatter,
        source: source.to_owned(),
        body: body.to_owned(),
        links,
        headings,
        table_references: crate::reference::parse_table_references(source),
    })
}

/// What a note source's frontmatter says about its uid: a valid one, an invalid value a store
/// should repair, or no uid key at all.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UidStatus {
    Present(NoteUid),
    Invalid(String),
    Missing,
}

/// Classify the `uid` key in a note source's frontmatter for adoption scans.
pub fn frontmatter_uid_status(source: &str) -> UidStatus {
    let Some(yaml) = split_frontmatter(source).0 else {
        return UidStatus::Missing;
    };
    let Ok(documents) = Yaml::load_from_str(yaml) else {
        return UidStatus::Missing;
    };
    let Some(value) = documents.first() else {
        return UidStatus::Missing;
    };
    match value.as_mapping_get("uid").and_then(|uid| uid.as_str()) {
        Some(raw) => match NoteUid::parse(raw) {
            Ok(uid) => UidStatus::Present(uid),
            Err(_) => UidStatus::Invalid(raw.to_owned()),
        },
        None => UidStatus::Missing,
    }
}

/// Write `uid` into a note source's frontmatter, keeping the body and unrelated keys.
///
/// A missing key is inserted (creating the frontmatter block when the source has none); a
/// different existing value is replaced. Line-based like [`retitle_source`], so key order and
/// formatting elsewhere are preserved.
pub fn ensure_note_uid(source: &str, uid: &NoteUid) -> String {
    let line = format!("uid: {uid}");
    let Some(rest) = source.strip_prefix("---\n") else {
        let sep = if source.is_empty() || source.starts_with('\n') {
            ""
        } else {
            "\n"
        };
        return format!("---\n{line}\n---\n{sep}{source}");
    };

    let mut offset = 0usize;
    for chunk in rest.split_inclusive('\n') {
        if chunk.trim_end_matches(['\n', '\r']).trim_end() == "---" {
            let head = &rest[..offset];
            let tail = &rest[offset + chunk.len()..];
            let mut out = String::from("---\n");
            let mut written = false;
            for existing in head.lines() {
                if existing.trim_start().starts_with("uid:") {
                    out.push_str(&line);
                    written = true;
                } else {
                    out.push_str(existing);
                }
                out.push('\n');
            }
            if !written {
                out.push_str(&line);
                out.push('\n');
            }
            out.push_str("---\n");
            let sep = if tail.is_empty() || tail.starts_with('\n') {
                ""
            } else {
                "\n"
            };
            out.push_str(sep);
            out.push_str(tail);
            return out;
        }
        offset += chunk.len();
    }

    // Unterminated frontmatter: treat the whole source as a body without frontmatter.
    let sep = if source.is_empty() || source.starts_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("---\n{line}\n---\n{sep}{source}")
}

/// Split source into its body (frontmatter removed, leading blank lines
/// trimmed like [`split_frontmatter`]) and the number of source lines before
/// the body starts, for live-preview line mapping. Sources without
/// frontmatter return themselves and offset 0.
pub(crate) fn split_body(source: &str) -> (&str, usize) {
    let (_, body) = split_frontmatter(source);
    let prefix = &source[..source.len() - body.len()];
    (body, prefix.matches('\n').count())
}

fn split_frontmatter(source: &str) -> (Option<&str>, &str) {
    let Some(rest) = source.strip_prefix("---\n") else {
        return (None, source);
    };

    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\n', '\r']).trim_end() == "---" {
            let yaml = &rest[..offset];
            let body = &rest[offset + line.len()..];
            return (Some(yaml), body.trim_start_matches(['\n', '\r']));
        }
        offset += line.len();
    }

    (None, source)
}

fn parse_frontmatter(yaml: &str, id: &NoteId) -> Result<Frontmatter> {
    let documents =
        Yaml::load_from_str(yaml).map_err(|error| SheetahError::InvalidNoteFrontmatter {
            id: id.clone(),
            reason: error.to_string(),
        })?;
    let value = documents
        .first()
        .filter(|value| value.as_mapping().is_some())
        .ok_or_else(|| SheetahError::InvalidNoteFrontmatter {
            id: id.clone(),
            reason: "expected a YAML mapping".to_owned(),
        })?;

    let title = value
        .as_mapping_get("title")
        .and_then(|title| title.as_str())
        .map(str::to_owned);
    let tags = unique(
        string_list(value.as_mapping_get("tags"))
            .into_iter()
            .filter_map(|tag| normalize_tag(&tag)),
    );
    let aliases = unique(
        string_list(value.as_mapping_get("aliases"))
            .into_iter()
            .map(|alias| alias.trim().to_owned())
            .filter(|alias| !alias.is_empty()),
    );

    // An unparsable uid is treated as missing rather than failing the whole note: the adopting
    // store replaces it with a fresh uid and reports the repair.
    let uid = value
        .as_mapping_get("uid")
        .and_then(|uid| uid.as_str())
        .and_then(|uid| NoteUid::parse(uid).ok());

    Ok(Frontmatter {
        uid,
        title,
        tags,
        aliases,
    })
}

fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn string_list(value: Option<&Yaml<'_>>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    if let Some(text) = value.as_str() {
        return vec![text.to_owned()];
    }
    value
        .as_sequence()
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn collect_links(body: &str) -> Vec<NoteLink> {
    let mut links = Vec::new();
    let mut pending_markdown_link: Option<(String, String)> = None;
    let mut in_code_block = false;
    // pulldown-cmark splits `[[wiki]]` syntax across several text events, so accumulate
    // neighbouring text before scanning for wiki links.
    let mut text_buffer = String::new();

    for event in Parser::new(body) {
        match event {
            Event::Text(text) => {
                if let Some((_, label)) = &mut pending_markdown_link {
                    label.push_str(&text);
                }
                if !in_code_block {
                    text_buffer.push_str(&text);
                }
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flush_wiki_links(&mut text_buffer, &mut links);
                in_code_block = true;
            }
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            Event::Start(Tag::Link { dest_url, .. }) => {
                flush_wiki_links(&mut text_buffer, &mut links);
                if !is_external_target(&dest_url) {
                    pending_markdown_link = Some((dest_url.into_string(), String::new()));
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                flush_wiki_links(&mut text_buffer, &mut links);
                if let Some(link) = markdown_link(&dest_url, None, true, format("image", &dest_url))
                {
                    links.push(link);
                }
            }
            Event::End(TagEnd::Link) => {
                flush_wiki_links(&mut text_buffer, &mut links);
                if let Some((destination, label)) = pending_markdown_link.take()
                    && let Some(link) = markdown_link(
                        &destination,
                        Some(label),
                        false,
                        format("link", &destination),
                    )
                {
                    links.push(link);
                }
            }
            _ => flush_wiki_links(&mut text_buffer, &mut links),
        }
    }

    flush_wiki_links(&mut text_buffer, &mut links);
    links
}

fn flush_wiki_links(text: &mut String, links: &mut Vec<NoteLink>) {
    if !text.is_empty() {
        collect_wiki_links(text, links);
        text.clear();
    }
}

fn collect_wiki_links(text: &str, links: &mut Vec<NoteLink>) {
    let mut rest = text;
    while let Some(open) = rest.find("[[") {
        let embed = open > 0 && rest[..open].ends_with('!');
        let content_start = open + 2;
        let Some(end) = rest[content_start..].find("]]") else {
            break;
        };
        let content_end = content_start + end;
        let inner = &rest[content_start..content_end];
        let (target, label) = inner
            .split_once('|')
            .map(|(target, label)| (target, Some(label.trim())))
            .unwrap_or((inner, None));
        if let Some(link) = internal_link(
            target.trim(),
            label.map(str::to_owned),
            embed,
            format_raw_wiki(inner, embed),
        ) {
            links.push(link);
        }
        rest = &rest[content_end + 2..];
    }
}

fn markdown_link(
    destination: &str,
    label: Option<String>,
    embed: bool,
    raw: String,
) -> Option<NoteLink> {
    if is_external_target(destination) {
        return None;
    }
    internal_link(destination.trim(), label, embed, raw)
}

fn internal_link(
    target: &str,
    label: Option<String>,
    embed: bool,
    raw: String,
) -> Option<NoteLink> {
    if target.is_empty() || target.starts_with('#') {
        return None;
    }
    // Table and cross-surface scheme targets are owned by `reference.rs`.
    if target.starts_with("table:") || target.starts_with("sheetah:") {
        return None;
    }

    if has_media_extension(target) {
        let path = clean_media_path(target)?;
        return Some(NoteLink {
            kind: LinkKind::Media,
            target: path,
            label,
            embed,
            raw,
        });
    }

    let slug = normalize_note_id(target)?;
    Some(NoteLink {
        kind: LinkKind::Note,
        target: slug,
        label,
        embed,
        raw,
    })
}

fn has_media_extension(target: &str) -> bool {
    let Some(extension) = std::path::Path::new(target)
        .extension()
        .and_then(|ext| ext.to_str())
    else {
        return false;
    };
    !extension.eq_ignore_ascii_case("md")
}

fn clean_media_path(target: &str) -> Option<String> {
    let trimmed = target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.contains("://")
        || trimmed.split(['/', '\\']).any(|part| part == "..")
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    Some(trimmed.strip_prefix("./").unwrap_or(trimmed).to_owned())
}

/// Resolve a media link target against a vault root. Targets are normalized like parsed media
/// links, and targets that are absolute, contain `..`, or are URLs never resolve, so a note can
/// not reach outside its vault.
pub fn resolve_media_path(root: &Path, target: &str) -> Option<PathBuf> {
    let target = clean_media_path(target)?;
    Some(root.join(target))
}

/// Extract Markdown headings from a note source. Line numbers are 0-based in the
/// full source (including frontmatter), so they can be passed to cursor/scroll APIs.
pub fn extract_headings(source: &str) -> Vec<NoteHeading> {
    let (body, body_line_offset) = split_body(source);
    let mut headings = Vec::new();
    let mut in_heading: Option<(u8, usize, String)> = None;
    for (event, range) in Parser::new(body).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let level = match level {
                    pulldown_cmark::HeadingLevel::H1 => 1,
                    pulldown_cmark::HeadingLevel::H2 => 2,
                    pulldown_cmark::HeadingLevel::H3 => 3,
                    pulldown_cmark::HeadingLevel::H4 => 4,
                    pulldown_cmark::HeadingLevel::H5 => 5,
                    pulldown_cmark::HeadingLevel::H6 => 6,
                };
                in_heading = Some((level, range.start, String::new()));
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, start, text)) = in_heading.take() {
                    let line =
                        body_line_offset + body[..start.min(body.len())].matches('\n').count();
                    let text = text.trim().to_owned();
                    if !text.is_empty() {
                        headings.push(NoteHeading { level, text, line });
                    }
                }
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, _, buf)) = &mut in_heading {
                    buf.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, _, buf)) = &mut in_heading {
                    buf.push(' ');
                }
            }
            _ => {}
        }
    }
    headings
}

fn is_external_target(target: &str) -> bool {
    let trimmed = target.trim();
    trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("//")
        || trimmed.contains("://")
}

fn format(prefix: &str, destination: &str) -> String {
    format!("{prefix}:{destination}")
}

/// Rewrite links that target `old` (a note id, matched case-insensitively with or without a
/// `.md` suffix) so they point at `new` instead. Wiki links, embeds, and standard Markdown
/// links are all updated; fenced code blocks are left untouched.
pub fn rewrite_note_links(source: &str, old: &str, new: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut in_fence = false;
    for line in source.split('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push_str(line);
        } else if in_fence {
            out.push_str(line);
        } else {
            let rewritten = rewrite_wiki_line(line, old, new);
            out.push_str(&rewrite_markdown_line(&rewritten, old, new));
        }
        out.push('\n');
    }
    out.pop();
    out
}

/// Does this link token point at `old`? Accepts `./` prefixes and an optional `.md` suffix.
fn link_token_matches(token: &str, old: &str) -> bool {
    let trimmed = token.trim();
    let without_dotslash = trimmed.strip_prefix("./").unwrap_or(trimmed);
    without_dotslash
        .strip_suffix(".md")
        .or_else(|| without_dotslash.strip_suffix(".MD"))
        .unwrap_or(without_dotslash)
        .eq_ignore_ascii_case(old)
}

/// Keep the `.md` suffix a rewritten token carried, so `[[trip.md]]` becomes `[[Journey.md]]`.
fn token_suffix(token: &str) -> &'static str {
    let trimmed = token.trim();
    if trimmed.to_ascii_lowercase().ends_with(".md") {
        ".md"
    } else {
        ""
    }
}

fn rewrite_wiki_line(line: &str, old: &str, new: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find("[[") {
        let content_start = open + 2;
        let Some(end) = rest[content_start..].find("]]") else {
            break;
        };
        let content_end = content_start + end;
        let inner = &rest[content_start..content_end];
        let (token, label) = match inner.split_once('|') {
            Some((token, label)) => (token, Some(label)),
            None => (inner, None),
        };
        if link_token_matches(token, old) {
            out.push_str(&rest[..content_start]);
            out.push_str(new);
            out.push_str(token_suffix(token));
            if let Some(label) = label {
                out.push('|');
                out.push_str(label);
            }
            out.push_str("]]");
        } else {
            out.push_str(&rest[..content_end + 2]);
        }
        rest = &rest[content_end + 2..];
    }
    out.push_str(rest);
    out
}

fn rewrite_markdown_line(line: &str, old: &str, new: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find("](") {
        let destination_start = open + 2;
        let Some(end) = rest[destination_start..].find(')') else {
            break;
        };
        let destination_end = destination_start + end;
        let destination = &rest[destination_start..destination_end];
        let bare = if let Some(inner) = destination.strip_prefix('<')
            && let Some(inner) = inner.strip_suffix('>')
        {
            inner
        } else {
            destination
        };
        if link_token_matches(bare, old) {
            out.push_str(&rest[..destination_start]);
            out.push_str(new);
            out.push_str(token_suffix(bare));
            out.push(')');
        } else {
            out.push_str(&rest[..destination_end + 1]);
        }
        rest = &rest[destination_end + 1..];
    }
    out.push_str(rest);
    out
}

/// Set the frontmatter `title` to `name`, inserting frontmatter (or a title line) when the
/// source has none. Non-title frontmatter keys are preserved.
pub fn retitle_source(source: &str, name: &str) -> String {
    let Some(rest) = source.strip_prefix("---\n") else {
        let sep = if source.is_empty() || source.starts_with('\n') {
            ""
        } else {
            "\n"
        };
        return format!("---\ntitle: {name}\n---\n{sep}{source}");
    };

    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\n', '\r']).trim_end() == "---" {
            let head = &rest[..offset];
            let tail = &rest[offset + line.len()..];
            let sep = if tail.is_empty() || tail.starts_with('\n') {
                ""
            } else {
                "\n"
            };
            if head
                .lines()
                .any(|line| line.trim_start().starts_with("title:"))
            {
                let mut out = String::from("---\n");
                for line in head.lines() {
                    if line.trim_start().starts_with("title:") {
                        out.push_str(&format!("title: {name}\n"));
                    } else {
                        out.push_str(line);
                        out.push('\n');
                    }
                }
                out.push_str("---\n");
                out.push_str(sep);
                out.push_str(tail);
                return out;
            }
            return format!("---\ntitle: {name}\n{head}---\n{sep}{tail}");
        }
        offset += line.len();
    }

    // Unterminated frontmatter: treat the whole source as an untitled body.
    let sep = if source.is_empty() || source.starts_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("---\ntitle: {name}\n---\n{sep}{source}")
}

fn format_raw_wiki(inner: &str, embed: bool) -> String {
    if embed {
        format!("![[{inner}]]")
    } else {
        format!("[[{inner}]]")
    }
}
