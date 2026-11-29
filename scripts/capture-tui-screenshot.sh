#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)
cd "$workspace_root"

usage() {
    cat <<'USAGE'
Usage: scripts/capture-tui-screenshot.sh [NAME] [OUTPUT_DIR]

Capture the sheetah-tui spreadsheet in a fixed-size tmux pane and render it to PNG.

  NAME        PNG filename (default: tui.png)
  OUTPUT_DIR  Destination directory (default: docs/screenshots)

Requires tmux, python3, and Pillow. Uses a temporary working directory, so it never
touches the sheetah.sqlite used by the running frontends.
USAGE
}

case "${1:-}" in
    -h|--help)
        usage
        exit 0
        ;;
esac

name=${1:-tui.png}
output_dir=${2:-$workspace_root/docs/screenshots}

for tool in tmux python3; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool not found: $tool" >&2
        exit 1
    fi
done
if ! python3 -c 'import PIL' >/dev/null 2>&1; then
    echo "error: python3 Pillow is required (pip install pillow)" >&2
    exit 1
fi

cargo build -p sheetah-tui --locked --quiet
binary="$workspace_root/target/debug/sheetah-tui"
work=$(mktemp -d)
session="sheetah-shot-$$"

cleanup() {
    tmux kill-session -t "$session" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT

tmux new-session -d -s "$session" -x 90 -y 28 -c "$work" "$binary"
sleep 1

# Build a small demo state: a second table renamed "Budget", then two edited cells on Sheet1.
tmux send-keys -t "$session" n
sleep 1
tmux send-keys -t "$session" r BSpace BSpace BSpace BSpace BSpace BSpace B u d g e t Enter
sleep 1
tmux send-keys -t "$session" '['
sleep 1
tmux send-keys -t "$session" Enter BSpace 4 2 Enter
sleep 1
tmux send-keys -t "$session" Right Enter BSpace h e l l o Enter
sleep 1

mkdir -p "$output_dir"
tmux capture-pane -p -e -t "$session" > "$work/pane.ansi"
python3 "$script_dir/render-tui-pane.py" "$work/pane.ansi" "$output_dir/$name"
echo "Saved screenshot: $output_dir/$name"
