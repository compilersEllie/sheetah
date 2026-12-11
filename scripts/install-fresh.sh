#!/usr/bin/env bash
# Build a fresh Sheetah release on this (dev) machine and install it to
# ~/.local/bin, so it can be run over SSH or copied elsewhere with scp.
#
# Usage:
#   ./scripts/install-fresh.sh            # build + install tui and gpui
#   ./scripts/install-fresh.sh tui        # only the terminal frontend
#   ./scripts/install-fresh.sh gpui       # only the desktop frontend
#
# Over SSH from another machine, rebuild remotely with:
#   ssh "<user>@<this-machine>" 'bash <checkout>/scripts/install-fresh.sh'
#
# Environment:
#   INSTALL_DIR   where binaries go (default: $HOME/.local/bin)
#   CARGO_TARGET_DIR is honoured via ${CARGO_TARGET_DIR:-<repo>/target}
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

INSTALL_DIR="${INSTALL_DIR:-$HOME/.local/bin}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
WHAT="${1:-all}"

case "$WHAT" in
  tui)  PACKAGES=(sheetah-tui) ;;
  gpui) PACKAGES=(sheetah-gpui) ;;
  all)  PACKAGES=(sheetah-tui sheetah-gpui) ;;
  *) echo "usage: $0 [tui|gpui|all]" >&2; exit 2 ;;
esac

# cli.rs embeds these with include_str!; fail early with a clear message
# instead of a cryptic rustc error halfway through the build.
for f in sheetah-tui.bash _sheetah-tui sheetah-tui.fish sheetah-tui.ps1; do
  if [ ! -f "sheetah-tui/completions/$f" ]; then
    echo "error: missing sheetah-tui/completions/$f (needed by sheetah-tui/src/cli.rs)" >&2
    exit 1
  fi
done

ARGS=()
for pkg in "${PACKAGES[@]}"; do
  ARGS+=(-p "$pkg")
done
cargo build --release --locked "${ARGS[@]}"

mkdir -p "$INSTALL_DIR"
for pkg in "${PACKAGES[@]}"; do
  src="$TARGET_DIR/release/$pkg"
  test -x "$src" || { echo "error: built binary not found at $src" >&2; exit 1; }
  install -m 755 "$src" "$INSTALL_DIR/$pkg"
  echo "installed: $INSTALL_DIR/$pkg ($(du -h "$INSTALL_DIR/$pkg" | cut -f1))"
done

# Headless smoke test (never launch the GPUI binary headless over SSH).
if [ -x "$INSTALL_DIR/sheetah-tui" ]; then
  "$INSTALL_DIR/sheetah-tui" help >/dev/null && echo "smoke test: sheetah-tui help OK"
fi

SSH_TARGET="${USER:-$(whoami)}@$(hostname)"
cat <<EOF

Run it:
  # Over SSH (data lives on this machine; cd to the repo root so the
  # local sheetah.sqlite next to it is the one that gets opened):
  ssh $SSH_TARGET
  cd $ROOT && tmux new -A -s sheetah
  sheetah-tui            # or: $INSTALL_DIR/sheetah-tui

  # Or copy the binaries to a local Linux x86_64 machine:
  scp $SSH_TARGET:$INSTALL_DIR/sheetah-tui ~/
EOF
