# Branding — settled direction (prototype)

Status: **settled and implemented** (2026-12-11). This records the brainstorming/grilling outcome and the
prototype assets in `assets/branding/prototype/`. The icon is now wired into the GPUI titlebar and
packaging (see below); the Warm Pelt palette remains an unpromoted experiment.

## Decision: Rising Bars is the app icon

`assets/branding/prototype/icons/rising-bars.svg` (256×256):

- Tile: `#17120F` rounded rect, inset 8px, radius 24px.
- Five bars, all 24px wide with 12px gaps (x = 44, 80, 116, 152, 188), bottoms aligned at y=184,
  heights 32 / 52 / 78 / 108 / 142px, symmetric 36px margins inside the tile.
- Bar colours (left → right): `#8A7663`, `#B99B78`, `#D8BE96`, `#ED8F2F`, `#F07F24`.
- Axis rule: `#D8BE96`, x=36, y=196, 184×8px.
- Strict 90° geometry — rectangles only, no rotations or offsets. Neatness and recognisability
  (a chart anyone reads instantly) beat literal cheetah imagery; the final orange bar carries the
  "cheetah" accent and the speed/growth story.

Rejected alternatives (prototype variants A and C): the 3×3 cell grid read as generic/Tailscale-like;
the 2×3 sheet-of-cells read as a child's drawing; all soft/rounded and diamond variants were too playful.

## Parked: literal cheetah art

Whole-cheetah and head drafts live in `assets/branding/prototype/art/` and are **parked**: every
hand-drawn iteration was judged too messy, and the closest version was a recolour of a stock-template
reference (too close to ship as a brand mark). Revisit only with a genuinely original pose or a proper
illustration pass. The endorsed reference's construction language (hairpin hind paw, shared diagonal,
hook front leg, inner Z) is documented in the prototype history if it is ever revived.
Spots-as-cells/nodes remains a *logo-concept* idea only — it is not a UI redesign direction.

## Settled inputs from grilling

- **Orange is an owned accent** (selection/focus/primary action, ~5–10% of a screen), not a theme option.
- **Tone:** quietly playful — calm, precise UI copy and errors; playfulness confined to brand moments.
- **Wordmark:** clean lowercase `sheetah`; the two-tone "ah" in the prototype is only a preview —
  final monochrome behaviour is a later decision.
- **Tagline:** "A fast, local-first sheet for notes and data."
- **Icons/fonts (existing):** Lucide-style 24px stroke icons tinted by theme (`sheetah-gpui/src/icons.rs`);
  IBM Plex Sans + Lilex intended (`sheetah-gpui/src/fonts.rs`, currently wasm-embedded only).
- **Splash screen:** none by design — instant first paint on the theme background instead.

## Palette experiment — not promoted

`assets/branding/prototype/themes/sheetah-warm-pelt-{dark,light}.json` are experiments only and are
deliberately **not** in `assets/themes/`, so the shipped default is still Catppuccin Mocha
(`assets/themes/catppuccin-mocha.json`). Promoting Warm Pelt later needs, in one change: an `accent`
token in the GPUI `Theme` struct (`sheetah-gpui/src/theme.rs` currently ignores extra keys), explicit
default-theme selection (the loader currently picks the first alphabetical JSON), light-mode support
(currently dark-only in practice), and regenerated screenshots.

## Implemented surfaces

- `packaging/icons/sheetah.{svg,png,ico,icns}` replaced with Rising Bars (PNG 256², ICO + ICNS
  generated from the SVG master); shipped by the `.deb`/`.rpm` assets in `sheetah-gpui/Cargo.toml`
  and used as the Android launcher icon source via `app.icon` in `sheetah-parallax/parallax.toml`.
- GPUI titlebar shows the icon (`IconName::RisingBars`, embedded from
  `sheetah-gpui/assets/icons/rising-bars.svg`, mirrored at `assets/icons/rising-bars.svg`) beside the
  "Sheetah" title. gpui-fast 0.1.19 has no window-icon API, so the OS window icon comes from packaging.
- README header carries the icon.

## Remaining

- Decide the Warm Pelt promotion (above) as its own change — deliberately not coupled to the icon.
