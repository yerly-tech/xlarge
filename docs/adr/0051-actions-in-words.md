---
status: accepted
date: 2026-12-22
---

# 0051 — Which actions a person may ask for in words

## Context

“Open customer Acme” and “add customer Acme” differ by one word. The
first finds a record. The second could create a duplicate. A person needs
to see which one the server understood before anything is written.

## Decision

**Rules come first.** A module lists the phrases it accepts, their fields
and the screen for each action. Matching those phrases needs no model.
The server checks the list at startup against the registry. Unlisted
actions, gated actions, confirmations and actions that require another
sign-in are out. Only ordinary writes already marked safe for scripts
qualify. Listing an action grants no permission (ADR 0013).

**One sentence can name only one action.** Within each language, compose
Unicode letters (NFC), lowercase them using that language's rules, trim
the ends and collapse whitespace. Two literal phrases must differ.
A placeholder can take several words. If either phrase has one, require
the fixed beginnings or the fixed endings to disagree. For example,
“show {query}” could mean “show leads”. We ignore words between
placeholders, so a module may need a more distinct verb even where those
middle words would have told the actions apart.

**The server owns the proposal.** It resolves records under the person's
permissions and shows the proposed values. If two customers match, the
person chooses. One press runs one write through the usual action checks.
Words from a record are always a value, never a command. A customer named
“add customer Acme” cannot start another request.

If a model is added later, it may pick a listed action and mark words in
the person's request. It can supply neither a value nor a risk class.
The server derives values from those words and authorised reads. The
privacy rules of ADR 0033 still apply. No audio is stored.

## Consequences

A new way to ask for an action needs a reviewed phrase in the module.
This first change checks declarations only. A later reader can rely on
one meaning per phrase in each language.
