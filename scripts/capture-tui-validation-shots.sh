#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)
cd "$workspace_root"

usage() {
    cat <<'USAGE'
Usage: scripts/capture-tui-validation-shots.sh [OUTPUT_DIR]

Capture the TUI invalid-draft error state, column-heading schema display, and column editor as PNGs.

  OUTPUT_DIR  Destination directory (default: docs/screenshots)

Requires tmux, python3, and Pillow. Uses temporary working directories, so it never touches
sheetah.sqlite in the workspace root.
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

cargo build -p sheetah-tui --locked --quiet
target_dir=${CARGO_TARGET_DIR:-$workspace_root/target}
binary="$target_dir/debug/sheetah-tui"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

new_session() {
    local name=$1 dir=$2
    mkdir -p "$dir"
    # Isolate global settings AND pin the workspace: each session records
    # its own workspace in the shared config, which would otherwise point
    # the next session at the previous session's directory.
    tmux new-session -d -s "$name" -x 120 -y 30 -c "$dir" "XDG_CONFIG_HOME=$work/config SHEETAH_WORKSPACE_DIR=$dir \"$binary\""
    sleep 1
}

capture() {
    local name=$1 target=$2
    tmux capture-pane -p -e -t "$name" > "$work/$target.ansi"
    python3 "$script_dir/render-tui-pane.py" "$work/$target.ansi" "$output_dir/$target.png"
}

cleanup_session() {
    tmux kill-session -t "$1" >/dev/null 2>&1 || true
}

mkdir -p "$output_dir"

error_dir="$work/error"
error_session="sheetah-error-$$"
new_session "$error_session" "$error_dir"
tmux send-keys -t "$error_session" Enter BSpace h e l l o Enter
sleep 1
capture "$error_session" tui-invalid-draft
cleanup_session "$error_session"

editor_dir="$work/editor"
editor_session="sheetah-editor-$$"
new_session "$editor_session" "$editor_dir"
tmux send-keys -t "$editor_session" e BSpace A m o u n t Up Up Up Up
sleep 1
capture "$editor_session" tui-column-editor
cleanup_session "$editor_session"

schema_dir="$work/schema"
schema_session="sheetah-schema-$$"
new_session "$schema_session" "$schema_dir"
# Wait for the startup open to create the tables before quitting: racing
# the open leaves an empty database file with no metadata table to update.
for _ in $(seq 1 300); do
    if python3 -c "
import sqlite3, sys
try:
    tables = {row[0] for row in sqlite3.connect(sys.argv[1]).execute(\"SELECT name FROM sqlite_master WHERE type = 'table'\")}
except sqlite3.Error:
    tables = set()
sys.exit(0 if 'sheetah_meta_fields' in tables else 1)
" "$schema_dir/sheetah.sqlite" 2>/dev/null; then
        break
    fi
    sleep 0.2
done
tmux send-keys -t "$schema_session" q
sleep 1
cleanup_session "$schema_session"

python3 - "$schema_dir/sheetah.sqlite" <<'PY'
import sqlite3
import sys

connection = sqlite3.connect(sys.argv[1])
connection.execute(
    "UPDATE sheetah_meta_fields SET name = 'Amount', source = 'manual', "
    "column_kind = 'text', number_kind = NULL WHERE field_id = 1"
)
connection.execute(
    "UPDATE sheetah_meta_fields SET name = 'Active', source = 'manual', "
    "column_kind = 'bool', number_kind = NULL WHERE field_id = 2"
)
connection.commit()
connection.close()
PY

new_session "$schema_session" "$schema_dir"
sleep 1
capture "$schema_session" tui-schema
cleanup_session "$schema_session"
