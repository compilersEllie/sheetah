#!/usr/bin/env bash
# Serve the latest Sheetah Parallax Android APK for one-tap install on
# Ellie's phone over Tailscale.
#
# Copies the debug APK produced by `cargo parallax build android` (in the
# shared CARGO_TARGET_DIR) into ~/sheetah-apk/, verifies it ships arm64-v8a,
# and serves just that directory on this machine's Tailscale IP. Prints the
# one-tap URL to hand to Ellie. Idempotent: re-running refreshes the copy
# and reuses a running server.
#
# Usage:
#   scripts/serve-apk.sh [APK_PATH]   serve (default: latest debug APK)
#   scripts/serve-apk.sh --stop       stop the server for $PORT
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

APK_NAME="$(basename "$APK_SRC")"

if [ ! -f "$APK_SRC" ]; then
  echo "error: APK not found: $APK_SRC" >&2
  echo "build it first, e.g.:" >&2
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
