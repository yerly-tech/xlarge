# Running Yerly XL on one machine

Everything here is the community edition running on hardware you control. There
is no queue, no cache and no message broker: the database, the server and a
folder for files, and nothing else to operate.

## With Docker

```sh
(
set -eu
umask 077
[ -e deploy/.env ] || {
  root=$(openssl rand -hex 32)
  sed '/^XLARGE_DB_PASSWORD=/d' deploy/.env.example > deploy/.env
  echo "XLARGE_DB_PASSWORD=$root" >> deploy/.env
}
chmod 600 deploy/.env
mkdir -p deploy/secrets
chmod 700 deploy/secrets
[ -s deploy/secrets/db_password ] || openssl rand -hex 32 > deploy/secrets/db_password
printf "USE NS yerly;\nDEFINE USER OVERWRITE xlarge ON NAMESPACE PASSWORD '%s' ROLES OWNER;\n" \
  "$(cat deploy/secrets/db_password)" > deploy/secrets/namespace.surql
[ -e deploy/secrets/smtp_url ] || : > deploy/secrets/smtp_url
chmod 644 deploy/secrets/*
docker compose -f deploy/docker-compose.yml up -d --build
)
```

Run again, it keeps an existing `.env` and database password.

The database imports `namespace.surql` every time it starts, so it always
defines the namespace user `xlarge`; the server signs in as that user with the
password in `db_password`. The root password in `.env` is used only to create
the user and never enters the server container; mode 0600 keeps it from other
local users. `smtp_url` holds the mail
account URL, or is empty when there is no mail. Both are files because a
container environment is shown by `docker inspect`.

The three files are 0644 on purpose, and the folder is what keeps them private.
Compose mounts each file into its container with the owner and the mode it has
on this machine, and the database and the server run there as users of their
own: with 0600 the database stops at `Permission denied`. The folder stays 0700,
so no other local user can list it or open a file in it.

The server comes up with no workspace yet and waits for one, saying so in its
log. Make it, with an owner; the sign-in code is printed, and there is no
default password anywhere in the product.

```sh
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin tenant create --tenant acme --name "Acme" --owner you@example.com \
    --vertical workshop
```

`--vertical workshop` gives it the workshop modules and what they depend on;
`docs/self-host.md` step 2 lists the other kinds. A kind this build does not
know is refused. Leave it out and the workspace has every community module.

Open `http://localhost:3001`, choose "I have a code", sign in with the address
and the code, and choose a password from "Password" in the menu. The server
serves the web client itself; there is nothing else to start.

The port is published on `127.0.0.1` only. To reach the server from another
machine, put a proxy that holds the certificate in front (see "Behind a proxy"
below), open the `https://` address it serves, and do not publish the plain
port on another interface.

## Without Docker

Four pieces, installed the usual way for the machine.

1. **SurrealDB.** Install 4.1.5 and run it against a file store, listening on
   localhost only. The pinned SurrealDB reads its root login from the
   environment, so the password is not in the command line or its process list:

   ```sh
   export SURREAL_USER=root
   read -rsp "SurrealDB root password: " SURREAL_PASS; echo
   export SURREAL_PASS
   surreal start --bind 127.0.0.1:8000 surrealkv:///var/lib/xlarge/db
   ```

   Use the same three environment lines in another terminal for the `surreal
   sql` command below. Do not use `--pass`: every local user can read a command
   line while that command runs.

   **Keep durable sync enabled.** A power cut must not lose a confirmed
   commit or an entry in the audit chain.

   An existing store written by SurrealDB 3.3.5 is not opened by 4.1: it moves
   by export and import, and the old store is kept for the rollback ("Upgrading
   from SurrealDB 3.3.5" below).

   Then give the server a user of its own that can reach only the product's
   namespace, and keep the root password for yourself:
   `echo "DEFINE USER xlarge ON NAMESPACE PASSWORD '<another long password>' ROLES OWNER;" | surreal sql --endpoint ws://127.0.0.1:8000 --ns yerly`

   and start the server with `XLARGE_DB_USER=xlarge`, `XLARGE_DB_PASS` or
   `XLARGE_DB_PASS_FILE`, and `XLARGE_DB_LEVEL=namespace`. A server that is
   compromised then holds a key to this product's workspaces and to nothing
   else on the database.

   The server gives each workspace's database a user of its own, called
   `request`, and answers every request through it: a workspace's own session
   cannot reach another workspace even by switching database inside one query
   (ADR 0023). Nothing to set up — its password is worked out from
   `XLARGE_DB_PASS` and never stored, so changing that password changes every
   workspace's with it, and the next request defines each one again.
2. **The server.** `cargo build --release --bin xlarge-server` and copy
   `target/release/xlarge-server` to `/usr/local/bin`. It is one binary; the templates
   and the fonts it prints with are inside it.
   Leave the server on `127.0.0.1` for a proxy on this machine, or set
   `XLARGE_LISTEN` to the server’s private IP address for a proxy on another machine.
3. **A folder for files.** Anything the server user can write to; tell it where
   with `XLARGE_FILES`.
4. **The web client.** `npm ci && npm run build` in `src/apps/web`, copy `dist`
   somewhere the server user can read, and tell the server with `XLARGE_WEB`.

The environment the server reads:

| Name | What it is |
|---|---|
| `XLARGE_DB` | where the database is, `ws://127.0.0.1:8000` |
| `XLARGE_DB_USER`, `XLARGE_DB_PASS`, `XLARGE_DB_PASS_FILE` | who the server signs in to the database as: a namespace user, its password, or the file that holds it. Set both or neither, never both forms of the password. Each workspace user `request` is derived from this password, so changing it is enough |
| `XLARGE_DB_LEVEL` | where that user is defined: `namespace` (recommended, and the only setting the shipped stack uses) or `root` |
| `XLARGE_NS` | the namespace that holds every workspace, `yerly` |
| `XLARGE_TENANT` | the one workspace this server answers for, at any address: one business, one server |
| `XLARGE_DOMAIN` | instead of `XLARGE_TENANT`: answer for every workspace, each at its own address under this domain — `acme.lab.example` is the workspace `acme` |
| `XLARGE_SANDBOXES` | with `XLARGE_DOMAIN` only: make a laboratory sandbox for anybody who asks at the bare domain, at most this many at once, at `demo-1` to `demo-N` under the domain |
| `XLARGE_DEMO_MINUTES` | how long a sandbox lives before its visitor gives an e-mail address; 10 when unset |
| `XLARGE_DEMO_EXTENDED_MINUTES` | how long it lives, from when it was made, once the code sent to that address is typed in; 60 when unset. Needs the mail settings below |
| `XLARGE_LEGAL` | where your privacy and terms pages are, such as `https://example.com/legal`; the demo's front page links to `…/privacy/`, `…/terms/` and `…/dpa/` under it, and so does the sign-up |
| `XLARGE_FREE_MODULES` | on a server with no plan, the modules an owner may switch, apart by commas (spec 084). Each must be a community module of this build with what it needs on the list too, or the server does not start. Unset, every community module is free. Not set together with `XLARGE_PLANS`: the hosted service uses plans instead (`docs/plans.md`) |
| `XLARGE_PLANS` | `on` runs hosted billing and the trial (spec 145, spec 146). The price list is in the database and the operator sets a workspace's billing at the company door. Unset or `off` is a server of one's own, and `XLARGE_FREE_MODULES` is what it was. At boot, a workspace with no plan keeps every module it already uses until billing is set. A fresh hosted database publishes version 1 of the list and does not replace a list that is already there |
| `XLARGE_SIGN_UP_TERMS` | with `XLARGE_DOMAIN` and `XLARGE_LEGAL`: the version of the terms and privacy notice a person accepts when they sign up. A server with no plan also needs a free list. Set, the bare domain takes sign-ups with a company address; unset, nobody signs up. With plans on, a sign-up starts a trial (`docs/plans.md`) |
| `XLARGE_SIGN_UPS_PER_DAY` | how many workspaces sign-ups make in a day, 5 when unset |
| `XLARGE_TRIAL_DAYS` | how many days a sign-up's trial lasts when plans are on, 30 when unset, empty or 0 |
| `XLARGE_FILES` | the folder files are kept in |
| `XLARGE_MIN_FREE_MB` | free megabytes that folder must still have. Under it, `/health` answers 503. 256 when unset. 0 lifts the floor. A bucket has no local volume, so the disk is skipped and the scratch write still runs |
| `XLARGE_MAILBOX_INSIDE` | mail servers inside this server's own network that a workspace's incoming mailbox may be read from, each `host:port`, separated by commas: `localhost:143, mail.internal:993`. Unset, a mailbox at a private, loopback or link-local address, or at a name that gives one, is refused. Only the host and port named are allowed; a value that is not `host:port` stops the server at start |
| `XLARGE_UPLOADS` | `off` for a server open to anybody, such as the public demo: no file is taken, and every screen's file box says so. `on` when unset |
| `XLARGE_OWNER_TAKEOUTS` | whether a workspace's owner may take the whole workspace away from **System, Takeout** (spec 082): the file `tenant import` restores, made in the background, kept seven days under `takeouts/` beside the files, outside every workspace's own. `on` when unset; `off` hides the screen and makes nothing |
| `XLARGE_DEALER_DOOR` | whether the dealer door Yerly's server calls is open (spec 086, ADR 0041): `on` opens `/dealer/v1/` on every workspace that has dealers. `off` when unset; off, the door answers as an address nobody serves, and the screens still work |
| `XLARGE_SCRIPTS` | whether a workspace may run its own scripts inside the server (spec 135, ADR 0042): `on` opens the screens, the actions and the MCP tools. `off` when unset; production turns it on only by the owner's word |
| `XLARGE_POS` | `on` to offer the counter sale (spec 088). `off` when unset: a sale rung up here is not a fiscal receipt, and software used without a cash register connected to it is fined on every finding (the Tax Procedure Law's communiqué 483), so the module is in no workspace's menu and its actions are refused until the server says, once a cash register is connected through the company and its accountant |
| `XLARGE_HELPER` | `on` for YerlyBot, the help bubble in the corner of every screen, with the articles this build ships; `off` when unset |
| `XLARGE_MEANING_URL` | the shared meaning service's address, such as `http://meaning:3101` when it runs as a container beside the servers (spec 148, part E). Every XL server on that machine asks it for vectors, so the model runs once; unset or unreachable, the server searches by words alone and says one line |
| `XLARGE_MEANING_MODEL` | the folder holding the model when it runs inside this server (granite-embedding-97m-multilingual-r2, Apache-2.0, about 220 MB on disk); each file is checked against the SHA-256 the build was measured with, and a wrong one stops the server. The image carries it at `/usr/share/xlarge/meaning`; unset, help is searched by its words alone. This is the fallback for a single self-hosted server; where several servers share one machine, the shared service owns the model and their stacks set this empty. Read only where `XLARGE_HELPER` is on |
| `XLARGE_CONNECTOR` | `on` to let agents outside, such as Claude at claude.ai, reach a workspace whose owner opened it: OAuth with the workspace's own sign-in, and MCP at `https://<workspace>.<domain>/mcp` (ADR 0035). `off` when unset, and then none of it answers. The public demo has it on, and each laboratory it makes is open |
| `XLARGE_COMPANY_MODEL` | `on` provides the company's model to every workspace that has no model of its own, at blind only (spec 148); `off` when unset. The demo opens it; the hosted service keeps it off until a company account whose terms allow serving customers, and the privacy page and DPA naming the provider. A workspace with its own (BYOK) keeps it and its level |
| `XLARGE_COMPANY_MODEL_URL` | with `XLARGE_COMPANY_MODEL=on`, the provider's OpenAI-compatible base, such as `https://opencode.ai/inference/go/openai/v1`; the server refuses to start without it |
| `XLARGE_COMPANY_MODEL_KEY_FILE` | with `XLARGE_COMPANY_MODEL=on`, a secret file holding the provider key, read once at boot and never written to the database or a log; the server refuses to start without it |
| `XLARGE_COMPANY_MODELS` | with `XLARGE_COMPANY_MODEL=on`, the models in the order they are tried, apart by commas: the first, then the next on a timeout, a 429 or 5xx, or a refusal; never a loop. On the demo `beam-free,deepseek-v4.1-flash` |
| `XLARGE_COMPANY_MODEL_LEVEL` | `blind`, and nothing else: the server refuses to start with any other value |
| `XLARGE_COMPANY_ASKS_HOUR_PERSON` | how many asks one person may make of the company model in an hour, 30 when unset |
| `XLARGE_COMPANY_ASKS_DAY_PERSON` | how many asks one person may make in a day, 200 when unset |
| `XLARGE_COMPANY_ASKS_DAY_WORKSPACE` | how many asks one workspace may make in a day, 2,000 when unset |
| `XLARGE_COMPANY_MAX_TOKENS` | the most tokens the model may write in one answer, a reasoning model's thinking included, 4,000 when unset; sent as `max_tokens` and checked against the answer's output tokens, never against the prompt |
| `XLARGE_COMPANY_MAX_INPUT_TOKENS` | the most input tokens one request may carry, 32,000 when unset; the system prompt and tool list estimated at the request's bytes divided by three, and a request over it is refused before anything is sent |
| `XLARGE_COMPANY_SECONDS` | the budget of one ask, all its calls together, 60 when unset |
| `XLARGE_COMPANY_KEY_FILE` | with `XLARGE_COMPANY_CONSOLE`: a file holding the SHA-256, in hex, of the key yerly.tech's console uses at the company door, read at every request; then the door listens on `XLARGE_COMPANY_PORT` (3100 when unset), the console reads the conversations people write to the team and answers them, and the bubble offers writing to the team; the console also gives and takes back the modules the owner may not switch, and reads the list of sign-ups (spec 085, ADR 0034). Without both, there is no company door and no writing to the team |
| `XLARGE_COMPANY_CONSOLE` | the console's address, or the name its container has on the network both share |
| `XLARGE_COMMIT` | the commit the server was built from, said at the company door |
| `XLARGE_LARGEST_UPLOAD_MB` | the largest ordinary file a person may upload, 25 when unset. PDF, Office files, pictures, text and a short video are kept, recognised from their bytes. This route always hands a file back as a download, never shown in place |
| `XLARGE_LARGEST_MEDIA_MB` | the largest video a person may upload, 64 when unset, through `POST /api/v1/media`. Zero turns video uploads off. Raising it is an explicit choice: the route holds the whole body in memory while it records the type and attaches the file, so a longer film needs a machine with the room for it. A PDF stays on the ordinary route. `GET /api/v1/media/{id}` plays a PDF, an MP4 or a WebM in place, with one byte range; every other stored file is refused there and still downloads from `/api/v1/files/{id}` |
| `XLARGE_RATE_PER_MINUTE` | an extra cap on how many requests to the API one caller may make a minute — a session, an API key, or an address with neither. Unset, the door's own guard is the limit (spec 169): 300 ordinary and 30 costly a minute, a burst of twice each, refused with `door.too_many_requests` and `Retry-After`. Set, this lower cap is layered in front and refused with `rate.limited`. Behind a proxy, set `XLARGE_CLIENT_ADDRESS_HEADER` too, or every visitor without a session is one caller (the dictionaries and the health check are never counted) |
| `XLARGE_GUARD` | the door's own guard (spec 169): `on` when unset, holding 300 ordinary and 30 costly requests a minute by address or proven session. `testing` leaves the counts effectively off for the browser walks, which all come from one address; it is a development build's alone, and a release build refuses to start with it |
| `XLARGE_WEB` | the built web client's folder, served at every address the API does not answer |
| `XLARGE_BUCKET` | a bucket instead of a folder; then `XLARGE_BUCKET_REGION` and, for anything that is not Amazon, `XLARGE_BUCKET_ENDPOINT` |
| `XLARGE_LISTEN` | IPv4 or IPv6 address for the server and the company door, `127.0.0.1` by default, `0.0.0.0` in Docker |
| `XLARGE_PORT` | the port to serve on, 3001 |
| `XLARGE_SHUTDOWN_SECONDS` | how long a server asked to stop (SIGTERM, as `docker stop` sends, or Ctrl-C) gives the requests it is answering, 20 when unset. It takes no new connection, ends open event streams at once so browsers connect again, starts no new background pass and lets the one running finish, then exits with 0; what is still running at the bound is cut off. A second signal exits at once. Keep the container's stop timeout above it: the Compose file gives 60 seconds |
| `XLARGE_CLIENT_ADDRESS_HEADER` | only behind a proxy: the header it writes the caller's address into, such as `X-Forwarded-For` |
| `XLARGE_TRUSTED_PROXY` | with the header, always: the proxy's address or the name its network gives it; the header is read only on a connection from it |
| `XLARGE_CLIENT_PORT_HEADER` | only with the address header: the header the same proxy writes the caller's source port into, such as `X-Client-Port`, read under the same rule; a product that keeps a traffic record is told it with every act |
| `XLARGE_SMTP_URL` | the mail server that sends sign-in codes and invitations, such as `smtps://user:password@smtp.example.com:465`; empty sends nothing |
| `XLARGE_SMTP_URL_FILE` | a file holding that URL instead, for a container: a variable of a container's is shown by `docker inspect`, and the URL carries the mail password. Never both |
| `XLARGE_MAIL_FROM` | the address mail comes from, such as `Laboratory <lab@example.com>` |
| `XLARGE_PUBLIC_URL` | the address people open to sign in, written in an invitation; with `XLARGE_DOMAIN` an invitation names the workspace's own address instead, and only this one's scheme is used. A single sign-on provider sends people back to it (`/sso`), so a server for one workspace offers single sign-on only with it set, and with a sealing key (spec 074). PayTR sends a payer back to it too, so with neither it nor `XLARGE_DOMAIN` set no PayTR pay page opens |
| `RUST_LOG` | how much to say, `info` |

**Many workspaces on one server** (ADR 0026). Set `XLARGE_DOMAIN` instead of
`XLARGE_TENANT`, point a wildcard DNS record — `*.lab.example` — at the
machine, and give the proxy in front of it a wildcard certificate for the same
name. Each workspace is then reached at its own address, and a browser keeps
each one's session out of every other's reach. A workspace's key carries `_`
as `-` in its address (`acme_back` is `acme-back.lab.example`), and an address
that names no workspace is answered `workspace.unknown`. Each workspace has at
most sixteen requests in flight at once, so a busy one slows itself rather than
its neighbours. With `XLARGE_SANDBOXES` the bare domain becomes the demo's front
page: one button makes a laboratory with a day's work in it that is the
visitor's for ten minutes, or for an hour once they type in the code mailed to
an address they give, and the server removes it when its time is up. The
addresses visitors give are kept a year; `xlarge-server admin demo leads` counts them
and `xlarge-server admin demo forget --email …` removes one on request. The
sandboxes' addresses are `demo-1` to `demo-N`, so a proxy in front needs a
certificate for each and not a wildcard. A workspace created by hand can be
given a last day too: `tenant create --expires-in 7d`. To try all of it on
one machine, set the domain to `localhost`: each laboratory answers at its own
`demo-N.localhost` address (in Chrome or Firefox; Safari does not resolve
those).

**Signing up** (spec 084, spec 145). A server with `XLARGE_DOMAIN`,
`XLARGE_LEGAL` and `XLARGE_SIGN_UP_TERMS` takes sign-ups at its bare domain
(`/api/v1/sign-up`): a company e-mail address, the company, the workspace's
address and, if wanted, its kind of business. A server with no plan also
needs a free list, and the workspace is made with those modules on. With
plans on, the free list is not needed and the workspace starts a trial
(`docs/plans.md`): the visitor picks at most 10 apps, or a kind whose apps
arrive ticked. A code goes to the address, and when it comes back the owner
is signed in at the workspace's own address, the terms' version in its
history. An address
at a free-mail or throwaway service is refused before a code is sent: the
lists are `src/apps/server/free-mail/`, one curated by hand and one from the
CC0 disposable-email-domains project. One workspace per address, three per
company domain, and `XLARGE_SIGN_UPS_PER_DAY` a day; the addresses are kept
only as keyed pseudonyms. A proxy that takes a certificate for each name as it
is first asked for (Caddy's on-demand TLS) asks `GET /edge/ask?domain=<name>`
first: a 200 only for an open workspace's address or its proved custom domain,
so a name nobody signed up gets none. A custom domain is proved by a DNS TXT
record this server reads through the machine's own resolver (TCP port 53):
`website.site` answers the record to publish (`domainRecord`), and saving the
domain again with `website.save_site` looks for it. Leave `XLARGE_SIGN_UP_TERMS` unset until your own terms and
privacy notice are published: then nobody signs up (`docs/plans.md`).

**Behind a proxy**, two things to set. The sign-in door counts the refusals it
hands out per caller, and a caller who has been turned away twenty times in a
quarter of an hour is not answered again until the quarter turns — that is
what keeps a stranger from growing a workspace's audit chain one wrong
password at a time. Behind a proxy (anything that holds the certificate, such
as Caddy or nginx) every caller arrives from the proxy's address, so the door
counts everybody as one caller and a stranger can shut it for all of them. Tell
the server which header the proxy writes the real address into, with
`XLARGE_CLIENT_ADDRESS_HEADER`; it reads the last address in it, which is the
one the proxy added. Name the proxy too, with `XLARGE_TRUSTED_PROXY` (an
address, or a name such as the proxy's container on a Docker network): the
header is read only on a connection from it, and anybody who reaches the
server past the proxy is the address they come from. The server will not start
with the header and without the proxy.

## Backing up, and putting it back

A backup that has never been restored is a hope. This is the rehearsal, and it
is expected to be done on a real machine before the first customer, and again
whenever the schema changes.

**Take a copy.** One file per workspace, holding its rows and its files:

```sh
install -d -m 700 /backups
xlarge-server admin tenant export --tenant acme --out /backups/acme-$(date +%F).xlarge
```

Keep the file somewhere that is not this machine. It contains everything that
workspace has, so it is as sensitive as the database itself.

It is written one file at a time and read back the same way, so a workspace
whose files come to more than the memory a takeout runs in still leaves whole.
The rows are written as the database sends them. Read whole, a takeout of
about 40 MB was killed at 251 MB on 2026-10-27, because the export was copied
once per pass. A restore still reads that first line whole before it replays
it. A takeout cut short — a disk that filled, a copy that stopped — is refused
before anything is restored, and a takeout written by an earlier build still
restores.

**Put it back**, into a workspace with a new name, so that the original is
untouched while the copy is checked:

```sh
xlarge-server admin tenant import --tenant acme_restored --name "Acme (restored)" \
  --file /backups/acme-2026-09-15.xlarge
```

**Check it.** A restore nobody looked at is not a restore:

```sh
xlarge-server admin user list --tenant acme_restored     # the people are there
xlarge-server admin audit --tenant acme_restored         # the chain is whole
```

Those two commands are the check: the people are there and the chain is whole.
The name must be one nobody is using — a restore onto a live workspace is
refused before anything is written (`tenant.exists`), which is the one typo
that used to replay one customer's rows into another's database. A deleted
workspace's name is refused too, unless the command says `--over-deleted`: that
puts a workspace back under its own name after `tenant delete`, which is what
Harbor's `xlarge restore` does. Try the file first, with
`tenant restore-check --file <file>`. And the chain
can be checked whatever state a workspace is in except deleted, `suspended` and
`exported` included: reading the record of what was done is a different question
from serving a request, so a workspace kept for archiving can still be verified.
Signing in to the restored copy needs a server that answers for it: one started
with `XLARGE_TENANT` answers for that workspace and no other, so either set it
to the restored name and restart, or run the server with `XLARGE_DOMAIN` and
open the copy at its own address (`acme-restored.<domain>`). When it is right, delete the copy:

```sh
xlarge-server admin tenant state --tenant acme_restored --to exported
xlarge-server admin tenant delete --tenant acme_restored --yes
```

`cargo test -p xlarge-platform --test it backup::` does the same thing against an
in-memory database on every commit, so the path stays working between
rehearsals.

## Upgrading

Stop the server, replace the binary, start it. Schemas are applied by the server
at boot and are written so that applying them again changes nothing; there are
no migration files to run in order and nothing to undo by hand.

Take a copy first anyway. `cargo test -p xlarge-platform --test it upgrade::` proves
a database with data in it survives the next schema, which is the same promise,
but it proves it about this repository rather than about your machine.

This page cannot verify a signed release yet: the source install tracks the
commit you fetched, and the release key is empty until the release tooling
writes it (`docs/self-host.md`, "What this install cannot verify yet").

## Upgrading from SurrealDB 3.3.5

SurrealDB 4.1.5 refuses a store a 3.x release last wrote. Its only way to open
one is an in-place upgrade that is off unless `SURREAL_EXPERIMENTAL_UPGRADE_FROM_3X`
is set, that the engine itself calls experimental, and that rewrites the store
so no 3.x release opens it again (surrealdb-core 4.1.5,
`Datastore::refuse_upgrade_from_3x`, and its error `UpgradeFrom3xNotEnabled`).
This deployment never sets it. A 3.3.5 store moves the one way this product
already tests on every commit instead: the old server exports each workspace on
3.3.5, SurrealDB 4.1 starts on an empty store, and the new server imports the
export. The 3.3.5 store is set aside untouched, and it is the rollback.

`cargo test -p xlarge-server --lib main_walks::surrealdb_3_3_5` rehearses it
with a takeout the last 3.3.5 build wrote: money, a datetime index, a unique
index and a second company's rows come back the same on 4.1.

Harbor does all of this itself: `xlarge update` to a release on SurrealDB 4
backs up on the old one, starts the new one on a store of its own, imports the
backup, and on any failure starts the old release again on its untouched store.
By hand, with Docker, one workspace `acme`:

```sh
c="docker compose -f deploy/docker-compose.yml"
# Still on the 3.3.5 build you run now, before you fetch the new one.
$c exec server touch /srv/xlarge/files/maintenance
$c exec server xlarge-server admin tenant export --tenant acme \
  --out /srv/xlarge/files/before-surrealdb-4.xlarge
$c exec server xlarge-server admin tenant restore-check \
  --file /srv/xlarge/files/before-surrealdb-4.xlarge
$c cp server:/srv/xlarge/files/before-surrealdb-4.xlarge ./before-surrealdb-4.xlarge
$c stop
# The build on SurrealDB 4.1. It opens xlarge-v4.db, a new store in the same
# volume; xlarge.db, the 3.3.5 one, is left as it is.
git pull --ff-only
$c up -d --build
$c exec server xlarge-server admin tenant import --tenant acme --name "Acme" \
  --file /srv/xlarge/files/before-surrealdb-4.xlarge
$c restart server
$c exec server xlarge-server admin user list --tenant acme
$c exec server xlarge-server admin audit --tenant acme
# Still in maintenance on 4.1.5. Keep the original takeout for rollback.
$c exec server xlarge-server admin tenant export --tenant acme \
  --out /srv/xlarge/files/after-surrealdb-4.xlarge
$c cp server:/srv/xlarge/files/after-surrealdb-4.xlarge ./after-surrealdb-4.xlarge
scripts/rehearse/compare-datastores before-surrealdb-4.xlarge after-surrealdb-4.xlarge
```

Run the comparison on the host with Python 3 and its SQLite module, once per
workspace. Protect both exports and allow private temporary disk space for a
copy of the records. The tool reads the exported rows and definitions without
executing them. It checks the attachment count only. Keep the restore check.

A is the 3.3.5 export and B the 4.1.5 export. Review every missing, extra or
changed id and field path. The report omits field values and definition bodies.
It includes events even though import replaces them with this build's events.
Exit 0 means equal records and definitions, including cases where only spelling
or layout changed. Those differences are named and counted as representations.
Exit 1 means data or definitions differ. Check the changes against the expected
schema and audit entries. Exit 2 means the comparison was incomplete. Resolve
the error and repeat it before allowing writes.

Only after reviewing the results for every workspace, resume service.

```sh
$c exec server rm -f /srv/xlarge/files/maintenance
```

During maintenance the serving process waits for the import to activate
the suspended workspace. This keeps the command running inside the container.
If the import fails, keep maintenance on and inspect the workspace with
`$c exec server xlarge-server admin tenant list` before recovering.

Keep `before-surrealdb-4.xlarge` off this machine. The maintenance flag stays on
from the export until the check: nothing is written to the old store after its
export, and nothing to the new one before it is checked. The first start on 4.1
rebuilds the indexes 3.x ordered differently once more, so it takes longer than
the starts after it.

Without Docker, the same order: the export with the 3.3.5 programs running,
then stop both, `mv /var/lib/xlarge/db /var/lib/xlarge/db-3.3.5`, start
SurrealDB 4.1.5 on the empty `/var/lib/xlarge/db`, define the namespace user
again (step 1 of "Without Docker"), start the new server and import.

**Rolling back.** Before the maintenance flag is off, nothing was written on
4.1, so the old build on its old store is the whole rollback. With Docker:
`$c stop`, check out the commit you ran before, `$c up -d --build` (3.3.5 opens
`xlarge.db` as the export left it), and remove the maintenance flag. Without
Docker, stop both, `mv /var/lib/xlarge/db-3.3.5 /var/lib/xlarge/db`, and start
the 3.3.5 programs. If the old store is gone or doubted, restore the pre-move
backup on the 3.3.5 binary instead, onto an empty store:
`xlarge-server admin tenant import --tenant acme --name "Acme" --file
before-surrealdb-4.xlarge` with the old server. Harbor's `xlarge rollback` does
that: it puts the store it set aside back and restores the pre-move backup on
3.3.5. If that store is gone, it keeps the one 4.1 wrote beside it, as
`database-<release>-<backup>`, and restores onto an empty store. When that name
is already taken by an earlier rollback of the same update, it refuses and
names the folders: move that folder away and run it again. Harbor writes the
SurrealDB version into the store (`database/.xlarge-surrealdb`) before it
starts one on it, and never starts 3.3.5 on a store 4.x wrote: such a rollback
is refused before anything stops, naming the folders. A move killed before its
store was fully set aside is put back by the next run, and its backup is not
offered to `xlarge rollback --backup` later. On Linux, Harbor gives a fresh
database directory to `xlarge` with mode 0700 before starting the service.
If a native update stops after recording a healthy start, either update or
rollback finishes that update and saves its history without importing again.
For manual rollback, Harbor enables maintenance before stopping the current
release. Compose and native rollback both record intent before deleting the
workspace. If interrupted
after the import and file copy, it checks a fresh export of the live workspace
on resume. If it cannot confirm completion, maintenance stays on for manual
recovery. It never repeats the deletion over later writes. Rows written
on 4.1 after the flag came off are not in either; a takeout of 4.1 is not
promised to restore on 3.3.5.

## Rehearsals

The two rehearsals of the documented install, `docker` and `self-host`, build
images from source, by hand before a release and never on a push. They run on
GitHub's machines (`.github/workflows/self-host-drill.yml`, started by hand),
or on any machine with Docker: `just rehearse docker`, `just rehearse self-host`.
