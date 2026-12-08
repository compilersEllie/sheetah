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
use smol_str::SmolStr;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

/// A stable, filesystem-safe identity derived from a note's name.
///
/// Names are normalized to lowercase slugs: `Meeting Notes.md` and `meeting-notes` identify the
/// same note. The normalization deliberately rejects path separators so a link can never escape
/// the notes directory.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct NoteId(SmolStr);

impl NoteId {
    pub fn new(raw: impl AsRef<str>) -> Result<Self> {
        let raw = raw.as_ref();
        let slug =
            normalize_note_id(raw).ok_or_else(|| SheetahError::InvalidNoteId(raw.to_owned()))?;
        Ok(Self(SmolStr::from(slug)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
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
    let separator = if body.is_empty() { "" } else { "\n" };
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

/// Read-only view of a note source string.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsedNote {
    pub id: NoteId,
    pub frontmatter: Frontmatter,
    pub source: String,
    pub body: String,
    pub links: Vec<NoteLink>,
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
pub fn parse_note(raw_id: impl AsRef<str>, source: &str) -> Result<ParsedNote> {
    let id = NoteId::new(raw_id)?;
    let (yaml, body) = split_frontmatter(source);
    let frontmatter = match yaml {
        Some(yaml) => parse_frontmatter(yaml, &id)?,
        None => Frontmatter::default(),
    };
    let links = collect_links(body);
    Ok(ParsedNote {
        id,
        frontmatter,
        source: source.to_owned(),
        body: body.to_owned(),
        links,
    })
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

    Ok(Frontmatter {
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

    let id = NoteId::new(target).ok()?;
    Some(NoteLink {
        kind: LinkKind::Note,
        target: id.as_str().to_owned(),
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
        return format!("---\ntitle: {name}\n---\n\n{source}");
    };

    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\n', '\r']).trim_end() == "---" {
            let head = &rest[..offset];
            let tail = &rest[offset + line.len()..];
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
                out.push_str(tail);
                return out;
            }
            return format!("---\ntitle: {name}\n{head}---\n{tail}");
        }
        offset += line.len();
    }

    // Unterminated frontmatter: treat the whole source as an untitled body.
    format!("---\ntitle: {name}\n---\n\n{source}")
}

fn format_raw_wiki(inner: &str, embed: bool) -> String {
    if embed {
        format!("![[{inner}]]")
    } else {
        format!("[[{inner}]]")
    }
}
