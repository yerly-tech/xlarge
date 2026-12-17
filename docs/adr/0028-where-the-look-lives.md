# 0028 — Where the look lives

**Status:** accepted (2026-09-28), after the before and after pictures of spec 007
**Date:** 2026-09-28
**Relates to:** 0008 (SolidJS and A2UI), 0009 (a screen is a file), 0018 (the
shell), 0025 (a slot in a screen), spec 007.

## Context

The client drew every screen in one colour, with no icons, a state as a word
and a record's screen as a stack of every form it had. The maintainer found it
too plain and asked for the previous panel's look. That panel's one clean idea
was its token-only theme (the private legacy UI-inventory notes §2.7): 26 colours in
one block, light and dark from the same names, and no component written twice.

Two things had to stay true while the look changed:

- **The client knows no module.** One client serves every sector and both
  editions (ADR 0005), so it cannot know that a sample is "received" in blue or
  that the laboratory's menu entries are teal.
- **A screen is data.** A module ships surfaces, not components (ADR 0009).

## Decision

**Safir colours, type and spacing come from `design/safir/tokens.json`.**
The web client uses Calm. The file's `web` section adds category accents,
seven distinguishable chart series, dark text tones and the web type and
density settings. A desktop list keeps twelve single-line rows in view
at laptop height. Touch layouts use the taller shared row.

The generated palette in `src/apps/web/src/index.css` exposes
`--color-xl-*` with overrides for dark mode. Tailwind's own palette is switched
off, and `just lint` refuses a palette class or a hex colour anywhere else in
the client. Dark mode is a class on `<html>`, chosen by a switch (follow the
computer, light, dark) and kept in the browser.

From `src/apps/web`, run
`node safir.mjs` to check the marked CSS blocks against the shared tokens
or `node safir.mjs --write` to refresh them. The web build uses the
checked-in CSS. The rail has its own focus colour. Badges keep the same
foreground and background together in either theme. Compact rows and controls
apply above 760 px on devices without a coarse pointer.

**The server says what things mean. The client says how they look.**

- A menu group's colour is the shell's. There are the seven groups of the
  previous panel, and a customer's own (`shell.rs`).
- A menu entry's icon is its manifest's (`[[extends.nav]] icon`).
- A state's tone is its surface's: `tones = { received = "info" }`.
- A record's heading, state and subtitle are the root card's (`heading`,
  `state`, `subtitle`).

The client knows seven colours, five tones and sixty icons, each by name. The
catalog holds the lists (`accent::ALL`, `tone::ALL`, `icon::ALL`), and a test
keeps the client's copies the same. A surface or a manifest naming one outside
them is refused where it is validated.

**The catalog grows only where a screen needed it:**

- `Columns`, for blocks side by side;
- the `range` format, for limits read as one;
- `tones`, `tone_field` and `below` on a column;
- `skip_empty` on a detail;
- `dialog` on a form, which then opens from its button;
- `icon` and `accent` on a tile;
- `reads` on a surface: further queries about the same subject, which a fill
  (ADR 0025) brings with it, so the module that owns the rows asks for them.

**The shell draws the page.** The root component is the page. A root card's
title and buttons make its header, with the menu entry's icon in its group's
colour, and what else it holds is laid out below, each block on its own card.
A root form or wizard is a page with one card.

**Inter is shipped, not named.** Inter 4.1, cut to Latin, is served from the
client with its licence. No page asks a font service for anything. The previous
panel named Inter and never shipped it, so most machines drew their system font.

**Icons are drawn in the client**, in Lucide's stroke style with its path data
(ISC), with no icon package.

## Consequences

- A module gets the look by writing a surface: a state column needs a `tones`
  line, and a menu entry needs an `icon`. It writes no colour and no component.
- A new colour is a token and a decision, never a class in a screen. The lint is
  what keeps it one.
- The previous panel's per-entity status maps (30 hand-written `Record`s) are
  one `tones` table per column, beside the column they colour.
- Favourites, folded groups and the theme are a person's arrangement of their
  own desk. They live in the browser, as they did in the previous panel.
  Following a person across machines is the server's job when somebody needs it.
- A screen that reads two things no longer needs one action that returns both:
  `reads` asks for each where it lives.
