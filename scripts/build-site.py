#!/usr/bin/env python3
"""Build the Sheetah GitHub Pages site into _site/ (or --out DIR).

Site shape (one showcase, no duplicates):
  /            marketing home page      (site/index.md)
  /robots.txt   crawler rules (search page excluded, sitemap listed)
  /sitemap.xml  every indexable page, lastmod from git
  /use-cases/  workflow story index     (site/use-cases/index.md)
  /use-cases/<slug>/
               one workflow, table half + notebook half
               (site/use-cases/<slug>/index.md)
  /install/    install & quick start    (site/install.md)
  /gallery/    the gallery, integrated into the site chrome
               (scripts/build-gallery.py rendered with site header/footer)
  /docs/       user documentation index (curated groups, below)
  /<stem>/     user-facing docs/*.md    (USER_DOCS only)

Everything else in docs/ (internal plans, research, capture-recipes)
stays in the repo and is linked to its github.com blob when a published
page references it. README.md links land on the home page and
docs/gallery.md|html links land on /gallery/. Relative links/images are
rewritten to their site locations; referenced screenshots/icons are
copied into the output.

After writing, the builder verifies every internal link, image, and
#anchor in the output resolves, and audits that every page carries the
one shared theme and chrome stylesheet (no page-local colour schemes, no
chrome variable the theme fails to define); it exits nonzero listing the
problems, so CI fails rather than publishing a broken or mismatched site. Heading ids use the
same GitHub-style slugs as scripts/check_links.py, so intra-doc anchors
keep working.

Requires the Markdown PyPI package (pip install Markdown==3.11.4; the
pages workflow installs it). Usage:

  python3 scripts/build-site.py [--out DIR]
"""

import argparse
import html
from enum import Enum
import importlib.util
import json
import posixpath
import re
import shutil
import subprocess
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit

ROOT = Path(__file__).resolve().parent.parent
REPO_SLUG = "compilersEllie/sheetah"
# Apex custom domain for this repo's Pages site (also set in the repo's
# Pages settings; writing it into _site/CNAME keeps the deploy
# self-describing). DNS at Hover must point mimir.systems (A/AAAA) and
# www (CNAME) at GitHub Pages before this is deployed.
SITE_DOMAIN = "mimir.systems"
SITE_URL = f"https://{SITE_DOMAIN}"

# The invite the README badge and support section already use.
DISCORD_URL = "https://discord.gg/sRyBUerCc6"

# The settled tagline from docs/branding.md, verbatim; the home <title> below
# carries it mid-sentence, lowercased.
TAGLINE = "A fast, local-first sheet for notes and data."

# The home <title>/og:title: the site name plus the tagline from
# docs/branding.md.
HOME_DOC_TITLE = "Sheetah — a fast, local-first sheet for notes and data"

BLOB_BASE = f"https://github.com/{REPO_SLUG}/blob/main"

# User-facing docs published to the site, grouped for the docs index.
# Anything in docs/ not listed here (internal plans/research, the capture
# recipes in screenshots.md, the generated gallery.md) is not rendered;
# links to it fall back to GitHub blobs. Keep this list deliberate.
DOC_GROUPS = [
    ("Guides", ["install", "commands", "settings", "search"]),
    ("Understand Sheetah", [
        "feature_status", "spreadsheet_mvp", "multi_table",
        "auto_schema", "notes_pkm_roadmap", "workspace_tree",
    ]),
    ("Project", ["roadmap", "current_state", "table_roadmap", "release", "changelog"]),
]
USER_DOC_STEMS = [stem for _, stems in DOC_GROUPS for stem in stems]

# Site titles overriding the source H1 (the doc keeps its own heading).
TITLE_OVERRIDES = {
    "index": "Sheetah",
    "install": "Install Sheetah",
    "roadmap": "Roadmap",
    "feature_status": "Features & status",
    "current_state": "Project status",
    "commands": "Commands & shortcuts",
    "spreadsheet_mvp": "Spreadsheet basics",
    "multi_table": "Tables, views & tags",
    "auto_schema": "Typed columns & schema",
    "notes_pkm_roadmap": "Notes & PKM",
    "workspace_tree": "Workspace & Files drawer",
    "table_roadmap": "Table roadmap",
    "release": "Releases",
}


# Pages rendered from Markdown: repo-relative source -> site directory
# ("" is the site root). The gallery page is generated (source None).
def page_map():
    pages = [
        (ROOT / "site" / "index.md", ""),
        (ROOT / "site" / "install.md", "install"),
        (ROOT / "site" / "roadmap.md", "roadmap"),
        (ROOT / "CHANGELOG.md", "changelog"),
        (ROOT / "site" / "use-cases" / "index.md", "use-cases"),
    ]
    for use_case in sorted((ROOT / "site" / "use-cases").glob("*/index.md")):
        pages.append((use_case, f"use-cases/{use_case.parent.name}"))
    for stem in USER_DOC_STEMS:
        if stem in ("changelog", "install", "roadmap"):  # authored pages above
            continue
        pages.append((ROOT / "docs" / f"{stem}.md", stem))
    pages.append((None, "docs"))     # generated user-docs index
    pages.append((None, "gallery"))  # integrated gallery app
    pages.append((None, "search"))   # generated search page
    return pages


ASSET_SUFFIXES = {".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico", ".csv"}

NAV = [
    ("Home", ""),
    ("Use cases", "use-cases"),
    ("Gallery", "gallery"),
    ("Install", "install"),
    ("Docs", "docs"),
    ("Features", "feature_status"),
    ("Discord", DISCORD_URL),
]


class PageKind(Enum):
    """How a built page is laid out and skinned."""

    STORY = "story"  # home + use cases: the page's own H1 is the hero
    MARKETING = "marketing"  # install/roadmap: warm chrome over a prose body
    DOC = "doc"  # everything else: the shared docs chrome

    @property
    def hero(self):
        """Story pages open with their own H1, so no page-title is added."""
        return self is PageKind.STORY

    @property
    def marketing(self):
        """Every page but the docs chrome wears the warm marketing skin."""
        return self is not PageKind.DOC


def page_kind(site_dir):
    """The layout kind for one built site directory."""
    if site_dir == "" or site_dir.startswith("use-cases"):
        return PageKind.STORY
    if site_dir in ("install", "roadmap"):
        return PageKind.MARKETING
    return PageKind.DOC


def plain_text(markup):
    """Visible text of an HTML fragment, whitespace-collapsed.

    Tag stripping turns `backed by <code>x</code>.` into "x ." — the
    punctuation cleanup keeps descriptions and search snippets tidy.
    """
    text = re.sub(r"<(script|style)[^>]*>.*?</\1>", " ", markup, flags=re.S)
    text = re.sub(r"<[^>]*>", " ", text)
    text = re.sub(r"\s+", " ", html.unescape(text)).strip()
    return re.sub(r"\s+([.,;:!?])", r"\1", text)


# Paragraphs classed with these are chrome (eyebrows, labels, pull quotes),
# not summaries; the meta description skips them.
NON_SUMMARY_CLASSES = {"eyebrow", "kicker", "label", "hero-note", "pull"}
# Shorter than this, a first paragraph carries too little to index.
MIN_SUMMARY_CHARS = 40


def meta_description(body, limit=160):
    """First substantive paragraph as a meta description.

    Marketing heroes open with an eyebrow/label paragraph that is not a
    summary, so those classed paragraphs are skipped.
    """
    skip = NON_SUMMARY_CLASSES
    for match in re.finditer(r"<p([^>]*)>(.*?)</p>", body, flags=re.S):
        attrs, inner = match.groups()
        found = re.search(r'class="([^"]*)"', attrs)
        classes = set(found.group(1).split()) if found else set()
        if classes & skip:
            continue
        text = plain_text(inner)
        if len(text) >= MIN_SUMMARY_CHARS:
            return text[: limit - 1].rstrip() + "…" if len(text) > limit else text
    text = plain_text(body)
    return text[: limit - 1].rstrip() + "…" if len(text) > limit else text


def social_metas(title, description, path, image=None):
    url = SITE_URL + "/" + path
    # Every preview (global card and per-page og crops) is 1200x630.
    image = image or SITE_URL + "/assets/social-preview.png"
    esc = lambda value: html.escape(value, quote=True)  # noqa: E731
    return (
        f'<meta name="description" content="{esc(description)}">\n'
        f'<meta property="og:title" content="{esc(title)}">\n'
        f'<meta property="og:description" content="{esc(description)}">\n'
        '<meta property="og:type" content="website">\n'
        f'<meta property="og:url" content="{esc(url)}">\n'
        '<meta property="og:site_name" content="Sheetah">\n'
        '<meta property="og:locale" content="en">\n'
        f'<meta property="og:image" content="{esc(image)}">\n'
        '<meta property="og:image:width" content="1200">\n'
        '<meta property="og:image:height" content="630">\n'
        '<meta name="twitter:card" content="summary_large_image">\n'
        f'<meta name="twitter:title" content="{esc(title)}">\n'
        f'<meta name="twitter:description" content="{esc(description)}">\n'
        f'<meta name="twitter:image" content="{esc(image)}">'
    )


def structured_data(site_dir, absolute, title, description):
    """JSON-LD for one page: software identity on the home page, the
    use-case trail on use-case pages, nothing elsewhere (the search page
    is noindexed; the docs are ordinary pages)."""
    if absolute:  # the 404, whose path is arbitrary
        return ""
    if site_dir == "":
        blocks = [
            {
                "@context": "https://schema.org",
                "@type": "SoftwareApplication",
                "name": "Sheetah",
                "description": description,
                "applicationCategory": "ProductivityApplication",
                "operatingSystem": "Linux, Android",
                "url": SITE_URL + "/",
                "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
                "sameAs": [f"https://github.com/{REPO_SLUG}", DISCORD_URL],
            },
            {
                "@context": "https://schema.org",
                "@type": "WebSite",
                "name": "Sheetah",
                "url": SITE_URL + "/",
                "potentialAction": {
                    "@type": "SearchAction",
                    "target": {
                        "@type": "EntryPoint",
                        "urlTemplate": f"{SITE_URL}/search/?q={{search_term_string}}",
                    },
                    "query-input": "required name=search_term_string",
                },
            },
        ]
    elif re.fullmatch(r"use-cases/[^/]+", site_dir):
        blocks = [
            {
                "@context": "https://schema.org",
                "@type": "BreadcrumbList",
                "itemListElement": [
                    {
                        "@type": "ListItem",
                        "position": 1,
                        "name": "Home",
                        "item": SITE_URL + "/",
                    },
                    {
                        "@type": "ListItem",
                        "position": 2,
                        "name": "Use cases",
                        "item": SITE_URL + "/use-cases/",
                    },
                    # The current page; a name without a URL is valid here.
                    {"@type": "ListItem", "position": 3, "name": title},
                ],
            }
        ]
    else:
        return ""
    payload = "".join(
        json.dumps(block, ensure_ascii=False, separators=(",", ":")) for block in blocks
    )
    return f'<script type="application/ld+json">{payload}</script>\n'


def slugify(heading):
    """GitHub-style anchor slug, mirroring scripts/check_links.py."""
    text = re.sub(r"</?[a-zA-Z][^>]*>", "", heading)
    text = text.replace("`", "")
    text = re.sub(r"[*_~]", "", text)
    text = text.lower()
    text = re.sub(r"[^\w\s-]", "", text, flags=re.UNICODE)
    return text.strip().replace(" ", "-")


def strip_frontmatter(text):
    if text.startswith("---\n"):
        end = text.find("\n---\n", 4)
        if end > 0:
            return text[end + 5 :]
    return text


def page_title(source, rendered):
    # `index.md` is only the home page when it sits directly under site/;
    # every use-case page is also an index.md and takes its own H1.
    if source.stem == "index":
        if source.parent.name == "site":
            return TITLE_OVERRIDES["index"]
    elif source.stem in TITLE_OVERRIDES:
        return TITLE_OVERRIDES[source.stem]
    text = source.read_text(encoding="utf-8", errors="replace")
    for line in text.splitlines():
        match = re.match(r"#\s+(.*\S)\s*#*$", line)
        if match:
            title = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", match.group(1))
            title = html.unescape(re.sub(r"[*_`~]", "", title)).strip()
            # The README opens with an HTML banner; its H1 is the title.
            if title:
                return title
        if line.startswith("```"):
            break
    human = re.sub(r"[-_]+", " ", source.stem).strip()
    return human[0].upper() + human[1:] if human else source.stem


def rel_url(from_dir, to_path):
    """URL of site path to_path (dir or file) relative to a page dir.

    Spaces in target names ("Daily log.csv") are percent-encoded here, once,
    instead of at every href/src call site.
    """
    rel = posixpath.relpath(to_path or ".", from_dir or ".")
    url = "./" if rel == "." else rel
    return quote(url, safe="/")


def git_lastmod(repo_rel):
    """Commit date of a page's source file, for sitemap <lastmod> ("": none)."""
    try:
        stamp = subprocess.run(
            ["git", "log", "-1", "--format=%cI", "--", repo_rel],
            cwd=ROOT, capture_output=True, text=True, timeout=10,
        ).stdout.strip()
    except (OSError, subprocess.TimeoutExpired):
        return ""
    return f"<lastmod>{stamp}</lastmod>" if stamp else ""


def site_asset_path(repo_rel):
    """Repo-relative file -> path under the site root."""
    parts = repo_rel.split("/")
    if parts[:2] == ["docs", "screenshots"]:
        return "/".join(["screenshots", *parts[2:]])
    if parts[:3] == ["sheetah-parallax", "docs", "screenshots"]:
        return "/".join(["parallax-screenshots", *parts[3:]])
    if parts[:2] == ["packaging", "icons"]:
        return "/".join(["assets", "icons", *parts[2:]])
    return "/".join(["assets", repo_rel])


class SiteBuilder:
    def __init__(self, out):
        self.out = Path(out)
        self.pages = page_map()
        self.page_dir_by_repo = {}  # "docs/commands.md" -> "commands"
        self.assets = {}            # repo-relative -> site path
        self.broken = []
        for source, site_dir in self.pages:
            if source is not None:
                self.page_dir_by_repo[self.repo_rel(source)] = site_dir
        # Repo entry points that land on site pages rather than files:
        # the README is the home page's predecessor, and both generated
        # gallery files are the one integrated /gallery/ page.
        self.page_dir_by_repo["README.md"] = ""
        self.page_dir_by_repo["docs/gallery.md"] = "gallery"
        self.page_dir_by_repo["docs/gallery.html"] = "gallery"

    @staticmethod
    def repo_rel(path):
        return str(Path(path).relative_to(ROOT)).replace("\\", "/")

    # -- link rewriting ----------------------------------------------------
    def rewrite_target(self, page_dir, page_source_dir, raw):
        """Map one href/src value to its site URL (or external blob)."""
        if not raw or raw.startswith(("#", "//")) or re.match(r"^[a-zA-Z][\w+.-]*:", raw):
            return raw
        parts = urlsplit(raw)
        path_part, frag = unquote(parts.path), parts.fragment
        if not path_part:
            return raw
        resolved = Path(posixpath.normpath(str(page_source_dir / path_part)))
        try:
            repo_rel = self.repo_rel(resolved)
        except ValueError:
            return f"{BLOB_BASE}/{path_part.lstrip('/').removeprefix('../')}"
        if repo_rel in self.page_dir_by_repo:
            target_dir = self.page_dir_by_repo[repo_rel]
            url = rel_url(page_dir, target_dir)
            if target_dir:
                url = url.rstrip("/") + "/"
            return url + (f"#{frag}" if frag else "")
        # Only media files become site assets; source/config files stay
        # readable in context on GitHub via the blob fallback below.
        if resolved.is_file() and resolved.suffix.lower() in ASSET_SUFFIXES:
            site_path = site_asset_path(repo_rel)
            self.assets[repo_rel] = site_path
            return rel_url(page_dir, site_path) + (f"#{frag}" if frag else "")
        if (
            not resolved.exists()
            and repo_rel.startswith(("docs/", "sheetah-parallax/"))
            and resolved.suffix in (".md", ".png", ".html")
        ):
            self.broken.append(f"{repo_rel}: link target does not exist: {raw}")
        return f"{BLOB_BASE}/{repo_rel}" + (f"#{frag}" if frag else "")

    def rewrite_links(self, page_dir, page_source, markup):
        source_dir = page_source.parent if page_source else ROOT / "docs"

        def sub(match):
            attr, url = match.group(1), match.group(2)
            return f'{attr}="{self.rewrite_target(page_dir, source_dir, url)}"'

        return re.sub(r'(href|src)="([^"]*)"', sub, markup)

    # -- heading anchors ----------------------------------------------------
    def add_heading_ids(self, markup):
        seen = {}

        def sub(match):
            level, attrs, inner = match.group(1), match.group(2), match.group(3)
            existing = re.search(r'\bid="([^"]*)"', attrs)
            text = html.unescape(re.sub(r"<[^>]*>", "", inner)).strip()
            slug = slugify(text)
            count = seen.get(slug, 0)
            seen[slug] = count + 1
            if count:
                slug = f"{slug}-{count}"
            if existing:
                attrs = re.sub(r'\bid="[^"]*"', f'id="{slug}"', attrs)
            else:
                attrs = f'{attrs} id="{slug}"'
            return f"<h{level}{attrs}>{inner}</h{level}>"

        return re.sub(r"<h([1-6])([^>]*)>(.*?)</h\1>", sub, markup, flags=re.S)

    # -- rendering ----------------------------------------------------------
    def render_markdown_page(self, source, site_dir, strip_first_h1=True):
        import markdown

        text = source.read_text(encoding="utf-8", errors="replace")
        text = strip_frontmatter(text)
        body = markdown.markdown(
            text,
            extensions=["extra"],
            output_format="html5",
        )
        # The layout supplies the page-title <h1>; drop the body's own
        # first H1 (the source title) so it is not shown twice. The
        # landing page keeps its hero <h1> and suppresses the layout's.
        if strip_first_h1:
            body = re.sub(r"<h1[^>]*>.*?</h1>\s*", "", body, count=1, flags=re.S)
        body = self.add_heading_ids(body)
        body = self.rewrite_links(site_dir, source, body)
        return page_title(source, body), body

    def site_header(self, site_dir, absolute=False):
        def url_for(target):
            if absolute:
                return SITE_URL + (f"/{target}/" if target else "/")
            url = rel_url(site_dir, target)
            return url.rstrip("/") + "/" if target else url

        def nav_link(label, target):
            if re.match(r"^[a-zA-Z][\w+.-]*:", target):
                return f'<a href="{target}">{html.escape(label)}</a>'
            return f'<a href="{url_for(target)}">{html.escape(label)}</a>'

        nav = "".join(nav_link(label, target) for label, target in NAV)
        nav += f'<a href="https://github.com/{REPO_SLUG}">GitHub</a>'
        icon = (
            f"{SITE_URL}/assets/icons/sheetah.svg"
            if absolute
            else rel_url(site_dir, "assets/icons/sheetah.svg")
        )
        # The search page renders its own focused search box; don't duplicate it.
        search = (
            ""
            if site_dir == "search"
            else (
                f'<form class="site-search" action="{url_for("search")}" method="get">'
                f'<input name="q" type="search" placeholder="Search docs…" '
                f'aria-label="Search documentation"></form>'
            )
        )
        return (
            f'<header class="site-header"><a class="brand" '
            f'href="{url_for("")}"><img src="{icon}" alt="" '
            f'width="28" height="28"> sheetah</a>\n'
            f'<nav aria-label="Site">{nav}</nav>{search}</header>'
        )

    def site_footer(self, source=None):
        edit = ""
        if source is not None:
            edit = (
                f' · <a href="{BLOB_BASE}/{self.repo_rel(source)}">Edit this page on GitHub</a>'
            )
        return (
            '<footer class="site-footer">'
            f'<p class="tagline">{html.escape(TAGLINE)}</p>'
            '<p>Generated by <code>scripts/build-site.py</code> '
            f"from the repo’s Markdown{edit} · "
            f'<a href="https://github.com/{REPO_SLUG}">github.com/{REPO_SLUG}</a></p>'
            "</footer>"
        )

    def layout(
        self, title, body, site_dir, source=None, landing=False,
        absolute=False, description=None, marketing=False,
        og_image=None, noindex=False,
    ):
        icon = (
            f"{SITE_URL}/assets/icons/sheetah.svg"
            if absolute
            else rel_url(site_dir, "assets/icons/sheetah.svg")
        )
        # The home page's display title is the site name; its document title
        # adds the settled tagline so the most-linked page carries keywords.
        # The 404 reuses site_dir "" with absolute=True; it keeps the plain
        # form (and never a canonical, which would claim the home URL).
        if title == "Sheetah" and site_dir == "" and not absolute:
            doc_title = HOME_DOC_TITLE
        elif title == "Sheetah":
            doc_title = "Sheetah"
        else:
            # "Pick the work you're doing." is the only page title that ends
            # a sentence; document titles do not carry the period.
            doc_title = f"{title.rstrip('.')} — Sheetah"
        if description is None:
            description = meta_description(body)
        path = f"{site_dir}/" if site_dir else ""
        page_title = "" if landing else f'<h1 class="page-title">{html.escape(title)}</h1>\n'
        canonical = "" if absolute else f'<link rel="canonical" href="{SITE_URL}/{path}">\n'
        robots = '<meta name="robots" content="noindex">\n' if noindex else ""
        json_ld = structured_data(site_dir, absolute, title, description)
        return f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{html.escape(doc_title)}</title>
{robots}{canonical}{social_metas(doc_title, description, path, image=og_image)}
{json_ld}<link rel="icon" href="{icon}">
<style>{CSS}</style></head><body{' class="marketing"' if marketing else ''}>
{self.site_header(site_dir, absolute=absolute)}
<main>{page_title}{body}</main>
{self.site_footer(source)}
</body></html>
"""

    def docs_index_body(self, titled):
        by_dir = {d: t for _, d, t in titled}
        # The index lives in docs/, so page links go up one level first.
        sections = []
        for heading, stems in DOC_GROUPS:
            items = "".join(
                f'<li><a href="../{d}/">{html.escape(by_dir[d])}</a></li>'
                for d in stems
                if d in by_dir
            )
            if items:
                sections.append(f"<h2>{html.escape(heading)}</h2><ul>{items}</ul>")
        return (
            "<p>User documentation for Sheetah, rendered from the Markdown "
            "in the repo. Looking for the work first? Browse the "
            '<a href="../use-cases/">use cases</a>, the '
            '<a href="../gallery/">gallery</a>, or start with '
            '<a href="../install/">installing Sheetah</a>.</p>' + "".join(sections)
        )

    @staticmethod
    def png_size(path):
        """Intrinsic size of a PNG from its IHDR chunk (no Pillow needed)."""
        try:
            with open(path, "rb") as fh:
                head = fh.read(24)
            if head[12:16] == b"IHDR":
                return int.from_bytes(head[16:20], "big"), int.from_bytes(head[20:24], "big")
        except OSError:
            pass
        return None

    def add_image_attrs(self, markup, dest_dir):
        """Give <img> tags intrinsic width/height and lazy-loading.

        Width/height attributes let the browser reserve the right box
        before the file arrives, so late images do not shift layout; the
        PNG sizes come straight from the IHDR header of the repo file
        the src URL was rewritten from. The first two body images stay
        eager (the marketing hero pair / the lead figure is the
        largest-contentful-paint candidate); everything after them loads
        lazily. Tags that already carry dimensions (the header icon) are
        left alone.
        """
        # Assets are copied into the output only after pages render, so the
        # src URL is resolved back to its repo file for the size lookup.
        asset_sources = {
            site_path: ROOT / repo_rel
            for repo_rel, site_path in self.assets.items()
        }
        eager_left = 2

        def sub(match):
            nonlocal eager_left
            tag = match.group(0)
            if "width=" in tag or "loading=" in tag:
                return tag
            src = re.search(r'src="([^"]+)"', tag)
            if not src:
                return tag
            target = Path(
                posixpath.normpath(str(dest_dir / unquote(src.group(1))))
            )
            size = None
            try:
                rel_out = str(target.relative_to(self.out))
            except ValueError:
                rel_out = ""
            if rel_out and target.suffix.lower() == ".png":
                repo_file = asset_sources.get(rel_out)
                if repo_file is not None:
                    size = self.png_size(repo_file)
            attrs = []
            if size:
                attrs.append(f'width="{size[0]}" height="{size[1]}"')
            if eager_left > 0:
                eager_left -= 1
            else:
                attrs.append('loading="lazy"')
            attrs.append('decoding="async"')
            return tag.replace("<img ", "<img " + " ".join(attrs) + " ", 1)

        return re.sub(r"<img [^>]*>", sub, markup)

    def integrated_gallery(self, gallery):
        """The one gallery page: build-gallery output in site chrome.

        Rather than publishing the markdown gallery and this app as two
        duplicate pages, /gallery/ is the filterable app itself, wearing
        the site header/footer and harmonised light/dark theme. Depth of
        /gallery/ equals docs/, so the generator's ../ and screenshots/
        prefixes shift by exactly one level.
        """
        page = gallery.render_html()
        header = self.site_header("gallery")
        page, count = re.subn(r"<header>.*?</header>", header, page, count=1, flags=re.S)
        if not count:
            self.broken.append("gallery: own <header> not found for replacement")
        footer = self.site_footer()
        page, count = re.subn(r"<footer>.*?</footer>", footer, page, count=1, flags=re.S)
        if not count:
            self.broken.append("gallery: own <footer> not found for replacement")
        # The gallery page carries its own <head>; give it the canonical the
        # site pages get from layout(), right after its <title>.
        page, count = re.subn(
            r"(</title>)",
            r'\1<link rel="canonical" href="' + SITE_URL + '/gallery/">',
            page,
            count=1,
        )
        if not count:
            self.broken.append("gallery: own <title> not found for canonical")
        # The capture-recipe deep dives live in the repo on GitHub now
        # (screenshots.md is not a site page, to avoid duplicating the
        # gallery), so detail links point at the matching GitHub anchors.
        replacements = [
            ('src="screenshots/', 'src="../screenshots/'),
            ('src="../sheetah-parallax/docs/screenshots/', 'src="../parallax-screenshots/'),
            ('href="screenshots.md#', f'href="{BLOB_BASE}/docs/screenshots.md#'),
            ('href="screenshots.md"', f'href="{BLOB_BASE}/docs/screenshots.md"'),
        ]
        for old, new in replacements:
            if old not in page:
                self.broken.append(f"gallery: expected pattern not found: {old}")
            page = page.replace(old, new)
        # The shared theme first (its :root wins by source order over the
        # gallery's dark-only palette), then the shared chrome (class
        # selectors, so stylesheet order is irrelevant), then the gallery's
        # own fit rules, which must come after build-gallery's stylesheet to
        # adjust its sticky bar.
        page = page.replace(
            "</head>",
            f"<style>{THEME_CSS}{CHROME_CSS}{GALLERY_FIT_CSS}</style></head>",
            1,
        )
        # Social/search metadata (the standalone render already carries a
        # description meta; replace it with the site-canonical set).
        page = re.sub(r'<meta name="description"[^>]*>\n?', "", page, count=1)
        metas = social_metas(
            "Sheetah gallery — every interface in one place",
            "Every Sheetah interface in one place: desktop goldens from "
            "CI, the terminal UI, and the Android shell.",
            "gallery/",
        )
        page = page.replace("</head>", metas + "\n</head>", 1)
        page = page.replace(
            "<main>",
            '<main><h1 class="page-title">Gallery</h1>'
            "<p class=\"lede\">Every Sheetah interface in one place — "
            "desktop goldens from CI, the terminal, and Android. "
            "Filter by surface or search captions.</p>",
            1,
        )
        for entry in gallery.ENTRIES:
            for name in (entry["file"], entry.get("alias")):
                if name:
                    self.assets[name] = site_asset_path(name)
        self.assets["packaging/icons/sheetah.svg"] = "assets/icons/sheetah.svg"
        return page

    # -- build + verify -----------------------------------------------------
    def build(self, gallery):
        if self.out.exists():
            shutil.rmtree(self.out)
        self.out.mkdir(parents=True)
        (self.out / ".nojekyll").write_text("", encoding="utf-8")
        (self.out / "CNAME").write_text(SITE_DOMAIN + "\n", encoding="utf-8")

        titled = []
        rendered = {}
        search_entries = []
        group_of = {
            stem: heading for heading, stems in DOC_GROUPS for stem in stems
        }
        for source, site_dir in self.pages:
            if source is None:
                continue
            kind = page_kind(site_dir)
            title, body = self.render_markdown_page(
                source, site_dir, strip_first_h1=not kind.hero
            )
            if kind is PageKind.MARKETING:
                body = f'<div class="marketing-prose">{body}</div>'
            titled.append((source, site_dir, title))
            rendered[site_dir] = (title, body, source, kind)
            headings = [
                {"text": plain_text(inner), "id": hid}
                for hid, inner in re.findall(
                    r'<h[1-6][^>]*\bid="([^"]*)"[^>]*>(.*?)</h[1-6]>', body, flags=re.S
                )
            ]
            section = group_of.get(source.stem.lower())
            if section is None:
                section = (
                    "Use cases"
                    if site_dir.startswith("use-cases")
                    else "Home"
                    if kind is PageKind.STORY
                    else "Site"
                )
            search_entries.append(
                {
                    "title": title,
                    "url": f"{site_dir}/" if site_dir else "",
                    "section": section,
                    "headings": [h["text"] for h in headings],
                    "text": plain_text(body)[:6000],
                }
            )

        # User documentation index (docs/).
        index_body = self.docs_index_body(titled)
        index_body = self.add_heading_ids(index_body)
        rendered["docs"] = ("Documentation", index_body, None, PageKind.DOC)
        search_entries.append(
            {
                "title": "Documentation",
                "url": "docs/",
                "section": "Docs",
                "headings": [],
                "text": plain_text(index_body),
            }
        )
        # Search page (client-side over search-index.json, written below).
        rendered["search"] = ("Search", SEARCH_BODY, None, PageKind.DOC)

        for site_dir, (title, body, source, kind) in rendered.items():
            dest_dir = self.out / site_dir if site_dir else self.out
            dest_dir.mkdir(parents=True, exist_ok=True)
            # Use-case pages share their own capture as the social preview
            # card instead of the generic one.
            og_image = None
            if re.fullmatch(r"use-cases/[^/]+", site_dir):
                slug = site_dir.partition("/")[2]
                og_rel = f"site/images/og/{slug}.jpg"
                if (ROOT / og_rel).is_file():
                    self.assets[og_rel] = site_asset_path(og_rel)
                    og_image = f"{SITE_URL}/{site_asset_path(og_rel)}"
            page = self.layout(
                title, body, site_dir, source, landing=kind.hero,
                marketing=kind.marketing,
                og_image=og_image,
                # The client-side search page's ?q= variants would be
                # near-duplicate URLs; keep it out of the index.
                noindex=site_dir == "search",
            )
            page = self.add_image_attrs(page, dest_dir)
            (dest_dir / "index.html").write_text(page, encoding="utf-8")

        # The gallery, integrated into the site chrome at /gallery/.
        gallery_dir = self.out / "gallery"
        gallery_dir.mkdir(parents=True, exist_ok=True)
        # build-gallery already lazy-loads the gallery's card images and the
        # cards are CSS-sized (fixed 13rem, object-fit), so it needs no
        # attribute pass.
        (gallery_dir / "index.html").write_text(
            self.integrated_gallery(gallery), encoding="utf-8"
        )
        for entry in gallery.ENTRIES:
            search_entries.append(
                {
                    "title": entry["title"],
                    "url": f"gallery/#{Path(entry['file']).stem}",
                    "section": gallery.SURFACES[entry["surface"]][1],
                    "headings": [],
                    "text": entry["caption"] + " " + entry["trigger"],
                }
            )
        (self.out / "search-index.json").write_text(
            json.dumps(search_entries, ensure_ascii=False, separators=(",", ":")),
            encoding="utf-8",
        )
        self.assets["site/social-preview.png"] = "assets/social-preview.png"

        # Custom 404 (GitHub Pages serves /404.html for unknown paths).
        # Absolute URLs throughout: the request path is arbitrary, so
        # relative links would resolve against the wrong directory.
        not_found = self.layout(
            "Page not found",
            f"<p>That page doesn't exist (any more) — it may have moved "
            f"in a site restructure.</p><ul>"
            f'<li><a href="{SITE_URL}/">Home</a></li>'
            f'<li><a href="{SITE_URL}/gallery/">Gallery</a></li>'
            f'<li><a href="{SITE_URL}/install/">Install Sheetah</a></li>'
            f'<li><a href="{SITE_URL}/docs/">Documentation</a></li></ul>'
            f'<form class="site-search" action="{SITE_URL}/search/" '
            f'method="get"><input name="q" type="search" '
            f"placeholder=\"Search docs…\" aria-label=\"Search documentation\"></form>",
            "",
            None,
            absolute=True,
            description="Page not found — Sheetah documentation, gallery, and install guides.",
        )
        (self.out / "404.html").write_text(not_found, encoding="utf-8")

        # Crawler surface: every indexable page in a sitemap (lastmod from
        # the source file's last commit), robots.txt pointing at it, the
        # search page excluded on both.
        sources = {d: src for d, (_, _, src, _) in rendered.items()}
        sitemap_dirs = [""] + sorted(
            d for d in list(rendered) + ["gallery"] if d and d != "search"
        )
        lines = [
            '<?xml version="1.0" encoding="UTF-8"?>',
            '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">',
        ]
        for d in sitemap_dirs:
            loc = f"{SITE_URL}/{d + '/' if d else ''}"
            source = (
                ROOT / "docs/gallery.md" if d == "gallery" else sources.get(d)
            )
            lastmod = git_lastmod(str(source.relative_to(ROOT))) if source else ""
            lines.append(f"<url><loc>{html.escape(loc)}</loc>{lastmod}</url>")
        lines.append("</urlset>")
        (self.out / "sitemap.xml").write_text("\n".join(lines) + "\n", encoding="utf-8")
        (self.out / "robots.txt").write_text(
            "User-agent: *\nDisallow: /search/\n\n"
            f"Sitemap: {SITE_URL}/sitemap.xml\n",
            encoding="utf-8",
        )

        # Copy referenced assets.
        for repo_rel, site_path in sorted(self.assets.items()):
            src = ROOT / repo_rel
            if not src.is_file():
                self.broken.append(f"asset listed but missing in repo: {repo_rel}")
                continue
            dest = self.out / site_path
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dest)

        problems = list(self.broken)
        problems += self.verify()
        problems += self.audit_theme()
        return problems

    def audit_theme(self):
        """The one palette and the one chrome, on every built page.

        Two failure classes from the site's history: a page shipping its
        own colour scheme (the gallery wore a dark-only palette while every
        other page was light-first), and a chrome rule referencing a
        variable the theme does not define (the gallery's nav hover pointed
        at an undefined --code).
        """
        problems = []
        expected_light = re.search(r":root\{[^}]*\}", THEME_CSS).group(0)
        expected_dark = re.search(
            r"(?<=dark\)\{):root\{[^}]*\}", THEME_CSS
        ).group(0)
        # Chrome must be theme-var driven, never a literal colour.
        for literal in re.findall(r"#[0-9a-fA-F]{3,8}\b", CHROME_CSS):
            problems.append(f"chrome rules must use theme variables, not {literal}")
        # And every variable it references must exist in both palettes.
        for name in sorted(set(re.findall(r"var\((--?[\w-]+)\)", CHROME_CSS + GALLERY_FIT_CSS))):
            for block in (expected_light, expected_dark):
                if f"{name}:" not in block:
                    problems.append(
                        f"chrome references {name}, missing from the shared theme"
                    )
        for html_file in sorted(self.out.rglob("*.html")):
            css = "".join(
                re.findall(r"<style>(.*?)</style>", html_file.read_text(encoding="utf-8"), re.S)
            )
            roots = [m.group(0) for m in re.finditer(r":root\{[^}]*\}", css)]
            if not (
                len(roots) >= 2
                and roots[-2] == expected_light
                and roots[-1] == expected_dark
            ):
                problems.append(
                    f"{html_file.relative_to(self.out)}: the shared theme is "
                    "missing or overridden by a page-local palette"
                )
            if CHROME_CSS not in css:
                problems.append(
                    f"{html_file.relative_to(self.out)}: the shared chrome "
                    "stylesheet is missing"
                )
        return problems

    def verify(self):
        problems = []
        ids_by_page = {}

        class Collector(HTMLParser):
            def __init__(self):
                super().__init__()
                self.refs = []
                self.ids = set()

            def handle_starttag(self, tag, attrs):
                attrs = dict(attrs)
                if "id" in attrs:
                    self.ids.add(attrs["id"])
                for key in ("href", "src"):
                    if key in attrs:
                        self.refs.append(attrs[key])

        pages = {}
        for html_file in sorted(self.out.rglob("*.html")):
            collector = Collector()
            collector.feed(html_file.read_text(encoding="utf-8", errors="replace"))
            pages[html_file] = collector
            ids_by_page[html_file] = collector.ids

        for html_file, collector in pages.items():
            for ref in collector.refs:
                if not ref or ref.startswith(("//", "data:")) or re.match(
                    r"^[a-zA-Z][\w+.-]*:", ref
                ):
                    continue
                parts = urlsplit(ref)
                target = html_file.parent
                if parts.path:
                    target = Path(
                        posixpath.normpath(
                            str(html_file.parent / unquote(parts.path))
                        )
                    )
                if target.is_dir():
                    target = target / "index.html"
                elif not target.suffix and (target / "index.html").is_file():
                    target = target / "index.html"
                elif target.is_dir() or not target.exists():
                    problems.append(f"{html_file.relative_to(self.out)}: broken link {ref}")
                    continue
                if parts.fragment and target.suffix == ".html":
                    if parts.fragment not in ids_by_page.get(target, set()):
                        problems.append(
                            f"{html_file.relative_to(self.out)}: broken anchor {ref}"
                        )
        return problems


# Shared site chrome: the header, nav, search, and footer rules every page
# wears. This is the ONE copy — CSS below interpolates it for site pages,
# and integrated_gallery() injects it over build-gallery's own stylesheet,
# where the class selectors outrank that stylesheet's element rules
# regardless of order. The class-scoped footer selectors matter for exactly
# that reason: an element rule could be outranked by the gallery's own
# `footer{...}`.
CHROME_CSS = """
.site-header{position:sticky;top:0;background:var(--panel);border-bottom:1px solid var(--line);display:flex;gap:1rem;align-items:center;flex-wrap:wrap;padding:.6rem 1rem;z-index:6;text-align:left}
.site-header .brand{display:flex;gap:.5rem;align-items:center;font-weight:800;font-size:1.15rem;color:var(--ink);text-decoration:none}
.site-header nav{display:flex;gap:.2rem;flex-wrap:wrap;margin-left:auto}
.site-header nav a{color:var(--ink);text-decoration:none;padding:.3rem .6rem;border-radius:.5rem}
.site-header nav a:hover{background:var(--code)}
.site-search{display:flex}
.site-search input{background:var(--panel);color:var(--ink);border:1px solid var(--line);border-radius:999px;padding:.35rem .8rem;font:inherit;min-width:9rem}
footer.site-footer{border-top:1px solid var(--line);color:var(--muted);text-align:center;padding:1.5rem 1rem;font-size:.9rem}
footer.site-footer .tagline{margin:0 0 .4rem;font-size:1.02rem;color:var(--ink)}
footer.site-footer a{color:var(--accent)}
"""

# The site's theme tokens, verbatim on every page: CSS composes them, and
# integrated_gallery() injects them over build-gallery's own stylesheet
# (a dark-only palette), so /gallery/ wears the same light/dark palette as
# every other page instead of a third colour scheme.
THEME_CSS = """
:root{color-scheme:light dark;--bg:#f6f6fa;--panel:#fff;--ink:#1e1e2e;--muted:#6c6f85;--accent:#b45a1b;--line:#dcdce6;--code:#ececf4}
@media (prefers-color-scheme:dark){:root{--bg:#181825;--panel:#1e1e2e;--ink:#cdd6f4;--muted:#a6adc8;--accent:#fab387;--line:#313244;--code:#313244}}
"""

CSS = THEME_CSS + """
*{box-sizing:border-box}body{margin:0;font-family:system-ui,-apple-system,"Segoe UI",sans-serif;background:var(--bg);color:var(--ink);line-height:1.65}
""" + CHROME_CSS + """
main{max-width:54rem;margin:0 auto;padding:1.5rem 1rem 3rem;background:transparent}
.page-title{margin-top:.2rem}
main a{color:var(--accent)}main img{max-width:100%;height:auto}
main table{display:block;overflow-x:auto;border-collapse:collapse;margin:1rem 0}
main th,main td{border:1px solid var(--line);padding:.35rem .6rem;text-align:left}
main pre{background:var(--code);padding:.8rem;border-radius:.5rem;overflow-x:auto}
main code{background:var(--code);padding:.1rem .3rem;border-radius:.3rem;font-size:.92em}
main pre code{background:none;padding:0}
main blockquote{border-left:4px solid var(--line);margin-left:0;padding-left:1rem;color:var(--muted)}
main .site-search{margin:1rem 0}
#results li{margin:.7rem 0}
.muted{color:var(--muted)}
/* Landing page (site/index.md) */
.hero{text-align:center;margin:1rem auto 2.5rem;max-width:46rem}
.hero>.eyebrow{color:var(--accent);font-weight:700;letter-spacing:.08em;text-transform:uppercase;font-size:.8rem}
.hero h1{font-size:2.4rem;line-height:1.15;margin:.4rem 0 .8rem}
.hero p{font-size:1.08rem;color:var(--muted)}
.hero img{max-width:100%;border-radius:.6rem}
.hero-cta{display:flex;gap:.6rem;justify-content:center;flex-wrap:wrap;margin:1.2rem 0 1.6rem}
.btn{display:inline-block;padding:.6rem 1.2rem;border:1px solid var(--line);border-radius:999px;text-decoration:none;color:var(--ink);background:var(--panel);font-weight:600}
.btn-primary{background:var(--accent);border-color:var(--accent);color:#fff}
@media (prefers-color-scheme:dark){.btn-primary{color:#1e1e2e}}
.feature-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(16rem,1fr));gap:1rem;margin:1rem 0 2rem}
.feature-card{background:var(--panel);border:1px solid var(--line);border-radius:.75rem;padding:1rem 1.1rem}
.feature-card h3{margin:.2rem 0 .5rem}.feature-card p{color:var(--muted);margin:.3rem 0 .7rem}
.showcase{display:grid;grid-template-columns:repeat(auto-fit,minmax(15rem,1fr));gap:1rem;margin:1rem 0}
.showcase figure{margin:0}.showcase img{border-radius:.6rem;width:100%}
.showcase figcaption{color:var(--muted);font-size:.9rem;margin-top:.35rem}
/* Marketing pages: a warm editorial layer over the shared docs chrome. */
body.marketing{
  --mk-bg:#f7f1e7;
  --mk-panel:#fffaf2;
  --mk-ink:#241d17;
  --mk-muted:#6f6257;
  --mk-accent:#b0491f;
  --mk-line:#e3d6c4;
  --mk-soft:#efe5d7;
  background:
    radial-gradient(1100px 540px at 82% -8%, rgba(176,73,31,.10), transparent 62%),
    radial-gradient(900px 480px at -8% 24%, rgba(120,90,50,.08), transparent 62%),
    var(--mk-bg);
  color:var(--mk-ink);
}
@media (prefers-color-scheme:dark){
  body.marketing{
    --mk-bg:#191512;
    --mk-panel:#221c17;
    --mk-ink:#f1e8dc;
    --mk-muted:#b9aa9a;
    --mk-accent:#e8905c;
    --mk-line:#3a3028;
    --mk-soft:#2b231d;
    background:
      radial-gradient(1100px 540px at 82% -8%, rgba(232,144,92,.10), transparent 62%),
      radial-gradient(900px 480px at -8% 24%, rgba(180,140,90,.06), transparent 62%),
      var(--mk-bg);
  }
}
body.marketing main{max-width:74rem;padding:0 1.25rem 3.5rem}
body.marketing h1,body.marketing h2,body.marketing h3,body.marketing .pull,body.marketing .story-card h3{
  font-family:"Iowan Old Style","Palatino Linotype","Book Antiqua",Palatino,Georgia,serif;
  font-weight:650;
  letter-spacing:-.015em;
}
body.marketing h2{font-size:clamp(1.75rem,3.2vw,2.5rem);line-height:1.12;margin:3.2rem 0 1rem}
body.marketing h3{font-size:1.28rem;line-height:1.25}
body.marketing p{font-size:1rem}
body.marketing .site-header{background:var(--mk-bg);border-bottom-color:var(--mk-line)}
body.marketing .site-header nav a:hover{background:var(--mk-soft)}
body.marketing .site-search input{background:var(--mk-panel);border-color:var(--mk-line);color:var(--mk-ink)}
body.marketing main a{color:var(--mk-accent)}
body.marketing .site-footer{border-top-color:var(--mk-line);color:var(--mk-muted)}
body.marketing footer.site-footer .tagline{color:var(--mk-ink)}
body.marketing .eyebrow{color:var(--mk-accent);font-weight:750;letter-spacing:.12em;text-transform:uppercase;font-size:.74rem;margin:0 0 .5rem}
body.marketing .hero{display:grid;grid-template-columns:minmax(0,1.02fr) minmax(0,.98fr);gap:clamp(1.5rem,4vw,3.4rem);align-items:center;text-align:left;max-width:none;margin:2.4rem auto 3.6rem}
body.marketing .hero h1{font-size:clamp(2.65rem,5.6vw,4.5rem);line-height:1.02;margin:.35rem 0 1.1rem;letter-spacing:-.035em;max-width:13ch}
body.marketing .hero p{font-size:1.1rem;line-height:1.6;color:var(--mk-muted);max-width:35rem}
body.marketing .hero .hero-cta{justify-content:flex-start;margin:1.3rem 0 1rem}
body.marketing .hero-note{font-size:.86rem!important;color:var(--mk-muted)!important;margin-top:.2rem}
body.marketing .hero-pair{display:grid;grid-template-columns:1fr 1fr;gap:.9rem;align-items:start}
body.marketing .hero-pair figure{margin:0;padding:.4rem;background:var(--mk-panel);border:1px solid var(--mk-line);border-radius:.6rem;box-shadow:0 22px 44px -30px rgba(40,25,10,.65)}
body.marketing .hero-pair figure:first-child{transform:rotate(-1.6deg) translateY(1.1rem)}
body.marketing .hero-pair figure:last-child{transform:rotate(1.25deg)}
body.marketing .hero-pair img{display:block;border-radius:.35rem}
body.marketing .hero-pair figcaption{padding:.45rem .2rem .15rem;font-size:.77rem;line-height:1.4;color:var(--mk-muted)}
body.marketing .hero-pair figcaption span{display:block;font-family:system-ui,sans-serif;font-size:.64rem;font-weight:750;letter-spacing:.12em;text-transform:uppercase;color:var(--mk-ink)}
body.marketing .btn{border-color:var(--mk-line);background:var(--mk-panel);color:var(--mk-ink);box-shadow:0 2px 0 rgba(70,45,20,.06)}
body.marketing .btn:hover{background:var(--mk-soft)}
body.marketing .btn-primary{background:var(--mk-accent);border-color:var(--mk-accent);color:#fff}
@media (prefers-color-scheme:dark){body.marketing .btn-primary{color:#1b1612}}
body.marketing .prose-pair{max-width:52rem;margin:0 auto}
body.marketing .prose-pair h2{margin-top:2.4rem}
body.marketing .pull{font-size:clamp(1.35rem,2.6vw,1.8rem);line-height:1.3;margin:1.6rem 0 0;padding-left:1.1rem;border-left:3px solid var(--mk-accent);color:var(--mk-ink)}
body.marketing .story-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(16rem,1fr));gap:1.15rem;margin:1.4rem 0 2rem}
body.marketing .story-card{display:block;padding:.6rem .6rem 1rem;background:var(--mk-panel);border:1px solid var(--mk-line);border-radius:.75rem;text-decoration:none;color:var(--mk-ink);box-shadow:0 10px 28px -24px rgba(50,30,10,.55);transition:transform .16s ease,box-shadow .16s ease}
body.marketing .story-card:hover{transform:translateY(-4px);box-shadow:0 20px 38px -26px rgba(50,30,10,.6)}
body.marketing .story-card img{display:block;width:100%;aspect-ratio:17/10;object-fit:cover;object-position:top left;border:1px solid var(--mk-line);border-radius:.45rem;background:#1e1e2e}
body.marketing .story-card .kicker{margin:.75rem .45rem .05rem;color:var(--mk-accent);font-size:.68rem;font-weight:750;letter-spacing:.11em;text-transform:uppercase}
body.marketing .story-card h3{margin:.1rem .45rem .45rem;font-size:1.32rem}
body.marketing .story-card p{margin:.25rem .45rem;color:var(--mk-muted);font-size:.93rem;line-height:1.55}
body.marketing .story-card .case-split{margin-top:.7rem;padding-top:.55rem;border-top:1px solid var(--mk-line);font-size:.78rem}
body.marketing .story-card .case-split strong{color:var(--mk-ink)}
body.marketing .story-card .card-more{margin:.7rem .45rem 0}
body.marketing .story-card > p:first-child{margin:0}
body.marketing .story-card h3 a{color:inherit;text-decoration:none}
body.marketing .story-card .card-more a{font-weight:650;text-decoration:none}
body.marketing .halves,body.marketing .today-next{display:grid;grid-template-columns:1fr 1fr;gap:1.1rem;margin:1.3rem 0 2rem}
body.marketing .half,body.marketing .today,body.marketing .next{background:var(--mk-panel);border:1px solid var(--mk-line);border-radius:.75rem;padding:1.1rem 1.25rem}
body.marketing .next{background:transparent;border-style:dashed}
body.marketing .half h3,body.marketing .today h3,body.marketing .next h3{margin:.15rem 0 .55rem}
body.marketing .half ul,body.marketing .today ul,body.marketing .next ul{padding-left:1.1rem;margin:.4rem 0 0}
body.marketing .half li,body.marketing .today li,body.marketing .next li{margin:.3rem 0;color:var(--mk-muted)}
body.marketing .label{margin:0;color:var(--mk-accent);font-size:.68rem;font-weight:750;letter-spacing:.12em;text-transform:uppercase}
body.marketing .lanes{display:grid;grid-template-columns:1fr 1fr;gap:1.3rem 1.6rem;margin:1.2rem 0 2rem}
body.marketing .lane{border-top:2px solid var(--mk-accent);padding:.75rem .1rem 0}
body.marketing .lane h3{margin:.2rem 0 .45rem}
body.marketing .lane p{margin:0;color:var(--mk-muted);font-size:.95rem}
body.marketing .status-band{display:grid;grid-template-columns:1fr 1fr;gap:1.2rem;margin:1.2rem 0 1rem;padding:1.2rem 1.4rem;background:var(--mk-soft);border:1px solid var(--mk-line);border-radius:.8rem}
body.marketing .status-band p{margin:.35rem 0 0;color:var(--mk-muted);font-size:.95rem}
body.marketing .center{text-align:center;margin:1.5rem 0}
body.marketing .story-hero{max-width:54rem;margin:2.2rem auto 2.2rem}
body.marketing .story-hero h1{font-size:clamp(2.5rem,5vw,3.7rem);line-height:1.03;margin:.35rem 0 1rem;letter-spacing:-.03em}
body.marketing .story-hero p{color:var(--mk-muted);font-size:1.08rem;max-width:44rem}
body.marketing .story-hero .hero-cta{justify-content:flex-start;margin:1.3rem 0 1rem}
body.marketing .story-media{display:grid;grid-template-columns:1fr 1fr;gap:1rem;margin:1rem auto 2.6rem;max-width:66rem}
body.marketing .story-media figure{margin:0;padding:.4rem;background:var(--mk-panel);border:1px solid var(--mk-line);border-radius:.6rem;box-shadow:0 18px 40px -32px rgba(40,25,10,.6)}
body.marketing .story-media img{display:block;border-radius:.35rem}
body.marketing .story-media figcaption{padding:.5rem .25rem .15rem;color:var(--mk-muted);font-size:.82rem;line-height:1.45}
body.marketing .story-media figcaption span{display:block;font-family:system-ui,sans-serif;font-size:.64rem;font-weight:750;letter-spacing:.12em;text-transform:uppercase;color:var(--mk-ink)}
body.marketing .persona{max-width:54rem;margin:2.2rem auto;padding:1.2rem 1.5rem 1.4rem;background:var(--mk-soft);border:1px solid var(--mk-line);border-radius:.8rem}
body.marketing .persona h2{margin:.2rem 0 .8rem}
body.marketing .stories{padding-left:1.35rem;margin:.4rem 0 0}
body.marketing .stories li{margin:.65rem 0;color:var(--mk-ink)}
body.marketing .closing{max-width:54rem;margin:2.5rem auto 0}
body.marketing .story-nav{display:flex;justify-content:space-between;gap:1rem;margin-top:2.2rem;padding-top:1rem;border-top:1px solid var(--mk-line);font-size:.92rem}
body.marketing .muted{color:var(--mk-muted)}
body.marketing .marketing-prose{max-width:52rem;margin:0 auto}
body.marketing main > .page-title{font-size:clamp(2.4rem,5vw,3.6rem);line-height:1.04;margin:2.2rem auto 1rem;max-width:52rem;letter-spacing:-.03em}
body.marketing .marketing-prose > p:first-child{font-size:1.1rem;color:var(--mk-muted)}
@media (max-width:900px){
  body.marketing .hero{grid-template-columns:1fr;gap:1.6rem}
  body.marketing .hero h1{max-width:16ch}
  body.marketing .story-media,body.marketing .halves,body.marketing .status-band,body.marketing .today-next,body.marketing .lanes{grid-template-columns:1fr}
}
@media (max-width:700px){
  body.marketing .site-search{display:none}
  body.marketing .site-header{gap:.35rem}
  body.marketing .site-header nav a{padding:.28rem .45rem;font-size:.92rem}
}
@media (max-width:620px){
  body.marketing .hero-pair{grid-template-columns:1fr;gap:1rem}
  body.marketing .hero-pair figure:first-child,body.marketing .hero-pair figure:last-child{transform:none}
  body.marketing .story-nav{flex-direction:column}
}
@media print{.site-header{display:none}main{max-width:none}}
"""

# Gallery-only fit rules: build-gallery's own stylesheet positions its
# sticky filter bar (.controls) and lede for a page without the site
# header; these two adjustments clear the header CHROME_CSS adds. The
# chrome itself is NOT repeated here — /gallery/ injects CHROME_CSS, the
# same stylesheet every other page interpolates, so the two can never
# drift apart.
GALLERY_FIT_CSS = """
.controls{top:3.25rem}
.lede{color:var(--muted);max-width:48rem}
"""

SEARCH_JS = """
const input=document.getElementById('site-search-input');
const box=document.getElementById('results');
input.value=new URLSearchParams(location.search).get('q')||'';
function esc(s){return s.replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));}
let INDEX=[];
function render(){
  const raw=input.value.trim().toLowerCase();
  if(!raw){box.innerHTML='<p>Try a feature, shortcut, or setting — e.g. “formula”, “sort”, or “CSV”.</p>';return;}
  const terms=raw.split(/\\s+/);
  const scored=INDEX.map(e=>{
    let s=0;const t=e.title.toLowerCase(),h=e.headings.join(' ').toLowerCase(),x=e.text.toLowerCase();
    for(const term of terms){
      if(t.includes(term))s+=10;
      if(h.includes(term))s+=5;
      let i=0,c=0;while(c<5&&(i=x.indexOf(term,i))!==-1){s+=2;i+=term.length;c++;}
    }
    return {e,s};
  }).filter(r=>r.s>0).sort((a,b)=>b.s-a.s).slice(0,25);
  if(!scored.length){box.innerHTML='<p>No matches — try fewer or different words.</p>';return;}
  box.innerHTML='<ul>'+scored.map(({e})=>{
    const x=e.text;let idx=-1;
    for(const term of terms){idx=x.toLowerCase().indexOf(term);if(idx>=0)break;}
    const snip=idx>=0?('…'+esc(x.slice(Math.max(0,idx-70),idx+130))+'…'):esc(x.slice(0,200));
    return '<li><a href="../'+esc(e.url)+'">'+esc(e.title)+'</a> <span class="muted">('+esc(e.section)+')</span><br><span class="muted">'+snip+'</span></li>';
  }).join('')+'</ul>';
}
fetch('../search-index.json').then(r=>r.json()).then(d=>{INDEX=d;render();})
  .catch(()=>{box.textContent='Search index failed to load.';});
input.addEventListener('input',render);
"""

SEARCH_BODY = (
    "<p>Search the documentation and gallery. Results update as you type.</p>"
    '<form class="site-search" action="../search/" method="get">'
    '<input id="site-search-input" name="q" type="search" '
    'placeholder="Search docs…" aria-label="Search documentation" autofocus></form>'
    '<div id="results" aria-live="polite"><noscript>'
    "Search needs JavaScript (the index itself is a static file)."
    "</noscript></div><script>" + SEARCH_JS + "</script>"
)


def load_gallery_module():
    spec = importlib.util.spec_from_file_location(
        "build_gallery", ROOT / "scripts" / "build-gallery.py"
    )
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", default="_site", help="output directory")
    args = parser.parse_args(argv)

    try:
        import markdown  # noqa: F401
    except ImportError:
        print(
            "build-site: the Markdown package is required "
            "(pip install Markdown==3.11.4); see .github/workflows/pages.yml",
            file=sys.stderr,
        )
        return 2

    gallery = load_gallery_module()
    problems = gallery.validate()
    if problems:
        for problem in problems:
            print(f"build-site: gallery manifest: {problem}", file=sys.stderr)
        return 1

    out = Path(args.out)
    if not out.is_absolute():
        out = ROOT / out
    builder = SiteBuilder(out)
    problems = builder.build(gallery)
    if problems:
        for problem in problems:
            print(f"build-site: {problem}", file=sys.stderr)
        return 1
    count = sum(1 for _ in builder.out.rglob("index.html"))
    print(f"build-site: wrote {count} pages + {len(builder.assets)} assets to {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
