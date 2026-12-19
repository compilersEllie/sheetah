# Install Sheetah

Sheetah is pre-alpha (0.x). Packages are built for Linux x86_64 today; Windows and macOS binaries are future work.

## Download a package

Grab the latest `.deb`, `.rpm`, `.tar.gz`, or shell installer from [GitHub Releases](https://github.com/compilersEllie/sheetah/releases). On macOS or Linux you can also use the Homebrew formula in [compilersEllie/homebrew-tap](https://github.com/compilersEllie/homebrew-tap).

## Or install from crates.io

```bash
cargo install sheetah-tui    # terminal UI + headless CLI
cargo install sheetah-gpui   # desktop app
```

The desktop app needs a few Linux system libraries first:

```bash
sudo apt install libfontconfig-dev librust-xkbcommon-dev
```

## Run it from source

From a checkout of the repo:

```bash
cargo run -p sheetah-gpui   # desktop app
cargo run -p sheetah-tui    # terminal UI
```

Both open the same `sheetah.sqlite` in the current directory and seed a first table (`Sheet1`) on first run.

## Android

The Android app (Parallax) builds from source — see its [README](../sheetah-parallax/README.md) for the toolchain (Rust, JDK 17, Android SDK/NDK, `cargo-parallax`).

## Headless CLI

The terminal binary also runs headless against the same database — handy in scripts:

```bash
cargo run -p sheetah-tui -- tables
cargo run -p sheetah-tui -- show Sheet1
cargo run -p sheetah-tui -- new
cargo run -p sheetah-tui -- import leads.csv
cargo run -p sheetah-tui -- export Sheet1 out.csv
cargo run -p sheetah-tui -- commands
```

## Settings

Configuration lives in `~/.config/sheetah/settings.json` (global), overridden per workspace by `sheetah.settings.json` and by `sheetah.workspace.json` when present (workspace config, which can also carry settings and backends). The active workspace comes from `SHEETAH_WORKSPACE_DIR`, `active_workspace`, or the current directory (the CLI also accepts `--workspace DIR`). See [Settings](../docs/settings.md) for every option, and [Commands & shortcuts](../docs/commands.md) for the keymap.

Stuck, or curious what other people do with it? Join the [Sheetah Discord server](https://discord.gg/sRyBUerCc6) to ask questions, share ideas, or follow release announcements.

Next: [take the quick tour in the gallery](../docs/gallery.html), or [browse the documentation](../docs/).
