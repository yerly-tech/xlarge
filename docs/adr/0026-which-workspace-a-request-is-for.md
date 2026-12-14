# 0026 — Which workspace a request is for

**Status:** accepted
**Date:** 2026-09-23
**Relates to:** 0007 (a tenant is a database), 0010 (who is asking), 0023 (a
workspace signs in as itself), spec 004 §3 (one service, many workspaces).

## Context

Phase 1 built the isolation: a database per workspace, a handle that cannot
follow another, a pool that holds many at once. What it did not build is the
choosing. A server is started with `XLARGE_TENANT` and answers for that one
workspace, whatever address a request arrives at, so one business is one
server. That is right for self-hosting and wrong for everything else: the demo
is a workspace per visitor, and a hosted service is many businesses on one
machine.

A session lives in its workspace's own database (ADR 0010), so a token cannot
say which workspace it belongs to. The request has to, before anything is
looked up — and the roadmap left open whether it says so in the host name or in
the path.

## Decision

1. **The host names the workspace.** A server started with
   `--domain lab.example` answers `acme.lab.example` as workspace `acme`: the
   first label of the host, under the domain, is the workspace's key, checked
   by the same rule a key is created by. A host that is not one label under
   the domain, or a key no workspace has, is refused by code
   (`workspace.unknown`) before any database is opened — the same answer for
   both, so the address is not a way to ask who else is a customer.

   The host and not the path, because a browser keeps what one origin stores
   out of every other's reach: a session token kept by `acme.lab.example` is
   not readable by a page from `globex.lab.example`, and nothing in this code
   has to make it so. The client's addresses stay relative and unchanged. The
   price is operational and paid once: one wildcard DNS record and one wildcard
   certificate (`deploy/README.md`). In development `acme.localhost` reaches
   the loopback address in every browser, with nothing to set up.

2. **A server started with `--tenant` is what it was.** It answers for that one
   workspace at any address. Self-hosting — one business, one server — is
   unchanged, and the two settings are refused together.

3. **One workspace cannot starve another.** Each workspace has at most sixteen
   requests in flight on a server; the seventeenth waits its turn, for up to ten
   seconds, and is then answered `workspace.busy`. Every workspace already has
   its own database connection, so what this bounds is how much of the
   server's and the database's time one workspace can hold at once — a busy
   laboratory importing a spreadsheet slows itself, not its neighbours. The
   bell's stream takes no turn: it is open for as long as a tab is, and a
   workspace with sixteen people signed in would otherwise have none left. A
   server started with `--tenant` takes no turns at all: it has no neighbour to
   protect, and the queue only delayed its own people — a sign-in waited
   fifteen seconds behind two hundred rows being saved at once. The sixteen are
   for the workspace's signed-in people; a request with no session of its own
   there — the sign-in door, a portal link, a stranger — takes one of four
   turns kept for such requests (amended 2026-09-28 after the phase-3 audit,
   which found sixteen slow requests from nobody holding every turn a
   workspace had).

4. **Scheduled work runs for every workspace served.** The scheduler's tick
   walks the workspaces that may be served, each in a task of its own, instead
   of the one named at boot.

5. **A sandbox is a workspace with a last day.** A workspace may be created
   with a time to live (`tenant create --expires-in 24h`). A server-level
   sweep removes every workspace whose time is up — its database, its files
   and its registry row, the way `tenant delete` does — and writes that it did
   in the log, because the workspace's own chain goes with it. A server started
   with `--sandboxes N` turns its bare domain into the demo's front door
   (`/api/v1/demo`): one button makes a laboratory for a visitor, at most three
   an hour per caller — counted in the server's memory, because the demo is
   one server — and at most N open at once. The visitor is sent to the
   sandbox's address with the session after the `#`, which reaches no server
   and no log.

   **Amended 2026-09-29 (spec 011).** A day was a server's resources held for
   a look of a few minutes, and nothing said who had looked. A sandbox now
   lives ten minutes (`XLARGE_DEMO_MINUTES`); two minutes before the end its
   visitor is asked for an e-mail address, and the code sent there keeps it
   an hour from when it was made (`XLARGE_DEMO_EXTENDED_MINUTES`). The address
   is kept in the platform's database a year, for the code and for news only
   when the visitor ticked that, and removed at once on request
   (`xlarge-server admin demo forget`). The sandboxes' addresses are no longer
   random: `demo-1` to `demo-N`, taken in turn, so the edge in front holds a
   certificate for each without a wildcard; a removed sandbox's record goes
   with it so its address can be made again, where a business's deleted
   workspace keeps its record for ever. The bare domain's page is the
   product's front page, and each sandbox opens with a laboratory's day in it.

   **Amended 2026-12-14.** A separate public site can link straight to
   `GET /start?kind=general&language=en&apps=crm,accounting` on the bare
   domain. Route that exact path to the demo server, preserving Host, query
   and the configured client address header. Serve it over HTTPS. Never
   prefetch this link, cache the response or log its Location header. The
   server sends a 303 straight to the assigned host with the session in the
   fragment. The original JSON button shares the same limits and allocator.

   The kind defaults to general business. Use the installed kind key and
   `tr` (default), `en` or `de` for samples. Optional `apps` are catalog
   keys and `modules` are module keys, both comma-separated. They add to the
   kind using the owner's switches and dependencies (ADR 0037). An
   unavailable choice fails before allocation. A plan still takes precedence.

   One worker prepares up to four unclaimed workspaces inside the N addresses,
   one per kind and sample language. It starts with the build's own kinds and
   general business in Turkish then English, and follows recent requests.
   A miss may replace an idle workspace. Only live visitors can fill the
   service. Each prepared workspace stays closed to requests until a visitor
   takes it. Both lifetimes start at that handoff. The worker discards old
   sample days and unfinished preparations left by a restart. Releasing a
   sandbox also clears its module grants.

## What this does not do

- **It does not give workspaces custom domains.** `lab.acme.com` pointing at a
  hosted server is a later decision, with certificates of its own.
- **It does not move a workspace between servers.** Which server holds which
  workspace is still the operator's choice; a takeout and a restore move one.
- **It does not make one server shard.** Many workspaces on one server is the
  demo and a small hosted service; a large one is several servers, each told its
  domain, behind something that knows which is where.

## Amended 2026-10-02: the hosted servers

The company decided how the hosted service is laid out. Its servers are
numbered machines in Istanbul, each with its
own fixed address and its own front door, about twenty workspaces each to start
with. A workspace lives at `<key>.xl.yerly.app` and is opened on the server a
"current server" setting names; moving one to another server is a takeout and a
restore, as this record already says. `demo-*`, `www`, `api` and `admin` are
never a workspace's name: the demo's sandboxes and the service's own names hold
them, and creating a workspace under one of them is refused
(`tenant.name_reserved`).

**The certificate is per workspace, not a wildcard** (the company's decision,
approved on 2026-10-02; it replaces the wildcard this record
named at the top). It is the demo's path already: one `*.xl.yerly.app` DNS
record points every name at the server, and the edge takes a certificate of its
own for each workspace's name. No DNS key goes on a server and the edge is not
rebuilt. The cost is known: a workspace's name appears in the public
certificate logs, so a workspace is set up only once its account's code has
come back (identity's open registration since spec 014 keeps that). Moving to a
wildcard is its own spec, if a customer asks for its name not to be seen or the
workspaces grow quickly; its DNS key would then be held apart, able to change
only the validation record. How a new workspace's name reaches the edge is
settled with the company's operations at the first hosted install.
