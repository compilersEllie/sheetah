#!/usr/bin/env python3
"""Inject Android launcher/store metadata into cargo-parallax's generated
Android project (which rewrites its manifest every run) + render extra
launcher icons.

Source of truth: sheetah-parallax/android-metadata.json
Usage: python3 scripts/patch_android_metadata.py --project <gen> --metadata <json>
"""
from __future__ import annotations

import argparse
import json
import re
import shutil
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr

DENSITIES = {
    "mipmap-mdpi": 48,
    "mipmap-hdpi": 72,
    "mipmap-xhdpi": 96,
    "mipmap-xxhdpi": 144,
    "mipmap-xxxhdpi": 192,
}


def xml_escape(value) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    return escape(str(value), {'"': "&quot;"})


def attr(name: str, value) -> str:
    return f"android:{name}={quoteattr(str(value).lower() if isinstance(value, bool) else str(value))}"


def add_application_attrs(manifest: str, attrs: dict) -> str:
    match = re.search(r"<application\s+([^>]*)>", manifest, re.DOTALL)
    if not match:
        raise SystemExit("no <application> in generated AndroidManifest.xml")
    body = match.group(1)
    additions = []
    for key, value in attrs.items():
        full = f"android:{key}"
        if re.search(rf"\b{re.escape(full)}\s*=", body):
            continue
        additions.append(attr(key, value))
    if not additions:
        return manifest
    injected = body + "\n        " + "\n        ".join(additions)
    return manifest[: match.start(1)] + injected + manifest[match.end(1) :]


def add_activity_attrs(manifest: str, attrs: dict, activity_name: str) -> str:
    pattern = re.compile(
        r'(<activity\b[^>]*android:name="' + re.escape(activity_name) + r'"[^>]*>)',
        re.DOTALL,
    )
    match = pattern.search(manifest)
    if not match:
        raise SystemExit("launcher activity not found in generated AndroidManifest.xml")
    tag = match.group(1)
    additions = []
    for key, value in attrs.items():
        full = f"android:{key}"
        if re.search(rf"\b{re.escape(full)}\s*=", tag):
            continue
        additions.append(attr(key, value))
    if not additions:
        return manifest
    injected = tag[:-1].rstrip() + "\n            " + "\n            ".join(additions) + ">"
    return manifest[: match.start(1)] + injected + manifest[match.end(1) :]


def add_permissions(manifest: str, permissions: list) -> str:
    existing = set(re.findall(r'<uses-permission[^>]*android:name="([^"]+)"', manifest))
    rows = []
    for perm in permissions:
        if isinstance(perm, str):
            perm = {"name": perm}
        name = perm["name"]
        if name in existing:
            continue
        extra = ""
        if "maxSdkVersion" in perm:
            extra += " " + attr("maxSdkVersion", perm["maxSdkVersion"])
        rows.append(f'    <uses-permission android:name="{escape(name)}"{extra} />')
    if not rows:
        return manifest
    block = "\n".join(rows) + "\n"
    app = re.search(r"\n\s*<application\s", manifest)
    if not app:
        raise SystemExit("no <application> in generated AndroidManifest.xml")
    return manifest[: app.start()] + "\n" + block + manifest[app.start() :]


def patch_monochrome(res_dir: Path, drawable_ref: str) -> None:
    adaptive = res_dir / "mipmap-anydpi-v26" / "ic_launcher.xml"
    if not adaptive.exists():
        return
    text = adaptive.read_text()
    if "<monochrome" in text:
        return
    # drawable_ref like @mipmap/ic_launcher_monochrome
    closing = "</adaptive-icon>"
    mono = f'    <monochrome android:drawable="{escape(drawable_ref)}" />\n'
    text = text.replace(closing, mono + closing)
    adaptive.write_text(text)


def render_round_and_monochrome(res_dir: Path) -> None:
    try:
        from PIL import Image, ImageDraw
    except Exception as e:  # pragma: no cover - environment without Pillow
        print(f"Pillow unavailable; skipping generated round/monochrome icons: {e}")
        return
    for density in DENSITIES:
        src_dir = res_dir / density
        if not src_dir.is_dir():
            continue
        launcher = src_dir / "ic_launcher.png"
        if launcher.exists():
            im = Image.open(launcher).convert("RGBA")
            size = im.size[0]
            mask = Image.new("L", (size, size), 0)
            draw = ImageDraw.Draw(mask)
            draw.ellipse((0, 0, size - 1, size - 1), fill=255)
            out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
            out.paste(im, (0, 0), mask)
            out.save(src_dir / "ic_launcher_round.png")
        foreground = src_dir / "ic_launcher_foreground.png"
        if foreground.exists():
            im = Image.open(foreground).convert("RGBA")
            pixels = im.load()
            w, h = im.size
            for y in range(h):
                for x in range(w):
                    r, g, b, a = pixels[x, y]
                    if a > 8:
                        pixels[x, y] = (255, 255, 255, a)
                    else:
                        pixels[x, y] = (0, 0, 0, 0)
            im.save(src_dir / "ic_launcher_monochrome.png")


def write_strings(res_dir: Path, strings: dict) -> None:
    values = res_dir / "values"
    values.mkdir(parents=True, exist_ok=True)
    out = ['<?xml version="1.0" encoding="utf-8"?>', "<resources>"]
    for key, value in strings.items():
        out.append(f"    <string name=\"{escape(key)}\">{escape(str(value))}</string>")
    out.append("</resources>")
    (values / "strings.xml").write_text("\n".join(out) + "\n")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--project", required=True, type=Path)
    parser.add_argument("--metadata", required=True, type=Path)
    args = parser.parse_args()

    project = args.project
    meta = json.loads(args.metadata.read_text())
    manifest_path = project / "src" / "main" / "AndroidManifest.xml"
    res_dir = project / "src" / "main" / "res"

    render_round_and_monochrome(res_dir)
    patch_monochrome(res_dir, meta.get("monochrome_drawable", "@mipmap/ic_launcher_monochrome"))

    manifest = manifest_path.read_text()
    app_attrs = dict(meta.get("application_attributes", {}))
    app_attrs.setdefault("roundIcon", "@mipmap/ic_launcher_round")
    app_attrs.setdefault("appCategory", "productivity")
    app_attrs.setdefault("description", "@string/app_description")
    app_attrs.setdefault("allowBackup", meta.get("allow_backup", True))
    app_attrs.setdefault("usesCleartextTraffic", meta.get("uses_cleartext_traffic", False))
    app_attrs.setdefault("resizeableActivity", meta.get("resizeable_activity", True))
    manifest = add_application_attrs(manifest, app_attrs)

    activity_attrs = meta.get("activity_attributes", {})
    if meta.get("screen_orientation"):
        activity_attrs.setdefault("screenOrientation", meta["screen_orientation"])
    if activity_attrs:
        manifest = add_activity_attrs(
            manifest, activity_attrs, "io.github.xuckless.parallax.ParallaxActivity"
        )

    permissions = meta.get("permissions", [])
    manifest = add_permissions(manifest, permissions)
    manifest_path.write_text(manifest)

    strings = meta.get("strings", {})
    strings.setdefault("app_description", meta.get("description", "Sheetah"))
    write_strings(res_dir, strings)

    listing = meta.get("store_listing", {})
    if listing:
        listing_dir = project / "store-listing"
        listing_dir.mkdir(exist_ok=True)
        (listing_dir / "listing.json").write_text(json.dumps(listing, indent=2) + "\n")
        if "short_description" in listing:
            (listing_dir / "short-description.txt").write_text(listing["short_description"].strip() + "\n")
        if "long_description" in listing:
            (listing_dir / "long-description.txt").write_text(listing["long_description"].strip() + "\n")

    print(f"patched Android metadata in {project}")


if __name__ == "__main__":
    main()
