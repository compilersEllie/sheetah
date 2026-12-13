<div class="hero" markdown="1">

<p class="eyebrow">Local-first · Desktop, terminal &amp; Android · Pre-alpha</p>

# Spreadsheets and notes, one workspace on your machine

Sheetah combines an editable spreadsheet grid with linked Markdown notes — no server, no account, no sync subscription. Your tables, notes, and settings live in local files you own, and the same workspace opens the same way everywhere.

<p class="hero-cta"><a class="btn btn-primary" href="../docs/gallery.html">See it in action</a> <a class="btn" href="install.md">Install Sheetah</a></p>

<a href="../docs/gallery.html#multi-table"><img src="../docs/screenshots/multi-table.png" alt="Sheetah desktop shell with the table grid and Files drawer"></a>

</div>

## Everything in one place

<div class="feature-grid" markdown="1">

<div class="feature-card" markdown="1">

### Spreadsheets that behave

Typed columns with inferred or manual schemas, formulas (`=SUM(A1:A4)`), per-view sorting and filters, named views, table tags, and CSV import/export. Invalid input is caught in the cell — it's never silently committed.

<a href="../docs/gallery.html#formulas">Formulas in the gallery →</a>

</div>

<div class="feature-card" markdown="1">

### Notes that connect

Markdown notes with frontmatter, wiki links and backlinks, embeds and transclusion, task checklists you can tick in place, a fuzzy quick-switcher (Ctrl+P), and full-text search (Ctrl+F).

<a href="../docs/gallery.html#notes-view">Notes in the gallery →</a>

</div>

<div class="feature-card" markdown="1">

### One command system, everywhere

Press `:` and every action — new table, import CSV, sort, settings — is one fuzzy search away. The same command registry drives the desktop, terminal, Android, and CLI shells, and your shortcuts and pins carry across.

<a href="../docs/gallery.html#gpui-command-palette">The palette in the gallery →</a>

</div>

<div class="feature-card" markdown="1">

### Yours, offline

Tables live in a local SQLite database; settings are plain JSON in `~/.config/sheetah/` and your workspace. Nothing phones home, and most of the app works with the network unplugged — because there is no network.

<a href="../docs/gallery.html#gpui-settings">Settings &amp; storage →</a>

</div>

<div class="feature-card" markdown="1">

### Every screen you use

A native desktop shell, a keyboard-first terminal UI, a touch Android shell, and a headless CLI for scripts — all over one shared Rust model, so a table looks and behaves the same everywhere.

<a href="../docs/gallery.html#tui">The terminal UI →</a>

</div>

<div class="feature-card" markdown="1">

### Fast, honest grids

Numbers sort numerically, text sorts naturally (`item2` before `item10`), blanks always last. Column types are validated as you type, and sorting/filtering is a view — your stored row order is never touched.

<a href="../docs/gallery.html#gpui-sort-ascending">Sorting in the gallery →</a>

</div>

</div>

## See it in action

<div class="showcase">

<figure><a href="../docs/gallery.html#formulas"><img src="../docs/screenshots/formulas.png" alt="Grid with =SUM(A1:A4) showing 100"></a><figcaption>Formulas recalculate in dependency order.</figcaption></figure>

<figure><a href="../docs/gallery.html#notes-editing"><img src="../docs/screenshots/notes-editing.png" alt="Notes editor with live preview, cursor, and selection"></a><figcaption>Notes stay pretty-rendered — except the line you're editing.</figcaption></figure>

<figure><a href="../docs/gallery.html#sheet-dark"><img src="../sheetah-parallax/docs/screenshots/sheet-dark.png" alt="Sheetah spreadsheet grid on Android"></a><figcaption>Same workspace, thumb-sized: the Android shell.</figcaption></figure>

</div>

<p style="text-align:center"><a class="btn btn-primary" href="../docs/gallery.html">Browse the full gallery</a></p>

## Quick start

From the workspace root, both shells open the same local database:

```bash
cargo run -p sheetah-gpui   # desktop shell
cargo run -p sheetah-tui    # terminal UI
```

The terminal binary doubles as a headless CLI:

```bash
cargo run -p sheetah-tui -- tables
cargo run -p sheetah-tui -- show Sheet1
cargo run -p sheetah-tui -- import leads.csv
```

[Install options & quick-start guide →](install.md)

## Honest by design

Sheetah is **pre-alpha (0.x)**: features land incrementally and the storage format may still change. Charts, forms, and backup/restore are planned, not promised. Today's per-shell feature table is kept current in [Features & status](../docs/feature_status.md), and [Project status](../docs/current_state.md) snapshots what is actually implemented.
