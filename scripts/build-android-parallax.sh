#!/usr/bin/env bash
# Build the Android app and inject repo-maintained launcher/store metadata
# (cargo-parallax rewrites its generated AndroidManifest.xml every run).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="$ROOT/sheetah-parallax"
METADATA="$APP_DIR/android-metadata.json"
PATCHER="$ROOT/scripts/patch_android_metadata.py"

# Locate the generated project root.
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
    TARGET_DIR="$CARGO_TARGET_DIR"
else
    TARGET_DIR="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import sys,json;print(json.load(sys.stdin)["target_directory"])')"
fi
GEN="$TARGET_DIR/parallax/android/sheetah-parallax"

# Build once with cargo-parallax (renders base icons + generated project),
# patch metadata, then rebuild the Gradle side with our patches applied.
( cd "$APP_DIR" && cargo parallax build android "$@" )

python3 "$PATCHER" --project "$GEN" --metadata "$METADATA"

GRADLE_BIN="${GRADLE_BIN:-}"
if [ -z "$GRADLE_BIN" ]; then
    if command -v gradlew >/dev/null 2>&1; then
        GRADLE_BIN="$(command -v gradlew)"
    elif command -v gradle >/dev/null 2>&1; then
        GRADLE_BIN="$(command -v gradle)"
    elif [ -x "$GEN/gradlew" ]; then
        GRADLE_BIN="$GEN/gradlew"
    else
        GRADLE_BIN="$(find "$HOME/.gradle/wrapper/dists" -name gradle -type f -path '*/bin/*' -print -quit 2>/dev/null || true)"
    fi
fi

if [ -z "$GRADLE_BIN" ]; then
    echo "Patched $GEN; no Gradle binary found to rebuild. Set GRADLE_BIN." >&2
    exit 1
fi

( cd "$GEN" && "$GRADLE_BIN" assembleDebug )

APK="$GEN/build/outputs/apk/debug/sheetah-parallax-debug.apk"
echo "Patched + rebuilt: $APK"
