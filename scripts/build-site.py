#!/usr/bin/env python3
"""Build the Sheetah GitHub Pages site into _site/ (or --out DIR).

Renders the root README.md as the home page and every docs/*.md as a page
with shared navigation, rewrites relative links/images to their site
locations (links to non-documentation repo files go to the matching
github.com blob), copies referenced screenshots/icons, and includes the
standalone filterable gallery (scripts/build-gallery.py) at gallery-app/.

After writing, the builder verifies every internal link, image, and
#anchor in the output resolves; it exits nonzero listing broken ones, so
CI fails rather than publishing a broken docs site. Heading ids use the
same GitHub-style slugs as scripts/check_links.py, so intra-doc anchors
keep working.

Requires the Markdown PyPI package (pip install Markdown==3.11.4; the
pages workflow installs it). Usage:

  python3 scripts/build-site.py [--out DIR]
"""

import argparse
import html
import importlib.util
import posixpath
import re
import shutil
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parent.parent
REPO_SLUG = "compilersEllie/sheetah"
# Custom domain configured for this repo's Pages site (also set in the
# repo's Pages settings; writing it into _site/CNAME keeps the deploy
# self-describing). compilersellie.github.io/sheetah redirects here.
SITE_DOMAIN = "blog.mimir.systems"
BLOB_BASE = f"https://github.com/{REPO_SLUG}/blob/main"

# Pages rendered from Markdown: repo-relative source -> site directory
# ("" is the site root). docs/screenshots.md lands in screenshots/, which
# also holds the screenshot PNGs; index.html and the PNGs coexist there.
def page_map():
    pages = [
        (ROOT / "README.md", ""),
        (ROOT / "CHANGELOG.md", "changelog"),
    ]
    for md in sorted((ROOT / "docs").glob("*.md")):
        pages.append((md, md.stem))
    pages.append((None, "docs"))          # generated documentation index
    pages.append((None, "gallery-app"))   # generated standalone gallery
    return pages


ASSET_SUFFIXES = {".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico"}

NAV = [
    ("Home", ""),
    ("Gallery", "gallery"),
    ("Gallery app", "gallery-app"),
    ("Screenshots", "screenshots"),
    ("Feature status", "feature_status"),
    ("Commands", "commands"),
    ("Settings", "settings"),
    ("All docs", "docs"),
]

# Curated "start here" entries for the generated docs index.
START_HERE = [
    "gallery", "feature_status", "current_state", "screenshots",
    "commands", "settings", "search", "spreadsheet_mvp", "multi_table",
    "auto_schema", "notes_pkm_roadmap", "table_roadmap", "release",
]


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
    text = source.read_text(encoding="utf-8", errors="replace")
    for line in text.splitlines():
        match = re.match(r"#\s+(.*\S)\s*#*$", line)
        if match:
            title = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", match.group(1))
            title = re.sub(r"[*_`~]", "", title).strip()
            # The README opens with an HTML banner; its H1 is the title.
            if title:
                return title
        if line.startswith("```"):
            break
    human = re.sub(r"[-_]+", " ", source.stem).strip()
    return human[0].upper() + human[1:] if human else source.stem


def rel_url(from_dir, to_path):
    """URL of site path to_path (dir or file) relative to a page dir."""
    rel = posixpath.relpath(to_path or ".", from_dir or ".")
    return "./" if rel == "." else rel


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
        # The standalone gallery's own path (docs/gallery.html in repo).
        self.page_dir_by_repo["docs/gallery.html"] = "gallery-app"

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
    def render_markdown_page(self, source, site_dir):
        import markdown

        text = source.read_text(encoding="utf-8", errors="replace")
        text = strip_frontmatter(text)
        body = markdown.markdown(
            text,
            extensions=["extra"],
            output_format="html5",
        )
        # The layout supplies the page-title <h1>; drop the body's own
        # first H1 (the source title) so it is not shown twice.
        body = re.sub(r"<h1[^>]*>.*?</h1>\s*", "", body, count=1, flags=re.S)
        body = self.add_heading_ids(body)
        body = self.rewrite_links(site_dir, source, body)
        return page_title(source, body), body

    def layout(self, title, body, site_dir, source=None):
        def nav_link(label, target):
            if re.match(r"^[a-zA-Z][\w+.-]*:", target):
                return f'<a href="{target}">{html.escape(label)}</a>'
            url = rel_url(site_dir, target)
            if target:
                url = url.rstrip("/") + "/"
            return f'<a href="{url}">{html.escape(label)}</a>'

        nav = "".join(nav_link(label, target) for label, target in NAV)
        nav += f'<a href="https://github.com/{REPO_SLUG}">GitHub</a>'
        # Home page's title is already the site name; don't duplicate it.
        doc_title = "Sheetah" if title == "Sheetah" else f"{title} — Sheetah"
        icon = rel_url(site_dir, "assets/icons/sheetah.svg")
        edit = ""
        if source is not None:
            edit = (
                f' · <a href="{BLOB_BASE}/{self.repo_rel(source)}">Edit this page on GitHub</a>'
            )
        return f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{html.escape(doc_title)}</title>
<link rel="icon" href="{icon}">
<style>{CSS}</style></head><body>
<header class="site-header"><a class="brand" href="{rel_url(site_dir, '')}"><img src="{icon}" alt="" width="28" height="28"> Sheetah</a>
<nav aria-label="Site">{nav}</nav></header>
<main><h1 class="page-title">{html.escape(title)}</h1>
{body}</main>
<footer>Generated by <code>scripts/build-site.py</code> from the repo’s Markdown{edit} ·
<a href="https://github.com/{REPO_SLUG}">github.com/{REPO_SLUG}</a></footer>
</body></html>
"""

    def docs_index_body(self, titled):
        by_dir = {d: t for _, d, t in titled}
        # The index lives in docs/, so page links go up one level first.
        start_items = "".join(
            f'<li><a href="../{d}/">{html.escape(by_dir[d])}</a></li>'
            for d in START_HERE
            if d in by_dir
        )
        all_items = "".join(
            f'<li><a href="../{d}/"><code>{d}</code> — {html.escape(t)}</a></li>'
            for _, d, t in sorted(titled, key=lambda x: x[1])
            if d and d != "docs"
        )
        return (
            "<p>Every rendered page on this site, generated from the "
            "Markdown in the repo root and <code>docs/</code>. The "
            "standalone filterable gallery is at "
            '<a href="../gallery-app/">gallery-app/</a>.</p>'
            "<h2>Start here</h2><ul>" + start_items + "</ul>"
            "<h2>All documentation</h2><ul>" + all_items + "</ul>"
        )

    def standalone_gallery(self, gallery):
        page = gallery.render_html()
        # This page lives at gallery-app/, one level below the site root,
        # while the generator emits paths relative to docs/.
        replacements = [
            ('src="../packaging/icons/sheetah.svg"', 'src="../assets/icons/sheetah.svg"'),
            ('src="screenshots/', 'src="../screenshots/'),
            ('src="../sheetah-parallax/docs/screenshots/', 'src="../parallax-screenshots/'),
            ('href="screenshots.md#', 'href="../screenshots/#'),
            ('href="screenshots.md"', 'href="../screenshots/"'),
            ('href="../README.md"', 'href="../"'),
            ('href="gallery.md"', 'href="../gallery/"'),
        ]
        for old, new in replacements:
            if old not in page:
                self.broken.append(f"gallery-app: expected pattern not found: {old}")
            page = page.replace(old, new)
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
        for source, site_dir in self.pages:
            if source is None:
                continue
            title, body = self.render_markdown_page(source, site_dir)
            titled.append((source, site_dir, title))
            rendered[site_dir] = (title, body, source)

        # Documentation index (docs/).
        index_body = self.docs_index_body(titled)
        index_body = self.add_heading_ids(index_body)
        rendered["docs"] = ("Documentation index", index_body, None)

        for site_dir, (title, body, source) in rendered.items():
            dest_dir = self.out / site_dir if site_dir else self.out
            dest_dir.mkdir(parents=True, exist_ok=True)
            page = self.layout(title, body, site_dir, source)
            (dest_dir / "index.html").write_text(page, encoding="utf-8")

        # Standalone gallery app.
        app_dir = self.out / "gallery-app"
        app_dir.mkdir(parents=True, exist_ok=True)
        (app_dir / "index.html").write_text(
            self.standalone_gallery(gallery), encoding="utf-8"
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


CSS = """
:root{color-scheme:light dark;--bg:#f6f6fa;--panel:#fff;--ink:#1e1e2e;--muted:#6c6f85;--accent:#b45a1b;--line:#dcdce6;--code:#ececf4}
@media (prefers-color-scheme:dark){:root{--bg:#181825;--panel:#1e1e2e;--ink:#cdd6f4;--muted:#a6adc8;--accent:#fab387;--line:#313244;--code:#313244}}
*{box-sizing:border-box}body{margin:0;font-family:system-ui,-apple-system,"Segoe UI",sans-serif;background:var(--bg);color:var(--ink);line-height:1.65}
.site-header{position:sticky;top:0;background:var(--panel);border-bottom:1px solid var(--line);display:flex;gap:1rem;align-items:center;flex-wrap:wrap;padding:.6rem 1rem;z-index:5}
.site-header .brand{display:flex;gap:.5rem;align-items:center;font-weight:800;font-size:1.15rem;color:var(--ink);text-decoration:none}
.site-header nav{display:flex;gap:.2rem;flex-wrap:wrap;margin-left:auto}
.site-header nav a{color:var(--ink);text-decoration:none;padding:.3rem .6rem;border-radius:.5rem}
.site-header nav a:hover{background:var(--code)}
main{max-width:54rem;margin:0 auto;padding:1.5rem 1rem 3rem;background:transparent}
.page-title{margin-top:.2rem}
main a{color:var(--accent)}main img{max-width:100%;height:auto}
main table{display:block;overflow-x:auto;border-collapse:collapse;margin:1rem 0}
main th,main td{border:1px solid var(--line);padding:.35rem .6rem;text-align:left}
main pre{background:var(--code);padding:.8rem;border-radius:.5rem;overflow-x:auto}
main code{background:var(--code);padding:.1rem .3rem;border-radius:.3rem;font-size:.92em}
main pre code{background:none;padding:0}
main blockquote{border-left:4px solid var(--line);margin-left:0;padding-left:1rem;color:var(--muted)}
footer{border-top:1px solid var(--line);color:var(--muted);text-align:center;padding:1.5rem 1rem;font-size:.9rem}
footer a{color:var(--accent)}
@media print{.site-header{display:none}main{max-width:none}}
"""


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
