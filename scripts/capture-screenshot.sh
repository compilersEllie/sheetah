#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)
cd "$workspace_root"

usage() {
    cat <<'USAGE'
Usage: scripts/capture-screenshot.sh [NAME] [OUTPUT_DIR] [--keep-db] [--state STATE]

Capture a Sheetah screenshot with the headless GPUI renderer.

  NAME        PNG filename (default: sheetah.png)
  OUTPUT_DIR  Destination directory (default: docs/screenshots)
  --keep-db   Keep the existing sheetah-gpui/sheetah/sheetah.sqlite instead of
              deleting it to seed a fresh Sheet1 grid.
  --state     Render a prepared UI state: default, editor, notes, notes-editing,
              notes-quick-switch, notes-search, sort, sort-desc, filter-draft,
              csv-path-prompt, command-palette, settings, theme-rip-and-tear,
              theme-burgundy, or theme-picker.

Examples:
  scripts/capture-screenshot.sh multi-table.png
  scripts/capture-screenshot.sh editor.png docs/screenshots --keep-db --state editor
USAGE
}

name="sheetah.png"
output_dir="$workspace_root/docs/screenshots"
keep_db=0
state="default"
positional=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        -h|--help)
            usage
            exit 0
            ;;
        --keep-db)
            keep_db=1
            shift
            ;;
        --state)
            state=${2:-}
            if [[ -z "$state" ]]; then
                echo "error: --state requires a value" >&2
                exit 1
            fi
            shift 2
            ;;
        -*)
            echo "error: unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
        *)
            if [[ $positional -eq 0 ]]; then
                name=$1
            elif [[ $positional -eq 1 ]]; then
                output_dir=$1
            else
                echo "error: too many arguments" >&2
                usage >&2
                exit 1
            fi
            positional=$((positional + 1))
            shift
            ;;
    esac
done

mkdir -p "$output_dir"
output_dir=$(cd -- "$output_dir" && pwd)

if [[ $keep_db -eq 0 ]]; then
    rm -f "$workspace_root/sheetah-gpui/sheetah/sheetah.sqlite"
fi

SHEETAH_SCREENSHOT_DIR="$output_dir" \
SHEETAH_SCREENSHOT_NAME="$name" \
SHEETAH_SCREENSHOT_STATE="$state" \
    cargo test -p sheetah-gpui --locked --quiet capture_screenshot_when_requested -- --nocapture

output="$output_dir/$name"
if [[ ! -f "$output" ]]; then
    echo "error: expected screenshot was not created: $output" >&2
    exit 1
fi

echo "Saved screenshot: $output"
