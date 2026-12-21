# 0006 — Year one scope, the first slice, and how this repository goes public

> **Superseded in part (2026-12-06):** the client lines below, desktop as Tauri
> wrapping the web client and mobile as Capacitor wrapping it (the 2026-10-02,
> 2026-10-07 and 2026-10-28 amendments), are superseded by
> [ADR 0046](0046-the-mobile-apps.md) and [ADR 0047](0047-the-desktop-apps.md).
> Every native client, on the phone and on the desk, is built on nsh and draws
> the server's A2UI screens (spec 214); none is a wrapped web view. The original
> text is kept below as the record, with each superseded line marked.

**Status:** accepted; its self-hosted laboratory superseded by spec 207 (2026-11-23, amended below)
**Date:** 2026-09-15

## Context

The roadmap proposed eight phases for the first year and asked the
maintainer to confirm the choices that are his to make: which slice of the
product is built first, what is deliberately left out of year one, when the
repository stops being private, and which administration surface is built.
Those four were approved on 2026-09-15. The engineering choices that came with
them are recorded separately in ADR 0007.

The first-slice question had evidence rather than opinion behind it. In the
previous implementation the laboratory tables reference partners, products,
employees, stock lots and equipment, and nothing else: no sales order, no
invoice, no stock movement, no account. The two links that appear to reach the
commercial side are nullable and were replaced by a different concept.

## Decision

**The laboratory is the first slice.** The order is: the decision spike, the
platform core, the shared master data every module needs, then laboratory daily
work, then the commercial modules. A laboratory runs its daily work on a
self-hosted community edition at about week 24. Quotes, orders, shipments and
invoices arrive at about week 34.

**Year one contains** the platform core, shared master data, laboratory daily
work and accredited reporting, the commercial modules, the finance ledger, the
agent layer, and the quality-control depth. Roughly fifty weeks of work plus
two weeks of buffer, re-cut once at the end of the shared-master-data phase
against the rate actually achieved.

**Year one does not contain** mobile, desktop or terminal clients, offline
work, tenant scripting, our own model training, human resources beyond
employees and positions, customer relationship management, expenses, and the
long tail of small modules the previous system accumulated. Flutter is excluded
permanently. Each exclusion is listed in the roadmap with the phase where it
could return.

**The repository is developed locally first.** No remote until the decision
spike is proven. Then it is pushed to a private repository on GitHub, which is
what turns on continuous integration and the scheduled routines that keep the
project moving between sessions. It becomes public at the end of the laboratory
phase, when the community edition is useful to a stranger on its own server.
Until then, contributors are invited individually. *The laboratory phase closed on
2026-09-28; ADR 0029 sets the steps to public: the install drilled on a clean
machine, a lawyer's reading of the licence, a secret scan of the history, then
0.1.0.*

**Administration is a command line first.** `xlarge-server admin ...` ships with the
platform core. Administration screens in the browser come with the commercial
phase. A terminal user interface is not built in year one.

## Consequences

- A laboratory that adopts the community edition at week 24 keeps issuing its
  invoices wherever it does today for another ten weeks. That is the price of
  putting the laboratory first, and it is accepted.
- The shared master data phase is not a detour. Sample intake cannot exist
  without customers, products, staff, stock lots and equipment, so that phase
  is the laboratory's prerequisite and its small one-table modules are the
  cheapest material for proving the module contract.
- Because the work is local until the spike is proven, the phase-0 criterion
  "continuous integration is green" is met immediately after the first push,
  not before it.
- The excluded modules are not deleted from the plan; they are named in the
  roadmap's year-two list so that nothing disappears silently.

## Amended 2026-10-02: the clients and scripting

The company decided where three of the exclusions
above return. Desktop and mobile come after year one, both with Tauri wrapping
the web client, with the server chosen at first start (the hosted service, or
one's own address and key); a native client only if Tauri is not enough.
*(Superseded by ADR 0046 and ADR 0047, 2026-12-06: the desktop and mobile
clients are built on nsh with A2UI, not Tauri.)* The
admin terminal (ratatui and crossterm, the full-screen face of `xlarge-server admin`)
comes after Community is public. Tenant scripting comes as Community's
own-script module in Rhai, with an ADR of its own. Flutter stays excluded. The
roadmap's items 23 and 26 say where.

## Amended 2026-10-07: mobile with Capacitor

The maintainer changed the mobile half of that decision: mobile wraps
the web client with Capacitor; desktop stays with Tauri, as above. *(Superseded
by ADR 0046 and ADR 0047, 2026-12-06: no Capacitor shell and no Tauri shell is
built; both are nsh clients.)* Mobile comes
last, after the company's other products. Since 2026-10-06
there is no year one or year two either: whatever the previous system did is
built, P8 onward, and the clients come once the web product is whole. Flutter
stays excluded.

The web client a mobile app wraps is bundled inside it, never loaded from the
site (Capacitor's advice for production), so it is built with its server's
address: `VITE_DOOR=https://…` (spec 073). Unset, it calls its own origin, as
the served site does. Every call goes through `door.ts`, a source check keeps it
so, and the session stays a bearer the client keeps, never a cookie: a server
answering an app's origin over CORS sends no credentials. Another of the
company's apps is the first to use it; XL's own app wraps the same client, with CORS on
XL's server then. *(Superseded by ADR 0046, 2026-12-06, where this paragraph
describes a Capacitor shell: none is built for XL, and a phone opens the web
client in its browser until the nsh client ships. The `VITE_DOOR` build and
`door.ts` stay.)*

## Amended 2026-10-28: native renderers, Capacitor as the fallback

The mobile apps were decided later (ADR 0046, spec 145 G, spec 155).
The company's mobile apps, xlarge's among them, are native: iOS SwiftUI, Android Compose, each a
shared renderer of the server's screen definitions. Capacitor stays the
fallback and keeps the role the 2026-10-07 amendment gave it, until those
renderers draw the catalog. Nothing goes to Apple before the company decides
the store listing (ADR 0046). Desktop stays Tauri. *(Superseded by ADR 0046 and
ADR 0047, 2026-12-06: "Capacitor stays the fallback" and "Desktop stays Tauri";
every native client is built on nsh.)*

## Amended by spec 207 (2026-11-23): no self-hosted laboratory

Spec 207 moved laboratory work out of this repository. ADR 0005's amendment of
the same day has the boundary; this one says what it ends here.

**Kept, as history:** the laboratory was the first slice, and the order above
stands as the record of it. The laboratory phase closed on 2026-09-28.

**Superseded:** "A laboratory runs its daily work on a self-hosted community
edition at about week 24", and the consequence that begins "A laboratory that
adopts the community edition at week 24". The community edition carries no
laboratory work, so there is nothing of it to self-host.

**Superseded:** "laboratory daily work and accredited reporting" as part of what
this repository contains. Both belong to `xlarge-lims`, a private repository that
runs only in the company's hosted service until the owner opens it.

**The core's scope** is the general community ERP: the platform, the shared
master data and the modules any sector can use, free to self-host. The general
modules a laboratory also uses, such as equipment, calibration and quality, stay
in it.

## Amended 2026-12-10: the source opens before 0.1.0

The repository opens as source, without a tag, and the signed 0.1.0 follows;
ADR 0029 has the order.
