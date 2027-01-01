# Running Yerly XL on your own server

This is the path a workshop takes from an empty machine to its first day's
work, and on through its first backup and its first upgrade. Any of the fifteen
kinds a community build knows can take the same path. The laboratory is the
hosted edition `xlarge-lims`: a community build does not carry it and refuses
`--vertical laboratory`.

The install, the backup and the upgrade are the steps
`scripts/rehearse/self-host.sh` takes against the Docker images this repository
builds — `just rehearse self-host` — so a step that stops working stops the
rehearsal before it stops a workshop. It installs an earlier build first and
upgrades it in the middle, because an upgrade is only proved on a workshop that
already holds something. `deploy/README.md` is the reference behind it: every
setting, running without Docker, and running behind a proxy. The install was
last run by hand on a clean Linux machine on 2026-11-27, and it ended with a
working instance.

## What you need

Git, OpenSSL, Docker with Compose v2, 4 GB of memory for the database and
the server, and a few gigabytes of disk. Building the image needs more: on a
clean machine with 8 GB of memory and no swap the build was killed for want of
memory; with a 4 GB swap file it finished, at 6.9 GB of memory and 1.5 GB of
swap at its peak. So build on 8 GB plus a 4 GB swap file, or on 12 GB or more:

```sh
sudo fallocate -l 4G /swapfile && sudo chmod 600 /swapfile
sudo mkswap /swapfile && sudo swapon /swapfile
```
Nothing else: no queue and no cache. A mail server is optional: put the mail
account's URL in `deploy/secrets/smtp_url` (an empty file means no mail; the
install below creates it), which Compose mounts into the server as
`/run/secrets/smtp_url` and the server reads through `XLARGE_SMTP_URL_FILE`, and
set `XLARGE_MAIL_FROM` in `deploy/.env`. Then sign-in codes and invitations are
e-mailed; without them, a code is handed out from the command line. The URL is a
file and not an environment variable because a container's environment is shown
by `docker inspect`, and the URL carries the mail password. Instead of the
setting, the workspace's owner may enter the mail server on the "Mail server"
screen and send themselves a test mail; the setting, when set, comes first.
An account's password entered there is kept only when the server
has a sealing key, `XLARGE_SEALING_KEY_FILE`: a file holding 64 hex digits, as
`openssl rand -hex 32` writes them; without one, only a relay that asks for no
account can be entered. Every other mail a workspace sends goes
through its outbox, tried again when the mail server is down; it is sent
without limit unless you set one: `XLARGE_MAIL_PER_HOUR` and
`XLARGE_MAIL_PER_MONTH` per workspace, `XLARGE_MAIL_PER_DAY` over the whole
server.

YerlyBot answers in words where a workspace has a model of its own (a local
one the operator names, or a cloud provider with the workspace's own key), and
where the server provides the company's model (spec 148). The company's model
is off unless `XLARGE_COMPANY_MODEL=on`; then it needs an OpenAI-compatible
base in `XLARGE_COMPANY_MODEL_URL`, a secret file in
`XLARGE_COMPANY_MODEL_KEY_FILE`, and the models in
`XLARGE_COMPANY_MODELS`, in the order they are tried. It runs at blind only —
`XLARGE_COMPANY_MODEL_LEVEL` must be `blind`, and any other value stops the
server — so the model sees the person's words and the tool list, never a value
of the workspace. Its limits are settings too:
`XLARGE_COMPANY_ASKS_HOUR_PERSON` (30), `XLARGE_COMPANY_ASKS_DAY_PERSON`
(200), `XLARGE_COMPANY_ASKS_DAY_WORKSPACE` (2,000), a ceiling on what the
model writes in one answer, thinking included, in `XLARGE_COMPANY_MAX_TOKENS`
(4,000; it is sent as `max_tokens` and checked against the answer's output
tokens), a ceiling on the request it is sent in
`XLARGE_COMPANY_MAX_INPUT_TOKENS` (32,000; the system prompt and tool list
estimated at the request's bytes divided by three, checked before anything
leaves), and a budget of `XLARGE_COMPANY_SECONDS` (60). A workspace with its
own model keeps it and its own level.

## 1. Install

```sh
git clone https://github.com/yerly-tech/xlarge && cd xlarge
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

The example keeps an existing `.env` and database password.

The database imports `namespace.surql` every time it starts, so the server signs
in as the namespace user `xlarge`, not as root. The root password in `.env` is
used only to create that user and never enters the server container.

The three files are 0644 on purpose, and the folder is what keeps them private.
Compose mounts each file into its container with the owner and the mode it has
on this machine, and the database and the server run there as users of their
own: with 0600 the database stops at `Permission denied`. The folder stays 0700,
so no other local user can list it or open a file in it.

The first build compiles the server: about nine minutes on four cores, a
quarter of an hour on fewer. Later builds reuse what did not change. The server
comes up with no workspace and waits for one.

For local use open http://127.0.0.1:3001 after step 2. Keep this port on
loopback. For HTTPS point your DNS record at the host, allow TCP 80 and
443 and run Caddy on the host with this Caddyfile (replace the domain).

```caddyfile
xl.example.com {
    reverse_proxy 127.0.0.1:3001
}
```

Caddy obtains and renews the certificate. Set `XLARGE_PUBLIC_URL` to
your HTTPS URL, `XLARGE_CLIENT_ADDRESS_HEADER=X-Forwarded-For` and
`XLARGE_TRUSTED_PROXY` to the proxy address **as seen by the container**
in `deploy/.env`. Recreate with `docker compose -f deploy/docker-compose.yml up -d`.
Check `curl -f https://xl.example.com/health` after setup.

## 2. The first workspace

Skip creation if you followed the README. Otherwise enter your address.

```sh
printf 'E-mail: '
read -r owner
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin tenant create --tenant acme --name "Acme Workshop" \
    --owner "${owner:?set owner to your address}" --vertical workshop
```

`--vertical` names the kind of business, and the workspace is given that kind's
modules and what they depend on: `manufacturing`, `retail`, `cafe`,
`restaurant`, `grocery`, `pharmacy`, `hairdresser`, `wholesale`,
`services`, `field_service`, `workshop`, `construction`, `consulting`,
`software` or `general`. A kind this build does not know is refused, and the
refusal names the ones it does. Leave the flag out and the workspace has every
community module. Either way the owner switches modules on and off later from
**Modules**, under System in the menu. The command prints a sign-in
code. The example sets `XLARGE_TENANT=acme`; with another key, change it there
and run `docker compose -f deploy/docker-compose.yml up -d` again (a `restart`
does not read `.env`). Wait for
`curl -f http://127.0.0.1:3001/health` to print `ok`. Open the address
above, choose "I have a code", and enter your address and code. Set a
password under "Password" in the menu.
For another code run `docker compose -f deploy/docker-compose.yml exec server
xlarge-server admin user code --tenant acme --email "$owner"` with your address.

Colleagues are invited from the "People" screen — with a mail server set, the
invitation is e-mailed and they ask for their own code at the door — or from
the command line, which prints a code to hand them:

```sh
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin user invite --tenant acme --email "${colleague:?set colleague to their address}" --role operator
```

## 3. What the workshop already keeps, from spreadsheets

The "Imports" screen takes a spreadsheet saved as CSV — in UTF-8, or in the
encoding Turkish Excel writes when it saves one — or an Excel workbook
(`.xlsx`), checks every row against the
form it will go through, shows what it would refuse and why, and loads the rest
when somebody presses the button. Columns are recognised by the field's name or
its label, in English, Turkish or German; a column that matches neither is not read,
and the imports list says which ones under "Columns not read". Rows copied from
a spreadsheet, header included, can be pasted on the same screen instead
("Paste rows"): they are checked and loaded exactly as a file with the same
text would be. The list has a search box, by the file's name or by what was
loaded.

A workshop loads its customers and suppliers first, then its products, because
a repair names a customer and its parts name products:

| File | Loaded through | Columns |
|---|---|---|
| Customers and suppliers | Partners | code, name, kind (customer, supplier, both), tax number, e-mail, telephone, address, city |
| Products | Products | SKU, name, unit (by code, such as `KG`), barcode, customs code |

A workspace that has them takes a file for people, positions, departments and
bank statement lines on the same screen. A row still goes through the form it
names, so it is refused for the same reasons a person typing it would be.

## 4. A day's work

A unit is booked in at the counter. Open **Repairs** under **Commercial**, click
**New repair**, and give the product's code, the unit's serial or batch where it
has one, the customer and what is wrong. Where the unit was delivered to that
customer, the repair shows its warranty from the delivery date for the product's
warranty months, and new lines start not charged. Click **Confirm**, then
**Start the repair**: **Add a spare part** by its code, and **Add labour** with
the hours and the rate. While the repair is open, it shows what its parts are
expected to cost at today's average. **Repaired** takes the parts off the shelf
and tells the books what they cost. **Make the invoice** turns the charged lines
into an invoice draft for the customer, once.

Around that day, what a workshop moving from the previous system expects:

- A purchase order is raised under **Purchase orders**, sent for approval, and
  its lines are received onto a shelf when the goods arrive; nobody approves an
  order they sent, and a line never receives more than was ordered.
- A product kept by serial or batch has a serial for each unit, and a serial is
  on one shelf at most; a repair names the unit it is for.
- A repair line is a part from stock or labour at a rate; a part taken off the
  unit goes back to a shelf or to scrap, and the product is received onto the
  shelf once and sent back once.
- A quote to the customer lists the charged lines and is sent once; until the
  customer accepts it, the repair itself is unchanged.
- A stocktake compares a shelf with the books, and a difference reaches the
  stock only when somebody else approves it.
- Products and partners carry the codes the other rows name: a product its
  unit, barcode and warranty months, a partner its kind and contact details;
  the same codes are read by imports, purchases, repairs and invoices.

## 5. Backups

The workspace's owner can take the same file without a terminal: **System,
Takeout**, made in the background and kept seven days (spec 082). For a copy
every night, off this machine, the command:

```sh
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin tenant export --tenant acme --out /srv/xlarge/files/acme-$(date +%F).xlarge
docker compose -f deploy/docker-compose.yml cp \
  server:/srv/xlarge/files/acme-$(date +%F).xlarge /somewhere/that/is/not/this/machine/
```

One file holds the workspace's rows and its files. Put it back under a new name
to check it, while the original goes on working:

```sh
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin tenant import --tenant acme_restored --file /srv/xlarge/files/acme-2026-09-24.xlarge
docker compose -f deploy/docker-compose.yml exec server xlarge-server admin user list --tenant acme_restored
docker compose -f deploy/docker-compose.yml exec server xlarge-server admin audit --tenant acme_restored
```

Import keeps the workspace name unless you pass `--name`. For older takeouts
without a name, it uses the previous name on a deleted key or the new key.
Import restores grant notes, end dates and read-only access. It lists modules
it cannot grant and names any missing dependencies. Expired grants stay
expired. Import also lists modules it enabled because another module needs
them, including ones switched off or absent at the source.

A takeout made by an older build is brought up to this one as it is restored.

Both `admin audit` and `restore-check` print the entry count and the chain's
head (the newest entry's number and hash), or `no head` for an empty chain.

The same check in one command, which takes the newest takeout of a workspace
from a folder (named `<key>-<YYYY-MM-DD>.xlarge`, as the export above names
them), restores it under a throwaway name, reads its people, files and chain,
and removes it again:

```sh
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin tenant restore-check --tenant acme --dir /srv/xlarge/files
```

Without `--tenant` it takes one of the newest night's takeouts, whoever's, a
different workspace's each day in the order of their keys: for a server with
many workspaces and none of them the one to check. `--file <path>` tries one
takeout, whatever it is called.

### Putting it back on an empty server

Rehearse this once before you need it. Keep `deploy/.env`, `deploy/secrets` and
the platform's own erasure records somewhere else too: a workspace's file does
not hold them.

On an empty machine, run step 1 only. Define these two functions and set
`backup` to the saved file. Use the original workspace name, and leave mail and
outgoing integrations off until you have compared the result.
**Stop the server before import.** The workspace is temporarily suspended,
which can restart the serving container and interrupt an import inside it.
Run the checks and import in a separate container. Start serving only on
success. Keep the original copy if anything fails.

```sh
dc() { docker compose -f deploy/docker-compose.yml "$@"; }
admin() { dc exec -T server xlarge-server admin "$@"; }
```

```sh
dc stop server &&
dc run --rm -T --entrypoint sh server -ec '
  umask 077
  cat > /tmp/check.xlarge
  xlarge-server admin tenant restore-check --file /tmp/check.xlarge
  xlarge-server admin tenant import --tenant acme --name "Acme Workshop" --file /tmp/check.xlarge
' < "$backup" &&
dc up -d &&
admin user list --tenant acme &&
admin audit --tenant acme
```

`restore-check` removes its temporary copy. Import keeps `acme`.
Compare customers, invoice lines and totals, and
download and compare a file byte for byte. Check erasures and legal holds
before reopening. A workspace export alone cannot recover platform state.

### A new sealing key

A workspace's signing keys are sealed with the server's sealing key
(`XLARGE_SEALING_KEY_FILE`). Before you give the server another one, stop it and
seal them again, once for each workspace, with both files where the command can
read them:

```sh
xlarge-server admin tenant reseal-signing-keys --tenant acme --from /run/secrets/old_key --to /run/secrets/new_key
```

It changes no signature. It covers signing keys only: passwords of mail servers
and people's authenticator apps are sealed with the same key and are set up
again.

It may be the first command after an upgrade. It brings the workspace up to the
new build before anything else, so take the backup first, as for any upgrade.
Run it for suspended and exported workspaces too: they stay closed. One left
out cannot sign when it is opened again. A deleted workspace is refused.

It succeeds only when the new key opens the key that signs. It then says how
many keys are under the new one and whether they already were, and the audit
trail has an entry with the same count. Otherwise it ends with an error and
leaves no entry:

- `esign.seal_wrong_key`: the file after `--from` is not the key the server used
  until now. No signing key was changed.
- `esign.seal_unfinished`: a running server made another key meanwhile. Stop it
  and run the command again.
- `esign.no_key`: this workspace has no signing key, so there is nothing to seal.

If it stops half way, run it again: it does what is left. When the old key is
lost, "Generate the key" on the Signatures screen makes a new signing key, and
earlier signatures can still be checked with their public keys. Keep the
workspace's audit chain with its keys when restoring a takeout. Verification
of a two-way signature looks up the key's generation entry there. An earlier
Ed25519 signature requires the original document.

### Comparing a saved audit head

If someone disables the append-only protection and cuts entries off the end,
the remaining chain can still pass verification. Save the workspace name,
head number and hash from `admin audit` outside the database.

On the next check, compare the hash at the saved number, even if the chain
has grown. The audit screen omits hashes. In the workspace's SurrealDB
database (`t_acme_restored` for `acme`), run this read-only query, replacing `2` with
the saved number.

```sql
SELECT VALUE hash FROM audit WHERE seq = 2;
```

Expect one value equal to the saved hash. Investigate an empty result or a
different hash, even if the current head has a higher number.

To check a backup, use the retained import above (`t_acme_restored`) and a
head saved from the original workspace before the backup. Import adds a new
entry. `restore-check` deletes its temporary copy before you can query it.

## 6. Upgrading

**Moving from SurrealDB 3.3.5 to 4.1.5?** Follow the
[export and import procedure](../deploy/README.md#upgrading-from-surrealdb-335)
before using the ordinary upgrade below. Keep writes paused. Export each
workspace on 3.3.5, import into an empty 4.1.5 store and export again. Compare
the two files on the host before leaving maintenance.

```sh
just compare-datastores before-surrealdb-4.xlarge after-surrealdb-4.xlarge
just compare-datastores --lang en --help
```

Review the ids, field paths and definitions. Exit 0 means equal, 1 means
different and 2 means incomplete. Spelling and field order are counted
separately. The report omits values. Keep both files private.

<!-- turkish-on-purpose: The upgrade check is also documented in Turkish. -->
**Türkçe** — Bakım modunda her çalışma alanını 3.3.5 sürümünde dışa
aktarın. Boş bir 4.1.5 deposuna aktarıp tekrar dışa aktarın. Bakımı bitirmeden
önce yukarıdaki komutla iki dosyayı karşılaştırın. Kimlikleri, alan yollarını
ve tanımları inceleyin. Değerler gösterilmez. Yazım ve alan sırası farkları
ayrı sayılır. Çıkış kodu 0 eşit, 1 farklı, 2 karşılaştırma tamamlanamadı.
Yardım için `just compare-datastores --lang tr --help` çalıştırın.

**Deutsch** — Im Wartungsmodus jeden Arbeitsbereich unter 3.3.5 exportieren,
in einen leeren 4.1.5-Speicher importieren und erneut exportieren. Vor der
Freigabe beide Dateien mit dem obigen Befehl vergleichen. IDs, Feldpfade und
Definitionen prüfen. Werte bleiben verborgen. Schreibweise und Feldreihenfolge
werden getrennt gezählt. Rückgabecode 0 bedeutet gleich, 1 unterschiedlich,
2 unvollständig. Hilfe mit `just compare-datastores --lang de --help`.

### Ordinary upgrades

```sh
git rev-parse HEAD   # note it: it is the build you go back to
git pull --ff-only && docker compose -f deploy/docker-compose.yml up -d --build &&
  curl --retry 12 --retry-connrefused --retry-delay 5 -f http://127.0.0.1:3001/health
```

The same volumes, a new image. The server brings every workspace up to its own
schema as it starts, including the rows an older build wrote; there are no
migration files to run and nothing to undo by hand. Sessions survive it: people
signed in before are still signed in after. Take a backup first anyway.

**Going back.** An older build cannot read what a newer one migrated. So before
an upgrade you may want to undo, pause writes, stop the stack and copy both
volumes, and keep that copy with the old image, commit, `deploy/.env` and
`deploy/secrets`. To go back, stop the new stack, keep its volumes, and start
the old build on the copy. What was written after the upgrade is not in it.
`xlarge rollback` knows only the updates the installer made.

## What this install cannot verify yet

The source follows main. The image bases are pinned by digest, but the source is
not signed, and there is no signed release to check: the release keys (`src/harbor/src/update.rs`,
`RELEASE_PUBLIC_KEY` for Ed25519 and `RELEASE_MLDSA_PUBLIC_KEY` for ML-DSA-87, each
with a standby) are empty until the maintainer's key day (spec 234), and the
`deploy/get` scripts say so. The installer refuses an install or an
update rather than trusting an unsigned one, which is the right failure, but it
also means this page cannot prove who built what it installs. Only
`xlarge install --unsigned-manifest`, named by the person for a manifest they
built themselves, skips that check, and it prints what it skipped.

Until a signed release exists, record the source commit (`git rev-parse HEAD`)
and the base-image digests you build from, and prefer the `xlarge` installer when
it can verify its manifest with a published key. Do not describe an install as
verified until that key exists; the upgrade in step 6 only proves the schema,
not the provenance of the code.

## Where to go from here

- Behind a proxy that holds the certificate: set `XLARGE_CLIENT_ADDRESS_HEADER`
  and `XLARGE_TRUSTED_PROXY` (`deploy/README.md`).
- Many workspaces on one server, each at its own address: `XLARGE_DOMAIN`
  instead of `XLARGE_TENANT` (ADR 0026).
- A server of one's own leaves `XLARGE_PLANS` unset. `XLARGE_FREE_MODULES`
  unset means every community module is free; a list means only those are
  (`deploy/README.md`).
- The hosted service uses plans instead of that list: `XLARGE_PLANS=on`.
  Prices are the price list in the database (`docs/plans.md`), which the
  company console edits. There is no price file.
  Sign-up with plans on starts a 30-day trial and does not need a free list.
  It stays closed until `XLARGE_SIGN_UP_TERMS` is set (`docs/plans.md`).
- `/health` answers 503 when the database will not read or write, or the files folder is under `XLARGE_MIN_FREE_MB` megabytes free (256 when unset); that is the path a monitor should ask (`deploy/README.md`).
- A workspace's incoming mailbox is read only from the public network: a mail
  server of your own inside it is refused until you name it in
  `XLARGE_MAILBOX_INSIDE` as `host:port` (`deploy/README.md`).
- Without Docker, restrict inbound traffic to the HTTPS proxy before startup.
  See `deploy/README.md`, "Without Docker".
