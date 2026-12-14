<div class="story-hero" markdown="1">

<p class="eyebrow">Life &amp; home · Budget &amp; expenses</p>

# Budget &amp; expenses

Transactions belong in a table. The reason you spent differently this month belongs in a note. Sheetah keeps the ledger and the monthly review together.

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="Expenses.csv" download>Download the starter table</a></p>

<p class="hero-note">Sample data · 7 transactions · 3 linked notes</p>

</div>

<div class="story-media" markdown="1">

<figure markdown="1">
<img src="../../images/use-cases/budget-table.png" alt="Expenses table in Sheetah with date, category, description, and amount">
<figcaption><span>The table</span> Date, category, description, amount. The month as it actually happened.</figcaption>
</figure>

<figure markdown="1">
<img src="../../images/use-cases/budget-notes.png" alt="Monthly budget review note in Sheetah with totals, what changed, what to watch, and next-month decisions">
<figcaption><span>The notebook</span> What changed, what to watch, and what to do next month.</figcaption>
</figure>

</div>

<section markdown="1">

## The split-brain version

The transactions are in a spreadsheet. The budget is in an app. The monthly review is a note on your phone. The decision to cut a subscription is in a conversation. Next month, nobody remembers why the grocery number changed.

A budget is a table with a story. The table is the evidence; the note is the interpretation. Without the note, the numbers repeat. Without the table, the note has nothing to stand on.

</section>

<section markdown="1">

## In Sheetah

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table half</p>

### Expenses

`Date` is a date column and `Amount` is a number column, so sorting and filtering behave the way you expect. Filter `Category` to `Groceries` for a weekly check, or add a `=SUM` cell for the month. The stored rows stay untouched; views do the rearranging.

</div>

<div class="half" markdown="1">

<p class="label">The notebook half</p>

### Monthly reviews

The review note holds the totals, what changed, and what to watch. The next-month list turns "cancel the storage plan" into a task. A link back to the previous month keeps the comparison honest, and backlinks show every review that mentions a category or a goal.

</div>

</div>

</section>

<section class="persona" markdown="1">

<p class="eyebrow">The budgeter</p>

## Three stories

<ol class="stories">
<li><strong>As a budgeter</strong>, I want every transaction in a typed table, <strong>so that</strong> sorting and totals do not depend on a formula I copied from a template.</li>
<li><strong>As a budgeter</strong>, I want a monthly review note that explains what changed, <strong>so that</strong> next month starts from a decision instead of a surprise.</li>
<li><strong>As a budgeter</strong>, I want the ledger and the review in the same local workspace, <strong>so that</strong> my finances are not spread across a cloud app and a notes service.</li>
</ol>

</section>

<section markdown="1">

## Today / Next

<div class="today-next" markdown="1">

<div class="today" markdown="1">

<p class="label">Works today</p>

- Date and number columns with real sorting
- Filters and named views per table
- Formulas such as `=SUM` for monthly totals
- A Markdown review note with links and tags
- Wiki links and backlinks between reviews
- CSV import and export for your bank's export

</div>

<div class="next" markdown="1">

<p class="label">Next on the roadmap</p>

- Link a transaction to its review note
- Charts for spending by category
- A form for capturing a receipt
- A query console for ad-hoc totals
- Encryption at rest

</div>

</div>

</section>

<section class="closing" markdown="1">

## Try it with the sample data

Import the expenses table and write the first monthly review. The point is not prettier numbers; it is a decision you can find later.

```bash
cargo run -p sheetah-tui -- import Expenses.csv
```

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="../index.md">All use cases</a></p>

<div class="story-nav">
<a href="../project/index.md">← Solo project management</a>
<a href="../health/index.md">Next: Health &amp; habits →</a>
</div>

</section>
