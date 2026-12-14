<div class="story-hero" markdown="1">

<p class="eyebrow">Life &amp; home · Health &amp; habits</p>

# Health &amp; habits

A daily log is a table. A weekly review is a note. Sheetah keeps the measurements and the meaning in one local workspace, so a pattern can become a decision.

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="Daily%20log.csv" download="Daily log.csv">Download the starter table</a></p>

<p class="hero-note">Sample data · 6 days · 4 linked notes</p>

</div>

<div class="story-media" markdown="1">

<figure markdown="1">
<img src="../../images/use-cases/health-table.png" alt="Daily health log table in Sheetah with date, sleep, steps, mood, and resting heart rate">
<figcaption><span>The table</span> Sleep, steps, mood, resting heart rate. One row per day, typed columns.</figcaption>
</figure>

<figure markdown="1">
<img src="../../images/use-cases/health-notes.png" alt="Weekly health review note in Sheetah with averages, patterns, and the next experiment">
<figcaption><span>The notebook</span> The weekly review where the pattern becomes a change worth trying.</figcaption>
</figure>

</div>

<section markdown="1">

## The split-brain version

The daily numbers are in a tracker. The weekly reflection is in a journal. The habit experiment is in a note on your phone. The reason you stopped the experiment is nowhere. The data accumulates; the learning does not.

A health log has two jobs. It records what happened, and it helps you decide what to change. A table is good at the first. A note is good at the second. Keeping them apart makes both weaker.

</section>

<section markdown="1">

## In Sheetah

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table half</p>

### Daily log

`Date` is a date column; `Sleep`, `Steps`, and `Resting HR` are numbers. Sort by date, or add a formula cell for a weekly average. `Mood` is text, so it can hold your own vocabulary instead of a fixed scale.

</div>

<div class="half" markdown="1">

<p class="label">The notebook half</p>

### Weekly reviews

The review note holds the averages, the patterns, and the next experiment. A short task list keeps the experiment actionable. Each experiment gets a note with a hypothesis, and backlinks show every review that mentions it. The point is not more tracking; it is closing the loop.

</div>

</div>

</section>

<section class="persona" markdown="1">

<p class="eyebrow">The habit-keeper</p>

## Three stories

<ol class="stories">
<li><strong>As a habit-keeper</strong>, I want a daily log with typed numbers, <strong>so that</strong> a week's average is arithmetic, not a guess.</li>
<li><strong>As a habit-keeper</strong>, I want a weekly review note that names the pattern, <strong>so that</strong> I change one thing instead of everything at once.</li>
<li><strong>As a habit-keeper</strong>, I want the log and the reviews in the same local workspace, <strong>so that</strong> personal health data does not leave my machine.</li>
</ol>

</section>

<section markdown="1">

## Today / Next

<div class="today-next" markdown="1">

<div class="today" markdown="1">

<p class="label">Works today</p>

- Date and number columns for a daily log
- Sorting, filters, and named views
- Formula cells for averages and totals
- Weekly review notes with links and backlinks
- Wiki links and backlinks for experiments
- Full-text search across the vault

</div>

<div class="next" markdown="1">

<p class="label">Next on the roadmap</p>

- Link a day to its review note
- A sleep or step trend chart
- A form for logging from a phone
- A graph view of experiments and reviews
- Encryption at rest and backup/restore

</div>

</div>

</section>

<section class="closing" markdown="1">

## Try it with the sample data

Import the daily log and write the first weekly review. The table is the evidence; the note is the decision.

```bash
cargo run -p sheetah-tui -- import \
  "Daily log.csv"
```

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="../index.md">All use cases</a></p>

<div class="story-nav">
<a href="../budget/index.md">← Budget &amp; expenses</a>
<a href="../tabletop/index.md">Next: Tabletop campaign →</a>
</div>

</section>
