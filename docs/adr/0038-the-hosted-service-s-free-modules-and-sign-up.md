# 0038 — the hosted service's free modules and sign-up

**Status:** accepted; for the hosted service, superseded by `docs/plans.md`
(specs 146 and 171), see the amendments at the end
**Date:** 2026-10-13
**Relates to:** the company's decision of 2026-10-12 on the hosted offer; amends
[0037](0037-the-owner-switches-the-modules.md) (which community modules the
owner switches) and [0026](0026-which-workspace-a-request-is-for.md) (a
certificate per workspace, now taken when it is first asked for); builds on
[0014](0014-how-a-rule-is-kept-in-the-database.md) (a key every writer writes)
and [0034](0034-yerlybot-help-and-the-company-door.md) (the company door).
**Measured on:** surrealdb 3.3.0, 2026-10-12: eight sign-ups at once for one
company domain made three workspaces in every round with the `sign_up_turn`
row and more without it (`platform/tests/sign_up.rs`, in memory, with a pause
inside the transaction); on surrealkv, `just rehearse sign-up`, four rounds of
eight over two servers, three in each.

## Context

That decision makes Yerly XL on xl.yerly.app a subscription: a company signs up with
its own address and gets a few modules free at once; the others are paid and
come on top. Charging waits for the company and a payment provider, so
"paid" has to mean something before any money moves. Until now a real
workspace was made only by the operator's command, and ADR 0037 let every
owner switch every community module. A server of one's own stays as it is:
every community module free (R4).

## Decision

- **The free list is the server's setting**, `XLARGE_FREE_MODULES`, written
  into the platform's database at boot (`entitlement_free`) so the operator's
  commands read the same list. It is refused at boot when it names a module
  this build lacks, an enterprise one, or leaves out what a module on it
  depends on. Unset, every community module is free. The hosted stack's list
  was the one decided on 2026-10-12, the business core; it has none now, and
  its compose file is not in this repository (amended 2026-12-14, below).
- **A module not on the list is paid.** The Modules screen shows it as paid;
  the owner can neither switch it on nor off (ADR 0037's switch is narrowed to
  the free list), and "everything on", a kind, a bundle and a module arriving
  with a build switch only free ones. **Ask for it** (`workspace.ask_for`)
  writes to the team once, in three languages, as a conversation the console
  reads at the company door, and the module reads "asked for" while it waits.
  The operator grants it with `xlarge-server admin entitlement grant`, as before
  ADR 0037: on the owner's word, since a grant is money, from
  the operator's shell until Yerly Tech's support console has an action for
  it at the company door, beside the conversation that asked.
- **Sign-up is a front-door action of the hosted server** (`sign_up.rs`):
  with a domain, a free list, the legal pages and the terms' version, its bare
  domain answers `/api/v1/sign-up`. An address at a free-mail or throwaway
  service is refused before a code is sent; the lists are compiled into the
  build (`free-mail/`, one curated, one the CC0 disposable-email-domains list).
  The code made good makes the workspace as its kind with the free modules,
  its owner the address, the terms' version in its chain and in the
  platform's `sign_up` row, where the address is only a keyed pseudonym.
- **The limits are one guarded rule**: one workspace per address, three per
  company domain, `XLARGE_SIGN_UPS_PER_DAY` (5) a day on the server. Every
  reservation first writes the server's one `sign_up_turn` row, because a
  count is a read and a read meets no other writer (ADR 0014's rule).
- **The edge asks before it takes a certificate.** `GET /edge/ask?domain=`
  answers 200 only for an open workspace's address; the edge's on-demand TLS
  takes a certificate for a name only then. Nothing is pushed to the edge.
  Five a day because Let's Encrypt's weekly allowance is shared by the whole
  of yerly.app.
- **Its own stack**, `xlarge/hosted`: its own database and files, uploads on,
  the connector off, nightly takeouts and the restore check (which, naming no
  workspace, takes a different one of the newest night's each day). Never the
  demo's database. The takeout script travels in the server's image, so every
  stack runs the one built with its binary.

## Consequences

- No payment code. When charging comes, it writes the same entitlement
  rows the operator's grant writes today; the screens do not change.
- A free-mail list compiled in grows with a build, not at boot as the spec
  first said: a list read from a file at boot is one more thing the server must
  carry and the image would not prove.
- The hosted stack ships dark until the terms and privacy notice a person
  accepts are published: the commit that sets `XLARGE_SIGN_UP_TERMS` is the
  one that opens sign-up.
- A workspace made by sign-up is an ordinary workspace: its takeout, restore,
  deletion and the owner's switches are the ones every workspace has.

## Amended 2026-12-11: plans.md supersedes the free list on the hosted service

The hosted service no longer works the way this record says.
[`docs/plans.md`](../plans.md) (specs 146, 171 and 145) is what holds, and it
wins where the two disagree:

- **Superseded:** "the free list is the server's setting" and "a module not on
  the list is paid", for the hosted service. With `XLARGE_PLANS=on` the core
  plus one app the workspace picks are free, and each further app has a monthly
  price from the price list in the database. A sign-up starts a thirty-day trial
  and needs no free list. The server refuses to start with both
  `XLARGE_PLANS` and `XLARGE_FREE_MODULES` set.
- **Superseded:** "no payment code". The owner pays a month by card on
  iyzico's hosted form or by bank transfer (spec 171), as `docs/plans.md`
  says under "Paying".
- **Kept:** the free list for a server of one's own that sets it (unset, every
  community module is free); sign-up as a front-door action that refuses a
  free-mail or throwaway address before a code is sent; the limits as one
  guarded rule; the edge asking before it takes a certificate; and the hosted
  stack staying closed until the commit that sets `XLARGE_SIGN_UP_TERMS`,
  which it still does not set.

## Amendment for hosted sign-up (2026-12-13)

Personal mail is accepted. Only company domains count for the domain cap and
the single trial per business. A tax number is required even with personal
mail. See [Plans](../plans.md) for eligibility and the free plan after a trial.

## Amended 2026-12-14: which server reads which setting (specs 145, 146 and 209)

- **`XLARGE_FREE_MODULES` is for a server with no plan**, one of one's own:
  set, only the modules on it are free; unset, every community module is.
- **`XLARGE_PLANS=on` replaces it on the hosted service.** A server given both
  refuses to start (`server.plans_replace_the_free_list`).
- **Hosted sign-up needs no free list.** With plans on it needs the domain, the
  legal pages and `XLARGE_SIGN_UP_TERMS`, and a business's first sign-up starts
  a trial of thirty days (`XLARGE_TRIAL_DAYS` changes the length). A server
  with no plan that takes sign-ups still needs the list.
- **The hosted stack left this repository** (spec 209). "Its own stack" above
  still describes how the service runs, but its compose file lives with the
  hosted service, so no test here reads a module list from it. What stays here
  is the self-host stack, which sets no plans, and the nightly takeout script.
