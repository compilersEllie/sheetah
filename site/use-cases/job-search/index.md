<div class="story-hero" markdown="1">

<p class="eyebrow">Knowledge work · Personal CRM</p>

# Job search

A job search is a pipeline with people in it. The leads table holds the stage and the next step. The notes hold what you learned in every conversation.

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="Leads.csv" download>Download the starter table</a></p>

<p class="hero-note">Sample data · 5 leads · 3 linked notes</p>

</div>

<div class="story-media" markdown="1">

<figure markdown="1">
<img src="../../images/use-cases/job-search-table.png" alt="Job leads table in Sheetah with company, role, stage, contact, next step, and updated date">
<figcaption><span>The table</span> Company, role, stage, contact, next step. The pipeline without a CRM subscription.</figcaption>
</figure>

<figure markdown="1">
<img src="../../images/use-cases/job-search-notes.png" alt="Interview note in Sheetah for a platform engineer role, with people, interview notes, follow-ups, and backlinks">
<figcaption><span>The notebook</span> The people, the questions, the follow-up, and what you actually thought.</figcaption>
</figure>

</div>

<section markdown="1">

## The spreadsheet and the human part

The application tracker is one spreadsheet, and everything human about the search spreads across emails, notes apps, and messages you send yourself. The question you meant to ask about on-call is still in your drafts.

The table is good at the pipeline: stage, next step, date. The notebook is good at the human part: who you met, what they cared about, what you want to ask next. When they live apart, follow-ups are the first thing to slip.

</section>

<section markdown="1">

## In Sheetah

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table half</p>

### Leads

The starter table has `Company`, `Role`, `Stage`, `Contact`, `Next step`, and `Updated`. Filter to `Interview` when you are preparing, or sort by `Updated` when you are deciding who to chase. `Updated` stays a date column, so the order is real, not alphabetical.

</div>

<div class="half" markdown="1">

<p class="label">The notebook half</p>

### Interview notes

One note per company: the role, the people, the interview notes, and the follow-up. A short next-actions list keeps the follow-ups visible. A job-search index note links every company note together, so backlinks show the whole search from any one conversation.

</div>

</div>

</section>

<section class="persona" markdown="1">

<p class="eyebrow">The job hunter</p>

## Three stories

<ol class="stories">
<li><strong>As a job hunter</strong>, I want every application's stage and next step in one table, <strong>so that</strong> no follow-up depends on remembering it.</li>
<li><strong>As a job hunter</strong>, I want a note for each company with the people and the questions I asked, <strong>so that</strong> the next interview starts from context instead of a blank page.</li>
<li><strong>As a job hunter</strong>, I want to search across every interview note, <strong>so that</strong> I can reuse a good answer without hunting through old documents.</li>
</ol>

</section>

<section markdown="1">

## Today / Next

<div class="today-next" markdown="1">

<div class="today" markdown="1">

<p class="label">Works today</p>

- A typed leads table with stage and next step
- Date columns and per-view sorting and filters
- One Markdown note per company
- Wiki links, backlinks, and full-text search
- CSV import and export
- Multiple tables if you want a separate archive

</div>

<div class="next" markdown="1">

<p class="label">Next on the roadmap</p>

- Link a lead row to its company note
- A stage-count chart for the pipeline
- A form for capturing a lead from a phone
- A dated follow-up view
- Sync across devices

</div>

</div>

</section>

<section class="closing" markdown="1">

## Try it with the sample data

Import the leads table and write the first company note before the next call. Future you will be grateful.

```bash
cargo run -p sheetah-tui -- import Leads.csv
```

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="../index.md">All use cases</a></p>

<div class="story-nav">
<a href="../book/index.md">← Writing a book</a>
<a href="../project/index.md">Next: Solo project management →</a>
</div>

</section>
