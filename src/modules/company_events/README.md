# company_events

The company's events (spec 111): a day or two moments, a place, for
everybody, a team or a department, with who is coming; on the month with
every other dated thing. An event also has ticket types (spec 188): a name,
a price in whole minor units of the workspace's currency (nought is free), a seat limit and the days it sells
between; and people register against one, waiting for a payment or confirmed
at once when the ticket is free, with a waiting list when every seat is
taken, each registration carrying a secret ticket code for its QR. The public list is `/events`: announced events that have not ended, with the date, the place, the seats left and a link to each event's page. Each booth is its own record, booked one at a time at `/events/<id>/booths`: a free price is booked at once, a paid one is reserved and paid through the payment engine the way a ticket is, and the database refuses a second active booking. An exhibitor adds a description, a website link and a booth; the public page is `/events/<id>/exhibitors/<sponsor>`. One event's page is `/events/<id>`, drawn by the website module through this module's published door. Named
`company_events` because `events` is the platform's outbox.

| | |
|---|---|
| Edition | community |
| Group | organisation |
| Depends on | nothing; uses teams, departments and employees |
| Schema version | 21 |

## The rules the database keeps

- An event ends no earlier than it starts.
- New, then booked, announced, done, or cancelled (spec 190); a cancelled
  one takes no change, and none is deleted. A type is a template: default
  tickets, seats, questions and mails, copied onto an event made from it.
  A mail schedule is sent once per confirmed registration, through the
  platform's mail templates and outgoing mail: after registration, before
  the event, or after it. A second pass queues nothing.
- A ticket or booth with a payment checks it again when confirming. A return,
  refund or manual resolution cannot confirm a booking when its hold expires.
- A confirmed registration has a badge: the person's name, their company,
  the ticket and a QR of the ticket code. Print-all is one page per
  confirmed attendee. A pending, waiting or cancelled registration is not
  on it.
- One answer a person an event.
- Every change moves the version by one.
- A ticket type has a name, a price of nought or more in whole minor units of
  the workspace's currency (1500 is 15.00 lira and 1,500 yen), at least one
  seat, and a sale window that ends after it opens. It is never deleted.
- A registration is confirmed at once when its ticket is free, and waits on
  `pending_payment` when it is not, until the payment is confirmed; then it
  is `confirmed`, `checked_in` at the door, or `cancelled`. A cancelled one
  takes no further change and none is deleted.
- An exhibitor keeps a description, a website link that starts with
  http:// or https://, and one booth of the same event. A booth of another
  event is refused, including a row written straight into the table. The
  public page shows those three.
- A booth is one record: a name, a type, and free, reserved or booked. Two
  bookings at once take it once, and a second active booking written
  straight into the table is refused. A free price is booked at once. A
  paid one is reserved for about 15 minutes. The form does not offer
  bank transfers. When an earlier transfer arrives after release, it
  books the booth only if still free. Payments without a confirmed
  booth appear in Payments to review. A payment received after cancellation
  stays on that list and confirms neither a booth nor a ticket.
- A ticket type's seat limit holds: two registrations at once take one seat,
  and a seat held by a registration written straight into the table counts
  too. A full ticket puts the next person on the waiting list, and a
  cancellation moves the first one in: confirmed when their ticket is free,
  waiting for payment when it is not. A waiting person who leaves frees no
  seat.
- A registration is given a ticket code drawn from the platform's secret
  source, unique across the workspace, and it never changes. A registration
  made before the code existed is given one when the workspace is brought
  forward.

In Rust, with the reason: who may change or cancel an event (its organiser,
or a manager) needs the session's role; the same holds for making a ticket
type.
