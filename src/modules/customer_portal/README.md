# customer_portal — a customer's own page

A customer opens a **link** the laboratory hands them, or signs up on the
site, and sees their own samples, reports, quotes, invoices, orders and
addresses — and nothing else in the building. Signing up shows a box whose
link is the workspace's privacy page at `/privacy`. The words on that page
are not stored here; the row keeps the path.

## The link

- **One live link per customer in each company.** `customer_portal.issue`
  makes a link and shows it once, under the form, to be sent to the customer;
  this product keeps only a SHA-256 digest of its secret, so it cannot be shown
  again. Issuing again replaces the link — the old one is withdrawn and every
  session it opened is ended in the same breath — so a link forwarded
  somewhere it should not have gone stops working the moment a new one is
  sent.
- **The link belongs to one company.** It takes the writing company of the
  operator who issued it; a customer who signs up on the site gets one in the
  workspace first company. The staff list (`customer_portal.links`) shows only
  the links of the caller companies, and `customer_portal.withdraw` ends only
  the link of the caller company, not the same customer link in another one.
  Two companies serving one customer each keep their own live link.
- **Existing links.** A row written before links had a company takes the
  company of the member who issued it when that member belongs to exactly one
  company; every other old row, sign-ups included, keeps `company:the`. The
  migration ends every open portal session, because a session opened before a
  link named a company cannot be given the right scope. It ends the sessions
  first and then places the links, so an upgrade that failed half way leaves a
  link with no company, and the next start finishes both. Once every link has
  a company, a start signs nobody out.
- **Withdrawn, never removed.** `customer_portal.withdraw` ends a customer's
  link and whatever it opened; the row stays, because it is part of who was let
  in, when, and by whom.
- **Ninety days**, then the laboratory issues another.
- A link nobody issued, one withdrawn or replaced, one past its day: the same
  refusal, so a stranger trying links learns nothing (invariant 873).

## The session it opens

`customer_portal.open` is let in at the door with no session, beside signing
in (`auth::PUBLIC`), for a workspace that has this module. It opens a **portal
session**: no account behind it, eight hours, one subject — the customer —
and one company: the company its link belongs to. The session is narrowed to
that company through the platform company wall, so the portal reads only the
quotes, invoices, orders and other company rows of that one company. Every
other company in the workspace is outside the session.

The platform draws the module line, both ways, in one place
(`permission::allows_for`):

- an action whose permission is `customer_portal.portal` is for a portal
  session only — the laboratory's own people cannot call it as if they were a
  customer;
- a portal session may call nothing else, reads and writes alike, except the
  shell drawing its own menu — and that menu lists the portal and nothing
  else.

### The module that issued the link (recommendation)

Today the line is the `.portal` suffix, whichever module owns the action: a
customer session may call every portal action in the build. The least
privilege shape is a link that names the module which issued it, and a
registry that lets the session call only that module portal actions. That is
not this change. Helpdesk, appointment, website, qms and dealers deliberately
share one portal session today, and binding each of them to its own link is a
separate change with those modules. This paragraph is the direction to take
next (security review 2026-11-27).

Inside the portal, `customer_portal.samples` lists that customer's samples and
`customer_portal.report` shows the report of one of them; a sample that is not
theirs is not found, the same answer as one nobody has. Both read the rows of
the laboratory's modules (`lab_samples`, `lab_reports`, which the portal uses
where the workspace has them) through the platform's lookups by name
(`xlarge_platform::lookup`, spec 207 step 1.4), so this crate names neither; a
workspace without them lists no sample.

The `lab_samples.samples_of` listing supplies `receivedOn` as a calendar date
(`YYYY-MM-DD`). An older listing sends the moment, `receivedAt`; the day shown is
that moment's day in the workspace's time zone.
For a rejected sample, `lab_reports.report` answers
`{"rows":[{"state":"rejected"}]}`. Only an expected report uses
`no_report_yet`. Neither answer offers a download. Issued files and older
listings of result lines still work as before.

A project shared with the customer is read the same way, through project's
door (`customer_portal.projects`, `customer_portal.project_tasks`): the tasks
and how many are done. The rate and the hours stay off that page.

In the browser, the link is `/#portal=<secret>`: the client takes the secret
out of the address bar before anything else happens, so it is not left in the
history, and lands on the customer's samples.

## The customer's quotes and their answer (spec 018)

- **Their quotes**, every one that left draft and none of anybody else's
  (sales holds that rule, 858), on "Your quotes", the portal's second entry.
- **An answer needs the link and a code.** "Send me a code" mails six digits
  to the address the laboratory has on file for the customer and to no other;
  the visitor cannot type or change it. The code lives ten minutes and is used
  once (859). Two presses at once are kept to one by a row the database
  admits once for that code (`portal_code_use`), and the second press is told
  the code is spent even when the first has already closed the quote. Five
  wrong tries kill it and
  lock the link for a quarter of an hour, the fifth try already answering
  locked, and no new code is sent inside
  the lock (860, 861); a new code waits half a minute after the last (872),
  and a link is sent at most three an hour. Only the code's digest is kept
  (`portal_code`), and the chain never sees the code (`oneTimeCode` is one of
  the platform's secret names).
- **The answer is the laboratory's own acceptance or rejection**, recorded as
  `portal: <address>`; an accepted quote opens the laboratory's request as one
  accepted in the laboratory does. The chain keeps the quote, the answer, the
  link and the address the code went to (a business contract's evidence),
  never an IP address. Once answered, the quote is read-only there.
- **A customer with no address on file** sees the quote and is asked to call
  the laboratory instead of the buttons.

Without a mail server the code goes nowhere; a development build writes it to
the log only when `XLARGE_CODE_TO_LOG` is set, as a sign-in code.

## My account (spec 178, B14)

- **Their orders**, every one that left draft, on "My account": the number,
  the state, and whether the goods have left (`none`, `partial`, `shipped`)
  with the carrier's tracking codes. Stock answers that. A draft and another
  customer's order are not in the list.
- **Their addresses.** They can add one, change one, and mark one as the
  default. The default is the only one marked; choosing another clears the
  first. An address of another customer is refused.
- **Signing up** is a page on the site, `GET` and `POST /account/sign-up`,
  there only when the workspace has this module live. The box must be
  ticked. It links to `/privacy` and to nowhere else. Every address that
  passes the form's checks gets the same answer: a link to finish is on its
  way. A new address is mailed a link (`/account/sign-up/confirm`, a day,
  used once; opening it shows a button, and only the button's post
  finishes). An address is mailed at most once a day, whoever asks; another
  ask within the day is answered as the first and mails nothing. An address
  already on file is mailed nothing and nothing is kept for it, so the form
  tells nobody who is a customer. Until the mailed
  link is answered there is no partner and no portal link; the name, the
  address and the link's digest wait in `portal_sign_up` and go when it is
  answered or expired. Answering makes the partner, keeps that the box was
  ticked and the path, and shows the portal link once; it opens the same
  way a link the laboratory issued does. Nobody in the laboratory is named
  on it. While the portal or partners is read-only, both posts answer 503
  with a page that says sign-up is closed for now: nothing is mailed, kept or
  made, and a link already mailed is not spent.

## The customer's invoices (spec 020)

- **Their issued invoices**, newest first, on "Your invoices", the portal's
  third entry: the number, the day it was issued, the due day, the total and
  what is still open on it, and whether it is open, partly paid or paid
  (spec 026).
  Never a draft, a cancelled one or anybody else's; read through invoice's
  door.
