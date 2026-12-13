# Search

One index-backed search implementation in `sheetah-model`
(`src/search_index.rs`), used for note bodies and spreadsheet cells.

## Query syntax

- Plain text: case-insensitive substring (`tent` finds `Tent`).
- `/pattern/`: a `regex`-crate regular expression, case-sensitive as written
  (`/te.t/`, `/^Sheet\d+/`). An invalid pattern matches nothing; cell search
  reports `error: invalid regex: ...` in the status line.

## Index

`TextSearchIndex` stores each document's text under a caller-chosen `u64` id
(note position, or `row << 32 | column` for cells) plus a trigram inverted
index (lowercased 3-char sequences → posting lists).

- Literal queries of 3+ chars intersect the query trigrams' posting lists
  and verify the survivors against the stored text. Shorter queries scan.
- Regex queries extract a *required literal* from the pattern's Hir
  (mandatory concatenation/repetition parts only — alternations are not
  required) and narrow by that literal's trigrams when one exists;
  verification always runs the real regex, so narrowing affects speed only.
- A compressed BWT/FM-index was considered and rejected for now: it serves
  exact substring search over a compressed corpus, which fits neither the
  small local corpora nor regex verification. The trigram index matches the
  existing substring semantics and extends to both corpora.

## Consumers

- Notes unified search (`NotesSearchMode::Search` in `notes_session.rs`): one overlay for
  quick-switch and full-text alike (both the `notes.quick_switch` Ctrl+P and
  `notes.full_text_search` Ctrl+F chords open it). Fuzzy title/alias/tag hits rank first
  (a note that also matches in the body keeps its fuzzy position and shows the body
  snippet), then body-only hits; `/regex/` queries search bodies only. The trigram index
  over note bodies is cached in the session (`search_body_hits` builds it once from the
  store and reuses it across keystrokes, invalidated at every mutation funnel —
  save/create/delete/rename/refresh), so repeated searches touch no store IO.
- Cell search (`SpreadsheetSession::search_cells`) keeps a maintained index
  for the active table, keyed by `(cells_version, table_id)` and rebuilt
  when stale. The palette's multi-step **Search cells…** flow
  (`table.search`) runs it, stores hits in state, selects the first visible
  hit, and reports the count in the status line.
