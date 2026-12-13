#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)

usage() {
    cat <<'USAGE'
Usage: scripts/capture-tui-sort-shots.sh [OUTPUT_DIR]

Capture the sheetah-tui view-sort states as PNGs: ascending and descending.

  OUTPUT_DIR  Destination directory (default: docs/screenshots)

Requires tmux, python3, and Pillow. Uses a temporary working directory, so it
never touches the sheetah.sqlite used by the running frontends.
USAGE
}

case "${1:-}" in
    -h|--help)
        usage
        exit 0
        ;;
esac

output_dir=${1:-$workspace_root/docs/screenshots}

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

cd "$workspace_root"
cargo build -p sheetah-tui --locked --quiet
target_dir=${CARGO_TARGET_DIR:-$workspace_root/target}
binary="$target_dir/debug/sheetah-tui"
if [[ ! -x "$binary" ]]; then
    echo "error: sheetah-tui binary not found: $binary" >&2
    exit 1
fi

work=$(mktemp -d /tmp/opencode/sheetah-tui-sort.XXXXXX)
session="sheetah-sort-shot-$$"

cleanup() {
    tmux kill-session -t "$session" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT

# Isolate global settings so a recorded active_workspace cannot point the
# app at the developer's real workspace instead of this temp dir.
tmux new-session -d -s "$session" -x 90 -y 28 -c "$work" "XDG_CONFIG_HOME=$work/config SHEETAH_WORKSPACE_DIR=$work \"$binary\""
sleep 1

# Seed a numeric demo column (10, 2, 100, 33) on Sheet1, then cycle the view sort.
# Every seeded cell starts as "0" and the edit draft starts from the stored value,
# so each edit needs a BSpace before typing.
tmux send-keys -t "$session" Enter BSpace 1 0 Enter
sleep 1
tmux send-keys -t "$session" Down Enter BSpace 2 Enter
sleep 1
tmux send-keys -t "$session" Down Enter BSpace 1 0 0 Enter
sleep 1
tmux send-keys -t "$session" Down Enter BSpace 3 3 Enter
sleep 1

tmux send-keys -t "$session" o
sleep 1
mkdir -p "$output_dir"
tmux capture-pane -p -e -t "$session" > "$work/pane.ansi"
python3 "$script_dir/render-tui-pane.py" "$work/pane.ansi" "$output_dir/tui-sort.png"
echo "Saved screenshot: $output_dir/tui-sort.png"

tmux send-keys -t "$session" o
sleep 1
tmux capture-pane -p -e -t "$session" > "$work/pane.ansi"
python3 "$script_dir/render-tui-pane.py" "$work/pane.ansi" "$output_dir/tui-sort-desc.png"
echo "Saved screenshot: $output_dir/tui-sort-desc.png"
