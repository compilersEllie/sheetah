<div class="story-hero" markdown="1">

<p class="eyebrow">Life &amp; home · Tabletop campaign</p>

# Tabletop campaign

The NPC roster is a table. The session recap is a note. Sheetah keeps the cast list and the story in one local workspace, so prep survives the week between sessions.

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="NPCs.csv" download>Download the starter table</a></p>

<p class="hero-note">Sample data · 5 NPCs · 3 linked notes</p>

</div>

<div class="story-media" markdown="1">

<figure markdown="1">
<img src="../../images/use-cases/tabletop-table.png" alt="Tabletop NPC table in Sheetah with name, faction, role, location, and disposition">
<figcaption><span>The table</span> Name, faction, role, location, disposition. The cast at a glance.</figcaption>
</figure>

<figure markdown="1">
<img src="../../images/use-cases/tabletop-notes.png" alt="Session recap note in Sheetah with a recap, loot table, clocks, and links to NPCs">
<figcaption><span>The notebook</span> The recap, the loot, the clocks, and the promises the party made.</figcaption>
</figure>

</div>

<section markdown="1">

## The campaign in fragments

The NPC list is in a spreadsheet. The session recap is in a document. The clock is on an index card. The name of the ferryman is in the group chat. By next session, you are reconstructing the campaign from fragments.

A campaign is a world with state. NPCs have factions, roles, locations, and dispositions. But the story does not fit a grid. It is recaps, clocks, loot, and consequences. You need the roster and the narrative, and you need them to agree.

</section>

<section markdown="1">

## In Sheetah

<div class="halves" markdown="1">

<div class="half" markdown="1">

<p class="label">The table half</p>

### NPCs

`Name`, `Faction`, `Role`, `Location`, `Disposition`. Filter to a faction when the party visits their territory, or sort by location when you are prepping a journey. Add a `Seen` yes/no column when the party starts forgetting who they met.

</div>

<div class="half" markdown="1">

<p class="label">The notebook half</p>

### Session notes

Each session gets a recap: what happened, what was looted, which clocks advanced, and what the party promised. Wiki links point at people and places. A campaign index note links every session, so backlinks show the history of any NPC or location you mention.

</div>

</div>

</section>

<section class="persona" markdown="1">

<p class="eyebrow">The game master</p>

## Three stories

<ol class="stories">
<li><strong>As a game master</strong>, I want the NPC roster in a filtered table, <strong>so that</strong> I can find everyone in a faction without rereading my notes.</li>
<li><strong>As a game master</strong>, I want a recap note per session with loot and clocks, <strong>so that</strong> the next session starts where the last one ended.</li>
<li><strong>As a game master</strong>, I want to search every note for an NPC or a place, <strong>so that</strong> a promise made six sessions ago does not disappear.</li>
</ol>

</section>

<section markdown="1">

## Today / Next

<div class="today-next" markdown="1">

<div class="today" markdown="1">

<p class="label">Works today</p>

- A typed NPC table with filters and named views
- A Markdown recap with headings, lists, and tables
- Wiki links and backlinks for people and places
- Prep notes and unresolved promises in the same vault
- Full-text search across the campaign
- CSV export for a player-facing handout

</div>

<div class="next" markdown="1">

<p class="label">Next on the roadmap</p>

- Link an NPC row to their note
- A relationship or faction graph
- A form for capturing a session from a phone
- Charts for session pacing
- Sync for a shared campaign workspace

</div>

</div>

</section>

<section class="closing" markdown="1">

## Try it with the sample data

Import the NPC roster, then write the recap after the next session. The table remembers who; the note remembers why.

```bash
cargo run -p sheetah-tui -- import NPCs.csv
```

<p class="hero-cta"><a class="btn btn-primary" href="../../install.md">Install Sheetah</a> <a class="btn" href="../index.md">All use cases</a></p>

<div class="story-nav">
<a href="../health/index.md">← Health &amp; habits</a>
<a href="../inventory/index.md">Next: Small-business inventory →</a>
</div>

</section>
