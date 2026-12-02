# Homebrew formula for sheetah-tui (publish via a `homebrew-tap` repository;
# copy this file to `Formula/sheetah-tui.rb` in the tap and `git tag`/`brew update`).
#
# `url` points at the crates.io source tarball for the published crate
# (crates.io is Sheetah's main distribution). Fill `sha256` after publishing
# with: `curl -sL <url> | shasum -a 256`. Prefer pulling a GitHub Release
# binary tarball instead if you ship prebuilt `sheetah-<os>-<arch>.tar.gz`.
class SheetahTui < Formula
  desc "Terminal UI for Sheetah backed by the shared sheetah-model session"
  homepage "https://github.com/compilersEllie/sheetah"
  url "https://crates.io/api/v1/crates/sheetah-tui/0.1.0/download"
  sha256 "REPLACE_WITH_SHA256_OF_THE_PUBLISHED_TARBALL"
  license "MIT"
  version "0.1.0"

  depends_on "rust" => :build

  def install
    # Build & install the `sheetah-tui` binary from source into the cellar.
    system "cargo", "install", "--locked", "--root", prefix, "--path", "."
  end

  test do
    # `sheetah-tui` opens a full-screen TUI; just assert the binary runs.
    system "#{bin}/sheetah-tui", "--version"
  end
end
