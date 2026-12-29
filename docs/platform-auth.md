# Platform authentication

People sign in to a workspace with the existing password, e-mailed-code,
second-step or passkey routes. They all use the same session token format.
Spec 206 provides the credential core, sign-in, self-service and administrator
management, recovery integration, audit events and browser screens.

## Canonical origin

A passkey belongs to the workspace's configured canonical address, obtained by
`passkey::CanonicalOrigin::for_tenant` from the same server configuration used
for workspace sign-in links: `XLARGE_PUBLIC_URL`, with the workspace's own host
when the server serves workspaces under a domain. A request's `Host`, `Origin`
or return URL never selects the relying party.

The origin must be HTTPS without credentials, a path, query or fragment. HTTP is
accepted only for localhost or a loopback IP. The RP ID is exactly the canonical
host; parent domains and subdomains are not silently allowed. If no canonical
address is configured, passkey ceremonies fail closed.

## Registration core

`src/platform/src/passkey.rs` provides `start_registration`,
`finish_registration` and `list_registered`. Registration requires a live person
session and proof from the last ten minutes. The options request user
verification and a discoverable credential, exclude credentials already on the
account, and request no attestation.

The browser receives a ceremony id and creation options. The paired
`PasskeyRegistration` state is serialised only into the workspace's server-side
`passkey_ceremony` table. A row binds the account, session, registration kind,
canonical origin and RP ID and expires after five minutes. Finishing consumes it
with `DELETE ... RETURN BEFORE` in a guarded transaction; an invalid, expired or
replayed response cannot spend it again. Ceremony rows are excluded from takeouts.

A verified `Passkey` is stored as serialised public credential material in
`passkey`, with an internal id, unique credential key, signature counter, name,
creation and last-use times, and optional revocation time. No private key or
biometric data is stored. The metadata read returns only the internal id, name
and timestamps, never the credential id, user handle, public key or ceremony
state.

Every account has one opaque passkey user handle, created on first registration.
Account erasure removes that handle, all credentials and all waiting ceremonies.

## Authentication and sessions

The checked public actions `auth.passkey_start` and `auth.passkey_finish` use
the same per-caller attempt limits as password sign-in. Starting needs no
account name and returns no credential ids; because it writes state without
proving a secret, its attempt stays counted even on success. Its server-side
authentication state holds the workspace's active public credentials, expires after five
minutes and is consumed once in a guarded transaction. Unknown, revoked,
unverified, invalid, expired and replayed assertions all answer
`identity.bad_credentials`.

Finishing discovers the credential by its id inside the current tenant only.
A guarded counter update allows a zero counter, advances a positive counter,
and refuses a non-zero regression. Regression revokes that credential and ends
only sessions tied to its internal id. Parallel calls cannot spend one
ceremony twice or overwrite a counter with a stale value.

A user-verified passkey opens the existing `Opened::Session` through the
existing session writer, with `stepped = true` even when the workspace requires
a second step. The session stores the internal passkey id, not credential
material. Authentication reads the key's revocation on every request, so an
in-flight request ends immediately while password and other-passkey sessions
remain valid. Absolute and inactivity expiry are unchanged.

## Management and authority

The `auth.own` actions are `auth.passkeys`, `auth.passkey_register`,
`auth.passkey_register_finish`, `auth.passkey_rename` and
`auth.passkey_revoke`. They act on the account named by the live person session,
never on an account supplied by the caller. Registration requires recent proof
both when the ceremony starts and when it finishes; revocation requires it too.
Renaming does not require another proof and does not change sign-in or sessions.

Revocation marks only the named active credential revoked and ends only sessions
tied to its internal id. A password session and sessions from the person's other
passkeys remain usable. An unknown, revoked or another account's key has the same
`passkey.not_found` answer from self-service mutation.

Administrator reads and revocation use `identity.passkeys` and
`identity.passkey_revoke` under `identity.write` and the existing authority
guard. An owner may manage another owner; a manager may manage lesser roles but
not an owner or a peer manager. Nobody uses the administrator route for their
own account, and no administrator add action exists. The read returns only the
internal passkey id, display name, creation time and last-use time.

## Account recovery

If mail is missing or its secret cannot be opened, Forgot password gives
the same help for every address. It leaves existing links valid and creates
no reset token or reset request audit entry. The person is sent to whoever
runs the server, who prints a sign-in code with
`xlarge-server admin user code --tenant <key> --email <address>`.

Losing an authenticator does not create an administrator bypass. The existing
`auth.request_password_reset` and `auth.reset_password` mail flow remains the
recovery route. Its random token is still stored only as a hash, expires and is
spent once; resetting the password ends the account's existing sessions. Old
passkeys remain credentials for devices that are still held, while revoked or
lost ones cannot be used to open a replacement.

After signing in through the recovered account, the person must have recent
proof before registration starts or finishes. The first passkey created after a
used password-reset token writes `auth.passkey_recovery_replacement`. Closing an
account makes every one of its keys unusable and ends its sessions; account
erasure deletes its credentials, ceremonies and opaque user handle.

## What an account being given more ends

A way in is good for what it was given for, and it belongs to whoever may hold
it. What somebody else may hold carries a mark with their names,
`given:<who>,<who>`. A name alone is somebody who knows it: they set the
password, were shown the code or made the key, or could sign in as whoever did.
`~` before a name is somebody who could only have been signed in where its own
person made it. One place writes the mark, `who_else_knows` in
`src/platform/src/identity/users.rs`: **what is made in a session belongs to
whoever could have opened it, and what is given in one belongs to them and to
the giver.** The session remembers the mark of what opened it
(`session.opened_by`), through a second step too. A code is spent once, so the
session it opened has its name with a `~`. Whoever has no account here (the
support console) or no name (a code an earlier build kept) is somebody else all
the same.

What lets somebody into an account, or speaks for it:

| Kind | Who else may hold it | How that is known | What ends it |
|---|---|---|---|
| A password | Whoever set it, or could have opened the session it was set or chosen in | The mark before its hash | A new one; its mark ending (below); the account erased |
| A passkey | Whoever could have opened the session it was added in | `given`, first in the stored credential | Its person or an administrator; its mark ending; the account erased |
| A shown code | Whoever was shown it, or could have opened that session | Their names, in the code's own id | Its first use; ten minutes; a change of role, permission or delegation; the end of an owner who was shown it |
| A mailed code, a reset link | Nobody: it goes to the account's address | It has no mark | Its first use; its time; a change of role, permission or delegation |
| A session | Whoever could have offered what opened it | `session.opened_by` | Signing out; its time; a new password; a change of role; its mark ending; the account closed |
| A sign-in that waits for its second step | The same | The same | Ten minutes; five wrong codes; what ends a session |
| An authenticator app | Whoever could have opened the session, or taken the first step, it was set up in | The mark, first in the app's id | Its person with a code; an owner's or the server's reset; its mark ending |
| One's own API key | Whoever could have opened the session it was made in | `api_key.given` | Being revoked; its last day; its mark ending; the account closed or erased |
| A key somebody else made | Its maker, or whoever could have opened that session | `api_key.given`; `created_by` on one from an earlier build | The same, and its maker being an owner no more |
| A program's access (a connector) and its refresh token | Whoever could have opened the session it was agreed to in | `given`, after its lendings | Being disconnected; its mark ending; it is never more than its person was that day |
| A delegate | The manager it was given to | `delegation` on their account | Its day; being recalled; either one's role; the owner closed or erased |
| A stream's ticket and its stream | Whoever holds the session or key that asked for it | `opened_by` names that session or key | A minute, or its use; the stream, with what asked for it |
| A browser that is told (push) | Whoever could have opened a session of the account | No mark: a marked session that was good after it subscribed | Being turned off; the browser gone; the account's marks ending |
| A scheduled report, an automation rule | The same | No mark: the same | Being paused or removed; the account closed; the account's marks ending pauses it |
| Approval authority a person lent (`src/platform/src/delegation.rs`) | Whoever could have opened the session it was lent in; a leave lends in the session, or with the key, it is asked for with | `approval_delegation.given`; `delegation_asked.given` while the leave waits | Its last day; its lender or an owner; its mark ending, while the leave waits too. It reaches as far as its lender's role of the moment |
| A single sign-on binding, a directory's link | Whoever holds that account there: the provider or the directory answers for it | An owner connected it, and it vouches for the address | The provider or the link changed; the account erased or closed |
| An agent's token from the server's command | The operator who printed it | The chain | A change of role; its time; the account closed |

Signing in never takes a mark away: whoever set the password could have. What
is made is the person's own only when the session was opened by what reached the
person alone: a code or a link sent to their address, a single sign-on provider
or a directory, or a passkey that has no mark. A workspace with no mail proves
nothing of the kind, so there a higher role always ends in a fresh code from an
owner. A password, passkey, app, key or lent approval authority from before this
rule has no mark and counts as the person's own.

**A leave lends when it is asked for.** Naming a delegate on a leave writes the
mark then, in a row of its own (`delegation_asked`) that lends nothing and is in
no list. What ends a marked lending ends that row in the same statement. The
approval takes the row away and copies its mark, and its end if it has one, to
the delegation it writes; a shorter leave copies both from the one it replaces.
A leave refused or withdrawn leaves no row. A leave that was already waiting
when a workspace took this version has none, so nothing says whose session it
was asked in: its approval lends nothing, and its person can lend by hand.
Whoever approves is told when a leave lends nothing (`lendsNothing` in the
answer, a sentence on the leave's screen).

What a change ends, in the transaction that writes it (direct or approved, one
text, `end_ways_in_of_the_old_role`):

| A way in | A step down | Any other role | A permission or a delegation |
|---|---|---|---|
| An unused code or reset link | ends | ends | ends |
| What carries a manager's mark: password, passkey, app, program, lent approval authority | stays | ends | ends |
| What carries an owner's mark: password, passkey, app, program, lent approval authority | stays | ends | stays |
| The person's own password, passkey, app, program or lent approval authority | stays | stays | stays |
| An API key made by, or marked with, somebody who is no owner | stays | ends | ends |
| An API key made by, or marked with, an owner or the server, or the person's own | stays | stays | stays |
| A session opened by what is the person's own, or carries an owner's mark | ends | ends | stays |
| A session that carries a manager's mark | ends | ends | ends |
| A browser that is told, a scheduled report or a rule, where a manager's mark was in a session | stays | ends | ends |

A step down is from owner to anything, from manager to operator, accountant or
staff, and from anything to staff. An operator and an accountant each do what
the other may not, so neither is below the other. Anybody who is no owner in
office when the change is made counts as the manager does here, a closed owner
too. When a password ends, so does every session of the account and its lock.
An invitation's code is also stored as a digest of the code and the role
together, so it opens nothing once the account has another role, whatever wrote
it. A report or a rule that ends is paused, and its person turns it on again.

**A program is never more than it was lent.** A connector keeps, beside its
lendings, the role its person had when they agreed, the permissions added to it,
the owner whose authority was lent to them and the modules they were narrowed
to. At each use it holds what is in both that and what the person is now; an
operator who became an accountant leaves it what staff may do. A connector from
before this was kept says none of it, so it ends when the account is given more,
and the person connects the program again.

**An owner who is one no more.** Lowered, closed or erased, what still depends
on them ends in the same transaction (`end_what_a_former_owner_holds`), on every
account that is more than plain staff:

| What | They leave by themselves | Another owner lowers or closes them |
|---|---|---|
| A code they showed that nobody has used | ends | ends |
| A key they made for somebody else (plain staff too) | ends | ends |
| A password they gave, and what else carries their mark on that account | ends | ends |
| A password its person has chosen since, and what they made there | stays | ends |
| The ways in of whoever is acting | | stay |

The server's own command and a directory that maps somebody lower count as
leaving by oneself. With a second person's yes, whoever asked and whoever agreed
both act. A plain colleague's password they set stays, as a manager's does. The
endings are one statement a table over the whole workspace, not one a person.

**An owner stays.** The database refuses the last owner's leaving, whatever
writes it (`last_owner_stays` in `src/platform/schema/tenant.surql`). Every
owner who is lowered, closed or erased writes the one row of `owner_leaving`, so
two who leave at the same moment collide: the second runs again, counts the
owners the first one left, and is answered `identity.last_owner`.

**Whose key.** A key is made for oneself, or by an owner for somebody who is no
owner. Somebody an owner's authority is lent to makes one for whom they may let
in, never for an owner; one made for an owner by somebody else opens nothing.
`apikeys::add` asks this, whoever calls it.

After a permission or a delegation, only an owner may show a code for that
account or set its password. A sign-in let through before a role, a permission
or a delegation changed opens no session after it, and `identity.set_password`
asks again, in the transaction that stores the password, that neither account
has changed since the caller was allowed.

### Nobody is left outside

For every account that is not closed the person's page (`identity.person`) names
a way in whenever nothing opens it: no password, no passkey, no session. How it
came to that does not matter (a change above, a sign-out, a session or a code
that ran out), nor does the account's state.

- `needsFreshCode`, without mail: the reader presses **Show a fresh code**
  (`identity.renew_invitation`), once, and the account waits for that code. Only
  a reader who may let the person in is told so: an owner for another owner and
  for somebody given more than their role.
- `asksForACode`, with mail: the person asks for a code on the sign-in screen.
- `needsTheServer`, for an owner without password, passkey or mail whom no other
  owner will be able to let in. Somebody who is out is helped by an owner who
  can get in or is in; for somebody still in, only an owner who can come back
  counts, so the page warns two owners who both have nothing while they are in.
  Afterwards the operator runs
  `xlarge-server admin user code --tenant <workspace> --email <address>`.
- `asksForTheApp`, when a code from an authenticator app is asked for after the
  fresh one: an owner presses **Reset their authenticator app** if it is not at
  hand. `appNeedsTheServer` says the same to an owner no other owner can help,
  with the operator's
  `xlarge-server admin user reset-second-step --tenant <workspace> --email <address>`.

An account that nothing opens after a change waits in the state `invited`. An
owner whose ways in ended because another owner left stays `active`. Neither
counts as an owner who could let others in: what is asked is whether a way in is
left, not the state.

**The last owner** is one whom no other owner who can sign in after this stands
beside; they stay an owner (`identity.last_owner`). Without mail, another owner
who came in with a shown code is one: signed in, or later with the password they
chose. One whose only way in is a password the leaving owner gave is not, until
they choose their own.

The tables and the way back are run line by line in
`src/platform/tests/mail_server/ways_in.rs`, and `ends.rs` and `leaves.rs` beside it.

## Sensitive acts need a person

The acts that ask a person to prove themselves again are `apikeys.add`,
`identity.set_role`, `workspace.takeout_ask`, `workspace.takeout_file`,
`certificate.store`, and the passkey register, register-finish and revoke
actions (`SENSITIVE_ACTIONS` in `src/platform/src/identity.rs`). Recent proof
within ten minutes lets a person through; older proof answers
`identity.step_up_needed` so the client can ask for the password or app code.
A read on the list asks as a write does: `workspace.takeout_file` is a read,
and the export route that hands a takeout over
(`/api/v1/export/workspace.takeout_file`) reads it through the registry, so an
old owner session cannot download the workspace
(`every_sensitive_act_asks_a_quiet_session_to_prove_itself_again` walks the
whole list and the route).

A principal that is not a person cannot answer that question. Before the action
runs, the registry returns `identity.person_only` with the action name for an
API key (`key:<name>`), an agent, a stream, a scheduled draw, a script, a guest,
a portal session and the machine itself. The operator at the server's own
command line is the one exception: `xlarge-server admin ...` acts as the
`operator` kind, with no session, so a role change still works there and the
chain says the operator did it. That kind is made only by the command line's
own way in, never by a token, a job, a guest or a portal, so the door cannot
reach it. `identity.person_only` is a separate code rather than
`identity.step_up_needed` on purpose: the latter means "prove yourself and
retry", which would send a key or a job into a prompt it can never answer. The
tests are `a_key_cannot_do_an_act_that_asks_a_person` and
`the_command_line_operator_may_change_a_role_but_a_machine_a_key_or_an_agent_may_not`
in `src/platform/tests/apikeys.rs`; `the_machine_is_not_a_person` in
`src/platform/src/identity/tests.rs` holds the kind table.

## Session token storage

The session is a bearer the client keeps, never a cookie (ADR 0006, spec 073):
a client bundled in an app calls its door from another origin, and the door
answers CORS without credentials, so a cookie would never arrive. The web client
therefore keeps the token in `sessionStorage` under `xlarge.session`, not in
`localStorage`: a reload keeps the person signed in, closing the tab ends the
copy on that machine, and another tab does not inherit it. It is cleared on
sign-out and whenever the server calls the session no longer good; when storage
is unavailable the person signs in again after a reload.

Two larger options were compared and not taken in this change:

- **An `HttpOnly; Secure; SameSite=Lax` cookie.** This is the strongest answer to
  script theft, because page script cannot read the value. It needs an ADR 0006
  change: the served app would stop being bearer-only, the wrapped app could
  not use it across origins, and the CORS no-credentials rule would need a
  different client. It also needs a CSRF model for cookie-authenticated
  state-changing requests. It is the next step if the owner accepts changing
  that decision.
- **A short-lived session with a refresh token.** This bounds the useful life of
  a stolen bearer, but it is not small: the session writer has an absolute
  30-day life with no refresh today (`SESSION_DAYS`), and a refresh token needs
  rotation, reuse detection, a revocation path, client retry on a refused call
  and tests for each.

What remains: a script that runs in the tab during its life can still read the
bearer, so the frame and transport headers, the escape rules and the redaction
tests keep carrying their share. `sessionStorage` narrows persistence and
cross-tab exposure; it does not replace the cookie design.

## Security headers

`security_headers` in `src/door/src/http.rs` runs around every answer of a
served product. Every answer carries
`Referrer-Policy: no-referrer` and `X-Content-Type-Options: nosniff`; a
secure one (its own scheme, or the trusted proxy's `X-Forwarded-Proto`) also
carries `Strict-Transport-Security: max-age=31536000`. An answer that is not
HTML (the API's JSON, a script, a font, a file) carries nothing more.

An HTML answer carries one of three `Content-Security-Policy` values, each a
constant built once:

| Directive | The app (`APP_POLICY`) | `/addin/` (`ADDIN_POLICY`) | A published site (`SITE_POLICY`) |
|---|---|---|---|
| `default-src` | `'self'` | `'self'` | `'self'` |
| `script-src` | `'self' 'wasm-unsafe-eval'` | `'self' https://appsforoffice.microsoft.com` | `'self'` |
| `connect-src` | `'self' http://127.0.0.1:9376` | `'self'` | `'self'` |
| `img-src` | `'self' data: blob:` | `'self' data: blob:` | `'self' data: blob: https: http:` |
| `frame-src` | `'self' blob:` | (`default-src`) | `'self' https:` |
| `font-src` | `'self'` | `'self'` | `'self'` |
| `style-src` | `'self' 'unsafe-inline'` | the same | the same |
| `object-src`, `base-uri` | `'none'` | `'none'` | `'none'` |
| `form-action` | `'self'` | `'self'` | `'self'` |
| `frame-ancestors` | `'none'` | the four Outlook hosts | `'none'` |

Why each source is there, measured on the client in `src/apps/web/src/`:

- **No inline script, no `'unsafe-eval'`.** An injected script is not run, so
  it cannot read the bearer and send it anywhere. The built page loads only
  `/theme.js` and its bundle; the site editor and the kiosk load
  `/edit/script.js` and `/kiosk/script.js`. A new page must do the same.
- **`'wasm-unsafe-eval'`** compiles the camera's barcode reader
  (`camera.ts`, WebAssembly served from this origin) where the browser has no
  `BarcodeDetector`. It evaluates no text as code.
- **`connect-src`.** Every `fetch` and `EventSource` goes through `toServer`
  to this origin (`door.ts`); the client opens no `WebSocket`, and `'self'`
  covers this origin's `ws:`/`wss:` behind a proxy in CSP 3. Passkeys call
  `navigator.credentials`, which CSP does not govern. The one other address is
  the qualified-signature program on the person's own computer
  (`src/apps/sign/src/helper.rs`, spec 159).
- **Pictures and frames.** A chart is a `data:` SVG; a file, a logo and an
  export's preview are fetched with the bearer and shown from a `blob:`.
- **`style-src 'unsafe-inline'`.** The client's templates carry `style`
  attributes, and the pages the server draws (unsubscribe, verify, rating,
  the site) carry a `<style>` block. A style runs no code and makes no call
  the policy does not already allow.
- **The mail pane** is framed by Outlook and loads Office.js, the add-in
  runtime, from Microsoft's address; that origin is named for `/addin/` only
  (`docs/addin/README.md`).
- **A published site** (the site gate marks its answers with `PublishedSite`)
  shows any picture address its writer gave and an event's live stream in a
  frame; its scripts and calls are as narrow as the app's.

Every HTML answer also carries `X-Frame-Options: DENY`, except the mail pane,
since that header cannot name an allowed origin. The policy is
tested directive by directive in `src/door/tests/headers.rs`; `just
csp-walk` serves the built client through the door and fails on any refusal
(`src/apps/web/tests/csp.spec.ts`). The development server sends no policy,
so `just e2e` against it cannot see one.

## Browser screens

`src/apps/web/src/passkey.ts` is the native WebAuthn adapter. It converts the
server's base64url options to browser binary buffers, calls
`navigator.credentials.create` or `navigator.credentials.get`, and returns the
authenticator response in the shape `webauthn-rs 0.6.2` deserialises. The existing
surface dispatcher then sends the finish action, so token storage, stepped
sessions, navigation, refusals and retry handling stay shared with every other
action. Conditional UI is not enabled.

The password and code doors offer a passkey button without removing their
existing forms. `auth.passkeys` lists names, creation and last-use times and
provides add, rename and confirmed revocation forms from My account.
`identity.person-passkeys` offers metadata and confirmed revocation to an
authorised administrator from the workspace-person screen; it has no add form.
All words have Turkish, English and German entries. Unsupported browsers,
cancellation, browser failure and a non-canonical origin produce translated
sentences while password and e-mailed-code routes remain usable.

`src/apps/web/tests/passkey.spec.ts` walks registration of two credentials,
sign-in with each, rename, own and administrator revocation, password recovery
and a replacement credential through Chromium virtual authenticators. The same
walk checks tr/en/de labels at 390 and 1280 px and saves screenshots in
Playwright's test output. With no mail server, the walk checks the recovery
message and asks the workspace owner to set a new password for the test
account before registering the replacement credential.

## Audit and redaction

Registration finish, rename, self-service revocation and administrator
revocation are audited by the action registry. Their entries name the acting
account and contain internal account, passkey and acting-session ids; the API
response does not expose the audit-only before-image. Public sign-in success and
refusal use `auth.signed_in` and `auth.sign_in_refused`. A passkey success also
names the new session and internal passkey id. Counter regression writes
`auth.passkey_counter_regressed` with the account, credential and ended session
ids, and recovery writes the event named above.

The recursive action redactor covers ceremony ids, responses, options,
challenges, credential ids and keys, raw ids, public keys, user handles,
attestation and user-agent values at any depth. No challenge, authenticator
response, public key, credential id, user handle, user-agent string or
attestation is written to the chain or lifecycle logs.

## Dependency and verification

The implementation uses exactly `webauthn-rs 0.6.2`, with default features off
and only server-side ceremony-state serialisation enabled. It reaches
the patched rsa 0.10.0, so RUSTSEC-2023-0071 does not concern it; the older rsa
in the lock comes from SurrealDB, and `docs/advisories.toml` says why that copy
is not built.

`src/platform/tests/passkey.rs` verifies real COSE/WebAuthn registration and
signed authentication vectors, two-key metadata, recent-proof checks at start
and finish, expiry, wrong origin and RP ID, duplicate credentials, tenant
isolation, replay, parallel ceremonies and zero counters, stepped sessions,
counter regression, per-key session revocation, self-service ownership and
rename, administrator authority and metadata, mail recovery, account closure
and erasure, lifecycle audit ids and recursive WebAuthn secret redaction. The
server auth tests cover the public-action list, per-caller refusal limit and
passkey sign-in audit redaction. The browser walks named above cover the native
adapter, all three languages, both widths and the unsupported-browser fallback.

## SurrealDB 4.1.5

The server creates new databases with `COMPATIBILITY 3`, the schema rules
used by upgraded stores. This lets a module define a required field before
its own migration fills old rows, including rows protected by events.
Level 4 would require a database-managed migration at definition time.
Existing database settings are left alone. Takeouts omit the database
definition because the destination controls those settings. Storage
conversion remains disabled.

The 4.1.5 release includes the fixes introduced in 4.0.0. We retain the
application safeguards below. The reachability assessment describes the
previous 3.3.5 deployment as of 2026-12-04.

| Advisory | Here | Why | Shown by |
|---|---|---|---|
| GHSA-ffvm-mqh3-7986 | Reachable, closed | An alert rule could name a variable the table permissions read. `single_read` refuses it. | `src/platform/tests/alert_reader.rs` |
| GHSA-g422-fj9r-m92g | Reachable, closed | Product code sums decimals people type, and an alert rule could call the same functions. Every new stored decimal is kept below 10^15 (`surql::decimals_bounded`), an invoice line's total too, and a rule may call no `math::` or `vector::` function. Redefining a field leaves old rows alone on 3.3.5, so an apply finds and logs their oversized decimals without changing them. Invoice totals and the credit cap check all their stored inputs first and refuse one outside the bound with `invoice.amount_too_large`; no value is dropped from a sum. | `src/platform/tests/surrealdb_advisories.rs`, `src/apps/server/src/modules/tests/stored_numbers.rs`, `src/modules/invoice/tests/rules.rs`, `src/platform/src/surql.rs` |
| GHSA-cff7-q66j-4hc8 | Not reachable | A duplicate is answered as `db.duplicate` with the index's name; the database's words stay in the server. That a value is taken is still told, as any unique rule tells it. | `src/platform/tests/surrealdb_advisories.rs` |
| GHSA-ff2q-h4x7-cpj4 | Not reachable | No schema here uses `REFERENCE`, and such a refusal is answered as `db.unexpected` with nothing in it. | `src/platform/tests/surrealdb_advisories.rs` |
| GHSA-623g-mhxq-5hmf | Not reachable | No interactive transaction is opened. | `no_transaction_is_opened_from_rust` in `src/platform/tests/tenant_boundary.rs` |
| GHSA-3rcm-c653-wgmr | Not reachable | The product has no `RELATE`; a rule may not contain one. | `src/platform/tests/module_boundary.rs`, `src/platform/src/surql.rs` |
| GHSA-pvv9-h693-m8r4 | Not reachable | The live queries are the server's own text (`notify.rs`, `follow.rs`); a rule may not contain `LIVE`. | `src/platform/tests/tenant_boundary.rs` |
| GHSA-fh2q-8f75-m4h6 | Not reachable | No schema here uses `REFERENCE`. | `rg REFERENCE src -g '*.surql'` |
| GHSA-5xcv-fm6g-4hf3 | Not reachable | No field hides itself from `SELECT`, and no computed field has a quoted name. | `src/modules/*/schema.surql` |
| GHSA-wjh3-m4pv-q6cp | Not reachable | No field hides itself from `SELECT`. | `src/modules/*/schema.surql` |
| GHSA-qh3v-rr48-x3cq | Not reachable | Nobody but the server signs in to the database. A takeout is taken by the server, for the owner. | `src/platform/src/tenant.rs` |
| GHSA-3287-hpm5-3f8r | Not reachable | No person's session may define anything; only the server applies a schema. | `src/platform/src/schema.rs` |
| GHSA-m887-2246-mgw3 | Not reachable | No database user has the viewer role. | `rg VIEWER src` |
| GHSA-5w6j-qm42-4rc2 | Not reachable | Embedded JavaScript is off: our build lacks the feature and no start command allows it. | `Cargo.toml`, `deploy/docker-compose.yml`, `src/harbor/src/install.rs` |
| GHSA-fq69-wr4w-v3gm | Not reachable | The same. | the same |
| GHSA-q83r-f38r-rwvj | Not reachable | The experimental `surrealism` capability is not turned on. | the same |
| GHSA-cph5-pm57-9w9c | Not reachable | No bucket is defined; files are kept by the server. | `src/platform/src/files.rs` |
| GHSA-6c37-x4jm-529x | Not reachable | The same, and Windows is not supported. | the same |
| GHSA-7pqw-x84x-frxc | Not reachable | The same. | the same |
| GHSA-p3c2-wh5f-jwqm | Not reachable | No database configures GraphQL, and the database's port is not published. | `deploy/docker-compose.yml` |
| GHSA-cr79-9p8r-p5wx | Not reachable | `/mcp` is this server's own; the database's MCP server is not run. | `src/apps/server` |
| GHSA-7r2m-g5wf-pj9j | Not reachable | No machine-learning model is exported. | `rg export_ml src` |
| GHSA-4p8w-qx5v-p6fc | Not reachable | The crate is not in the build, and the fault needs Rust code that calls it. | `Cargo.lock` |
| GHSA-m9qr-4rcq-3jhc | Not reachable | Needs Rust code that calls `reblessive` itself; none here does. | `Cargo.toml` |
| GHSA-whfh-76h8-2r66 | Not reachable | Concerns an operator who prints the database program's help in its container. | — |
