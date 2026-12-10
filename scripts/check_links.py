#!/usr/bin/env python3
"""Check that relative links in Markdown files point at files that exist.

Scans Markdown files under the repository root (or ROOT if given), extracts
inline links/images and HTML href/src attributes, and verifies that every
relative target exists on disk. Targets with a `#anchor` are also checked
against the target file's headings (GitHub-style slugs), including
anchor-only links to the same file.

External URLs (any scheme, protocol-relative), fenced code blocks, and
inline code spans are ignored.

Usage: scripts/check_links.py [ROOT]

Exit status: 0 when every relative link resolves, 1 otherwise.
"""

import os
import re
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

SKIP_DIRS = {".git", "target", "node_modules", "dist"}
MD_SUFFIXES = {".md", ".markdown"}

# [text](target), [text](<target with spaces>), [text](target "title")
INLINE_LINK = re.compile(r"!?\[[^\]]*\]\(\s*(<[^>]+>|[^\s)]+)(?:\s+\"[^\"]*\")?\s*\)")
# [label]: target   (reference-link definitions; footnote labels [^x] excluded)
REF_DEF = re.compile(r"^\s{0,3}\[([^\]^][^\]]*)\]:\s*(<[^>]+>|\S+)")
HTML_ATTR = re.compile(r"""(?:href|src)\s*=\s*(?:"([^"]+)"|'([^']+)')""")
SCHEME = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")
FENCE = re.compile(r"^(\s{0,3})(`{3,}|~{3,})")
INLINE_CODE = re.compile(r"(`+)(.+?)\1")
ATX_HEADING = re.compile(r"^#{1,6}\s+(.*\S)\s*#*\s*$")
SETEXT_1 = re.compile(r"^=+\s*$")
SETEXT_2 = re.compile(r"^-+\s*$")


def slugify(heading):
    """GitHub-style anchor slug for a heading's raw Markdown text."""
    text = re.sub(r"</?[a-zA-Z][^>]*>", "", heading)  # strip HTML tags
    text = re.sub(r"!\[([^\]]*)\]\([^)]*\)", r"\1", text)  # images -> alt text
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)  # links -> link text
    text = text.replace("`", "")
    text = re.sub(r"[*_~]", "", text)
    text = text.lower()
    text = re.sub(r"[^\w\s-]", "", text, flags=re.UNICODE)
    return text.strip().replace(" ", "-")


def heading_anchors(path):
    """Anchor slugs for every heading in a Markdown file, with -1/-2 dedupe."""
    anchors = set()
    seen = {}
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return anchors
    in_fence = False
    prev_text = None
    for line in lines:
        if FENCE.match(line):
            in_fence = not in_fence
            prev_text = None
            continue
        if in_fence:
            continue
        heading = None
        match = ATX_HEADING.match(line)
        if match:
            heading = match.group(1)
        elif prev_text and (SETEXT_1.match(line) or SETEXT_2.match(line)):
            heading = prev_text
        if heading is not None:
            slug = slugify(heading)
            if slug in seen:
                seen[slug] += 1
                slug = f"{slug}-{seen[slug]}"
            else:
                seen[slug] = 0
            anchors.add(slug)
        prev_text = line.strip() if line.strip() and not ATX_HEADING.match(line) else None
    return anchors


def is_external(target):
    return target.startswith("//") or bool(SCHEME.match(target))


def iter_markdown_files(root):
    for path in sorted(root.rglob("*")):
        if any(part in SKIP_DIRS for part in path.relative_to(root).parts):
            continue
        if path.is_file() and path.suffix.lower() in MD_SUFFIXES:
            yield path


def extract_targets(lines):
    """Yield (lineno, raw_target) for links outside fenced code blocks."""
    in_fence = False
    for lineno, line in enumerate(lines, 1):
        if FENCE.match(line):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        cleaned = INLINE_CODE.sub("", line)
        for match in INLINE_LINK.finditer(cleaned):
            yield lineno, match.group(1)
        ref = REF_DEF.match(cleaned)
        if ref:
            yield lineno, ref.group(2)
        for match in HTML_ATTR.finditer(cleaned):
            yield lineno, match.group(1) or match.group(2)


def main(argv):
    if len(argv) > 1 and argv[1] in ("-h", "--help"):
        print(__doc__.strip())
        return 0
    if len(argv) > 2:
        print("error: expected at most one ROOT argument", file=sys.stderr)
        return 2
    if len(argv) == 2:
        root = Path(argv[1]).resolve()
    else:
        root = Path(__file__).resolve().parent.parent
    if not root.is_dir():
        print(f"error: not a directory: {root}", file=sys.stderr)
        return 2

    anchor_cache = {}
    problems = []
    checked = 0

    def anchors_for(path):
        if path not in anchor_cache:
            anchor_cache[path] = heading_anchors(path)
        return anchor_cache[path]

    for md_path in iter_markdown_files(root):
        lines = md_path.read_text(encoding="utf-8", errors="replace").splitlines()
        rel = md_path.relative_to(root)
        for lineno, raw in extract_targets(lines):
            target = raw.strip()
            if target.startswith("<") and target.endswith(">"):
                target = target[1:-1].strip()
            if not target or is_external(target):
                continue
            checked += 1
            parts = urlsplit(target)
            anchor = unquote(parts.fragment) if parts.fragment else ""
            anchor = anchor.lower() if anchor else ""
            path_part = unquote(parts.path)
            if not path_part:
                dest = md_path
            elif path_part.startswith("/"):
                dest = root / path_part.lstrip("/")
            else:
                dest = md_path.parent / path_part
            # Normalise `..` segments without requiring the path to exist.
            dest = Path(os.path.normpath(dest))
            if not dest.exists():
                problems.append((rel, lineno, raw, "missing file"))
                continue
            if anchor and dest.suffix.lower() in MD_SUFFIXES and dest.is_file():
                if anchor not in anchors_for(dest):
                    problems.append(
                        (rel, lineno, raw, f"missing anchor #{anchor} in {dest.name}")
                    )

    for rel, lineno, raw, reason in problems:
        print(f"{rel}:{lineno}: {raw} ({reason})")
    print(f"check_links: checked {checked} relative links, {len(problems)} broken")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
