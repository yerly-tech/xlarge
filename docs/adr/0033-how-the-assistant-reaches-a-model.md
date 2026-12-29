# 0033 — How the assistant reaches a model

**Status:** accepted
**Date:** 2026-10-06
**Relates to:** 0007 (three levels of what a model is shown; a model never
reaches for data), 0013 (what an agent may do), 0015 (a model chooses a
question), 0016 (no phone home; the egress rule), 0014 (write skew). Spec 033.
Measured on rig 0.45.0 and surrealdb 3.3.0.

## Context

ADR 0007, 0013 and 0015 decided what an assistant may be shown, what it may
do and how it asks. Spec 033 builds the first slice: a workspace's model, a
person's lending, and one skill, a draft quote asked for in words. What was
left to decide is how a request reaches a model and comes back without a
word of it, a value of the workspace or a provider's key ending up anywhere
it should not.

## Decision

- **The model is behind a trait of our own** (`agents::provider::Provider`).
  rig handles Chat Completions for OpenAI-compatible endpoints. The Anthropic
  shape trials the official `anthropic` 0.2.0 Messages client with only rustls.
  We pin `anthropic-version` to `2023-06-01` to preserve the Messages
  contract used before the SDK switch. We have not verified the SDK's
  `2026-10-21` default through a gateway. Wire strips all `x-stainless-*`
  headers so providers never receive the server's platform diagnostics.
  Tests use scripted providers or a stand-in network.
- **Both clients use our transport.** The SDK's retries and redirects are
  disabled. Both clients send through
  `agents::rig::Wire`: a cloud provider's calls go through the egress rule
  (`https` only, the address checked at every call, 120 seconds for a model),
  a local model's only to the address the server's operator named and under
  it (`egress::call_inside`). An address is never typed on a screen for a
  local model.
- **Nothing a model is sent or answers is logged.** A provider call is logged
  by its shape: how long, how many tokens each way, how it ended. rig writes
  both sides pretty-printed at TRACE under `rig::completions` and
  `rig::streaming`. The Anthropic SDK traces bodies under
  `anthropic::http::body` even before the leak guard checks the request.
  A separate layer excludes both rig targets and all `anthropic` targets
  regardless of `RUST_LOG` (`agents::NEVER_LOGGED`). A provider's refusal body is not
  kept: it can quote what it was sent.
- **At blind, the default, the model is told "done", a reference and a
  count.** A reference (`@k3v9qa.1`) holds only in its run, is a counter and
  never the id, is resolved again at every use with the person's authority
  and the lending read again, and is in no log line and no chain entry. At
  masked every field a read policy guards, whoever from, and every field the
  action calls personal reach the model masked; at full the answer. A secret
  reaches no model.
- **A request in words is the door's, not the registry's** (`agents.ask`). It
  is answered where the registry is, because every step of it is a call to the
  registry as the person, holding the lending; no agent finds it among its
  tools. The person is shown each step from the answer (the catalog's `Steps`),
  a link to a record a step made, and every write left for them to review.
- **One lending of a set per person, guarded by a write to their slot for
  it** (`lending_slot`), not by reading first (ADR 0014, amended).

## Consequences

**A self-hoster's model in the building is reached exactly as a cloud model
is**, through our wire, so the walks prove the whole path with a
stand-in OpenAI-compatible server at the operator's address.

**rig's minors will break us**, four in four months: the pin is exact, and
the rig adapter is one file (`agents/rig.rs`) with its own tests against a
stand-in network. Moving the pin is reading rig's source again and running
those tests.

**At blind, a request of several steps works only where a list can be
narrowed to one record by what was typed** (`query`), because a reference to
several records is refused rather than guessed. A model that cannot see
values cannot choose among them; that is the price of blind, and the owner
who wants more chooses masked or full.

**The hosted service runs no cloud model** until XL's privacy page and
agreement say what happens then (spec 033); a model in the building is a
self-hoster's.


## Amendment for issue 334 — one press runs one write

The application prepares every registry write, including an ordinary draft.
The registry already counts confirmation as a gate. The application now
decides by kind alone. A separate agent under a lending keeps the registry’s
existing rules. The person runs the reviewed action in their own session,
so their press owns the audit entry.

A batch ends at the first reply containing writes. Only independent changes
belong in that reply. Each gets a distinct retry key derived from the
conversation, company, time of the answer, lending and step position.
The waiting turn keeps the original company. The door checks it before
claiming a key and the conversation checks it again before resuming.
A switch leaves the card usable back in the original company. Older review
keys without a company expire. Standalone cards receive their own key. The existing
one-day receipt outlives the review. A repeat can report completion but
cannot start another continuation. A dropped connection can leave a pressed
write running (ADR 0032). The person checks the record in that case.

Only the live card requests another turn, after every press in its batch
succeeded. The server checks the latest turn of the person's conversation,
the lending and every settled receipt. It counts steps from the last person
message, issues fresh references for single records under current authority
and reports the outcome to the provider. A press that requests approval
keeps the approval id on its retry record. The card reads the decision
without sending the write again. An action policy also requires a successful
execution result, recorded with the resulting record id. While waiting or
after refusal, a resume reports that state with no tools and ignores any
suggested actions. A pending turn remains resumable. A list or report that needs
its contents again must be read again. The next write gets its own review.

A batch that stops early, at the step limit or at the same refusal twice,
still leaves whole cards: each has its key and its time limit and can be
continued. Cards of a lending that ended inside the batch are not shown.

Two questions at once in one conversation are both kept, each beside its own
answer in the order they finished. A question that lands while a review is
being continued ends that review.

A module can name a read for the card (`[[reviews]]` in its manifest). The
line of a quote shows the quote's number, what is offered and the price it
will be written at.

Amended 2026-12-25. What a person approves is what is written:

- The card's key carries a digest of the whole answer of the module's read. A
  press works it out again and is refused (`agents.review_moved`) when it
  differs. The action then compares the values it is about to write
  (`review::agree`), so nothing moves between the check and the write. The
  client asks `agents.review_again` for a fresh card of the same step: no model
  is asked, and it is still one write. An approval request keeps the digest, and
  the approved write is held to it too.
- The card is for the person who presses, so what they may read is on it in
  full, a phone number and the words of a message included. The model, its
  record, the chain and the log get those masked, as before.
- A field that holds a record keeps the id and is shown by the record's name.
  The build says which fields do (`Registry::holds_record`): a form's record
  picker, a row's record column, or, where no screen has the field, the one the
  write's subject is in. Every other field is on the card exactly as it will be
  stored, in rows too, and so is one nobody describes. A reference the model
  gives where words go is stored and shown as the id it stands for: the model
  never had the name, and putting the name into the text would write a value
  nobody typed (amended 2026-12-26).
- The build does not say of every field what it holds, so the card does not
  depend on it. A string that is stored as the id of a record this person can
  read is explained by the record's name, apart from the value. An id nobody can
  name has no press where a record goes, nor in a field nothing describes. A
  field a form describes as words keeps its press. In every other field a record
  has two spellings, its id and `table:id` with its own table: a space round it
  or a second table has no press, and is shown as it was given, because an action
  may tidy it and then write about a record the card never named. A record that
  goes in by a code of its own is shown by that code. Modules declare the fields a
  person decides by (`[records]`), and the card of a partner merge says which
  one stays (amended 2026-12-26).
- A field under its form's spelling is put under the name the form sends. One
  with an underscore that no form has is refused on the card by name, and so are
  two names that are one field, where one value would be lost
  (amended 2026-12-26).
- A card has no press when a field is hidden from this person, when the
  module's read was refused, or when a field that holds a record names one this
  person can read no name of. It says which in words.
- A write waits for an approval only when its call asked for one
  (`approval::waiting_answer`). The dispatch gives that as an outcome of its own
  (`registry::Dispatched`), the retry record keeps it, and the browser is told in
  a header, `x-xl-approval`. No field a module answers with says it, whatever it
  is called (amended 2026-12-26).
- A request a handler's own call leaves is the handler's write's to wait for, at
  any depth and through a retry. Only a handler that calls with `dispatch` goes
  on by itself. The header then names each request, with a space between two
  (amended 2026-12-26).
- What became of a write is one typed value (`registry::Became`): `done`,
  `waiting`, `approved`, `refused` or `unknown`. The door says it in one header,
  `x-xl-outcome`, on the answer of every write and of everything sent with a
  key, with `; repeat` after it when the key was sent before and nothing ran. An
  error's answer has none. No client reads it from the answer, where a plugin may
  use the same words, and a test keeps it so (`tests/outcome.mjs`). An answer to
  a key that does not say is unknown and never done: the client asks once more
  with the same key, and then says that it does not know (amended 2026-12-26).
- `unknown` is an approved write that lost its connection, or whose server
  stopped between the yes and the write. The yes stands and is spent: nobody can
  run that write again, and pressing again asks nothing new of it. A write that
  has said nothing for a minute after its yes is told as unknown. Whoever asked
  looks whether it is there, and asks again if it is not (amended 2026-12-28).
- A field the write empties is on the card as removed.

We rejected a background job because it would keep going after the person
left. A suspended provider request would also hold a workspace turn open
while someone reads a card. Replaying raw answers or trusting a record id
from the browser would bypass the current disclosure checks. The existing
conversation and retry records suffice without storing a new token.
