# helpdesk

The helpdesk (spec 121): a customer's tickets, numbered DST-2026-0001, due by
the company's hours for their priority, given to somebody, moved and
reopened within the owner's days; their thread, an internal note the
customer never sees; the customer's own side of them in the portal; and the
knowledge base, drafted and published with every published text kept.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners |
| Schema version | 5 |

## The rules the database keeps

- A ticket moves open, in progress, waiting, solved and closed by its ways,
  and back to open from solved or closed; never deleted; every write names
  the version it read.
- A message is never changed or deleted but by an erasure, which rewrites
  the body alone to its `Erased #n` label; a customer writes no internal note.
- Every published text of an article is kept as a numbered revision, never
  changed.

## The rules the code keeps

- A ticket takes the current company; its messages and number series follow
  that company. Articles, revisions, settings and due hours are per company.
  Existing rows migrate to `company:the`. A person sees and changes only the
  companies their session allows; a ticket and article must share a company.
  A ticket is given to somebody of its company.
- A ticket's due day is today plus the whole days of the company's hours
  for its priority; solving and closing stamp the day, which a reopening
  counts from (14 days unless the owner says otherwise). A customer's message
  on a closed ticket reopens it even after that window; a staff message does
  not change its state.
- The portal's actions (`helpdesk.portal`) read and write the session's own
  customer's tickets alone, in the company carried by the portal link;
  another customer's or company's ticket is as not there. They never show an
  internal note, who wrote a message or whom a ticket is given to. A
  customer's message and reopening tell the person it is given to, or its
  company's managers while it is nobody's. The client sends spec 032's
  `Idempotency-Key` on the open, so one repeated submit does not mint a
  second `DST-` number.
- An article's draft is edited without touching what was published;
  publishing a draft already published as it is changes nothing. The
  search folds case and the Turkish I's. The portal shows the published
  articles only where the owner turns it on.
- A ticket's subject and every message are personal (`[[personal]]`, of the
  partner): erased with the customer.

## Screens

Support tickets and one ticket (give, move, write, a note, an article),
the knowledge base and one article (the draft in place, publish), the
settings; in the portal, my requests, one request, and the help articles.

## Tested

`tests/rules.rs` (a ticket from the portal through to closed and too late to
reopen, another customer refused, the internal note kept out, an article
drafted, published once and found by a folded word, two workspaces),
`tests/company.rs` (cross-company reads, writes, references and raw record
sessions, portal source companies, allowed multi-company work and migration of
all five tables) and
`src/apps/web/tests/helpdesk.spec.ts` (at a phone's width and a laptop's).
