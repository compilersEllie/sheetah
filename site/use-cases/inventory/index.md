<div class="story-hero" markdown="1">

<p class="eyebrow">Business &amp; ops · Small-business inventory</p>

# Small-business inventory

Stock counts belong in a table. Supplier terms, incidents, and the reorder procedure belong in a note. Sheetah keeps both in one local workspace the next person can actually use.

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="Stock.csv" download>Download the starter table</a></p>

<p class="hero-note">Sample data · 7 SKUs · 3 linked notes</p>

</div>

<div class="story-media" markdown="1">

<figure markdown="1">
<img src="../../images/use-cases/inventory-table.png" alt="Stock table in Sheetah with SKU, item, on hand, reorder point, supplier, and unit cost">
<figcaption><span>The table</span> SKU, item, on hand, reorder point, supplier, unit cost. The count you can trust.</figcaption>
</figure>

<figure markdown="1">
<img src="../../images/use-cases/inventory-notes.png" alt="Supplier note in Sheetah with contact, terms, standing order, incidents, and links">
<figcaption><span>The notebook</span> Terms, contacts, incidents, and the reorder steps that do not fit in a cell.</figcaption>
</figure>

</div>

<section markdown="1">

## The count and the know-how

The stock count is in a spreadsheet. The supplier terms are in an email. The reorder procedure is in someone's head. The incident where a delivery came up short is in a message thread. The count says what you have; nothing says what to do about it.

Inventory is a table with an operating manual. The table answers "what is low?" The notes answer "who do I call, what did we agree, and what went wrong last time?" A business needs both, and it needs them without a cloud subscription.

</section>

<section markdown="1">

## In Sheetah

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table half</p>

### Stock

`SKU`, `Item`, `On hand`, `Reorder at`, `Supplier`, `Unit cost`. `On hand` and `Reorder at` are number columns, so sorting puts the next reorder at the top of the list. `Unit cost` stays numeric, ready for a formula when you want stock value.

</div>

<div class="half" markdown="1">

<p class="label">The notebook half</p>

### Suppliers and SOPs

Each supplier gets a note: contact, terms, lead time, standing order, and incidents. The reorder procedure is its own note, linked from the supplier index. When someone new takes over the ordering, the table gives them the count and the notes give them the context.

</div>

</div>

</section>

<section class="persona" markdown="1">

<p class="eyebrow">The shop owner</p>

## Three stories

<ol class="stories">
<li><strong>As a shop owner</strong>, I want stock counts and reorder points in one table, <strong>so that</strong> "what is low?" is a filter, not a walk around the storeroom.</li>
<li><strong>As a shop owner</strong>, I want supplier terms and incidents in a note, <strong>so that</strong> the next order starts from the agreement, not from memory.</li>
<li><strong>As a shop owner</strong>, I want the inventory and the procedures in one local workspace, <strong>so that</strong> operations do not depend on a cloud account or one person's inbox.</li>
</ol>

</section>

<section markdown="1">

## Today / Next

<div class="today-next" markdown="1">

<div class="today" markdown="1">

<p class="label">Works today</p>

- A typed stock table with number and text columns
- Sorting, named views, and a filter per supplier
- Formula cells for stock value
- Supplier notes with terms, contacts, and incidents
- A reorder SOP linked from the supplier index
- CSV import and export for a stocktake

</div>

<div class="next" markdown="1">

<p class="label">Next on the roadmap</p>

- Link a stock row to its supplier note
- A low-stock chart or dashboard
- A form for stocktake from a phone
- A query console for reorder lists
- Borg backup and encryption at rest

</div>

</div>

</section>

<section class="closing" markdown="1">

## Try it with the sample data

Import the stock table and write the supplier note before the next order. The count is the easy part; the context is what saves the reorder.

```bash
cargo run -p sheetah-tui -- import Stock.csv
```

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="../index.md">All use cases</a></p>

<div class="story-nav">
<a href="../tabletop/index.md">← Tabletop campaign</a>
<a href="../index.md">All use cases →</a>
</div>

</section>
