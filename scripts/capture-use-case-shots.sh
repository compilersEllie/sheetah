#!/usr/bin/env bash
set -euo pipefail

# Capture the two seeded marketing screenshots per use case: the table half
# (the GPUI grid on an imported starter CSV) and the notebook half (the GPUI
# notes view on the matching sample vault). The fixture CSVs and notes live
# beside the use-case pages in site/use-cases/<slug>/; the PNGs are written to
# site/images/use-cases/ and are referenced by those pages.
#
# These are manual captures, not CI goldens: the data is fixture content, not
# a prepared UI state, so the golden test would only pin the sample data.

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)
cd "$workspace_root"

usage() {
    cat <<'USAGE'
Usage: scripts/capture-use-case-shots.sh [--only SLUG] [--out DIR]

Capture table + notes screenshots for every use case (or one slug) into
site/images/use-cases/. Requires a headless GPU adapter, the same as the
other GPUI screenshot scripts.

  --only SLUG   Capture one use case: research, job-search, tabletop,
                budget, health, book, project, or inventory.
  --out DIR     Destination directory (default: site/images/use-cases).
USAGE
}

only=""
out="$workspace_root/site/images/use-cases"
while [[ $# -gt 0 ]]; do
    case "$1" in
        -h|--help)
            usage
            exit 0
            ;;
        --only)
            only=${2:-}
            if [[ -z "$only" ]]; then
                echo "error: --only requires a slug" >&2
                exit 1
            fi
            shift 2
            ;;
        --out)
            out=${2:-}
            if [[ -z "$out" ]]; then
                echo "error: --out requires a directory" >&2
                exit 1
            fi
            shift 2
            ;;
        *)
            echo "error: unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

# slug | starter CSV | note title to open in the notes screenshot
cases=(
    "research|Papers.csv|Attention Is All You Need"
    "job-search|Leads.csv|Acme Health — Platform Engineer"
    "tabletop|NPCs.csv|Session 12 — The Drowned Vault"
    "budget|Expenses.csv|March review"
    "health|Daily log.csv|Week 11 review"
    "book|Chapters.csv|Chapter 4 — What the River Kept"
    "project|Tasks.csv|Sprint 14 — decisions"
    "inventory|Stock.csv|Supplier — Northwind"
)

mkdir -p "$out"
out=$(cd -- "$out" && pwd)

cargo build -p sheetah-tui --locked --quiet
binary="${CARGO_TARGET_DIR:-$workspace_root/target}/debug/sheetah-tui"
# A long, neutral temp path keeps the workspace label in the captures
# abbreviated to ".../<slug>" instead of exposing a random mktemp name.
work="$(mktemp -d)/use-case-captures"
mkdir -p "$work"
cleanup() {
    rm -rf "$work"
}
trap cleanup EXIT

capture() {
    local slug=$1 state=$2 name=$3 note=$4 ws=$5
    SHEETAH_WORKSPACE_DIR="$ws" \
    XDG_CONFIG_HOME="$work/config-$slug" \
    SHEETAH_SCREENSHOT_DIR="$out" \
    SHEETAH_SCREENSHOT_NAME="$name" \
    SHEETAH_SCREENSHOT_STATE="$state" \
    SHEETAH_SCREENSHOT_NOTES_ROOT="$ws/notes" \
    SHEETAH_SCREENSHOT_NOTE="$note" \
    SHEETAH_SCREENSHOT_WIDTH=1360 \
    SHEETAH_SCREENSHOT_HEIGHT=800 \
        cargo test -p sheetah-gpui --locked --quiet \
        capture_screenshot_when_requested -- --nocapture
    if [[ ! -f "$out/$name" ]]; then
        echo "error: expected screenshot was not created: $out/$name" >&2
        exit 1
    fi
    echo "Saved screenshot: $out/$name"
}

for entry in "${cases[@]}"; do
    slug=${entry%%|*}
    rest=${entry#*|}
    sheet=${rest%%|*}
    note=${rest#*|}
    if [[ -n "$only" && "$only" != "$slug" ]]; then
        continue
    fi
    fixture="$workspace_root/site/use-cases/$slug"
    if [[ ! -f "$fixture/$sheet" ]]; then
        echo "error: missing fixture: $fixture/$sheet" >&2
        exit 1
    fi
    if ! grep -qF "title: $note" "$fixture"/notes/*.md; then
        echo "error: no note titled '$note' in $fixture/notes" >&2
        exit 1
    fi
    ws="$work/$slug"
    mkdir -p "$ws/notes"
    cp "$fixture/notes/"*.md "$ws/notes/"
    XDG_CONFIG_HOME="$work/config-$slug" \
        "$binary" --workspace "$ws" import "$fixture/$sheet" >/dev/null

    capture "$slug" default "$slug-table.png" "$note" "$ws"
    capture "$slug" notes "$slug-notes.png" "$note" "$ws"

    # Social preview card (og:image): the table shot cropped to 1200x630,
    # top-anchored to keep the app chrome. JPEG keeps the eight cards light;
    # og cards do not need lossless text.
    og_dir="$workspace_root/site/images/og"
    mkdir -p "$og_dir"
    python3 - "$out/$slug-table.png" "$og_dir/$slug.jpg" <<'OG' || exit 1
import sys

try:
    from PIL import Image
except ImportError:
    sys.exit("og cards need Pillow (python3 -m pip install Pillow)")

src, dst = sys.argv[1], sys.argv[2]
im = Image.open(src).convert("RGB")
crop_h = round(im.width * 630 / 1200)
card = im.crop((0, 0, im.width, crop_h)).resize((1200, 630), Image.LANCZOS)
card.save(dst, "JPEG", quality=88, optimize=True, progressive=True)
print(f"Saved og card: {dst}")
OG

    # The pages embed these PNGs at ~520px CSS width, so store them at
    # 1096x644 (2x the largest slot) instead of the 2720x1600 render —
    # a ~58% byte cut for identical visible sharpness. The og card above
    # crops from the full-res render before this downscale.
    python3 - "$out/$slug-table.png" "$out/$slug-notes.png" <<'SCALE' || exit 1
import sys

try:
    from PIL import Image
except ImportError:
    sys.exit("downscaling needs Pillow (python3 -m pip install Pillow)")

for path in sys.argv[1:]:
    im = Image.open(path)
    if im.size == (1096, 644):
        continue
    im.resize((1096, 644), Image.LANCZOS).save(path, optimize=True)
    print(f"Downscaled: {path}")
SCALE
done
