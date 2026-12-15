<div class="story-hero" markdown="1">

<p class="eyebrow">Knowledge work · Writing a book</p>

# Writing a book

The chapter table tells you where the manuscript stands. The notes tell you what you meant. Sheetah keeps the tracker and the drafting notebook in one local workspace.

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="Chapters.csv" download>Download the starter table</a></p>

<p class="hero-note">Sample data · 6 chapters · 4 linked notes</p>

</div>

<div class="story-media" markdown="1">

<figure markdown="1">
<img src="../../images/use-cases/book-table.png" alt="Chapters table in Sheetah with chapter number, title, status, point of view, and word count">
<figcaption><span>The table</span> Chapter, POV, status, word count. The manuscript's state at a glance.</figcaption>
</figure>

<figure markdown="1">
<img src="../../images/use-cases/book-notes.png" alt="Chapter note in Sheetah with a scene list, open decisions, a line to keep, and links to other chapters">
<figcaption><span>The notebook</span> Scenes, open decisions, lines to keep, and links to the chapters they touch.</figcaption>
</figure>

</div>

<section markdown="1">

## Four open tabs before the first sentence

The word-count tracker is a spreadsheet. The outline is a document. The scene notes are in another document. The line you refuse to lose is in your phone. By the time you sit down to draft, you have four places to check before you can write a sentence.

A book is a project with state. Chapters have a POV, a status, and a word count. But the work of writing is not tabular: it is scenes, decisions, motifs, and lines. You need both, and you need them close together.

</section>

<section markdown="1">

## In Sheetah

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table half</p>

### Chapters

`Chapter` and `Words` are number columns; `Status` and `POV` are text. Sort by chapter to read the book in order, or filter to `Outline` when you are planning rather than drafting. The table is the answer to "where am I?" without opening a single document.

</div>

<div class="half" markdown="1">

<p class="label">The notebook half</p>

### The outline and chapter notes

The sample vault has an outline note and one note per chapter. Chapter notes hold the scene list, the open decisions, and the lines worth keeping. Wiki links connect a chapter to the chapters it touches; backlinks show every note that mentions it.

</div>

</div>

</section>

<section class="persona" markdown="1">

<p class="eyebrow">The novelist</p>

## Three stories

<ol class="stories">
<li><strong>As a novelist</strong>, I want to see every chapter's status and word count in one place, <strong>so that</strong> I know what to draft next without rereading the manuscript.</li>
<li><strong>As a novelist</strong>, I want a note per chapter with the scenes and open decisions, <strong>so that</strong> I can pick up a chapter after a week away.</li>
<li><strong>As a novelist</strong>, I want to search for a character or a place across every note, <strong>so that</strong> continuity does not depend on my memory.</li>
</ol>

</section>

<section markdown="1">

## Today / Next

<div class="today-next" markdown="1">

<div class="today" markdown="1">

<p class="label">Works today</p>

- A typed chapters table with status and word count
- Sorting and filters for drafting or planning
- A Markdown outline and chapter notes
- Wiki links, backlinks, and aliases
- Full-text search across the vault
- CSV export for a backup or a beta reader

</div>

<div class="next" markdown="1">

<p class="label">Next on the roadmap</p>

- Link a chapter row to its note
- A word-count chart over time
- Forms for capturing a scene from a phone
- A graph view of character and place links
- Borg backup for the whole workspace

</div>

</div>

</section>

<section class="closing" markdown="1">

## Try it with the sample data

Import the chapter tracker, then write the first chapter note. The table gives you the state; the note gives you the next sentence.

```bash
cargo run -p sheetah-tui -- import Chapters.csv
```

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="../index.md">All use cases</a></p>

<div class="story-nav">
<a href="../research/index.md">← Research &amp; lit review</a>
<a href="../job-search/index.md">Next: Job search →</a>
</div>

</section>
