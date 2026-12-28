# campaigns

E-mail campaigns (spec 123): one mail to many — partners of a kind and a
city, or addresses typed — sent once at its time to those whose consent to
be written to stands that day, through the platform's outbox and its
limits, each campaign taking no more than its share of the day; every mail
ending with a link that records the withdrawal; and what a campaign cost
against the leads and sales orders it brought. Nothing is sent until the
owner turns sending on.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners; uses crm, sales, communication |
| Schema version | 10 |

## The rules the database keeps

- Every campaign row belongs to one legal company (spec 199). Campaigns, SMS
  campaigns, mailing lists, consents and bounce identities take their creator's
  current company. Recipients, trials, links, returns, list members and daily
  counters carry their parent's company. Existing rows migrate to `company:the`.
- A campaign moves draft → scheduled → sending → sent, back from scheduled
  to a draft, or is cancelled before it goes; never deleted; every write
  names the version it read.
- A consent is one per company and address, with the day it was given and how, and the
  day it was withdrawn. Erasure removes the address and partner immediately,
  records the objection, and leaves only its digest and consent evidence for
  three years after withdrawal.
- Every new e-mail or SMS campaign names its purpose, `campaigns.read` readers
  and a finite expiry. Expired or policy-less campaigns cannot send. The nightly
  sweep removes recipient addresses, numbers, names, links and message-level
  identifiers while the rows needed for anonymous aggregate counts remain.
- Recipients, list members, consents, bounce addresses, SMS numbers and İYS
  evidence are `PERMISSIONS NONE` for record sessions and private to alert rules.
  Campaign actions return only the fields their screens use; there is no general export.
- A lead or a sales order is named as brought by one campaign at most.
- A mailing list holds each address once; a saved segment is a filter (a
  list, a partner kind, a city, a word) over the contacts who agreed.
- A bounce is one per campaign and address: hard marks the address and stops
  every later mail to it, soft counts.
- An open and a click are counted once a recipient, whatever a mail program
  asks for the pixel or the link again.

## The rules the code keeps

- A recipient is each address once a campaign (the adding statement), and
  the outbox queues one mail a campaign and address whatever happens.
- The sending job, every five minutes: a campaign whose time has come moves
  to sending at the version read, once; each sending campaign queues its
  waiting recipients whose consent stands today in that campaign's company, no more than the
  campaigns' per-company share of the server's daily limit left (`XLARGE_CAMPAIGN_SHARE`,
  a quarter unless set; none where the server sets no daily limit), the
  rest waiting; the outbox then holds every mail to the server's and the
  workspace's limits as it does all mail. A recipient without consent, or
  whose consent was withdrawn, is skipped with why.
- Each mail ends with a withdrawal link whose key is kept only as its
  digest; following it records the withdrawal in the recipient's company from that day
  (`/mail/unsubscribe` on the workspace's address, served by the server).
- Every mail carries a one-pixel open link and its http links move through a
  click route, both signed by that recipient's token and both counted once
  (`/mail/open`, `/mail/click`). A link the campaign does not hold is not
  followed.
- A mailing list or a saved segment brings only the addresses whose consent
  stands today. The outbox's held and given-up campaign mails are read as a
  hard and a soft bounce at the start of a sending pass.
- What a campaign brought is read through crm's and sales' doors
  (`lead_worth`, `order_net`); its return is (value − cost) ÷ cost.
- The `iys::Registry` port checks a number or imports dated evidence. Every call
  has a ten-second timeout; an unavailable answer is tried at most three times
  with backoff and jitter, while missing credentials are not retried. Imports
  carry a stable key derived from company, number, registry reference and check
  time. The fake opens no socket; no live adapter is wired yet.
- One evidence row per company and number holds the registry reference, status,
  check time and validity deadline. Only current approved evidence permits a
  marketing SMS; missing, refused, withdrawn and expired evidence skip it. No
  configured port fails the whole send closed. `iys_consent` remains only a
  recipient cache. Communication's opt-out still wins after evidence succeeds.
- Erasing İYS evidence removes the number and records withdrawal. The digest,
  registry reference, status and dates remain for three years after withdrawal,
  then the nightly sweep removes the row. Transactional receipts are unchanged.
- Turning sending on is the owner's alone.

## Screens

Campaigns (by state, searched, one written), one campaign (recipients,
scheduling, a lead it brought, the return), mail consents with the owner's
switch, and SMS campaigns with an İYS evidence card: check a number through the
port, import dated registry evidence, and inspect status and validity.

## Tested

`tests/company.rs` (two companies' campaigns, closed personal tables, alert
read refusal, independent daily counters, public pixel/click/withdrawal tokens,
raw record-session writes and the `company:the` and consent-digest migration),
`tests/rules.rs` (sending and consent rules, erasure with aggregates and
suppression evidence, finite retention, expired-send refusal and repeat sweeps),
`src/iys.rs` (registry retries, stable import keys and evidence freshness),
`src/apps/server/src/campaign_walks.rs` (the withdrawal page and the return),
`src/apps/web/tests/campaigns.spec.ts` and `campaigns-iys.spec.ts` (at a phone's
width and a laptop's, with one worker).
