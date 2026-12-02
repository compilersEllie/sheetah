#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)
cd "$workspace_root"

usage() {
    cat <<'USAGE'
Usage: scripts/capture-gpui-sort-shots.sh [OUTPUT_DIR]

Capture the GPUI view-sort states as PNGs: ascending (`▲` heading marker) and
descending (`▼`), each over a freshly seeded demo column.

  OUTPUT_DIR  Destination directory (default: docs/screenshots)

Each capture deletes the GPUI test database first so the prepared state seeds a
fresh Sheet1; the runtime sheetah.sqlite is never touched.
USAGE
}

case "${1:-}" in
    -h|--help)
        usage
        exit 0
        ;;
esac

output_dir=${1:-$workspace_root/docs/screenshots}
mkdir -p "$output_dir"

scripts/capture-screenshot.sh gpui-sort-ascending.png "$output_dir" --state sort
scripts/capture-screenshot.sh gpui-sort-descending.png "$output_dir" --state sort-desc

echo "Saved GPUI sort screenshots in $output_dir"
