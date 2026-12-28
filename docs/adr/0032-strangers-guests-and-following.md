# 0032 — strangers, guests at a table, and following a record

**Status:** accepted
**Date:** 2026-10-05
**Relates to:** 0010 (who is asking), 0011 (the registry is the only way in), 0031 (the door as a crate). Retires Yerly's ADR 0004 (public reads before a public principal).
**Measured on:** this repository at 9c50f37; surrealdb 3.3.0.

## Context

The platform knew four kinds of caller: a person, the system, a stream ticket
and a customer's portal link. Every one of them is somebody the workspace
issued something to. Yerly's consumer site is read by people nobody has issued
anything to, so Yerly kept a list of actions anybody may call and ran them as
the system (its ADR 0004), which put a stranger's reads in the log as the
machine's own work and left no way to limit them. Its live table (Yerly spec
015) needs more: a person at a table who scanned its QR code adds to the
table's order with no account, and everybody at the table, the waiter, the
kitchen and the till see each line as it is written. The previous Yerly built
that with no authorisation at all (its security report of 2026-06-15).

## Decision

**A stranger is a principal of its own.** A permission `<module>.public` opens
an action to anybody. `Registry::add` refuses one that is not a read
(`registry.public_write`): a write a stranger could send would be a write
nobody made, so such a registry is never built and the server does not start.
With no session, the door answers it as `Principal::stranger()` — kind and
user `public`, nothing else — which `permission::allows_for` lets call
`.public` and nothing else; a person or a portal session calls it as
themselves. `Ctx::stranger` is the context, and
`xlarge_door::http::answer_a_stranger` the whole answer, for the door's own
action route and for a product that answers its own (Yerly does).

**Every call of a stranger is counted, by address.** `door::called` keeps a
count per caller and quarter of an hour in `call_count`, keyed by the window
and a digest of the caller, like the refusals in `door_count` (ADR 0010):
in the workspace's database, so two servers count together.
Above the product's `stranger_calls` (600 unless it says otherwise, generous
because a carrier's network puts many phones behind one address) the answer is
`door.slow_down` with the minutes left in the window.

**A guest's pass is a session for one record.** A product checks what a guest
brings (a table's code, in a door action of its own) and calls
`identity::open_guest_pass(handle, record, lasts)`: a `session` of kind
`guest` with the record as its `subject` and no account, like a portal
session; `lasts` is the product's, refused above `MOST_GUEST_HOURS` (twelve,
an evening at a table) with `guest.too_long`. The database refuses a pass
with no record or with a person behind it. `identity::end_guest_passes(record)`
ends every pass for a record when the product closes it, and an expired or
ended pass is refused like any session that is over.

A pass is `Principal::guest(pass, record)`, named `guest:<pass>@<record>`:
in the chain, in the log and on every row an action writes with
`ctx.actor()`. Never by a name the guest typed, so two guests at one table are
two names and neither is a person's. `<module>.guest` and a pass are for each
other alone, as `<module>.portal` and a portal session are
(`permission::allows_for`, then `Registry::authorize`): a pass calls `.guest`
actions and what is open to anybody, and a `.guest` action answers no other
session, an owner's included (`guest.not_allowed`, `guest.only_for_a_guest`).
The registry hands the action the pass's record as `input.record` before any
hook or handler sees the input; a request that names another record is
refused (`guest.not_yours`) rather than quietly turned round, so a phone that
thinks it is at table 5 finds out it is not.

**A guest's calls are counted by the pass.** The door counts them in the same
`call_count`, as `guest:<pass>`, against the product's `guest_calls` (300 a
quarter of an hour): everybody at a restaurant shares its Wi-Fi, and one guest
tapping too fast must not shut out the rest. A wrong table code at the join is
a refusal, counted by address in `door_count` as a wrong sign-in code is.
`xlarge_door::http::count_a_guest` is the count, for a product that answers
its own action route.

**Following a record says "it changed" and nothing else.** A module declares
what may be followed (`[[follows]]`: the table, the reads that read one, the
tables whose rows change it by a link). `GET /api/v1/follow?record=&read=`
checks the follower by calling that read as them, a guest only for the record
their pass is for. The first follower of a record on a server opens one live
query per declared table, each filtered by the database to that record
(`LIVE SELECT id FROM <table> WHERE <link> = $followed`, measured on surrealdb
3.3.0: told of that record's rows and no other's), in a session of its own as
the bell's is; every later follower shares them, and the last to leave ends
them. A task drains them as they speak and raises a flag each follower reads
when it can, so a write sends `changed` with the record's name — once for
several to a follower slower than the writes — and the screen reads the record
again through its own read.

`just rehearse table` found why both halves matter (surrealdb 3.3.0, debug
build): with a query per follower, thirty phones made every line thirty
notifications on the connection all of the workspace's requests share, and a
burst of lines was more than SurrealDB would queue for it — in two runs of six
it closed that connection ("a WebSocket whose client stopped reading its
notifications") and other people's writes failed with "Connection reset". With
one query per record and the drain, six runs of six were clean, the last line
reached the twenty-nine followers reading as they went within a millisecond of
its write being answered, and a follower that read nothing until the end cost
the others nothing. A stream that carried rows would have to apply every read's
rule — a guest's, a waiter's, the till's — a second time, and get one wrong;
this costs one read per change. The stream ends with the authority that opened
it, checked at the door's pulse: a person's as for the bell, a guest's when
the pass is ended or runs out. Since 2026-10-08 the record's own read is asked again at
every pulse too, as the follower, as it was on the way in: a module's rule —
who works at which business — can say no while the person, their role and a
session all still hold (Yerly's P3 audit). One read per follower per pulse. A browser opens it with a one-minute ticket
(`notify.ticket`, or `notify.guest_ticket` bound to a pass), never a token in
the address. A screen says `follows = true`; the server puts `/_follow` (the
record and the read) in its data, and the web client follows it and reads the
screen again on `changed`, keeping drafts, once at a time.

**A retry key, for every write.** A write may carry an `Idempotency-Key`;
`once::call` takes it, per caller, before the write — a row `retry_key` keyed
by a digest of the caller and the key, holding the action, when, and,
once the write is done, the id it answered with — and gives it back if the
write is refused, so that a refused write can be sent again. A repeat within a
day is answered with that id and `repeated: true`; one still running,
`once.in_flight`; the key for another action, `once.other_action`. Nothing of
the request is kept, not even a digest of it: a digest of a short request — a
name and a phone number — is a guess anybody holding the table can confirm.
The action is the line drawn instead, and the rest is the client's rule: a
new key of at least 128 random bits for every new intent, the same key only
for the same thing sent again (2026-10-05). The web client keeps a write's key
until the page has been read again after it (2026-12-25): a payment that was
saved while the page after it was lost was entered a second time from the old
page and stored twice.

The server runs the claim, the write and settlement in one task. The
request waits for it. Closing the connection leaves the task running.
Where the door limits concurrent requests per workspace, the task shares
the request’s turn until it finishes settling the key. Graceful shutdown
waits for these tasks within the same bound as other work (normally 20 seconds).

An ordinary refusal gives the key back. A write whose answer was lost keeps it:
it may have been written (2026-12-28). A panic can happen after the record
has been written, so the server answers 500 and keeps the key held. A retry
then gets `once.in_flight` until the key is a day old, just as for a killed
process.

A process killed after claiming a key, including at the shutdown bound,
can leave it running whether or not the write landed. The person sees
“Try again in a moment” on every retry with that key until it is a day old.
The client keeps the key on `once.in_flight`. Check the record or history
before starting a new request or retrying after that day, since either can
write again. There is no early takeover of a running key.

**A count holds no address, for a quarter of an hour, in no backup**
(amended 2026-10-05, Yerly's measure of 3dacef7). The digest was a plain
SHA-256 of the address, which for IPv4 is undone in minutes by trying every
address, so in practice it was the address; rows lingered until the next write
to the table, days for `door_count`; and the nightly backup carried them for
fourteen nights on the hosted server and thirty on a development machine. Now a caller is an HMAC under
a secret worked out from the server's own password and namespace, never
written down, and the day (`Handle::door_digest`): two servers of one
installation count one caller as one, the same address on two days is two
digests, and a database or a takeout alone gives nothing back. A count lives
for its quarter of an hour: older ones are ignored and removed whenever the
table is read or written. No takeout, and so no nightly backup, carries the
rows of `door_count`, `call_count` or `retry_key` (`door::KEPT_OUT`; their
definitions travel). The upgrade removes the counts kept before. A server
whose password is changed works out another secret, so that quarter of an
hour's counts start again from nothing; accepted (2026-10-05).

## Consequences

A stranger's read is in the log as `public`, never as the system, and the one
place to ask "what can a stranger call" is the permissions themselves: a grep
for `.public`. Yerly deletes its `public.rs` when it pins this, and each action
on that list takes a `.public` permission.

Yerly's live table is a module with `.guest` actions over its table
sessions; nothing of it is in the platform but the pass, the rule and the
count. A guest has no bell: the notification stream refuses a pass, and what a
guest listens to is the table.

A followed record costs a session and a live query per declared table on each
server, however many follow it, for as long as anybody does.

**The bell, the same way** (amended 2026-10-05). It held a live query per
listener (`notify::watch`), and the same burst closed the same connection:
`just rehearse bell` — thirty listening on one server, two hundred
notifications raised through two — lost ten raises to "Connection reset" or
"Broken pipe" in three runs of three on surrealdb 3.3.0, writes of people who
were not listening at all. Now a server holds one live query on the bell for
everybody listening, a task drains it into a broadcast channel each listener
filters for itself, and a listener 256 behind skips what it missed (the client
asks for what is unread whenever it opens the stream or the bell). Five runs of
five were clean, and fifty listeners hold one query (`just rehearse listeners`).

One write per stranger's or guest's call, the count's. A read that cost one
query now costs two; at the consumer site's rate that is cheap, and a limit
kept in one process's memory is the one ADR 0010 already turned down.
