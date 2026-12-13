#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)
cd "$workspace_root"

usage() {
    cat <<'USAGE'
Usage: scripts/capture-tui-screenshot.sh [NAME] [OUTPUT_DIR] [--state STATE]

Capture the sheetah-tui spreadsheet in a fixed-size tmux pane and render it to PNG.

  NAME        PNG filename (default: tui.png)
  OUTPUT_DIR  Destination directory (default: docs/screenshots)
  --state     Render a prepared UI state: default or commands (command palette).

Requires tmux, python3, and Pillow. Uses a temporary working directory, so it never
touches the sheetah.sqlite used by the running frontends.
USAGE
}

name=tui.png
output_dir=$workspace_root/docs/screenshots
state=default
positional=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        -h|--help)
            usage
            exit 0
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
binary="${CARGO_TARGET_DIR:-$workspace_root/target}/debug/sheetah-tui"
work=$(mktemp -d)
session="sheetah-shot-$$"

cleanup() {
    tmux kill-session -t "$session" >/dev/null 2>&1 || true
    rm -rf "$work"
}
trap cleanup EXIT

# Isolate the global settings file too: an active_workspace recorded there
# would point the app at the developer's real workspace (and its tables)
# instead of this script's fresh temporary one.
tmux new-session -d -s "$session" -x 90 -y 28 -c "$work" "XDG_CONFIG_HOME=$work/config SHEETAH_WORKSPACE_DIR=$work \"$binary\""
sleep 1

# Build a small demo state: a second table renamed "Budget", then two edited cells on Sheet1.
# Keys are paced one batch at a time: the rename commit is async, and firing the
# whole sequence as one burst can outrun it and corrupt the demo state.
tmux send-keys -t "$session" n
sleep 1
tmux send-keys -t "$session" r
sleep 1
tmux send-keys -t "$session" BSpace BSpace BSpace BSpace BSpace BSpace
sleep 1
tmux send-keys -t "$session" B u d g e t
sleep 1
tmux send-keys -t "$session" Enter
sleep 1
tmux send-keys -t "$session" '['
sleep 1
tmux send-keys -t "$session" Enter BSpace 4 2 Enter
sleep 1
tmux send-keys -t "$session" Right
sleep 1
# Column B starts as i32, which rejects "hello": set it to text via the column
# editor (Up cycles the type dropdown; I32 is four steps above Text).
tmux send-keys -t "$session" e
sleep 1
tmux send-keys -t "$session" Up Up Up Up
sleep 1
tmux send-keys -t "$session" Enter
sleep 1
tmux send-keys -t "$session" Enter BSpace h e l l o Enter
sleep 1

if [[ "$state" == "commands" ]]; then
    # Open the shared command palette and filter it to the CSV commands.
    tmux send-keys -t "$session" ':'
    sleep 1
    tmux send-keys -t "$session" c s v
    sleep 1
fi

mkdir -p "$output_dir"
tmux capture-pane -p -e -t "$session" > "$work/pane.ansi"
python3 "$script_dir/render-tui-pane.py" "$work/pane.ansi" "$output_dir/$name"
echo "Saved screenshot: $output_dir/$name"
