#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)
cd "$workspace_root"

usage() {
    cat <<'USAGE'
Usage: scripts/capture-gpui-column-shots.sh [OUTPUT_DIR]

Capture the GPUI column-heading schema display and the open column editor as PNGs.

  OUTPUT_DIR  Destination directory (default: docs/screenshots)

Requires python3. Uses a temporary bootstrap screenshot, then seeds a fresh copy of the
GPUI test database, so it never touches the runtime sheetah.sqlite.
USAGE
}

case "${1:-}" in
    -h|--help)
        usage
        exit 0
        ;;
esac

output_dir=${1:-$workspace_root/docs/screenshots}
if ! command -v python3 >/dev/null 2>&1; then
    echo "error: required tool not found: python3" >&2
    exit 1
fi

mkdir -p "$output_dir"
work=$(mktemp -d /tmp/opencode/sheetah-gpui-shots.XXXXXX)
trap 'rm -rf "$work"' EXIT

database="$workspace_root/sheetah-gpui/sheetah/sheetah.sqlite"
rm -f "$database"

# Let the app seed a fresh Sheet1 database before applying the demo schema overrides.
scripts/capture-screenshot.sh gpui-bootstrap.png "$work" >/dev/null

python3 - "$database" <<'PY'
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

scripts/capture-screenshot.sh gpui-column-headings.png "$output_dir" --keep-db
scripts/capture-screenshot.sh gpui-column-editor.png "$output_dir" --keep-db --state editor

echo "Saved GPUI column screenshots in $output_dir"
