# The xlarge installer — install and run Yerly XL from a terminal

`xlarge` is the community edition's installer and console. It is one binary
with a terminal UI, a command line with `--json`, and an MCP server, all
calling the same core (`src/harbor`). ADR 0044 says why, and ADR 0049 names it.
`xlharbor` is the previous name: it prints `xlharbor is now xlarge` and runs
the same command.

Build the console from this checkout with stable Rust (1.98+), a C
compiler and Git. The registry package and signed server images are
unavailable. **To run the ERP today follow [self-host](self-host.md).**
The install, backup and update commands below target an installer-managed
stack (`compose.yml`), separate from that source build.

```sh
cargo build --locked -p xlarge --bin xlarge
export PATH="$PWD/target/debug:$PATH"
xlarge check
```

## What the machine needs

Linux (Debian or Ubuntu for a clean pass), two processors, 4 GiB of memory,
10 GiB of free disk, Docker with Compose v2, and ports 80 and 443 free.

## Commands

```sh
xlarge                      # the terminal UI: home, logs, backups, update, doctor, settings
xlarge check                # the preflight, in words
xlarge check --json         # the same report, for a script
xlarge check --domain xl.example.com   # also check the name's DNS
xlarge status               # each service's health, the disk, the memory
xlarge status --json
xlarge doctor               # findings, in sentences. Nothing is changed.
xlarge doctor --fix         # each safe fix's plan. Nothing is changed.
xlarge doctor --fix --yes   # apply those fixes. A Defender exclusion is Windows only.
xlarge logs server          # the last 200 lines; --lines N for fewer
# With a real signed release, set domain and owner first
xlarge install --manifest release.json \
  --domain "${domain:?}" --email "${owner:?}"
```

`install` writes the stack under `/opt/yerly-xl` on Unix or
`C:\Program Files\Yerly XL` on Windows (change it with `--install-dir`).
It creates the database and admin secrets in the private `secrets` folder
and starts the Compose project.
It waits for a healthy database, provisions the owner in a
temporary container without HTTP and then starts the server and Caddy.

The admin command creates the `acme` workspace and makes the install's e-mail
address its owner, then prints the initial password (also in `secrets/admin_password`). Open the `https://`
address and sign in with the e-mail address and password. On Unix, the secrets
and backup folders are mode 0700 and their files mode 0600, including folders an earlier install left
more open. A backup folder that holds other things too keeps its mode; see Backups. The command prints the firewall rules it would add and applies them
only with `--yes`.

```sh
xlarge install --manifest release.json --domain "${domain:?}" --email "${owner:?}" --yes
```

`install` reads the manifest the way `update` does (see Update): both of its
detached signatures, `release.json.sig` (Ed25519) and `release.json.mldsa`
(ML-DSA-87) beside the file, must verify against the public keys this binary
carries before anything is written (see Release signatures). A missing
signature, a signature that does not match, or a build with no key in it
refuses the install. This build carries no key yet, so every release is
refused, the same as an update. A manifest you built yourself installs with
`--unsigned-manifest`: neither signature is then read nor checked, and
`install` prints a line on standard error saying so.

```sh
xlarge install --manifest release.json --domain "${domain:?}" --email "${owner:?}" --unsigned-manifest
```

The wizard asks five questions, each with a default: the domain, the e-mail
for the certificate, the install folder, the backup folder, and the language
(Turkish or English). It makes a plan and installs nothing; run the `install`
command it shows. `i` opens it from Home when nothing is scheduled.

Home is eight lines. Each line is a symbol and a word (`✓ ok`, `! attention`,
`✗ problem`, `↑ new`, `⏲ plan`, `i info`), never a colour on its own. Under
them are the live numbers: CPU, memory, requests a minute, slow requests,
open sessions, and how full the disk is. A scheduled update shows on Home and
on Update; `i` cancels it until it has started. Enter on Update schedules
03:00. `e` installs now. If that install's health check fails, the backup
comes back on its own, and `xlarge rollback` still returns to the previous
version. A write shows its plan and waits for a yes. The Filo tab is there
only when `~/.config/xlarge/fleet.toml` exists.

## The release manifest

Set `database_version` to the exact SurrealDB version of the pinned image.
Harbor requires it for new Docker installs and updates. Only an already
installed legacy release may omit it, in which case Harbor assumes 3.3.5.

The manifest names the version and three images. Replace all placeholder
digests and the server image in `deploy/harbor/release.json.example`.
The unsigned flag cannot supply missing images.

```json
{
  "version": "0.1.0",
  "database_version": "4.1.5",
  "images": {
    "database": { "image": "surrealdb/surrealdb", "digest": "sha256:…" },
    "server": { "image": "ghcr.io/example/xlarge-server", "digest": "sha256:…" },
    "caddy": { "image": "caddy", "digest": "sha256:…" }
  }
}
```

A digest is `sha256:` and sixty-four hex characters. A tag is refused.

## Release signatures

Once releases ship, each artefact (`release.json`, `xlarge` and `xlarge.exe`) is signed
twice, and the installer takes one only when both signatures hold (spec 234, ADR 0044
decision 4):

- `<artefact>.sig`: Ed25519, in Minisign's pre-hashed format.
- `<artefact>.mldsa`: ML-DSA-87 (FIPS 204), pure, with the empty context,
  over the file's exact bytes. Four lines, read strictly; a wrong order, an
  unknown line or a second signature is refused:

  ```text
  xlarge-signature v1
  algorithm: ML-DSA-87
  key: <16 hex: the first 8 bytes of SHA-256 of the raw public key>
  signature: <base64 of the raw 4,627-byte signature>
  ```

Update, install, `self-update` and the copy `fleet add` makes all call one
check, `verify_release` (`src/harbor/src/signature.rs`). Which signatures are
required is compiled into the binary, never read from a file: no flag skips
one side, and a `.mldsa` that names another algorithm (`ML-DSA-44` or
`ML-DSA-65`) is refused even when its signature is valid. A missing file, a
signature that does not match, a key the binary does not carry, or a build with
no key on a side refuses the release, and the refusal names every side that
failed:

```text
the release signature is not valid: both must hold. ML-DSA-87 (.mldsa): the signature file is missing
```

`--unsigned-manifest` (a manifest you built yourself) still skips both
signatures; nothing skips one.

The binary carries four public keys in `src/harbor/src/update.rs`, a current
key and a standby on each side: `RELEASE_PUBLIC_KEY` and
`RELEASE_STANDBY_PUBLIC_KEY` (Minisign), `RELEASE_MLDSA_PUBLIC_KEY` and
`RELEASE_MLDSA_STANDBY_PUBLIC_KEY` (the base64 of the raw 2,592-byte ML-DSA
key). A side verifies against either of its two keys. A lost or stolen key is
dropped by the next release, signed with that side's standby, which carries
the standby as current and a new standby; a stolen key alone installs nothing,
because the other side still has to hold. All four are empty until the
maintainer's key day, and an empty side refuses every release.

### The first install

The get scripts (`deploy/get/xlarge`, `deploy/get/xlarge.ps1`) check the
Ed25519 signature with `minisign` and nothing else: no program a Mac or a
Windows machine has checks ML-DSA. So the first install is protected by TLS to
get.yerly.tech and the Ed25519 signature alone; from the first `xlarge update`
on, both hold. For a signature only a forgery made before the install counts,
so this is the classical case until a quantum computer that breaks Ed25519
exists. The downloaded binary does not check itself: a forged binary would say
yes.

On a machine with OpenSSL 3.5 or newer, `xlarge.mldsa` can be checked by hand
against `xlarge.mldsa.pub` (absent until key day), in the folder that holds
the three files. The first line makes the raw key a `SubjectPublicKeyInfo`;
OpenSSL prints `Signature Verified Successfully` and exits 0, or exits 1.
`the_hand_check_in_the_docs_verifies_with_openssl` runs this block as written;
it was measured with OpenSSL 3.5.10 and 4.1.1 on macOS, and not yet with
Debian 13's OpenSSL.

<!-- mldsa-hand-check -->
```sh
{ printf 'MIIKMjALBglghkgBZQMEAxMDggohAA==' | base64 -d; base64 -d < xlarge.mldsa.pub; } > xlarge.mldsa.der
sed -n 's/^signature: //p' xlarge.mldsa | base64 -d > xlarge.mldsa.bin
openssl pkeyutl -verify -pubin -inkey xlarge.mldsa.der -keyform DER -rawin -in xlarge -sigfile xlarge.mldsa.bin
```

### Signing a release

The keys are made and used by hand, on the maintainer's machine, offline,
never in CI and never in a repository; Ed25519 and ML-DSA secrets never share
a medium or a password, and each is kept in two copies on two offline media.

- Ed25519: `minisign -G`, once for the current key and once for the standby
  (each secret password-encrypted by Minisign).
- ML-DSA-87: `just release-keygen <out>`, once for each. It asks for a password
  twice, refuses a folder inside a repository and never writes over a key, and
  writes `xlarge-ml-dsa-87.sealed` (the PKCS#8 seed sealed the way the installer seals
  backup secrets: AES-256-GCM, the key PBKDF2-HMAC-SHA256 of the password) and
  `xlarge.mldsa.pub`.

The four public halves go into `src/harbor/src/update.rs`, and the current
ones into `deploy/get/xlarge.pub` and `deploy/get/xlarge.mldsa.pub`;
`just release-key-check <tag>` refuses a tag where one is empty, malformed,
a standby repeats its current key, or a `.pub` holds a different key.

`just release-sign <tag> <ed25519 secret> <sealed ML-DSA key>`, with the tag
checked out, signs `release.json`, `xlarge` and `xlarge.exe` in
`target/release-artefacts/<tag>` (or the folder named after them): `minisign`
writes each `.sig`, then each `.mldsa` is written, and both signatures of
every artefact are checked against the keys the tag carries, as an update will.
A key the tag does not carry is refused before anything is signed.
`just release-licences <tag>` puts `LICENSE`, `NOTICE`,
`THIRD-PARTY-LICENSES.txt` and SurrealDB's full BUSL-1.1 text
(`SurrealDB-BUSL-1.1.txt`) in the same folder; they are not signed.

### Lost or broken

- One key lost: the next release is signed with that side's standby.
- One key stolen: nothing installs with it alone; the next release drops it.
- One algorithm broken: the other still guards every install. A release,
  signed under the old rule, ships a binary with a new pair (for example
  ML-DSA and SLH-DSA). The rule changes only through a release that passed it.
- Both keys of one side lost, or both sides stolen: `update` cannot reach
  installed copies; each is reinstalled by hand from the get script, and the
  release notes say so.

SLH-DSA (FIPS 205) has room and is not built: the `algorithm:` line and the
compiled list of required sides let a `<artefact>.slhdsa` join without a
format change, once the crypto the tree builds ships it.

## Backups

```sh
xlarge backup                  # the export and the data folder, now
xlarge backup list             # what is in the folder, newest first
xlarge restore 20260601T120000Z          # what it would do
xlarge restore 20260601T120000Z --yes    # do it
xlarge backup schedule         # the timer, or a cron line printed
xlarge backup schedule --yes   # write it and turn it on
```

A backup is the takeout the server already offers — `xlarge-server admin tenant export`,
the one `deploy/server/backup.sh` writes every night — plus the data folder, in
one folder named by the moment it was taken (`20260601T120000Z`), and the newest
fourteen are kept (`--keep N` changes that). The folder's name is what makes it
a backup: one with another kind of name, one whose `backup.json` gives another
name, and a link are not listed, restored, counted or removed, and `xlarge
backup list` says which ones it left alone. It also names a backup whose
`backup.json` cannot be read; that one is not used or removed either. Which
backups are too many is decided after the new one is in place, from what the
folder holds then. A backup is written under a temporary
name and moved into place only when both parts are there, so a list or a
restore never picks up half a backup. The folder is the wizard's fourth answer
(`--backup-dir`). It defaults to `/var/backups/yerly-xl` on Unix and
`C:\ProgramData\Yerly XL Backups` on Windows, outside the folders removed
by a native uninstall with `--purge`.

A folder that holds only backups is closed to every other account. The top of
a disk, a folder every account may add to, and a folder that holds anything
else, may be somebody else's too. It keeps its own permissions, each backup in
it is made private by itself, and what has another name is not entered, changed
or removed. Such a folder is refused when other accounts may rename or remove
what is in it. On Linux and macOS that is when they may write in it and it does
not keep each entry for its owner (the sticky bit, as on `/tmp`). On Windows it
is when its access list lets an account other than the one running the command,
Administrators, SYSTEM or Windows itself delete what is in it, or change the
list or the owner; the list Windows gives a new disk does not. A list that
cannot be read is refused too. On Windows a backup is also held open while it
is written or restored, so nobody can move it. A folder for the backups alone
is the better choice.

On Linux and macOS more than one account can keep backups in one folder, for
example root every night and a person by hand. A run changes, counts and removes
only the backups of the account it runs as, so each account keeps its own newest
fourteen. Root's are believed by everybody and are readable by root alone: for
another account `xlarge backup list` names them among those it cannot read, and
root restores them. In a folder every account may add to (the sticky bit), a
backup of any other account is left alone, and a restore of it says what to do.

On Windows, use a drive and a root for both folders, for example
`D:\Backups`. Run backups and restores under the same account. Only that
account gets access to the backup tree. The `secrets` and backup folders are
created with that account as their owner and alone on their access list. One
that is already there is used only when it is a real folder, not a link or a
junction, and belongs to that account, Administrators or SYSTEM. The same holds
for what is directly in it. In a backup folder it holds for what has a name the
installer gives, and for what is directly in each backup; a backup that is read
back or removed is looked at whole. The top of the disk Windows is on may
belong to Windows itself. Otherwise the
command stops before writing into the folder, names the folder or the entry in
it, and says what to do. It removes nothing that belongs to another account. To
read back backups of another account, from another computer or an earlier
Windows, copy them into a new folder and give that one, or take ownership of
their folder. A folder of Administrators needs a terminal opened with "Run as administrator".
The folder has to be on a drive that keeps owners, such as NTFS: not FAT or
exFAT, and not a network drive that does not let the account own a folder. For
a disk mounted on a folder, give a folder on that disk.
The parent folders of a folder you name yourself are yours to keep safe.
The data folders of an install without containers follow the same rule; there
the three services own what they wrote, and the installer keeps the right to
let them in again.

Before renaming the temporary folder, the installer writes the final checksum
and flushes each file, and an older backup is removed only after the rename. On
Linux and macOS it then flushes the backup folder. On Windows it requests a
write-through move; Windows provides no equivalent directory flush here.

A restore replaces the existing workspace. For an empty server see
[self-host](self-host.md#5-backups). It deletes nothing until the backup is proved good: its checksum and file
count are checked, and its export is replayed under a throwaway name, which is
removed again. Then maintenance is turned on, so nothing more is written,
everybody is signed out, and a backup of the stack as it is is taken. Only then
is the workspace deleted and the backup put in its place, with its files, and
the stack started again. If that stops half way, the backup taken first goes
back by itself, and the command fails and names it. If that one cannot go back
either, it is kept, the server goes on refusing writes, and the message says
which `xlarge restore` to run. The backup being restored is never pruned by the
one taken first.

Files the server does not keep itself (anything in the data folder outside
`tenants/` and `takeouts/`) are copied over what is there; none is deleted. The
workspace's custom domain, its place in a group and its owner's takeouts are not
in a backup, so they are set up again after a restore.

It asks twice in the terminal UI (`b`, then Enter twice) and needs `--yes` in the
command line. The command line without `--yes` prints the plan and changes
nothing. If the stack does not come back healthy, the name of the backup taken
first is printed.

`backup schedule` writes `/etc/systemd/system/xlarge-backup.service` and
`.timer` on a machine systemd runs, and turns the timer on only with `--yes`; on
one without systemd it prints the cron line for the root crontab and writes no
file. Either way it runs at 03:30 by the machine's own clock.

## Update

```sh
xlarge update --manifest https://releases.example.com/0.2.0/release.json
xlarge update --manifest ./release.json      # or a file, with release.json.sig and .mldsa beside it
```

The manifest is checked before anything is pulled: both of its detached
signatures, `<manifest>.sig` (Ed25519) and `<manifest>.mldsa` (ML-DSA-87), at
the same address or beside the file, must verify against the public keys this
binary carries (ADR 0044, spec 234; see Release signatures). A missing
signature, a signature that does not match, or a build with no key in it
refuses the release. With no key written into `src/harbor/src/update.rs` yet
(the maintainer's key day writes all four), every update is refused, which is
the safe side.

Before moving between database majors on Linux, Harbor checks the mounted
namespace, password files and Caddyfile and grants each service its file
groups. Keep the secrets directory private (0700) and the files at 0640.
Harbor stops the serving process before export, keeping the database up
for the admin commands. It saves the platform erasure records separately
in the checked backup and verifies them on the new store before reopening.
An ordinary workspace restore cannot supply those records. If rollback
recreates the old store, Harbor recovers the ledger from the sealed move
backup before it ends maintenance. A failed comparison leaves maintenance
on. A retry checks the ledger again without deleting a restored tenant.

Before reopening a restored workspace, the server reapplies erasures made
since the takeout with their original log entries and numbers. It clears
custom fields marked personal in the takeout or named as personal in the
erasure log. Older entries lack custom keys, so only the takeout's marks
are available for those entries. After reopening, the outbox delivers each
erasure to its cleanup subscribers, including inspection even when switched
off. Only announcements created by restore skip scripts and webhooks.
Ordinary announcements still waiting in the takeout keep their subscribers.

**Check legal holds before discarding the takeout.** Restore knows only the
holds recorded in the takeout. A repeated erasure can expire a report if
its hold was placed later. Place those holds again. The takeout file still
contains the report, so keep it until you have checked the holds.

A release that verifies is then taken in this order: maintenance is turned on,
a backup of the stack is taken and its checksum and file count are checked,
the three `@sha256:` digests are written into `compose.yml`, `docker compose
pull` by those digests, `docker compose up -d`, and the stack asked for its
health for five minutes. Maintenance goes off only after that health check.
If a service does not come up, the new version is stopped, the pre-update
backup is restored, the previous version is started and health-checked, and
the command says what failed and where the logs are. The old images stay, so
they are not pulled again. The exit code is non-zero when the new release is
not what is running.

```sh
xlarge rollback                         # the plan for the newest update
xlarge rollback 20260601T120000Z --yes  # put that backup back
```

`rollback` puts back one of the last five updates. Without `--yes` it prints
the plan and changes nothing. An update that was killed is finished or rolled
back from `update-journal.json` the next time `xlarge` runs; it does not guess
the step from the files beside the journal.

## Fleet

`xlarge fleet` is the operator's terminal for every server that already
runs `xlarge` (spec 172). It reaches each one with the system `ssh`, and on the
server it runs only `xlarge <action> --json`. The host is an OpenSSH
destination, usually an alias from `~/.ssh/config`, so the port, the key and
a jump host stay OpenSSH's. The installer does not read `~/.ssh`.

The fleet file is `~/.config/xlarge/fleet.toml` on Linux and on macOS.

```toml
[thresholds]
disk_percent = 85
backup_hours = 26
certificate_days = 14
update_days = 14

[[servers]]
name = "lab"
host = "lab"
group = "test"
canary = true
```

A missing threshold keeps that default. A row is red when health is not
green, used disk is over the percent (85 counts as held), the newest backup
is older than the hours or there is none, the certificate has under the days
left, or an update has been waiting longer than the days.

```sh
xlarge fleet                         # the list: version, health, disk, backup, certificate
xlarge fleet add lab lab             # check the connection and the remote installer's version
xlarge fleet add lab lab --yes       # copy this binary when the installer is missing
xlarge fleet status                  # the same reading; the exit code stays 0
xlarge fleet status --json
xlarge fleet check                   # the same reading
xlarge fleet check --json
```

`fleet check` exits 0 when every row is green, 1 when any row is red, and 2
when any server is unreachable. Unreachable wins when a row is also red.
Reads run at most 8 at once and give each server 10 seconds. A server that
does not answer shows `unreachable` and the SSH error, and the others still
come back.

`ssh` is started with `-o BatchMode=yes -o StrictHostKeyChecking=yes -o
ConnectTimeout=10`. Each argument is one to 128 characters from
`A-Za-z0-9._:-`. A `;`, a space or `$(` is refused in this process, and
`ssh` is not started (`an_argument_with_a_semicolon_a_space_or_a_command_substitution_is_refused`).

The local and remote installer must share year and month (`harbor` in the JSON,
`YYYY.MM.PATCH`). Otherwise the row says `update Harbor there`, and only
`status` and `update` run on that server.

`fleet add` remembers the server after the connection and the version check.
When the installer is missing it prints an offer and copies nothing. `--yes` copies
the signed release binary to `/usr/local/bin/xlarge`, with its `.sig` and
`.mldsa` beside it, after both signatures are checked with the same public
keys as an update. This build still carries no key, so the copy is refused,
which is the safe side.

### The screen

`xlarge fleet` with no subcommand is the screen. It speaks Turkish when
`LC_ALL` or `LANG` starts with `tr`, and English otherwise. An 80×24 terminal
is enough. Only a key press is handled.

`j` and `k` move. Enter opens the server under the cursor (status, then `l`
for logs and `b` for backups). Esc goes back. Space selects. `/` filters by
name. `:` takes a command. `?` lists the keys. `q` quits. On a log, `f`
pauses the live follow. `r` reads the server again.

`:backup`, `:update <manifest>` and `:restore <id>` show a plan. Enter runs
it. Esc leaves it. A restore asks a second time.

The overview draws in English by default
(`a_red_row_is_red_and_an_unreachable_row_says_so`) and in Turkish
(`the_overview_speaks_turkish_at_eighty_by_twenty_four`). The two dictionaries
carry the same codes.

### Writes

A name on the command is a server in the file. `--group` keeps one group.
With neither, the write is the whole file. Without `--yes` the command prints
the plan (servers, order, what happens) and changes nothing.

```sh
xlarge fleet backup --group test
xlarge fleet backup --group test --yes
xlarge fleet update --group test --manifest release.json
xlarge fleet update --group test --manifest release.json --pause 5m --yes
xlarge fleet restore lab 20260601T120000Z
xlarge fleet restore lab 20260601T120000Z --yes --confirm
```

Backup runs the selection at the same time, at most 8 at once. Update runs
one server at a time: every canary first, then the rest. When a canary is
followed by another server, the run pauses after the last canary (`5m` when
`--pause` is left out; `30s` and `1h` are the other shapes). The first
failure, including a release that rolled back, stops the run and leaves the
rest unasked. Restore is one server. `--yes` alone prints the second ask;
`--yes --confirm` does it. The manifest and the backup name use the same
safe character set as an SSH argument, so a path or an address is refused
before anything is sent.

Every write appends one JSON line — time, operator, server, action, result —
to `~/.local/state/xlarge/fleet.log` on the laptop. The operator is the
local user (`USER`, then `USERNAME`, then `LOGNAME`). The installer on the
server appends its own line to that path there, naming the operator and the
server the laptop sent (`--operator`, `--server`).

The agent face of these commands is in the MCP section.

## MCP

```sh
xlarge mcp                   # readings only: a write tool answers with a plan
xlarge mcp --allow-writes    # a write tool with "confirm": true does it
```

`xlarge mcp` speaks JSON-RPC 2.0 over standard input and output, one object a
line: `initialize`, `tools/list` and `tools/call`, plus `ping`. The tools are the
core's actions, with the same names: `check`, `status`, `install`, `logs`,
`backup`, `backup_list`, `restore`, `update` and `rollback`. A reading changes nothing and
needs no flag. A tool that changes the machine answers with a plan — what it
would do, and why it did not — unless the server was started with
`--allow-writes` **and** the call says `"confirm": true`; either alone is still a
plan. A tool that fails after it was found answers with `isError` in its result,
as the protocol asks, so an agent sees the reason rather than a broken pipe.
`install` checks its manifest's signature when it makes the plan and again at
`apply`; `"unsigned_manifest": true` is the MCP form of `--unsigned-manifest`,
and the plan's first step says what it skips.

The fleet tools are listed beside those (spec 172): readings `fleet_status`,
`fleet_check`, `server_logs` and `server_backup_list`, and writes
`fleet_backup`, `fleet_update` and `server_restore`. `fleet_status` and
`fleet_check` print the same JSON as `xlarge fleet status --json`. A fleet
write without `--allow-writes` is a refusal. With the flag it answers with the
plan (servers, order, what happens) and does not run the write.

```sh
echo '{"jsonrpc":"2.0","id":1,"method":"initialize"}' | xlarge mcp
```

A test walks the core's action list and fails if an action has no command, or no
MCP tool. The fleet tools are not actions; that test still requires the core
list to be exactly the actions.

## What it writes

- `compose.yml` — SurrealDB, the XL server and Caddy, with memory limits and
  healthchecks as `deploy/` has them.
- `Caddyfile` — the one name, the certificate's e-mail, `reverse_proxy
  server:3001`.
- `secrets/db_password` and `secrets/database.env` stay mode 0600. The server
  never receives the database root credentials. A second install keeps the
  existing passwords.
- Linux Compose bind-mounts `secrets/namespace.surql` into the database and
  `secrets/namespace_password` and `secrets/admin_password` into the server.
  Harbor sets these files and the mounted Caddyfile to 0640 and gives each
  service the numeric groups of its mounts. The secrets folder stays 0700.
  Run `scripts/rehearse/harbor-fresh.sh` with the built installer and server
  paths to check a fresh Linux project with isolated volumes and no exposed ports.
- `release.json` — the manifest this install came from.

`status` and `logs` read the same folder. Nothing outside it is written except
a firewall rule the person confirms, the timer's two files, and the fleet's
own two files: `~/.config/xlarge/fleet.toml` and
`~/.local/state/xlarge/fleet.log`.

## What a test proves

`xlarge status --json` and the MCP `status` tool print the same JSON
(`status_json_and_the_mcp_tool_say_the_same`). A test walks the core's action
list and fails when a command or an MCP tool is missing or extra
(`no_action_exists_in_only_one_face`). The same test runs every action on the
local transport and as an SSH argument vector. `xlarge mcp` is a way in, not
an action, and `backup schedule` is how the backup action is installed for the
night. `xlarge fleet status --json` and the MCP `fleet_status` tool print the
same JSON (`fleet_status_and_fleet_status_json_say_the_same`). A fleet write
without `--allow-writes` is a refusal, and with the flag it is the plan
(`a_fleet_write_without_the_flag_is_a_refusal`,
`a_fleet_write_with_the_flag_is_the_plan`). `fleet check` exits 0, 1 and 2
as the Fleet section says
(`an_unreachable_server_exits_2_and_its_ssh_error_is_shown`), and lowering
`backup_hours` under the last backup's age turns that row red
(`the_thresholds_hold_the_line_and_the_file_can_lower_one`).

Every action's `--json` answer carries `harbor`, this installer's calendar
version (`YYYY.MM.PATCH`).

Backup then restore puts the workspace's export and its data folder back
(`a_backup_then_a_restore_brings_the_workspace_back`). A backup that is not good
is refused before anything is touched
(`a_backup_that_is_not_good_is_refused_before_anything_is_touched`), and a
restore that stops half way puts the copy taken first back
(`a_restore_that_stops_half_way_puts_the_safety_copy_back_by_itself`). Where Docker is running
and a server image is already on the machine, the same round trip runs through
`docker compose` on a throwaway stack and does not pull
(`a_throwaway_stack_backup_then_restore_brings_the_workspace_back`). That
stack's `xlarge` stores the export and the data folder; it is not the
product's database.

A clean Debian 13 machine, with the real server, a certificate and sign-in,
stays with the owner. So does an update onto a newer signed release: this
binary still carries no release key, so it refuses every update.

Spec 234's two signatures are proven side by side in
`src/harbor/src/signature/tests.rs`: both good verify; a missing, wrong or
swapped file, a key the binary does not carry, and an `ML-DSA-44` or
`ML-DSA-65` header over a valid signature are each refused by name; one
changed byte names both sides; a standby verifies and a third key does not.
`src/release/tests/release_key_check.rs` and `release_sign.rs` cover the key
check, `release-keygen` and `release-sign`.
