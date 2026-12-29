# 0037 — the owner switches the modules

**Status:** accepted
**Date:** 2026-10-12
**Relates to:** amends [0005](0005-editions-and-the-boundary-rule.md) (who writes
the entitlement table) and [0009](0009-a-module-is-a-folder.md) (`depends_on`
gains `uses`); builds on [0014](0014-how-a-rule-is-kept-in-the-database.md)
(a key both writers write).
**Measured on:** surrealdb 3.3.0, 2026-10-12: a read inside a guarded
transaction takes part in no conflict — two switches with a pause between
their check and their write, one off and one on, left bank on without
accounting in ten rounds of ten without the turn row and in none with it
(`platform/tests/entitlement.rs`, in memory); on surrealkv, `just rehearse
modules`, twenty rounds of eight writers over two servers, and a module
switched on and sown as the workspace's own `EDITOR` user.

## Context

Which modules a workspace may use was a row per module in the platform's own
database, written only by the operator's command line (ADR 0005): a hosted
customer could not grant themselves what they had not paid for. Spec 081 gives
the owner a screen to switch modules, the previous system's fifteen kinds of
business beside the laboratory and its eleven bundles. Two things stood in the
way: `sales` depended on `lab_methods` and `quality` on `lab_results`, so a
shop could not have quotes without a laboratory's module; and every community
module but the laboratory's was granted to every workspace, so there was no
"kind" to be.

## Decision

- **The owner writes the entitlement rows of community modules**, from the
  Modules screen, as `tenant.admin`; a manager reads it. Community means the
  code is yours, so switching it is yours too. An enterprise module stays the
  operator's: shown, never switched by the owner. The rows stay in the
  platform's database.
- **The server keeps what a module depends on.** On brings everything it
  depends on; off is refused while a module that is on depends on it. Both are
  one transaction that first writes the workspace's `entitlement_turn` row,
  the key every switch writes (ADR 0014), because the check is a read and a
  read meets no other writer.
- **A module may `use` another** where the workspace has it, beside the
  modules it `depends_on`. It is derived like `depends_on` and never granted
  with it; the module asks `Ctx::workspace_has` before it reaches one, and the
  door leaves off a form whose required picker reads a module the workspace
  does not have. Sales uses `lab_methods`, quality `lab_results`.
- **A kind of business is a declaration** of the modules it wants
  (`src/verticals/presets`, the laboratory's own crate). A workspace made as
  one is given those and what they depend on; made as none, every community
  module but the laboratory's, as before. A kind or bundle applied is
  remembered in the workspace's own `_seeded` table, so a restore remembers
  it too. A module a kind wants that no build carries
  yet is listed in `coming.toml`; the first build that carries it gives it at
  boot to the workspaces that wanted it and have no row for it — one its owner
  switched off has a row and stays off.

## Restoring module choices

A takeout lists live modules in `switchedOn`, those the server holds back
included, and inactive grants in `switchedOff`. Restore grants the live modules with their dependencies on
the destination. It records disabled rows only for explicitly inactive
modules that the restored selection does not need. A preset module absent
from both lists can arrive at startup. Older takeouts without `switchedOn` use
the preset defaults.

Restoring over a deleted workspace clears its previous grants and plan
before applying the takeout. The destination checks its own manifests and
free list, and the command names any modules it cannot grant. Enterprise
modules still require the operator's grant.

## A module the server holds back

A server may hold a module back from every workspace (`XLARGE_POS=off`). The
rule is kept in one place, the functions of
`src/platform/src/entitlement.rs` that write the grants:

- **While it is held back, only a restore writes its row**, the source's own
  with its terms. Every other write leaves it alone and says so. A write that
  names the module itself is refused with `workspace.not_offered`. A test over
  the source refuses a write of the table anywhere else.
- **The walk over what is needed never passes through it**, granted or not. It
  is nobody's missing dependency, and what only it needs waits with it: not
  given, and not taken by a plan that covers it.
- **At the first start that offers it, what covers it brings it**, where the
  workspace has no row for it: its kind and bundles, its plan, or a module in
  use that needs it. A row that waited stands as it was.
- **A plan is settled for it at that start and at no other.** What the guard
  left alone is kept for the workspace beside the free list
  (`entitlement_free`, one row a workspace), and so is what is held back when
  the workspace begins and at each start. The first start that offers a module
  kept there settles it and takes it off. The workspace's plan and its
  billing are both kept and either may have been written last, so the one that
  stands is the one whose other modules are all in use. It covers the module
  too, and so does a module in use that needs it. A live row that nothing
  covers any more is not lost: it is made read-only while the owner still
  chooses what to keep after a trial, and is switched off otherwise, with its
  note and its end date. A workspace that kept what it had before plans keeps
  this too, and gets it where its kind or bundle covers it.

## Consequences

- A module switched off keeps its rows; its screens leave the menu and its
  actions answer `entitlement.not_enabled`, as a revoked grant always did.
- Switching on runs the module's seed as the workspace's own user, which may
  not define a sequence: a module's schema has to be applied at boot, granted
  or not, as every boot already does. A module that sowed through a `DEFINE`
  would fail there; the rehearsal applies the laboratory to prove the seeds
  that exist do not.
- A new module that wants to be part of a kind adds its key to the kind (or
  takes it off `coming.toml`): `every_kind_and_bundle_names_a_module_here_or_to_come`
  refuses a key that is neither here nor coming, and one that is both.
