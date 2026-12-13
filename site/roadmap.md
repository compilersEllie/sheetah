# Roadmap

Sheetah is pre-alpha (0.x): the core works today, and the plan below is direction, not a delivery promise. Detail lives in the linked roadmaps; [Features & status](../docs/feature_status.md) is the per-shell truth table.

## Today

The workspace you can use now:

- **Spreadsheets** — typed SQLite columns (inferred or pinned manually), formulas, sort/filter views, multiple tables and named views, CSV import/export, undo/redo, and a shared command palette.
- **Notes/PKM** — Markdown notes with frontmatter, wiki links/backlinks/embeds, task checkboxes, tag filters, quick switcher, and full-text search.
- **Four shells, one model** — GPUI desktop, terminal UI + headless CLI, and an experimental Android shell, all dispatched through the same `Command` layer.
- **Local-first storage** — SQLite on your machine, plain-JSON settings, themes — no server or account in between.

## Next

Where active work is pointed:

- **Notes depth** — richer rendering and vault ergonomics (media, properties, graph-adjacent navigation) per the [notes roadmap](../docs/notes_pkm_roadmap.md).
- **Table maturity** — finishing the [table roadmap](../docs/table_roadmap.md) slices: views, tags, structural editing polish, and search at scale.
- **Workspace backends** — more storage choices behind the same backend trait (CSV and beyond), so workspaces are not tied to one format forever.

## Later

Explored, not yet scheduled — no mock-ups, no dates:

- **Visuals** — charts and a graph view over tables and note links.
- **Capture** — forms and a query console over the same tables.
- **Storage & safety** — additional backends (e.g. Postgres), Borg backup/restore, and encryption at rest.
- **Platforms** — Windows/macOS packaging catches up with Linux; the Android shell matures from experimental.

## Principles

- **Your files, your machine** — local-first and offline-first; SQLite is the source of truth today.
- **One model, every shell** — features land in `sheetah-model` and its command layer first, then surface in each frontend.
- **Commands, not direct calls** — every user action is a dispatchable `Command`, so the palette, keys, CLI, and tests all drive the same code paths.
- **Honest status** — planned means planned: this page and [Features & status](../docs/feature_status.md) say what works today, per shell.

See also [Project status](../docs/current_state.md) for the implemented-state snapshot, and the [gallery](../docs/gallery.html) for what the current UI looks like.
