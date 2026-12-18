#!/usr/bin/env bash
# Serve the latest Sheetah Parallax Android APK for one-tap install on
# Ellie's phone over Tailscale.
#
# Serves the phone APK for one-tap install over Tailscale. The served file
# is ALWAYS named sheetah-parallax-debug.apk in ~/sheetah-apk/, whatever the
# source was called — the printed URL is the one to hand over.
#
# Preferred mode (always use this for the Pixel): --release-arm64 builds a
# release APK (local [android.release] signing config is added if missing
# and restored afterwards; signed with the machine debug key so it installs
# as an update), repacks it arm64-only, and serves that (~27MB, vs the
# 203MB universal debug APK). The default mode serves an existing APK path
# (or the latest debug build) under the canonical name.
#
# Usage:
#   scripts/serve-apk.sh --release-arm64   build release arm64 APK and serve
#   scripts/serve-apk.sh [APK_PATH]        serve an existing APK
#   scripts/serve-apk.sh --stop            stop the server for $PORT
#
# Environment:
#   PORT             default 8811
#   SERVE_DIR        default ~/sheetah-apk
#   APK_PATH         override the source APK (or pass it as $1)
#   CARGO_TARGET_DIR honoured; falls back to ~/.cache/cargo/target (lego)
set -euo pipefail

PORT="${PORT:-8811}"
SERVE_DIR="${SERVE_DIR:-$HOME/sheetah-apk}"
CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}"
PIDFILE="$CACHE_DIR/serve-apk-$PORT.pid"
LOGFILE="$CACHE_DIR/serve-apk-$PORT.log"
TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/cargo/target}"
APK_SRC="${1:-${APK_PATH:-$TARGET_DIR/parallax/android/sheetah-parallax/build/outputs/apk/debug/sheetah-parallax-debug.apk}}"
if [[ ! -f "$APK_SRC" ]]; then
  # Per-worktree target dirs (see ~/.config/zsh/zshenv): fall back to the
  # most recently built APK under any of them.
  _candidate="$(ls -t "$HOME"/.cache/cargo/targets/*/parallax/android/sheetah-parallax/build/outputs/apk/debug/sheetah-parallax-debug.apk 2>/dev/null | head -n 1 || true)"
  [[ -n "$_candidate" ]] && APK_SRC="$_candidate"
fi
# APK_NAME is set after --stop handling below (basename rejects "--stop").

server_pid() {
  if [ -f "$PIDFILE" ]; then
    local pid
    pid="$(cat "$PIDFILE" 2>/dev/null || true)"
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
      echo "$pid"
      return 0
    fi
    rm -f "$PIDFILE"
  fi
  # Adopt a manually started server (e.g. an agent's earlier background run).
  pgrep -f "http.server $PORT " 2>/dev/null | head -n 1 || true
}

# Build the release arm64 APK: cargo-parallax release build (signed with
# the machine debug key via a temporary [android.release] config, restored
# on exit), repacked without x86_64 and re-signed with the same key so it
# installs as an update over any debug build. Prints the APK path.
build_release_arm64_apk() {
  local root crate toml backup bt rel work
  root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
  crate="$root/sheetah-parallax"
  toml="$crate/parallax.toml"
  backup="$(mktemp)"
  cp "$toml" "$backup"
  trap 'cp "$backup" "$toml"; rm -f "$backup"' EXIT
  if ! grep -q '^\[android\.release\]' "$toml"; then
    cat >>"$toml" <<EOF

[android.release]
keystore = "$HOME/.config/.android/debug.keystore"
key_alias = "AndroidDebugKey"
EOF
  fi
  # stdout goes to stderr: the caller captures this function's stdout as
  # the APK path, and cargo-parallax prints progress there.
  build_ok=1
  (cd "$crate" && PARALLAX_KEYSTORE_PASSWORD=android PARALLAX_KEY_PASSWORD=android \
    cargo parallax build android --release --apk 1>&2) || build_ok=0
  cp "$backup" "$toml"
  rm -f "$backup"
  trap - EXIT
  [ "$build_ok" = 1 ] || return 1
  rel="$(ls -t "$TARGET_DIR"/parallax/android/sheetah-parallax/build/outputs/apk/release/*release*.apk 2>/dev/null | head -n 1 || true)"
  if [ -z "${rel:-}" ] || [ ! -f "$rel" ]; then
    rel="$(ls -t "$HOME"/.cache/cargo/targets/*/parallax/android/sheetah-parallax/build/outputs/apk/release/*release*.apk 2>/dev/null | head -n 1 || true)"
  fi
  if [ -z "${rel:-}" ] || [ ! -f "$rel" ]; then
    echo "error: release APK not found after build" >&2
    return 1
  fi
  bt="$(ls -d "$HOME"/.local/share/android/Sdk/build-tools/*/ 2>/dev/null | sort -V | tail -n 1)"
  if [ -z "${bt:-}" ]; then
    echo "error: Android build-tools not found under ~/.local/share/android/Sdk" >&2
    return 1
  fi
  work="$(mktemp -d)"
  python3 - "$rel" "$work/packed.apk" <<'PYEOF'
import sys, zipfile
src, dst = sys.argv[1], sys.argv[2]
zin = zipfile.ZipFile(src)
zout = zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED, compresslevel=6)
for item in zin.infolist():
    if item.filename.startswith("lib/x86_64/"):
        continue
    if item.filename.startswith("META-INF/") and (
        item.filename.endswith((".SF", ".RSA", ".DSA", ".MF")) or "SIGNING" in item.filename
    ):
        continue
    zout.writestr(item, zin.read(item.filename))
zout.close()
PYEOF
  "$bt/zipalign" -p -f 4 "$work/packed.apk" "$work/aligned.apk"
  "$bt/apksigner" sign --ks "$HOME/.config/.android/debug.keystore" \
    --ks-pass pass:android --ks-key-alias AndroidDebugKey \
    --out "$work/signed.apk" "$work/aligned.apk" 2>/dev/null
  echo "$work/signed.apk"
}

if [ "${1:-}" = "--release-arm64" ]; then
  APK_SRC="$(build_release_arm64_apk)"
fi

if [ "${1:-}" = "--stop" ]; then
  pid="$(server_pid)"
  if [ -n "$pid" ]; then
    kill "$pid"
    echo "stopped serve-apk server (pid $pid, port $PORT)"
  else
    echo "no serve-apk server running on port $PORT"
  fi
  rm -f "$PIDFILE"
  exit 0
fi

APK_NAME="sheetah-parallax-debug.apk"

if [ ! -f "$APK_SRC" ]; then
  echo "error: APK not found: $APK_SRC" >&2
  echo "build it first, e.g.:" >&2
  echo "  scripts/serve-apk.sh --release-arm64        (preferred: release arm64, ~27MB)" >&2
  echo "  cd <sheetah-parallax worktree>/sheetah-parallax && cargo parallax build android" >&2
  exit 1
fi

if command -v unzip >/dev/null 2>&1; then
  # Capture first: `unzip -l | grep -q` races SIGPIPE under pipefail.
  listing="$(unzip -l "$APK_SRC" 2>/dev/null || true)"
  if [[ "$listing" != *"lib/arm64-v8a/"* ]]; then
    echo "error: $APK_SRC has no arm64-v8a native lib; refusing to serve an APK the Pixel cannot install" >&2
    exit 1
  fi
else
  echo "warning: unzip not found, skipping arm64-v8a check" >&2
fi

mkdir -p "$SERVE_DIR" "$CACHE_DIR"
cp "$APK_SRC" "$SERVE_DIR/$APK_NAME"

BIND="$(tailscale ip -4 2>/dev/null | head -n 1 || true)"
DISPLAY_IP="$BIND"
if [ -z "$BIND" ]; then
  BIND="0.0.0.0"
  DISPLAY_IP="$(hostname -I 2>/dev/null | awk '{print $1}')"
  [ -n "$DISPLAY_IP" ] || DISPLAY_IP="$BIND"
  echo "warning: no Tailscale IP found; binding all interfaces (phone must be on the same LAN)" >&2
fi
URL="http://$DISPLAY_IP:$PORT/$APK_NAME"
SHA="$(sha256sum "$SERVE_DIR/$APK_NAME" | cut -d' ' -f1)"
SIZE="$(du -h "$SERVE_DIR/$APK_NAME" | cut -f1)"

pid="$(server_pid)"
if [ -n "$pid" ]; then
  echo "$pid" >"$PIDFILE"
  if curl -fsI "$URL" >/dev/null 2>&1; then
    echo "already serving (pid $pid):"
  else
    echo "error: a server (pid $pid) is on port $PORT but $URL does not answer; try another PORT" >&2
    exit 1
  fi
else
  command -v python3 >/dev/null 2>&1 || { echo "error: python3 not found" >&2; exit 1; }
  if command -v setsid >/dev/null 2>&1; then
    setsid nohup python3 -m http.server "$PORT" --bind "$BIND" --directory "$SERVE_DIR" >"$LOGFILE" 2>&1 &
  else
    nohup python3 -m http.server "$PORT" --bind "$BIND" --directory "$SERVE_DIR" >"$LOGFILE" 2>&1 &
  fi
  echo $! >"$PIDFILE"
  sleep 1
  found="$(pgrep -f "http.server $PORT " 2>/dev/null | head -n 1 || true)"
  [ -n "$found" ] && echo "$found" >"$PIDFILE"
  if ! curl -fsI "$URL" >/dev/null 2>&1; then
    echo "error: server did not come up; log tail:" >&2
    tail -n 20 "$LOGFILE" >&2 || true
    exit 1
  fi
fi

echo "Serving Sheetah Parallax APK:"
echo "  $URL"
echo "  size $SIZE  sha256 $SHA"
echo "On pixel-6 (Tailscale on): tap the URL, download, Install."
echo "Stop after install: scripts/serve-apk.sh --stop   (PORT=$PORT)"
