<div class="story-hero" markdown="1">

<p class="eyebrow">Knowledge work · Solo project management</p>

# Solo project management

The task table is the plan. The notes are the reasons. Sheetah keeps the list you work from and the decisions you will forget in one local workspace.

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="Tasks.csv" download>Download the starter table</a></p>

<p class="hero-note">Sample data · 6 tasks · 3 linked notes</p>

</div>

<div class="story-media" markdown="1">

<figure markdown="1">
<img src="../../images/use-cases/project-table.png" alt="Solo project task table in Sheetah with task, status, priority, due date, and owner">
<figcaption><span>The table</span> Task, status, priority, due date. Enough project management for one person.</figcaption>
</figure>

<figure markdown="1">
<img src="../../images/use-cases/project-notes.png" alt="Sprint decision note in Sheetah with decided items, open questions, a log table, and links">
<figcaption><span>The notebook</span> The decisions, the trade-offs, and the things you deliberately did not do.</figcaption>
</figure>

</div>

<section markdown="1">

## The split-brain version

The task list is in a project app. The decision log is in a document. The reason you cut a feature is in a chat thread. The release checklist is in a note nobody opens. The plan and the thinking drift apart until the plan is just a list of words.

For a solo project, the overhead of a full project tool is the problem. You do not need sprints, permissions, and five views. You need a trustworthy list and a place to write down why.

</section>

<section markdown="1">

## In Sheetah

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table half</p>

### Tasks

`Task`, `Status`, `Priority`, `Due`, `Owner`. Filter `Status` to `Doing`, or sort by `Due` when the week gets tight. Priority is text, so you can use your own words instead of a fixed enum. Rename the columns and set their types whenever the table stops fitting the work.

</div>

<div class="half" markdown="1">

<p class="label">The notebook half</p>

### Sprint and decision notes

The sample vault has a sprint note with three sections: decided, open, and a log. The release checklist is its own note, linked from the sprint. Backlinks show every decision that touches the checklist. When someone asks "why did we cut that?", the answer is one search away.

</div>

</div>

</section>

<section class="persona" markdown="1">

<p class="eyebrow">The solo builder</p>

## Three stories

<ol class="stories">
<li><strong>As a solo builder</strong>, I want a task table with status, priority, and due date, <strong>so that</strong> I can decide what to do next without opening a project tool.</li>
<li><strong>As a solo builder</strong>, I want to record the decision and the trade-off in a note, <strong>so that</strong> I do not relitigate the same choice in three weeks.</li>
<li><strong>As a solo builder</strong>, I want the release checklist and the sprint notes in the same workspace, <strong>so that</strong> shipping does not depend on a document I forgot to update.</li>
</ol>

</section>

<section markdown="1">

## Today / Next

<div class="today-next" markdown="1">

<div class="today" markdown="1">

<p class="label">Works today</p>

- A typed task table with sorting and filters
- Named views for "doing" or "waiting"
- Markdown sprint and decision notes
- Wiki links, backlinks, and tag filters
- Full-text search across the workspace
- A command palette for the table commands

</div>

<div class="next" markdown="1">

<p class="label">Next on the roadmap</p>

- Link a task row to its decision note
- A burndown or status chart
- A form for quick capture
- A graph view of project notes
- Calendar and issue-tracker integrations

</div>

</div>

</section>

<section class="closing" markdown="1">

## Try it with the sample data

Import the tasks table, then write the decision you are about to make. The list stays useful; the note keeps it honest.

```bash
cargo run -p sheetah-tui -- import Tasks.csv
```

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="../index.md">All use cases</a></p>

<div class="story-nav">
<a href="../job-search/index.md">← Job search</a>
<a href="../budget/index.md">Next: Budget &amp; expenses →</a>
</div>

</section>
