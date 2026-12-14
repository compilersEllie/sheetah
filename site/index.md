<div class="hero" markdown="1">

<div class="hero-copy" markdown="1">

<p class="eyebrow">Local-first · tables + notes · pre-alpha</p>

# Your tables and notes. Finally on the same page.

Every real project has a structured half and a thinking half: the list you track, and the notes you think in. Sheetah keeps both in one local workspace — a typed table, a Markdown notebook, and files you own. No account, no cloud, no sync subscription.

<p class="hero-cta"><a class="btn btn-primary" href="use-cases/index.md">Find your use case</a> <a class="btn" href="install.md">Install Sheetah</a></p>

<p class="hero-note">Pre-alpha · Linux desktop, terminal, CLI, and an experimental Android shell</p>

</div>

<div class="hero-pair" markdown="1">

<figure markdown="1">
<img src="images/use-cases/research-table.png" alt="A papers table in the Sheetah desktop grid, with the notes list in the Files drawer">
<figcaption><span>The table</span> State you can sort, filter, and trust.</figcaption>
</figure>

<figure markdown="1">
<img src="images/use-cases/research-notes.png" alt="A paper note in the Sheetah notes view, with tags, wiki links, and backlinks">
<figcaption><span>The notebook</span> The why, the sources, the open questions.</figcaption>
</figure>

</div>

</div>

<section class="prose-pair" markdown="1">

## The problem isn't your spreadsheet. It's the gap.

The table holds the state: papers, leads, stock, tasks. The notebook holds the reason: what you learned, who you talked to, what you decided not to do. Keeping them in two apps means two search boxes, two ideas of "the current version," and a trail of links between them that only you can follow.

Sheetah puts both halves in one workspace. The table is a real grid with typed columns, formulas, views, and CSV import. The notebook is a real Markdown vault with wiki links, backlinks, and full-text search. They sit beside each other, in the same local workspace.

<p class="pull">One workspace. Two halves. Nothing leaves your machine.</p>

</section>

<section markdown="1">

## Pick the work you're doing

<div class="story-grid" markdown="1">

<div class="story-card" markdown="1">

[<img src="images/use-cases/research-table.png" alt="Papers table with title, year, venue, status, and rating columns">](use-cases/research/index.md)

<p class="kicker">Research &amp; lit review</p>

### [A reading queue you can trust](use-cases/research/index.md)

One row per paper, one note per paper you finish. Track the queue, keep the thinking.

<p class="card-more"><a href="use-cases/research/index.md">Read the workflow →</a></p>

</div>

<div class="story-card" markdown="1">

[<img src="images/use-cases/job-search-notes.png" alt="Interview note for a platform engineer role with links and backlinks">](use-cases/job-search/index.md)

<p class="kicker">Job search · personal CRM</p>

### [A job search that remembers people](use-cases/job-search/index.md)

A leads table for stage and next step; a note for every conversation and every follow-up.

<p class="card-more"><a href="use-cases/job-search/index.md">Read the workflow →</a></p>

</div>

<div class="story-card" markdown="1">

[<img src="images/use-cases/tabletop-table.png" alt="NPC roster table with faction, role, location, and disposition columns">](use-cases/tabletop/index.md)

<p class="kicker">Tabletop campaign</p>

### [A campaign that survives the week](use-cases/tabletop/index.md)

The cast list in a table, the recaps and clocks in notes. The prep survives the session.

<p class="card-more"><a href="use-cases/tabletop/index.md">Read the workflow →</a></p>

</div>

<div class="story-card" markdown="1">

[<img src="images/use-cases/inventory-table.png" alt="Stock table with SKU, item, on hand, reorder point, supplier, and unit cost">](use-cases/inventory/index.md)

<p class="kicker">Small-business inventory</p>

### [Stock counts plus the supplier brain](use-cases/inventory/index.md)

Stock counts in a typed table, supplier terms and reorder steps in the notebook.

<p class="card-more"><a href="use-cases/inventory/index.md">Read the workflow →</a></p>

</div>

</div>

<p class="center"><a class="btn" href="use-cases/index.md">All eight use cases →</a></p>

</section>

<section markdown="1">

## Two halves, one workspace

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table</p>

### Structure that holds

- Typed columns, inferred or set by hand
- Formulas, named views, sorting, and filters
- Table tags and cell search
- CSV import and export
- Multiple tables in one local SQLite database
- Undo and redo across structural edits

</div>

<div class="half" markdown="1">

<p class="label">The notebook</p>

### Thinking that connects

- Markdown notes with frontmatter title, tags, and aliases
- Wiki links, backlinks, and tag filters
- Markdown previews with headings, tables, and links
- A fuzzy quick switcher and full-text search
- A vault of plain files you can open anywhere
- A command palette, keymap, and CLI over one command layer

</div>

</div>

<p class="center"><a class="btn" href="install.md">Install and open both →</a></p>

</section>

<section markdown="1">

## Built for the work between

<div class="lanes" markdown="1">

<div class="lane" markdown="1">

### PKM & notes people

You already live in Markdown. Sheetah adds a real table for the parts a note is bad at: reading queues, inventories, logs, and anything with a status column.

</div>

<div class="lane" markdown="1">

### Spreadsheet power users

You want typed data and local files without a cloud account. Sheetah gives you the grid, the views, and the formulas, then gets out of the way.

</div>

<div class="lane" markdown="1">

### Researchers & academics

Keep the papers table and the reading notes together. Link the note to its sources, mark the claims to check, and search the whole vault later.

</div>

<div class="lane" markdown="1">

### Small business & ops

Counts, suppliers, and costs in a table. Terms, incidents, and the reorder procedure in a note that the next person can actually find.

</div>

</div>

</section>

<section markdown="1">

## What works today, what comes next

<div class="status-band" markdown="1">

<div class="status-today" markdown="1">

<p class="label">Today</p>

A desktop shell, a terminal UI, a headless CLI, and an experimental Android shell. A local SQLite grid with typed columns, formulas, views, and CSV. A local Markdown vault with links, backlinks, tags, and search.

</div>

<div class="status-next" markdown="1">

<p class="label">Next</p>

Direct table ↔ note links, charts, forms, a query console, and a graph view. Postgres, Borg backup/restore, encryption at rest, and sync are further out. Nothing here is promised until it ships.

</div>

</div>

<p class="muted">Sheetah is pre-alpha (0.x): features land incrementally and the storage format may still change. The honest per-shell matrix lives in <a href="../docs/feature_status.md">Features &amp; status</a>; the plan lives on the <a href="roadmap.md">roadmap</a>.</p>

</section>

<section markdown="1">

## Start in two minutes

From the workspace root, both shells open the same local database and the same notes vault:

```bash
cargo run -p sheetah-gpui   # desktop shell
cargo run -p sheetah-tui    # terminal UI
```

The terminal binary also works as a headless CLI:

```bash
cargo run -p sheetah-tui -- tables
cargo run -p sheetah-tui -- import Papers.csv
cargo run -p sheetah-tui -- show Papers
```

<p class="hero-cta"><a class="btn btn-primary" href="install.md">Install Sheetah</a> <a class="btn" href="../docs/gallery.html">See every screen</a></p>

<p class="muted">Questions, ideas, or a workflow we should add? <a href="https://discord.gg/sRyBUerCc6">Join the Discord</a>.</p>

</section>
