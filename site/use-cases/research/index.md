<div class="story-hero" markdown="1">

<p class="eyebrow">Knowledge work · Research &amp; lit review</p>

# Research &amp; lit review

Your papers table tracks what you have read. Your notes hold what you thought. Sheetah keeps the queue and the thinking beside each other instead of in two apps.

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="Papers.csv" download>Download the starter table</a></p>

<p class="hero-note">Sample data · 6 papers · 4 linked notes</p>

</div>

<div class="story-media" markdown="1">

<figure markdown="1">
<img src="../../images/use-cases/research-table.png" alt="Papers table in Sheetah with title, year, venue, status, and rating columns, and the notes list in the Files drawer">
<figcaption><span>The table</span> One row per paper. Typed year and rating. A status for the queue.</figcaption>
</figure>

<figure markdown="1">
<img src="../../images/use-cases/research-notes.png" alt="Paper note in Sheetah with tags, a summary, claims to check, quotes, and links">
<figcaption><span>The notebook</span> The summary, the claims to check, the quote, and the questions left open.</figcaption>
</figure>

</div>

<section markdown="1">

## The split-brain version

The reading list lives in a spreadsheet or a reference manager. The notes live in a Markdown vault. The PDF lives somewhere else again. Every time you sit down to work, you rebuild the context: which paper was next, why you saved it, and what you wanted to check.

The table is good at the queue: title, year, venue, status, rating. The notebook is good at the thinking: the argument, the caveats, the quote, the follow-up. Neither format is wrong. Separating them is.

</section>

<section markdown="1">

## In Sheetah

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table half</p>

### Papers

The starter table has one row per paper with `Title`, `Year`, `Venue`, `Status`, and `Rating`. Year and rating are number columns, so they sort numerically and blank ratings stay visible as blanks. Filter `Status` to `Queued` when you want the next thing to read.

</div>

<div class="half" markdown="1">

<p class="label">The notebook half</p>

### Reading notes

The sample vault has a note for the paper you actually finished. Frontmatter gives it a title, tags, and aliases. Wiki links point to related papers; backlinks show what points back. The claims to check sit right below the summary, next to the quote.

</div>

</div>

</section>

<section class="persona" markdown="1">

<p class="eyebrow">The researcher</p>

## Three stories

<ol class="stories">
<li><strong>As a researcher</strong>, I want one queue for the papers I have not read yet, <strong>so that</strong> I stop rebuilding the list from browser tabs every Monday.</li>
<li><strong>As a researcher</strong>, I want a note per paper with the claims I still need to verify, <strong>so that</strong> a second read starts from what I already know.</li>
<li><strong>As a researcher</strong>, I want to search the whole vault for a concept, <strong>so that</strong> the paper I half-remember does not stay half-remembered.</li>
</ol>

</section>

<section markdown="1">

## Today / Next

<div class="today-next" markdown="1">

<div class="today" markdown="1">

<p class="label">Works today</p>

- Typed columns with inferred or manual schemas
- Sorting, filters, and named views per table
- CSV import for the starter table
- Markdown notes with tags, aliases, and frontmatter
- Wiki links, backlinks, and full-text search
- One workspace, both halves, all local

</div>

<div class="next" markdown="1">

<p class="label">Next on the roadmap</p>

- Link a note directly to a table row
- Charts over rating and reading pace
- Forms for capturing a paper from a phone
- A query console over the table
- Postgres and backup/restore

</div>

</div>

</section>

<section class="closing" markdown="1">

## Try it with the sample data

Download the papers table and import it. The screenshots above are that exact table; the notes are one short file per paper, so the first one takes five minutes.

```bash
cargo run -p sheetah-tui -- import Papers.csv
```

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="../index.md">All use cases</a></p>

<div class="story-nav">
<a href="../index.md">← All use cases</a>
<a href="../book/index.md">Next: Writing a book →</a>
</div>

</section>
