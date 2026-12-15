#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
workspace_root=$(cd -- "$script_dir/.." && pwd)
cd "$workspace_root"

usage() {
    cat <<'USAGE'
Usage: scripts/capture-parallax-screenshot.sh [OUTPUT_DIR] [STATE ...]

Capture the Parallax Android (sheetah-parallax) screenshots on an emulator
and save them to OUTPUT_DIR (default: sheetah-parallax/docs/screenshots).
With no STATE arguments, captures every shot; otherwise only the named
states (notes, notes-guide, sheet, files, palette, settings,
column-editor, rename, renamed, theme-picker).

How it works: builds the debug APK, installs it on the emulator
($ANDROID_SERIAL, default emulator-5554; starts Pixel_7 headless via the
`android` CLI when no device answers), then for each state writes a
one-shot `screenshot-state` file into the app's workspace dir (consumed
and deleted by the app at startup, so normal launches are unaffected),
launches the app, waits for startup + state application, and screencaps.

Requires: cargo-parallax (Android SDK/NDK), adb, python3 with Pillow.
USAGE
}

output_dir=${1:-$workspace_root/sheetah-parallax/docs/screenshots}
if [[ "${1:-}" != "" ]]; then shift; fi

declare -A STATE_FILES=(
    [notes]=notes-dark.png
    [notes-guide]=notes-guide-dark.png
    [sheet]=sheet-dark.png
    [files]=files-tree-dark.png
    [palette]=palette-dark.png
    [settings]=settings-dark.png
    [column-editor]=column-editor-dark.png
    [rename]=rename-dark.png
    [renamed]=renamed-dark.png
    [theme-picker]=theme-picker-dark.png
)
if [[ $# -gt 0 ]]; then
    states=("$@")
else
    states=(notes notes-guide sheet files palette settings column-editor rename renamed theme-picker)
fi
for state in "${states[@]}"; do
    if [[ -z "${STATE_FILES[$state]:-}" ]]; then
        echo "error: unknown state '$state'" >&2
        usage >&2
        exit 1
    fi
done

# --- Build ---------------------------------------------------------------
# Touch the crate root first: with a shared CARGO_TARGET_DIR, another
# checkout's artifacts can look fresh to cargo's mtime fingerprint and the
# APK would silently package a stale .so (see PR #182). The post-build
# check below verifies the packaged library actually contains new code.
touch sheetah-parallax/src/lib.rs
(cd sheetah-parallax && cargo parallax build android)
target_dir=${CARGO_TARGET_DIR:-$workspace_root/target}
apk="$target_dir/parallax/android/sheetah-parallax/build/outputs/apk/debug/sheetah-parallax-debug.apk"
if [[ ! -f "$apk" ]]; then
    echo "error: APK not found at $apk" >&2
    exit 1
fi
python3 - "$apk" <<'PY'
import sys, zipfile
apk = sys.argv[1]
with zipfile.ZipFile(apk) as z:
    lib = z.read("lib/x86_64/libsheetah_parallax.so")
if lib.count(b"M15 2H6") == 0:
    print("error: packaged x86_64 library has no current code (stale build?)", file=sys.stderr)
    sys.exit(1)
PY

# --- Device --------------------------------------------------------------
adb_bin=""
if command -v adb >/dev/null 2>&1; then
    adb_bin=$(command -v adb)
elif [[ -n "${ANDROID_HOME:-}" && -x "$ANDROID_HOME/platform-tools/adb" ]]; then
    adb_bin="$ANDROID_HOME/platform-tools/adb"
elif [[ -x "$HOME/.local/share/android/platform-tools/adb" ]]; then
    adb_bin="$HOME/.local/share/android/platform-tools/adb"
else
    echo "error: adb not found (install Android platform-tools or set ANDROID_HOME)" >&2
    exit 1
fi
serial=${ANDROID_SERIAL:-emulator-5554}
device_ready() {
    [[ "$("$adb_bin" -s "$serial" get-state 2>/dev/null || true)" == "device" ]]
}
if ! device_ready; then
    if command -v android >/dev/null 2>&1; then
        echo "No device at $serial; starting Pixel_7 emulator headless…"
        nohup android emulator start --headless Pixel_7 >/tmp/sheetah-emulator-start.log 2>&1 &
        for _ in $(seq 1 60); do
            device_ready && break
            sleep 3
        done
    fi
fi
if ! device_ready; then
    echo "error: no device at $serial (start one with: android emulator start --headless Pixel_7)" >&2
    exit 1
fi
adb() { "$adb_bin" -s "$serial" "$@"; }

package="dev.sheetah.parallax"
activity="$package/io.github.xuckless.parallax.ParallaxActivity"
workspace_rel=""
cleanup() {
    adb shell am force-stop "$package" >/dev/null 2>&1 || true
    if [[ -n "$workspace_rel" ]]; then
        adb shell run-as "$package" rm -f "$workspace_rel/screenshot-state" >/dev/null 2>&1 || true
    fi
}
# NOTE on quoting below: `adb shell` joins its arguments and the device
# shell re-parses them, so multi-command `sh -c` strings split at the
# wrong layer. Keep every run-as invocation a single command (redirection
# stays inside the inner sh -c single quotes).
trap cleanup EXIT

adb install -r "$apk" >/dev/null
echo "Installed $(basename "$apk") on $serial"

# One launch so the app creates its workspace dir, then locate it (the
# directory holding sheetah.sqlite) for the state file.
adb shell am start -n "$activity" >/dev/null 2>&1 || true
for _ in $(seq 1 15); do
    db_path=$(adb shell run-as "$package" find "/data/user/0/$package/files" -name sheetah.sqlite 2>/dev/null | tr -d '\r' | head -1)
    if [[ -n "$db_path" ]]; then
        workspace_rel=${db_path%/*}
        break
    fi
    sleep 2
done
if [[ -z "$workspace_rel" ]]; then
    echo "error: could not locate the app workspace dir (sheetah.sqlite not found under /data/user/0/$package/files)" >&2
    exit 1
fi
echo "Workspace dir in app: $workspace_rel"

mkdir -p "$output_dir"
for state in "${states[@]}"; do
    file="${STATE_FILES[$state]}"
    # Fresh app data per state: seed vault/sheet and defaults are
    # deterministic, and mutations (the Budget rename) cannot leak
    # into later shots.
    adb shell am force-stop "$package" >/dev/null 2>&1 || true
    adb shell pm clear "$package" >/dev/null
    adb shell run-as "$package" mkdir -p "$workspace_rel"
    adb shell run-as "$package" sh -c "'echo $state > $workspace_rel/screenshot-state'"
    adb shell am start -n "$activity" >/dev/null 2>&1
    # Startup + screenshot-state application (worker rename/select ops for
    # the guide/rename shots) settle well within this window.
    sleep 6
    adb exec-out screencap -p > "$output_dir/$file"
    python3 - "$output_dir/$file" <<'PY'
import sys
from PIL import Image
path = sys.argv[1]
image = Image.open(path)
if image.size != (1080, 2400):
    print(f"warning: {path} is {image.size}, expected (1080, 2400)", file=sys.stderr)
PY
    echo "Saved screenshot: $output_dir/$file"
done
