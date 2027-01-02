# The module contract

A module is a folder. Everything it is made of lives inside that folder, and
nothing about it is written down anywhere else. Delete the folder and the module
is gone; copy it and you have a starting point.

This page is the whole contract. If something here is unclear, that is a bug in
this page, not a thing to ask about.

## Making one

```bash
just module new samples
```

That copies `src/modules/_template`, replaces the key, compiles what it
made and runs its tests — the template is outside the workspace, so nothing else would, and a
mistake in it would otherwise reach every module built from it.

Then two lines, and only two:

```toml
# src/apps/server/Cargo.toml
xlarge-module-samples = { path = "../../modules/samples" }
```
```rust
// src/apps/server/src/modules.rs
modules_in_this_build!(xlarge_module_partners, xlarge_module_uom, xlarge_module_samples);
```

Those are the only references to a module in the server's code, and
`opening_a_module_costs_two_lines_and_no_more` is what keeps them two. What
else names a new module outside its folder — the kinds that offer it, the API
document, the list walk, the ledger's parked rows, the feature map — is a list
in `CONTRIBUTING.md` ("Adding a module"), and `just test` names the one left
out. It
was seven until 2026-09-17 — a workspace alias, the dependency, and five
separate functions a contributor had to find — and nothing said so, which is how
it had grown to seven in the first place. If a sixth thing ever needs doing per
module, it belongs in the macro rather than in a step somebody has to remember.

## A product outside this workspace

A product that is not this server may depend on `xlarge-module-*` by git at the
same commit as `xlarge-platform` and `xlarge-door` (spec 166, ADR 0048). The
modules stay `publish = false`. There is no registry release and no version of
their own. The product names every crate of the set in its own `Cargo.toml`,
at that one rev, and mounts the set through the door's helper.

Yerly-tech's console is the product that does this today. Read 2026-11-08 in
its `src/console`. The company edition's `books` in
`src/console/src/product.rs` is:

```rust
xlarge_door::mount![
    xlarge_module_expense,
    xlarge_module_partners,
    xlarge_module_currency,
    xlarge_module_tax,
    xlarge_module_accounting,
    xlarge_module_bank ;
    xlarge_module_invoice,
    xlarge_module_products,
    xlarge_module_sales,
    xlarge_module_uom,
]
.expect("the books set names every dependency it mounts or carries")
.with_gate("books.see")   // BOOKS_SEE
.with_group_as("Muhasebe") // BOOKS_GROUP
```

The six names before the semicolon are mounted. The four after it are carried:
compiled at the same pin, with their tables applied and with no screen, no
action and no seed. Accounting depends on invoice, bank depends on invoice,
and invoice depends on sales and products; products depends on uom. Purchase
is not in the set. `src/console/Cargo.toml` names those ten module crates at
the same rev as `xlarge-platform` and `xlarge-door`.

A mounted screen may rely on a query action supplied by its host. If the
product lacks that action, the mount logs the module and screen once and
omits the screen from those a turn may open. A `[[spoken]]` declaration
that names the missing action or unavailable screen still stops startup.
When a mounted screen has its query but a form names an absent host
action, the screen remains available without that submit control. A
form-only screen without its host action is omitted.
The main server requires every screen's query except for disabled scripts.

`Product::mount` answers that set on the company edition (`books_mounted`) and
answers none on the games edition. The company edition names `Muhasebe` in
`Product::groups` (`COMPANY_GROUPS`). The door asks `books.see` after the role
check: the registry through `ask_product_gate` (`src/door/src/lib.rs`) and the
menu through `may_open` (`src/door/src/shell.rs`). `src/console/src/main.rs`
calls `xlarge_door::jobs::start_jobs` once, and only when `books_mounted()` is
set, so the games edition starts no loop.

`Mount` (`src/door/src/mount.rs`) builds the manifests, registry pieces,
subscribers, `events.drain`, `migrate_all`, `enable` and `seed`, and rewrites
only the navigation group on the copies it returns. The module files stay as
the modules wrote them. A set that leaves out a declared dependency is refused
with `mount.missing_dependency`. A carried module's tables are applied by
`migrate_all`, because a mounted module reads them — the posting run reads
invoice — and it is not sown, so it declares no job. The product adds its own
actions on top. xlarge's own server and its module list are unchanged: a pin
move in the console is one commit.

`fixtures/mounted-product` is the same helper inside this checkout: it mounts
expense and tax, carries the modules expense declares (products, partners,
sales, invoice, and the units and currency those need), pinned by path,
fetching nothing.

## Building a vertical outside this repository

A vertical (`xlarge-lims` first) is a Cargo workspace of its own: its module
crates, its kinds, a lock, and a server binary that is the community server
with its set added (spec 207, "Build, boundary and composition"). It depends on
`xlarge-server` (the community server, `src/apps/server`; its library is named
`xlarge`, so a vertical writes `xlarge = { package = "xlarge-server", … }` and
`xlarge::…` in its code), `xlarge-platform`,
and the community module crates it composes or its modules depend on; a
product that mounts modules without being this server also takes
`xlarge-door` (above). In service each is a git dependency at one immutable
community tag. It adds only through the seams below and never patches core: a
seam it is missing is a core change released first, then a pin move.

`fixtures/outside-vertical` is that vertical inside this checkout, pinned by
path, with its own workspace, lock and tests: an apiary kind, one module
(`hives`), a scale that sends weights, and a printed mark. `just test`,
`just test-fast`, `just lint` and `just fmt` build it with the same flags as
`fixtures/mounted-product`. Copy its shape.

| Seam | Path | What the vertical writes |
|---|---|---|
| The server binary | `xlarge::serve_with` (`src/apps/server/src/lib.rs`) | `fn main` calls its own preparation, then `serve_with(EXTRAS)`; the extras are installed before anything reads the module list (spec 097) |
| A module the community build does not name | `xlarge::extras::ExtraModule`, `BoxFuture` (`src/apps/server/src/extras.rs`) | One `impl` per module crate (`hives/src/extra.rs`) answering from the items every module has: manifest, schema, extends, surfaces, help, dictionary, actions, subjects, hooks, approvals, events, migrate, extend, seed. `report_marks` and `policy_gates` are optional |
| The ten extension points | this page, "The ten extension points" | Declared in the module's `module.toml`, as in a core module; the server reads an extra's the way it reads a core module's |
| A kind of its own | `xlarge::kinds::{OwnKind, Preset, install}` (`src/apps/server/src/kinds.rs`) | One `impl OwnKind` per kind: preset, sown note, own group, `sow`, button, `bundles`, `dictionary` (its group's, tour step's, kind's and bundles' words), mark, demo name, optional `a_day`. `install` once, before `serve_with`; a binary that installs its own set carries only those kinds |
| What reached the workspace | `xlarge::kinds::{own, all, in_an_own_group, no_such, offered_kinds, offered_bundles}` | Read back in tests: the kind is offered, its bundle is merged with the core's, `tenant.no_such_vertical` names it |
| Home screens and the tour | `[[extends.nav]] home = true`, `tour = "<code>"` (`NavEntry`, `src/platform/src/manifest.rs`) | On the module's nav entry; the step's words are in the kind's dictionary, which travels with the shell's (a module's `shell.*` codes do not) |
| Readings from an instrument | `xlarge_platform::readings_sink::{ReadingsSink, wire}` | One `impl` in the module that owns the readings (`hives/src/sink.rs`); `wire` before `serve_with` |
| A report's number and printed marks | `xlarge_platform::report_provider::{ReportProvider, wire}` | One `impl` in the module that writes reports (`hives/src/provider.rs`); `wire` before `serve_with` |
| Lookups another module asks by name | `xlarge_platform::lookup::{answer, ask}` | `answer` for each published question the vertical's modules answer (rule 10), before `serve_with` |
| Composing a test workspace | `xlarge_platform::compose::{compose, Part}`, `xlarge_platform::part!` | `xlarge_platform::identity::migrate(&handle)` first (the platform's own tables, which every workspace has and a seed may write, such as an approval tier), then `compose(&handle, &[part!(xlarge_module_partners), part!(apiary_hives)])`, then each part's `seed`: the core modules the test needs and the vertical's, nothing else |

A port holds the first answer wired in a process. The community server wires
no readings sink, report provider or laboratory lookup since the laboratory
left it (spec 207 step 2.5): with none wired, the instrument door has nowhere
to send readings, a printed page carries no module mark, and a lookup is
`None`. A vertical binary wires its own before `serve_with`, as
`xlarge-lims` wires the laboratory's.

What was made public for this (spec 207 step 2.3), and nothing else:
`xlarge::kinds::Preset` (re-exported from `xlarge-vertical-presets`, so a kind
needs only the server library) and `xlarge::kinds::{offered_kinds,
offered_bundles}` (the workspace's own `kinds` and `bundles`, which a
vertical's tests read back).

## What the folder holds

| Path | What it is |
|---|---|
| `module.toml` | The declaration: key, name, group, edition, schema version, dependencies, and the ten extension points. `group` is the area it belongs to, in the menu's words (`daily_work`, `commercial`, `quality`, `organisation`, `system`) or `master_data` or `portal`; a group a vertical's kind claims as its own (`OwnKind::group` in the server's kind registry, `src/apps/server/src/kinds.rs`; `laboratory` today) means more: such a module is given only to a workspace whose kind names it. A module still being finished says `stage = "beta"` (absent is stable): the menu and Modules screen mark its name, and its first screen says to check the figures before relying on them |
| `schema.surql` | The tables this module owns and every rule the database keeps for them |
| `src/` | The entity, the actions, and any rule that genuinely cannot live in the schema |
| `surfaces/` | The screens, as data |
| `i18n/` | `en.toml`, `tr.toml` and `de.toml`: code to text, never text in the code. Each carries `<key>.module_name` and `<key>.module_about`, which the Modules screen shows |
| `help/` | How to do things in it, for YerlyBot's bubble (spec 036): one Markdown file per article and language, `<slug>.<lang>.md`, with TOML front matter between `+++` lines (`id = "<module>.<slug>"`, `module`, `lang`, `title`, `screens`, and `asks`: a few questions a person would type that the article answers, in that language, searched but never shown). The body is paragraphs, `## ` headings, `1. ` steps, `- ` points and `**bold**`, nothing else. Listed in `HELP` in `lib.rs`; the server's test refuses one that is not in every language or names a screen this build does not have. An article says only what the module does today |
| `tests/` | Tests that try to break each rule the schema is supposed to hold, in one binary: `tests/it.rs` names every file in the folder as a module of it, and a file it does not name never runs (the platform's `tests/source.rs` says so) |
| `README.md` | One page: what it is for, and every rule in plain words |

A module table is readable by alert rules unless it is in the private set
(`xlarge_platform::surql::PRIVATE`, spec 177). Every other workspace table is
`PERMISSIONS FOR select FULL`, so a rule may read it and may not write it. A
private table is `PERMISSIONS NONE`. A company-tagged table carries
`company::RULE` instead, or `company::RULE_READ_ONLY` when only the module's
actions may write it, as a payroll run. The schema test names a table with
none of these, and a secret-shaped field whose table is missing from that set.

A notice to a role about a company's record says which company
(`Message::in_company`), and those of the role in that company read it, or the
owner where the company has nobody who can; with none, everybody of the role
does. One told to several roles is raised for `notify::roles_to_tell`, so the
owner hears of it once where the company has none of them. A shipped alert rule says it by answering
`company_id` in each row (`notify::ensure_company_rule`). Work on a record is
given to people of the record's company: `identity::person_for_work` refuses
anybody else, and a picker is filled by `identity::people_for_work_in`, asked
by a `[[reads]]` about the screen's record whose `key` is the picker's `from`.

## The ten extension points

A module may add to another module without editing it. These are the only ways,
and every module declares all ten in `module.toml` even where the list is
empty, so a reader never has to wonder whether a module reaches into something.

| Point | What it does | Today |
|---|---|---|
| `actions` | Publishes an action of its own | live; the list must match `definitions()` |
| `surfaces` | The screens this module ships | live; the list must match `SURFACES` |
| `nav` | Adds an entry to the navigation | live; the server builds the menu from it |
| `i18n` | Ships its dictionary | live; a language listed must have a file |
| `permissions` | Declares what a role may do here | live; must match what the actions ask for |
| `seeds` | Supplies starting data | live; sown once ever, when the module is granted. A **job** does not go in that body: it is declared in `seed()` in `src/lib.rs`, above the `seed::once`, so it is re-applied — and `no_module_declares_a_job_inside_its_seed` is what keeps the two apart |
| `schema` | Adds a field to another module's table | live; `extends.surql`, in a second pass |
| `hooks` | Runs before or after another module's action | live; a before-hook may refuse, and a guard refuses whatever the grant |
| `events` | Subscribes to something that happened elsewhere | live; from an outbox, after the fact |
| `slots` | Hangs components in another module's screen, where that screen names a slot | live since phase 3 (ADR 0025); a fill is one of the module's `surfaces` carrying `fills = "<screen>#<slot>"`, hung in only for a workspace that has the module, and its `Text` is printed on the screen's PDF |

All ten are dispatched now. They were not: six were typed on the manifest and
read by nothing, and `uom` declared a seed that no code path called for a whole
phase. A declaration nobody reads is worse than no declaration, because the next
person reads it and believes it — so
`every_extension_point_a_module_declares_names_something_that_is_there` checks
each one against the code in both directions, and a point that is ever inert
again is refused outright until its mechanism is built.

**A field on somebody else's table** goes in `extends.surql`, never in
`schema.surql`. Every module has one, usually empty; it is applied in a second
pass, after every module's own schema, so the owner's `DEFINE TABLE OVERWRITE`
has already run and cannot take the addition away —
`src/platform/tests/extension_points.rs` is the measurement that says a field,
an index and a rule all survive it, and that the neighbour's rule goes on
refusing. `extends.surql` is applied by the file, by a hash of what was last
applied. Any edit to it also raises the module `schema_version`, exactly as
`schema.surql` does, so an older build at the same number cannot re-apply its
older text (blue-green deployment, 2026-12-05). It used to carry the
module's own `schema_version` under a key of its own, which read like a
version of its own and was not one — a module that edited this file and left
`schema_version` alone, as the old paragraph told it to, shipped the field to
new workspaces and to no existing one, both reading the same version, with no
error and no log line. Every table it touches is listed in
`[extends] schema` so a reader sees the reach without opening the file, and none
of them may be a table this module owns: adding to your own table belongs in
`schema.surql`, where the version that re-applies it is the version of the thing
it is part of.

**Fold a code with `fn::fold_key`, never in Rust.** A column whose uniqueness
or search ignores case keeps a folded key beside the value — `sku_key` beside
`sku` — and that key is computed in the schema with `fn::fold_key`, a function
the platform defines. Anything that looks a row up by it asks the same way:
`WHERE sku_key = fn::fold_key($code)`. Two folds are two answers. They were:
the schema folded the Turkish dotted I and the scan that looked the row up
called Rust's `to_lowercase`, which follows the rules of English and turns that
letter into a plain `i` and a combining dot — so a product stored under one key
was searched for under another and was simply not found. The platform's schema
is applied before any module's, so the function is there.

**Declare the unit of every new integer money field.** Variant surcharges,
minimum price margins, carrier fees and monetary band thresholds store hundredths
of a major unit in every currency. Loyalty discounts and payment intents store
the document currency's minor units. Landed costs and shares use the posting
currency's minor units at the recorded scale. Older postings without a scale
keep two places. A deal's recurring and monthly amounts are the workspace
currency's minor units, with the places recorded beside them; one without was
kept at two. An entry's analytic portions are the workspace currency's
minor units, and a budget line keeps the places it reads them at. A shop
listing's price, the shop's delivery fees and the amounts its bands start at,
an event's ticket and booth and a public course are the
workspace currency's minor units too, the number `payment` is handed; only a
variant's surcharge is converted. A list's sums and pivots, a dashboard's money
tiles and an account figure are the workspace currency's minor units; a goal's
target and progress are hundredths. A card provider's unit is that provider's own and stays inside
`payment` (`src/units.rs`).

**Work money out with `fn::money_line_gross`, as the screens do.** A rule in a
schema, or an alert's query, that asks what a document comes to — never more
paid than is open, an invoice still owed past its day — reads the platform's
`fn::money_half_up` and `fn::money_line_gross`: half up at the currency's
places, a line's net and then the VAT on that net, the arithmetic of `sales`'
`line_amounts`. A module defines no function of its own; it may define a field
`COMPUTED` from them, which is read and never stored (`invoice.owed`, spec 026).
A test holds the database's answer to the screen's.

**What a definition cannot do on SurrealDB 4.** A `COMPUTED` field whose own
`SELECT` names a table with a company rule answers a person's company session
with an internal error, when it reads the field or the whole row and when it
writes the row; the server and the request's own connection never see it. Put
the `SELECT` in a closure inside the field and call it with the row, as
`purchase_invoice.owed` and `project_task.waiting_on` do: it runs, and the rule
still picks the rows. A field or an event does not see a variable of the query
that set it off, set by `LET` or bound: it reads what stands in the tables. And
inside a block, a `LET` of `$event`, `$before`, `$after`, `$value`, `$input`,
`$this`, `$self` or `$parent` is refused, so give it another name. All measured
on 4.1.5; `src/platform/tests/surrealdb_idioms.rs` refuses a schema file that
breaks either of the first two.

**And when a fold moves, say so in the same file.** Redefining the column
changes what the next write computes and nothing already stored, and redefining
the unique index over it indexes what is stored — so an existing workspace goes
on holding the old key and then accepts the same code twice, live, with no
refusal and no log line (measured, and the reason this paragraph exists). A line
reading `-- recompute` ends the definitions; what follows it is run on a
workspace that already carried this module, after every definition above it, as
the server. `src/modules/products/schema.surql` is the worked example, including
why it moves `version` (its own guard refuses a write that does not) and why it
says `WHERE` (so an edit that moves no expression writes no row). A refusal down
there stops the apply before the fingerprint is written, so a fold that makes
two rows collide leaves the workspace refusing to come up to date and naming
them, rather than holding a duplicate nobody can see.

**A repair after the schema.** When a module needs Rust to finish an
upgrade, call `schema::backfill(handle, &manifest, 1, work)` after applying
its file. One module has one pass. Raise the pass number when its work
changes. Two servers can both start the pass, so each write must be safe
to repeat, including after a partial failure. A pass that can leave work
for a later boot, such as copying names from records still missing, must
keep checking those rows.

Only a successful pass over the whole workspace can set the mark on
`_schema_version`. Its schema application and import epoch must still match
when it finishes. Replacing the schema clears the mark. A takeout leaves
marks out on replay, and restore replaces the version table before opening
the workspace.

Wrap a batch that loads rows in `schema::importing(handle, work)`. It clears
marks and advances the epoch before the first write and again on success
or error. The same transactions create and remove a durable note for that
batch. While any note remains, a pass runs but cannot record success. Row
writes need no extra work. Spreadsheet steps, ERP commits and demo edits
use this path.

A cancelled batch leaves its note behind. On startup a pass removes notes
older than 24 hours and resets the marks in the same transaction. The door
cuts requests at 30 seconds. Even outside the door a batch ends within
23 hours, leaving an hour for outstanding writes before recovery. Takeouts
leave these process-specific notes behind.
Intercompany bills use their own tables and post through accounting.

Cache a pass only if the schema prevents an old writer from undoing it,
or use `schema::backfill_checked` to test the result on every start.
Accounting compares two indexed counts in one transaction. Its
`backfill_indexes.surql` has the pass number and its own schema row.
Include that file in the product's schema texts for restore. Raise the
pass number when changing its indexes. A build without the pass still
sees the same accounting schema fingerprint.

Each ordinary base needs one mirror, and a unique base link allows at most
one. Adjustments and their reversals stay in one book. A lone entry from a server still
running an older build makes the counts differ even if its date is old.
The next start or `admin schema apply --all` repairs it.

To force every pass after an out-of-band load, run
`xlarge-server admin schema apply --tenant KEY`.

**Index upgrades.** On the first application after a 3.x upgrade, the
platform runs a separate `REBUILD INDEX` for each index a module's file
defines, written `OVERWRITE`, `IF NOT EXISTS` or plain, unless the database
says every field it covers is a string, a bool, a record or a uuid. It reads
the index and its fields' types from the database (`INFO FOR TABLE`), so a
field another module types counts, and a field nobody typed is rebuilt: it may
hold a decimal or a datetime. Full-text and vector indexes are always rebuilt.
It records the index format only once all rebuilds succeed. Fresh workspaces
start with the 4.x format.

**An index is sent again only when it changed.** On SurrealDB 3.3.4 a `DEFINE
INDEX … OVERWRITE` over an index that is there builds it again from every row,
the same definition included, so a file sent whole rebuilt every index in it
(spec 139). The platform takes a file's `DEFINE INDEX OVERWRITE` statements out
and sends each after the rest, only when its fingerprint (table, name, the
statement with its spaces folded) differs, SurrealDB no longer shows the same
definition, or its build failed. Write one index to a statement with
plain names; a quoted name is sent every time, as before. A new or changed
ordinary index on a workspace in use builds `CONCURRENTLY` behind a server that
answers. A `UNIQUE` one is always built before the server answers, because 3.3.4 lets a
duplicate in while one builds in the background. Changing an index's text, a
comment inside it included, rebuilds it; re-indenting does not.

After any storage format rebuild, the statement recording a schema or
extension checks every index against its definition and requires `ready`,
including unique indexes and those skipped earlier. If the check fails,
the server or command reapplies the file up to twice. Continued interference
leaves the file unrecorded and appears in `/health`.
If a build fails or the watch stops, the next start retries the file.
Use `OVERWRITE` when changing an index. A file cannot be recorded if
`IF NOT EXISTS` leaves a different definition in place or if the file
removes an index it defines.
Servers check the live definition and start a build in one database statement.
Servers requesting the same definition follow one build. A different definition
replaces even a running build. If another writer replaces the requested index
during the watch, the server retries twice before reporting a conflict through
`/health`. There is no limit on total build time.
A watch reports a stall after 30 minutes without a row scanned or an update
applied. A later start checks the live definition again.
Once definitions, backfills and constraints are in place, features such as
automation can use them while ordinary indexes build. A restore starts at
version zero and its source version only informs one-time migrations.

One-shot commands such as `admin schema apply` and `admin tenant import`
report how many indexes they are waiting for in each file. They wait through
the version write and name the table and index if a build fails.

**A hook is narrow on purpose.** It may refuse, it may do something of its own,
and it may not change what the caller is answered with — an answer that depended
on which modules happen to be in the build would make an action's contract
unwritable. A **before** hook runs first and its refusal *is* the caller's
answer, carrying `params.hook` so the person can find which module said no; that
is where a module stops another module's write, while there is still nothing to
undo. An **after** hook is shown what the action answered and cannot refuse: the
write has already happened, two `query()` calls are two transactions, and
telling the caller their write failed when it did not would be worse than the
hook's own failure. An after-hook that fails is logged loudly and the call
succeeds. A hook that must be able to say no is a before-hook.

A hook names the action it runs around, and a hook on a name no action in the
build has stops the boot. A hook on a typo is a hook that never runs and never
says so, which is the whole failure this extension point exists to avoid.

**A module's work stops where its grant does — all of it.** A hook runs only where its own module was granted, and so does a subscriber, a job, an approved request's **effect** (added 2026-09-21: approving used to run a lapsed module's write, because the action at the door was `approvals.decide` and its module is the platform's) and a module's **alert rules** (the same day: a revoked module went on ringing the bell every five minutes, for ever, pointing at a screen the door then refused). Refusal and withdrawal never run the approved effect. A module that locks a document while it waits says in `EffectDef::stopped` what it lets go of when the request is refused or withdrawn. The platform runs that text in the transaction that ends the request, also where the module's grant is gone, so no document waits on a request that has ended. Its `WHERE` names the waiting state and `$request_id`: a document sent again since waits on a newer request, and an older no must not release it.

**Whoever may change a record may take it back, and its request ends with it.** A colleague of the person who asked cancels the document or returns it to draft, whether or not they could have decided the request. It is neither a refusal nor the asker's withdrawal: the request shows `taken_back` or `cancelled` and who did it, and the chain gets an entry of its own (`approvals.taken_back`, `approvals.cancelled`). Whoever asked is told, and so is whoever had signed or was waited for, each once and never the person who did it. A module takes this road in three steps:

1. `[[taken_back]]` in `module.toml` names the `table`, its `waiting` state, the states it moves `to`, the request's `action` and the `permission` that changes the record. `migrate` applies `manifest.schema(SCHEMA)`, which is the module's file followed by the platform's rule: the `taken_back` field and the event that ends the request. Raise `schema_version`.
2. The write that moves the record out of its wait also sets `taken_back` to `{ request, by, how }`, before `state` and `request`.
3. After the commit the action calls `approval::note_taken_back`, which writes the chain's entry.

The database holds the rest. The mark is refused in a write that does not take the record out of its wait, from somebody of another company and from somebody who may not change the record. A step is refused the same end without the mark. Ending the request from its card, through the API or by writing to its step stays with those who could before. `stopped` does not run on this road: the module's own write has already moved the record.

**A grant stands only with everything it needs.** A module is live while its own grant is and every module in its `depends_on` is live too, however many steps away (`entitlement::live`). A need that ended, was switched off or was never granted takes the module with it: from the menu, its screens, actions, hooks, jobs and subscribers. A module this server holds back (`entitlement::hold_back`, the till unless `XLARGE_POS` is on) is off by itself and is no missing need: loyalty stays where it was given, on orders, quotes and the shop. The modules page says of a switch what the switch does, by the grants themselves: a module that waits for a need is still switched on, still holds what it needs, and may be switched off. Nothing is written to its own grant, so it is back the moment the need is. A need the build does not offer is not asked for. A released module that gains a `depends_on` is therefore gone in a workspace that lacks the new one until it is granted: the build that adds it grants it too, or says so.

**A read-only module is not written through another one.** The registry refuses a write action of a module that is read-only. The handle an action, a hook or a subscriber is given refuses the rest: a text that writes in a read-only module's table, other than the caller's own, is answered `entitlement.read_only` with that module's name, and none of it is stored. The tables are read from the text, not from what its conditions would have let through; `surql::written_tables` says which shapes it does not read.

**A handler asks before its first write.** One that stores something of its own in an earlier transaction, or asks somebody outside for something, and then writes in another module calls `Ctx::refuse_read_only` for each of those modules before it starts, so a refusal leaves nothing half done: a sale is reversed with its goods or not at all.

**It asks before the money.** Whoever starts something that ends in a payment calls `Ctx::ask_before_the_money` with every module that has to write to finish it, before a payment, a pay link or a pending transaction exists. The payment module holds that list for each kind of document it takes money for (`payment::published::ask_before_the_money`); a door with work of its own around the payment, the till or the shop's cart, adds its own modules. A module the work does not need is not asked for: a cart with no code is paid while loyalty is read-only. Check again before opening a provider page from a saved link, using the cart's stored code.

**Refunds follow the purchase.** A selling module can extend `payment_transaction` with a computed usage field and a database event. Check the document and its payment together. Handle only the first transition to `taken_back = true` and preserve any record of use. The event runs in the transaction that records the refund. Register the usage field in the payment hooks so the preview and the write use the same rule.

**What was paid is finished once.** Keep the provider's notice even while another module is read-only. A job or a retry can finish the document when that module reopens. Use payment's published check in the transaction that delivers the document. A payment a person dealt with, a refund or a return reported by PayTR stops automatic delivery, including on a repeated notice. Each advance receipt claims its invoice in the same transaction that creates the draft. Count separate receipts on advance invoices once, excluding links already counted on the order. Automatic confirmation requires the net receipts in the order currency to cover the requested advance within one minor unit. An edit or recovery that finds the advance covered closes the outstanding request in the confirmation transaction. A closed request requires a person to apply the money first. A pass also clears a refusal left behind after confirmation.

**A document and its goods move together.** Stock can prepare the moves and add them to the caller's guarded write. A repair uses this for the customer's goods and for parts taken off. Sales prepares priced lines the same way for a carrier charge or expenses added to an order. When staff accept a kiosk order the same write also attaches the guest's payment link.

**A session owns its receipts.** Check the session in the transaction that hands over the goods and tells the books, including on recovery. Only a sale with a recorded paid link can finish after close. The next Z report counts that receipt once. An ordinary sale refused at close can be rung again.

**A door that calls no action is closed too.** Every way of making a `Ctx` gives a handle on which every read-only module is refused, and a public page without one takes `context::for_a_visitor`. A door that has to be heard whatever the business pays for (a provider's notice of a payment, a person who stops the mails) opens that one module by name with `Ctx::still_writing_in`, or `Registry::hears_while_read_only` where the notice is an action. `tests/source.rs` in the platform names each of them with its reason, and each file that opens a workspace with nothing closed. Migrations and the start of the server keep their free hand.

The platform's own actions write whatever is read-only, and an erasure reaches every module. An approved request is the exception: its effect is held to the read-only modules like a call of the module it belongs to. The approver is told which module, the request stays as it was, and it can be approved once that module is open. A role or a person is the platform's record and waits for no module. A held-back action that meets a read-only module after its yes is not done; a new request with the same content waits in its place. An after-hook of a read-only module does not run, because it can only write and cannot refuse.

**A hook runs only where its own module was granted.** A hook reaches into
another module's call, reads and writes that workspace's database and can refuse
their write, so it is not something a workspace gets because the module happens
to be in the binary. It used to be: a workspace that bought `products` and not
`stock` had `stock`'s hook refusing its product edits, naming a module nobody
there had heard of, with no way to switch it off short of a different build.

**One exception: a guard** (`When::Guard`, added 2026-09-29 by spec 010). A
module whose rows another module's write would break refuses that write with a
guard, which runs before the handler whatever the workspace is granted now:
taking a module away does not take its rows away. `lab_results` refused to
reject a sample with a signed result only while it was granted, so switching
it off let such a sample be rejected. A guard reads and refuses and writes
nothing, because it may speak for a module the workspace no longer has; a guard
of a module the workspace never had finds none of its rows and says nothing.

**The before-image belongs to the action, not to a hook.** `ctx.remember` in a
hook is discarded and logged, because the before-image is what the *record*
looked like before this call changed it and the audit chain hashes it. A hook
that needs to record something writes its own entry.

**Two before-hooks are two calls, not one transaction.** If the first writes
something and the second refuses, what the first wrote is still there. A
before-hook decides; it does not do.

**An event is the opposite arrangement from a hook.** A hook runs inside
another module's call and may refuse it; a subscriber runs afterwards and cannot
refuse anything, because by the time it runs the write is committed and its
caller has been answered. A rule that must stop a write is a hook; work that
must not make the write wait is a subscriber.

Events go into an outbox in the workspace's own database, not down a wire as
they are raised. A slow subscriber cannot make the write slow, a failed one is
asked again with its reason written on the row, and a workspace's takeout
carries what it still owes. After five tries an event is set aside rather than
retried for ever, and `event::set_aside` is where somebody looks for why
something never happened. An event nobody subscribed to is marked dealt with
rather than left waiting: whether anybody cares is not the business of the
module that raised it, and the alternative would make adding a subscriber a
change to the module that publishes.

**Delivery is recorded per subscriber, and a subscriber runs only where its
module was granted.** Two subscribers on one event are independent: one of them
failing does not stop the other and does not cause the one that succeeded to be
asked again. It used to — delivery was recorded per event — so a receipt with a
ledger posting and a mail on it, sent while the mail server was down, posted to
the ledger five times. And a subscriber belongs to a module, so a workspace that
did not buy that module does not run it, the same way it cannot call its
actions.

**An event for a read-only module waits.** Its subscriber is not asked and no
attempt is spent; the other subscribers have theirs. The event stays in the
outbox and is looked at again every fifteen minutes, so it is delivered once the
module is open. If the module is switched off instead, the event ends as any
event of a module the workspace does not have.

**What the books are owed goes through the platform's own event**,
`books.entry_due` (`xlarge_platform::books`, spec 079). A module that moves
something of value — a delivery's cost, a receipt's worth — writes it with
`books::statement()` inside its own transaction, and the module that keeps the
books subscribes to it. Named after the module that raised it, the event would
make the ledger depend on every module that moves goods, and a workspace
granted the ledger would have to be granted them all; named by the platform,
neither side names the other. An entry carries its amount, the VAT inside it
and, where it has one, a part inside the net (`$books_other`, spec 130: a
payroll's social security beside its tax in the VAT); a posting profile line
names `gross`, `net`, `vat`, `other` or `remainder` (the net less the other).
Of a supplier return in another currency the `other` is what its goods took off
the stock, and `gain` and `loss` are the two sides of what is left: the
difference between the rate the goods came in at and the rate of the IADE.

One thing is **not** true and is measured rather than remembered:
`event::publish` writes its row in its own statement, so a process that dies
between a write and its event loses the event. A module that cannot afford that
puts `event::statement()` inside its own `Handle::guarded` body, and
`an_event_published_beside_a_write_is_not_inside_it` says on every run which of
the two the product has. The statement binds `$script_depth` as well as the
name and the payload; the caller binds it from `event::script_depth()`, so a
write a script caused does not look like a person's.

**A seed is not a migration, and `seed()` holds both halves.** What is inside `seed::once` is starting data, written once ever and then the workspace's own. What is beside it — a module's `jobs::ensure` — is a declaration, and the server calls `seed` again at every boot for every module the workspace has, so a job that is retimed or added in a later build reaches a workspace that already exists. Whatever you put outside the once must therefore be safe to run again.

**A seed is not a migration.** A schema is the truth and is applied again
whenever its version moves; starting data is written once and then belongs to
the workspace. `seed::once` records that it happened in the workspace's own
database, so a person who deletes a default unit deleted it on purpose and does
not get it back the next time the module is granted — and a restored workspace
carries its own answer rather than a fresh set of defaults on top of the rows
somebody asked to have back. Every module exposes
`pub async fn seed(&Handle) -> Result<Option<usize>>`, a no-op where there is
nothing to sow, because the server asks every module in the build and a reader
should not have to wonder whether one was forgotten.

`src/platform/tests/extension_points.rs` measures the one thing the schema point
was expected to be blocked on, and it is not: a field, an index and an event one
module adds to another's table all survive the owner's `DEFINE TABLE OVERWRITE`,
and the neighbour's rule goes on refusing.

**`docs/examples/module-hello` uses all ten**, with a test that asks each one to
take effect rather than checking that it is declared. It is a workspace member
so it compiles and its tests run, and nothing depends on it so it is in neither
build — read it before writing a module that reaches into another one.

An enterprise module may only add. If a vertical needs a change inside a
community module, the change is made in the community module, where everyone
gets it (ADR 0005).

## What the platform gives a module

A module never builds any of these, and a module that does is a module doing the
platform's work in a place only it benefits from. Everything here is reached
from the `Ctx` an action receives; the context is the tenant, the person, the
tenant's database and the tenant's files, and nothing in it can name another
tenant.

| What | Where | What it does for you |
|---|---|---|
| The request context | `ctx` | The tenant and the person, together. It cannot be built without both, so there is no call with an unknown caller. |
| The database | `ctx.handle()` | Already pointed at this tenant's own database. There is no other one to name. |
| Whose a row is | `company.rs` | Every table of a build is one of three (spec 189): it carries the company (`TAGGED`), it hangs from a record that does (`REACHED_THROUGH`: the table, its link, where that leads), or the whole workspace shares it for a reason written beside its name (`workspace_tables.rs` in the server crate). `every_table_is_a_company_s_or_the_workspace_s_on_purpose` reads the schema a workspace really has and fails for a table that is none of them. A query on a table that hangs from another names the parent's company itself (`equipment.company`, with the binds of `company::bound`) and stays on the editor connection: a company session does not see the other company's parent, reads its company as empty and takes the row for the first company's. |
| Files | `ctx.files()` | Put bytes, get bytes, delete. A folder or a bucket; a module never learns which. `files::attach` records what a file is and what it belongs to. A file belongs to the company of the company-tagged record it is about, or else to the company its uploader works in, and a person narrowed to other companies neither lists, reads nor removes it (spec 189, `docs/invariants.md`). A caller that decides a file's company and the permission its readers need, as a scheduled report's run does, names both to `files::attach_walled`, which writes them with the row. What an upload is recorded as, who reads a file and whether the list of files is open are the product's to answer, not a module's (ADR 0031, spec 012): the door asks it before `files.attach`, `files.get` and `files.list` run, whoever called them. |
| Permission | automatic | Checked in `Registry::call` from the permission on the action. A handler never checks a role. |
| Entitlement | automatic | A module nobody granted cannot be called at all — every path, including an approved request's effect and the module's own alert rules. No row means denied. |
| Audit | automatic | Every write leaves a hash-linked entry. A handler that wants the before-image calls `ctx.remember(&row)` on its way past. One exception: a pass that changed nothing may say so with `registry::unchanged(answer)`, and then no entry is written — the handler states it, the registry never works it out, and a handler that claims it while also remembering a row is contradicted, recorded and shouted at. |
| Read policy | `[[read_policies]]` in `module.toml` | Fields of a read's answer a role does not see: the reads, the answer's keys, `hidden_from = ["staff"]`. The registry masks them wherever the read is asked from — a screen, the API, an agent, an export — and a read that showed them to somebody allowed is in the chain when it is the one named `recorded_on` (a record's card, with its `kind` and `id`) or a file taken away; a list is not, and what the chain keeps is that they were shown, never what they were (spec 023). The partners' tax number is the first. |
| Erasure | `[[personal]]` and `[[keeps]]` in `module.toml` | One path for a person's data, in the platform (spec 030). A module names each table of its own that holds a person and the fields that are theirs: `[[personal]] table = "partner", fields = [...]`. For a table added after version 1, set `since_schema` to the first module schema version that defines it. Erasure checks the workspace’s applied version when a table is absent and stops if the table should exist. Tables still present after a module is switched off remain subject to erasure. Erased, a field that must hold text becomes `Erased #n`, the erasure's number, and an optional one is emptied; nothing else on the row is touched, and a row with a `version` moves by one. `of = "<link field>"` says the fields go when the person that link names is erased (a sample request's contact goes with its customer); `kept_from = "<day or instant>"` gives the table a retention period, which each workspace sets in years and the monthly job reads; `erased_by = "<action>"` names a table erased another way (an account, spec 014). `legal_years = <n>` says the law keeps the rows that long (a health file 15 years after its person left, a consent to commercial messages 3 years after it ended): erasing their person leaves them as they are, a request naming one is refused until its years from `kept_from` have passed (and always where it has none), and the monthly job asks for it once they have. `[[keeps]] table, link, day` says rows of yours keep another module's person while they are kept: the monthly job counts that person's years from the last of them (an invoice keeps its customer). `since_schema` on it means the same as on `[[personal]]`: a table that should be there and is not stops the job, so nobody is erased because a reason to keep them could not be read. Every field an action marks `personal` must be named by a `[[personal]]` of its module, and every declaration must hold against the schema, or the build fails (`every_personal_declaration_holds`). An owner asks from the record's screen, a second person decides through `approval`, and the run, the log and the files are the platform's: a module writes no erasure code. A record of yours the law keeps keeps its own copy (an issued invoice's customer, a result's analyst), because erasure clears the person, not the copies. |
| Reports in words | `[[reportable]]` in `module.toml` | The sources `report.run` may read (spec 148, part D). One block per source: `name`, `table`, the field a period applies to (`date`), and `[[reportable.fields]]` with each field's `kind` (`text`, `number`, `money`, `date`, `datetime`, `bool`, `enum`, `ref:<table>`) and which of `filter`, `group`, `sum`, `count`, `sort`, `show` it allows. A field reached through a link names its `path` (`invoice.partner`) and is read through it, so a payment can be grouped by its customer. A `path` with no dot names another column of the same table, which the field is then read from: a payment's `amount` reads `held`, what it still holds after its refunds. Nothing undeclared is reachable: the server builds the query from these names with bound values only, and a source's fields are checked against the schema and against `[[personal]]` when the build is read (`every_reportable_declaration_holds`). A field is personal exactly when `[[personal]]` names it; a read policy keeps one from a role. A source answers the reader's companies only: a table with no company of its own that hangs from a company's record names that path in `company.rs` (`THROUGH`), and `company_reads_walks` fails until it does. |
| Automation rules | `[[automation]]` in `module.toml` | The tables an automation rule may name (spec 178). One block per table, saying one way a record's company is told: `company`, the field that holds it or the path through the parent (`company_ref`, `invoice.company`); `shared`, why every company sees every record; or `about`, for a record that names another. `[automation.writes]` names the fields a rule may change and the action that owns each (`stage = "crm.move"`): the rule's write is that action's call, as the rule's author, with its approvals, and it is sent `id`, `version` and the field. A read, an action that asks to be confirmed and one in `[gates]` stop the boot. Anything undeclared is closed to rules, and `rule_tables.rs` walks every declaration against the schema and the company wall. |
| Numbers | `series` | Invoice numbers and sample codes, with a prefix, a reset policy and a preview. Take the number in the document write. Use the document’s local year or month, or the workspace’s issue day for a document issued now. Each period continues its own count. When upgrading a series that accepts earlier dates, use `series::resume` with the printed numbers in its scope under `series::hold` before the take. |
| Scheduled work | `jobs` | A job is one of your own actions on a schedule, run by whichever server is free, with a lock nobody has to clear. `jobs::ensure` is a **declaration**, re-applied like a schema: the action, its input and its timing are brought up to what this build says, while the workspace keeps when the job is next due, how many times it has run and whether somebody switched it off. A module declares its jobs in `seed()` but **outside** `seed::once`, and the server applies them when the module is granted and again at every boot, for every module that workspace has been given. |
| Telling somebody | `notify` | A code and its parameters, to a person or to a role. It reaches a browser without being asked for. |
| Mail to somebody outside | `outgoing::queue` | A mail to a customer goes through the workspace's outbox (spec 076): its `kind` (a code of your dictionary, shown on Sent mail), what it is `about` (`sample:<id>@<revision>`), the address, the words, and `for_whom` (`partner:<id>`) when it is for a person, so erasing them clears the address and the words; a module erasing in its own sweep calls `outgoing::forget_person(handle, "<table>:<id>")` for the same. The same kind about the same thing to the same address is queued once; `draft = true` leaves it for a person on Sent mail. The worker sends it within the workspace's limits, tries again when the mail server is down and holds back an address that cannot receive; From, Reply-To and the mail server are the platform's. A file that is one of your screens' printed pages is `outgoing::made_file(surface, about, language)`, drawn when the mail goes. Words for a mail come from your own dictionary, `i18n::say_from(crate::dictionary, …)`: the shell's has none of your codes. A person's own code goes at once (`mail_server::send_later`), never through the outbox. |
| A conversation on a record | `type = "Conversation"` | People talk on one of your records (spec 077): two `[[reads]]`, `talk.on` (key `talk`, `page_size = 20`) and `talk.about` (key `talk_about`), each `about = "id"` and `with = { kind = "<your table>" }`, and a `Conversation` component with `rows = "/talk"`, `around = "/talk_about"`, `kind`, `called` (the path to what the screen calls the record) and `screen` (this very screen, which a notice about it opens). Whoever may read the record's history reads and writes it; the kind must be one your writes are about (`SUBJECTS`). The screen follows the conversation, so a message appears for everybody with the record open. It goes in the takeout with your records; nothing of it is yours to keep. |
| A link to one file | `shared::sign` | A link that opens one of your screens' printed pages about one record, for a while, without signing in (spec 076): `/api/v1/shared/<token>`, signed by the server, kept as a digest with the person it is for. `shared::revoke(handle, surface, about)` takes back every link to it when what it opens is withdrawn; erasing the person takes theirs back. |
| Alert rules | `notify` | A rule is a row: a query and a code. A customer can add one without a release. |
| Paging | `page` | `Page` in, `Listing` out, by cursor. |
| A test's workspace | `compose` | A test builds the modules it exercises and no others (spec 207 step 1.5): `compose(&handle, &[part!(xlarge_module_x), …])` applies every part's schema in order, then every part's `extends.surql`, the order the server keeps. A module you only `uses` is not built for you: your schema links to its tables as optional and you ask `Ctx::workspace_has` before reaching one, so a test that does not exercise it leaves it out, and a test that does composes it on purpose. A core test never composes a sector's module except to exercise it. |
| A second pair of eyes | `approval` | Work that waits for somebody else's yes asks (`approval::ask`, or `approval::requests_in` to write the request in the same transaction as your document) under a subject, and the effect that runs once it is approved is declared beside it (`EffectDef`). Its `stopped` is what your module lets go of when the request is refused or withdrawn instead, in the same transaction: a document that waited is a draft again. Never read the request to find that out. Your own "take it back" action ends the request in the write that moves the document, for whoever may change it (`[[taken_back]]`). The request waits in the company of the record it is `about`, or else the asker's; work about a shared record that lands in one company says which (`approval::ask_in`). Who decides, in order, and from which amount, is the workspace's: a module sows its default with `approval::ensure_default_policy`, and the owner sets the tiers on the platform's own screen (`approvals.tiers`, spec 009) — one per subject, transition and amount, removed for good when they go. A subject nobody set a tier for is blocked, not free. A write that acts on many records at once — its `ids` — is gated with no code of yours: declare its work as an `EffectDef` under `approval::BULK` (`platform.bulk`, spec 133), and where the owner gave that subject a tier the registry asks rather than runs it. |
| Naming a request | `[[approval_labels]]` | Give the waiting writes in `actions`, a single-record read in `reads`, and its wire `fields` in display order. Optional `money = ["net", "currency"]` shows both together. The platform passes the request’s `about` as `id` through the registry as the viewer, including for a write gated as itself. A missing declaration or denied read leaves the requester’s name. The database finds requester and subject matches first. Description search uses at most 100 source reads per answer, including the labels of direct hits. Clients follow up to ten empty pages before offering to continue. |
| A row of another list | `input = "record"` | A dropdown filled from a list action (`from`), storing one field of the row (`value`) and showing another (`show`). It is one page of that list, so a long one gets a box beside it that asks the action again with `query`: **a list a picker reads answers `query`**, narrowing to rows whose shown field — and whatever else a person would type — contains it, folded on both sides with `fn::fold_key` (`page.searched()`, `page.query_binds()`). The server's forms test asks every picker in the build for a piece of its first row and for something no row holds. A picker of dictionary codes (`option_prefix`) is a fixed list and has no box. When the workspace has the module but a person's list read is refused, a single choice that takes a code, key, SKU, email or IBAN accepts typed text. An ID picker whose action also accepts a typed code declares `accepts_code = true`. The action checks it as usual. For internal identifiers and multiple choices, the door omits the enclosing form or wizard, including its dialog button, even for an optional field or a nested line. Other forms and the list remain available. A standalone form without a usable choice is refused. A detail keeps its values and loses only editors that need an unreadable identifier. |
| Formulas | `formula` | A workspace's expression over decimals: which names it needs, and its value, exact to 28 places, every failure named (ADR 0020). Its checked `add`, `subtract`, `multiply` and `divide` are what a module converting an amount uses instead of the operators, which panic. |
| Identifiers | `ids::new_id` | Sortable, unique, and safe to show. |
| Files out | `report` | The same table as CSV, as a spreadsheet, or as a printed page. Your screen's own columns; nothing to write per module. A document — a quote, an invoice — prints what it says about itself above its lines and what it comes to under them: the screen's query answers `printed = { heading, closing }` beside its `rows`, each a list of `{ label, value }`, the label a dictionary code printed in the reader's words (spec 013). A printed page is A4 unless the download asks `paper=roll`, an 80 mm roll whose height grows with what it holds (spec 088). |
| Words | `i18n` | Your dictionary, merged with everybody's, chosen by the reader. |
| Help | `help` | Your articles, searched in the reader's language and shown in the bubble to whoever may use one of the screens each names; on the screen they are about, they come first (spec 036). |
| A picture | `Image` | A component that shows the attachment a record holds: `src` is a path into what the screen read, to one attachment id or a list of them, never an id written into the screen. The browser fetches each through the files route with the session it has, so a picture nobody may read is not shown; a `file` field is how one arrives. |
| An amount of money | `input = "money"` | Use this for amounts on forms and in detail edits. When either mark could separate thousands, the web client asks which amount the person meant before sending it. Unit prices, rates, percentages and quantities use `input = "decimal"` so the local decimal mark can introduce three fractional digits. |
| A whole count from a box | `input = "number"` | The box sends what was typed, as text (`"30"`), because a browser's number is a float; an agent sends `30`. Read it with `wire::whole`, or `wire::mentioned_whole` in an update, which take either and refuse anything else on the field rather than read it as nought. A decimal is `input = "decimal"`, sent as text and read as `Decimal` (rule 6); a field a person may type with a comma or empty again reads it with `wire::mentioned_decimal`, which takes `41.5`, `"41,5"` and `"1.234,5"` and clears the field on an emptied box. |
| A file from a person | `input = "file"` | A box that takes a file. The bytes go up as they are chosen and what the form sends is the attachment's id; the field says `retention` — how long it is kept — because that is a decision, not a default. While one is on its way the form cannot be submitted, so a box that shows a file is never refused for being empty. |
| A box a password manager fills | `autofill = "one-time-code"` | A `Field` says what it holds, so Apple Passwords and every manager like it can fill it: `username` (the address somebody signs in with), `current-password`, `new-password`, or `one-time-code` (an authenticator's code, or one sent by e-mail). The client draws it as the box's `autocomplete`, and a code is typed with digits. Each goes only on the input it fits, a password on `password` and a code on `text` or `number`, and the catalog refuses the rest. Every box carries its `field` as its `name`. The platform's sign-in, password and second-step screens use it; a product's own sign-in screen should too. |
| A box the assistant drafts | `draft = true` | A `text` or `note` `Field` in a form offers **Draft with the assistant** (spec 095): what the person typed in the box is the ask, and the box is filled with the workspace's model's first version, for them to read and change before they save. The server answers only whoever may send the form the box is in, writes nothing, and says so when the workspace has no model. The catalog refuses it on any other input. Offer it where a person writes prose for somebody else to read: a complaint, a fault, a letter. |
| Sent without a name | `<module>.<verb>_unnamed` | An action whose name ends in `_unnamed` (`registry::UNNAMED`, spec 129) is kept nowhere as anybody's: the door writes no account into the request's trace and keeps no address, retry key or traffic for it; the chain names nobody and keeps neither its input nor its answer. Its handler must write no account either, and answer only that it came. A suggestion without a name and a survey's answer are the two. To recognise somebody without being able to say who (that one account answered one survey), keep `Handle::keyed_digest(label, text)`, an HMAC under the server's secret, never a plain digest anybody holding the database could try every account against. |
| A question a record asks | `label_params`, `options_at` | A `Field`'s label takes values from what the screen read, as a button's does (`label_params = { text = "/survey/slots/0/text" }` beside a code whose words are `{text}`), and a `choice` reads its options from there too (`options_at = "/survey/slots/0/options"`), shown as they are after an empty one. A form of a record's own questions is a box of each kind for each place, shown by `when` (spec 129, a survey's). |
| A form of boxes from a read | `boxes = "/<read key>"` | A `Form` may take its boxes from what the screen read: the read answers one row per box, `{ name, label, input, example, checks }`, and the client draws a `Field` for each and sends what it holds under `name`. Set `boxes_field` to send these values together as an array under that field name, in the order read. Static fields keep their own names. The path names the key a `[[reads]]` entry (or the screen `[query]`) lands under, so the boxes are there when the screen arrives. The catalog refuses a path no read of that screen fills, or a component that is not a form. |
| A box a code is read into | `scan = true` | A `text` `Field` that takes a code (a batch, a product at a counter) offers **Read with the camera** where the device has one (spec 131): the browser's own barcode reader, or the one compiled into the client where it has none or names one that never answers, its WebAssembly from this server. The code read fills the box as if it had been typed and submits nothing; no picture leaves the device. The catalog refuses it on any other input. |
| The owner's note and look | the platform's | The owner's note on a module (`module_note`, spec 131) is put at the top of every screen of that module by the door, for whom it is for; and while the owner looks without changing (a mark on their session), the registry refuses every write but `auth.change_again` and the door draws none, nor a button to a screen that is only a form. A module writes nothing for either. |
| A screen about one thing | `[query] about` | A screen can be opened **about** a record: a table row leads to it by sending its id, and the query names the field it arrives as (`about = "job"`). That one field and nothing else, so a caller cannot put fields of their own into an action. A `[[reads]]` entry may add constants its action is always asked with, `with = { kind = "sample" }`: never something the caller chose. |
| A document in its reader's language | `[query] language = true` | A file of the screen is asked for in the language it is printed in, as `language` (spec 133): a document whose own words (`document_words`, the platform's) or layout the workspace keeps for each language. The screen itself is asked without it. |
| Search in a list | `search = true` | A table bound to the screen's own list, or to one of its `[[reads]]`, gets a box above it. What is typed asks the same action again, with the same input and `query`, on the server, and "more" goes on inside the search (spec 008). The action must answer `query`, the way a picker's list does. A form with `filters = "<table id>"` narrows the same way with what its fields hold, instead of sending anything: the audit log's filters are one. The palette asks the same lists (`shell.search`): every menu screen whose own list has a box, as the person asking, three rows each, each opening the table's `row_action` about that row, or the list itself narrowed to what was typed. So a list in the menu with a box is also found from anywhere, with nothing more to write. |
| Where a write leads | `next = { screen, about }` | A write may choose its destination from the saved record. If it returns an array of rows, the first row carries `next` for the whole write. Without it the form follows its usual `after`. |
| A row that points elsewhere | `row_opens` | A table whose rows lead to different screens, as notices do, names the action that says where (`row_opens = "notify.open"`) instead of a `row_action`. A click sends the row's id; the action answers with `next = { screen, about }`, and the client opens that. An answer may also carry `said = { code, params }`, a sentence the client shows once above the next screen: "3 marked as read". |
| A screen read for a period | `period = "this_month"` | A screen can be read **for a period** (spec 038): the preset it opens on, one of `xlarge_catalog::period::ALL`. The door works the period out on the workspace's own today — a preset it was opened with (`period`), or two days (`from`, `to`) — and hands it to the query and every read as `period` (its preset, its first and last days, and the days of the period of the same length before), and keeps it at `/_period` for the screen's own choice: a `Form` whose `submit` is the screen itself, with boxes whose `default` is a path (`"/_period/preset"`), and `row = true` to stand them side by side. An action reads it with `clock::Period::handed`, which works it out again whoever sent it, and a figure's change against the period before is `Period::change`. A download of the screen is for the period on display. A fill hung in a period screen's slot is read for the same period; `order = 10` says where it stands among the others in its slot. |
| A record's history | `SUBJECTS` and `audit.history` | Every write's chain entry names the record it was about, by the `SubjectDef`s your `actions.rs` declares: the action, the kind of record, and the field of its answer (or its input) that holds the id. A screen shows the history with a `[[reads]]` of `audit.history`, `about = "id"` and `with = { kind = "<kind>" }`; anybody who may read your module may read it. A write left out of `SUBJECTS` is still in the chain, and in no record's history. The history and the record's talk stay in its company: the kind's table is company-tagged, or reached through a tagged record (`REACHED_THROUGH` in `company.rs`, a kind named apart from its table in `NAMED`), or listed as shared on purpose in `company_reads_walks`, which fails for a kind that is none of them. |
| A value corrected where it is read | `Detail` `update` and a row's `edit` | A record's screen has no Edit button: a value is corrected by clicking it (spec 009). The `Detail` names the action (`update = "<key>.update"`), and each row that may be corrected says with which box, `edit = { input = "text" }` — the keys a form's `Field` takes (`checks`, `options`, a picker's `from`, `show` and `value`), checked the same way. `edit.field` is what your action calls the value where the row shows another field: a department shown by `department_name` is sent as `department`, and the box starts from the record's `department`. Enter or leaving the box sends `{id, version, <field>}` with the record's own id and version, and the screen is read again; Escape sends nothing, and neither does a value left as it was. Answer with the record's new `version`: a person who types on while the save is on its way goes on from it, and a colleague's change in between is still told. A refusal is said under the box, and one on the field `version` offers the record as it is now, so your stale refusal names `version` (rule 5). Somebody your update's permission refuses is sent the detail without `update` and without the boxes, and reads plain values. A list's cells are never corrected in place. |
| Settings reserved to the owner | `owner_only = true` | On a form or button the door omits the control for anyone without their own workspace administration authority. On an editable detail it keeps the values and removes the editors. The action must still check `ctx.administers_workspace()`. |
| What a record screen offers | `when`, `unless`, `version` | A component with `when = "/<key>/<field>"` is drawn while that value is set, `unless` while it is not: leaving is offered to somebody who is here, coming back to somebody who has left. A form or a button that changes the record says where the screen holds the version it read, `version = "/<key>/version"`, and sends it with the record's id (rule 5). A row whose `row_action` leads to a screen the reader may not open is sent to them without it, and is not clickable. |

**A list that searches a large table answers from an index, not a scan**
(spec 165). Give each searched field a full-text index with the module's own
analyzer (`TOKENIZERS blank, class FILTERS lowercase, ascii, edgengram(1, 64)`)
and ask it with `field @@ $query`; `CONTAINS` over a folded field reads every
row, and the palette asks every list at once. A word, or the start of one, is
enough: a fragment from the middle of a word need not match. `partners`,
`products`, `lab_samples` and `invoice` are the worked examples. A field
reached through a link cannot be indexed, so a list searches what it stores
itself; the linked record is found on its owner's list.

**A number, a date or an amount the server writes is formatted by `cldr`**
(spec 210, Design 5): `cldr::number`, `cldr::date` (short or long, in the
time zone you pass) and `cldr::amount`, each given the reader's language as a
BCP 47 tag and formatted from CLDR's data through ICU4X; a tag CLDR does not
know reads as `en`. **An amount's currency comes from the money's ISO code,
never from the language**: a lira amount read in German still says TRY, a
euro amount read in Turkish still says €. You pass the currency's places
from the currency module (JPY 0, TRY 2), and the amount is written to them.
The web client keeps the browser's `Intl`. Mail, PDFs and CSV do not call it
yet; wiring them is later work.

Two things follow from that list. A module's own code is the rules of its
subject and nothing else; and anything above that a module needs and the
platform lacks is a gap in the platform, to be raised rather than worked around.

## Answers the first three modules had to find out

A contributor was asked to build a module from `CONTRIBUTING.md`, this file and
the template alone, and to write down every moment they had to open something
else. They got about forty per cent of the way. These are the answers, checked
against the code rather than reasoned out; each names the file that proves it,
so a reader can go and see.

**Uniqueness, and what the caller is told.** A tenant is a database, so "unique
inside a workspace" is one plain unique index: `DEFINE INDEX OVERWRITE <name> ON
<table> FIELDS <field> UNIQUE`. No tenant column in the key and no predicate to
forget — the previous system wrote `(org_id, lower(code))` on two dozen tables,
and a database per tenant removes the first half. It does not remove the second:
the index reads the value as it was stored, so a code that is the same code
whatever case it was typed in is folded **in the schema**, with
`VALUE string::uppercase(string::trim($value))`, not in the action — a second
write path arriving later cannot fold it differently. `departments` is the
worked example. "At most one active row of a kind" is the same unique index over
a computed field that is `NONE` while the row is not active, because SurrealDB
has no partial index but a unique one skips `NONE` (ADR 0014, idiom 10);
`uom.base_key` is that one.

**The refusals the platform already answers for.** When the database refuses a
write, the platform turns it into a code before your handler sees it. The whole
list is one function, `from_database_text` in `src/platform/src/error.rs`:

| Code | What said no | Carries |
|---|---|---|
| `db.invalid_value` | a field's `ASSERT`, including `record::exists` | the field |
| `db.readonly` | a field marked `READONLY` | the field |
| `db.duplicate` | a `UNIQUE` index | `params.index`, and **no field** |
| `db.busy` | two writers meeting, or an index replaced under a write (`db.conflict` inside the platform); `Handle::guarded` already tried again for three seconds, and six times at least when each try is slow. A body that sets `attempts` stops at that number | — |
| `db.not_permitted`, `db.unexpected` | ours to answer for, not the caller's | — |

They all have words in the platform's dictionary, and every module's dictionary
merges on top — so never copy one into your own: a code defined twice answers
`i18n.duplicate_code`. A `TYPE` refusing a value is **not** `db.invalid_value`;
SurrealDB words that refusal differently and it falls through to a 500. Write
the rule a caller should see as an `ASSERT`, not as the type alone.

**Throwing a code from the schema.** `{"code":"<key>.<name>","field":"<field>"}`
and nothing after it, and `AppError::new(code).on_field(f).with(k, v)` builds the
same object from Rust. **Every parameter is a string**: a thrown object with a
number in it fails to parse, the code is lost, and a refusal becomes a 500.
Write `{"depth":"3"}`. From Rust there is nothing to remember — `with` calls
`to_string`. In a dictionary a parameter is `{name}`, and a name with no value
is drawn on the screen as written, so the dictionary line and the call that
builds the error are written in the same sitting.

**Text a person typed goes through `fn::json_text` first.** A refusal that
quotes a place, a batch or a code is only JSON while that text is escaped: a
place named `A"B` ends the object early, this product cannot read the refusal
back, and the commonest refusal in a warehouse arrives as a 500 with nothing
for the person to act on — measured on 3.2.4, and found by the phase-2 audit.
So write `'"place":"' + fn::json_text($after.location.code) + '"'`, never the
bare value. A literal this file wrote needs nothing.

**A parameter naming a closed set carries its dictionary key, not the column's
value.** `'equipment.state.' + $after.state`, the way `tenant.surql` writes
`'identity.role.' + $after.needs_role`. Otherwise a Turkish sentence reads "İş
**new** durumundan **done** durumuna geçemez", with two English column values
in the middle of it and in different words from the dropdown the person just
used.

**What the dictionary tests read.**
`every_label_a_screen_shows_has_words_in_every_language` takes the `label` and
`shell.group.<code>` of every nav entry, every key called `title` or `label` at
any depth in every `surfaces/*.toml`, and every `example` written as a code.
An example that is words is a code, `<module>.example.<field>`, with words in
every dictionary: `every_example_in_words_is_in_the_readers_language` refuses
one written out, which a Turkish form showed in English until spec 007. A code,
a date or a number, `BAL-01`, reads the same in every language and is written
as it is.
`every_code_the_product_can_answer_with_has_words_in_every_language` reads the
source the way an auditor would: every `AppError::*` whose code is a literal in
a `.rs` under `src/`, and every `"code":"…"` in a `.surql`. Both ask every
language in `xlarge_platform::i18n::LANGUAGES` — the platform's list, the
shipped entries of `src/platform/languages.toml`, not the
one your `module.toml` declares. So an error code with no words fails `just
test`, in a file no crate compiles as readily as in one it does.

**A query body holds only words this repository wrote.** Every value a caller
sends travels as a bound parameter. A handle cannot name another workspace, but
a query *body* can: one batch may carry `USE DB`, and the server signs in on the
namespace. `cargo test -p xlarge-platform --test it tenant_boundary::` measures that
danger on every run and refuses the shapes that would exploit it. It accepts a
string literal; a `format!` whose holes are all UPPER_CASE constants or names
already vouched for; and a local handed over whole whose `let` binds literals
above it. Nothing else — an unfamiliar shape is a failure, not a pass.

**Both doors are scanned**: the driver's `.query(`, and `Handle::guarded`, which
takes a body your module wrote and wraps it in a transaction. The contract sends
you to `guarded` whenever an event has to go in with the write that caused it,
so that is the door most modules will use.

A name is vouched for **in the file it was vouched for in**, and it is compared
whole. A list of bare names vouches for a name rather than for a value: `name`
was on that list because `db.rs` builds a database name that `TenantId::parse`
has already refused anything odd in, which made every local called `name`
anywhere in the product free — and `http.rs` takes the surface name off the URL
path into a `&str` called `name`.

A list with alternative `WHERE` clauses writes each arm as a literal, and where
a condition is chosen at runtime it is a `&'static str`, so a `String` built
from a request cannot be one and the compiler says so rather than a scan.
`page::Source` is written that way throughout. Where a name still has to be
vouched for, it goes in `src/platform/tests/tenant_boundary.rs` with its file
and its reason. That file is the one platform file a module author edits, and
the pull request says why. It is a red test, never a compiler error: `just
check` and `just lint` do not run it.

**A lookup for each row copies the row's field first** (spec 138).
`(SELECT … WHERE thread = $parent.id)` reads the whole table it looks in, for
every row, index or not: SurrealDB 3.3.4 plans it as a table scan, and forty
rows over twenty thousand took 340 ms where a plain parameter took under 2.
Write `{ LET $v = $this.id; (SELECT … WHERE thread = $v) }`, whose last
expression is its value. No `RETURN` in the block: inside a `WHERE`, a
`RETURN` leaves the whole statement, and the query answers the block's value
instead of its rows. `cargo test -p xlarge-platform --test it parent_lookups::`
refuses both, in `.rs` and `.surql` files alike.

**A list in a condition is worked out before the query.**
`WHERE id IN $ids.map(|$id| type::record('employees', $id))` works the whole
list out again for every row it reads: 3,000 ids over 3,000 rows took 2.4
seconds on SurrealDB 4.1.5, and 13 ms with the list in a `LET` first. Write
`LET $cards = $ids.map(…); SELECT … WHERE id IN $cards`, and mind three things:
the `LET` is a statement, so the answer is `take(1)`; `.check()` before it keeps
an id the database refuses an error, where the query alone would find nothing;
and a plain list may be read by an index, so say `ORDER BY` where the order of
the rows matters.
`cargo test -p xlarge-platform --test it source::a_list_in_a_condition` refuses
a closure over a parameter beside `IN`, `INSIDE` or `CONTAINS`, in `.rs` and
`.surql` files alike.

**`group` is two fields.** `[[extends.nav]].group` is the menu heading your
screen hangs under; the top-level `group` is how the module is filed. The menu
has the previous panel's seven groups, in its order and its colours (spec 007,
ADR 0028), and each has words already: from the platform's dictionary, but
`laboratory`'s from the laboratory vertical's, merged through the kind registry
(`OwnKind::dictionary`, spec 207 step 2.1). The laboratory lives in
`xlarge-lims` since step 2.5, so a community build has no words for that
heading and no core module may hang an entry under it. The colours and the
order are still the server's (`GROUPS` in `src/apps/server/src/shell.rs`): a
nav entry has no field for a colour, so a vertical cannot declare its group's
yet.

| Group | Colour | What sits there |
|---|---|---|
| `daily_work` | blue | what a person does every day |
| `laboratory` | teal | the laboratory's own settings and records |
| `quality` | rose | quality work |
| `commercial` | indigo | customers, products, stock, selling and buying |
| `organisation` | purple | people and how they are organised |
| `system` | info | the workspace's settings and its data coming in |
| `account` | slate | the person's own |

`order` arranges entries inside one group. Any other code opens a new heading,
after these and in slate, and the words are yours, in `en.toml`, `tr.toml`
and `de.toml`, or the build fails.

**Every entry has an icon.** `icon = "test-tube"`, one of the catalog's
(`xlarge_catalog::icon::ALL`), which the client draws
(`src/apps/web/src/icons.tsx`). `just module check` refuses an entry with no
icon, or with one the client cannot draw. An icon is named by what it shows, not
by what it is for.

**A kind's home screens are declared on their entries.** `home = true` puts the
screen on the shell's short list (spec 153): today and every home screen the
person may open, in `order`. A menu with no home screen has no short list and
the general tour. `tour = "<key>"` on a home entry adds that step to the tour,
pointing at the screen; the key needs words in every language, like a label.
The shell names no kind's screens itself (spec 207 step 1.3); the laboratory's
(`lab_samples.list` with its tour step, `lab_results.list`, `lab_results.mine`)
are declared in `xlarge-lims` since step 2.5.

**How a screen looks is the client's, what it means is yours** (ADR 0028). A
column holding a state names a tone for each value that matters,
`tones = { received = "info", rejected = "danger" }`, and the client draws a
badge; a value with no tone is written plainly. `below` puts a second, quieter
field under a value. A range is `format = "range"` with `until`. Several values
in one cell are `format = "list"`, joined with commas, each read as a word when
the column has an `enum_prefix`. A telephone number is `format = "tel"`, a call,
or `format = "whatsapp"`, a chat at `wa.me` for a number in international form
(`+905320000009`); a value that is not a number stays text. A web address is
`format = "link"`, opened in a new tab; only an `https://` address becomes a
link, anything else stays text. A value corrected in place shows its link
beside the box. Nothing in a surface names a colour.

**An instant is not a day.** `created_at` and `updated_at` are instants, and the
database stamps them — `DEFAULT time::now()`, `VALUE time::now()` — so no code
path can forget one. An instant is absolute and carries no zone, which is why
the database may stamp it. An instant your own Rust decides comes from
`Clock::now()`, never `Utc::now()`. A *day* is rule 15's business and always
`LocalDay`.

**Only `handle.now()` stamps `journal_entry.created_at`.** Each writer reads
the clock once per transaction attempt and shares that instant across both
ledgers. Imports and duplicates get a fresh stamp too. For editor writes the
closed-month guard checks the grant at the later of that stamp and the newest
stamp in the same company, ledger and journal. Writers can commit out of order
while a grant holds, and a clock step back cannot reopen an expired grant once
the journal has moved on. Record sessions use the database's own time.

**What the macro expects.** `modules_in_this_build!` needs each crate to expose
`manifest()`, `SCHEMA`, `SURFACES` of any length, `dictionary(&str)`,
`migrate(&Handle)`, `seed(&Handle)`, `actions::definitions()` and
`hooks::definitions()` and `events::definitions()`. Keep the names; add screens or
languages by growing `SURFACES` and `dictionary`, never by adding a function the
server has to call. `actions` in `module.toml` must be exactly what
`definitions()` returns — a test in every module says so, which is why that one
cannot drift.

**Schema versions.** A workspace reads `schema.surql` again **whenever the
file changes**, and so does `extends.surql`, so a normal upgrade needs no
number. This used to hang on raising `schema_version`, and nobody ever had:
`products` changed its schema three times and `stock` several at version 1, so
every workspace older than a change ran the rule it replaced. Every definition
is `OVERWRITE`, so re-applying a file changes nothing a person or a rule relies
on — rows, additions from other modules and sequence counts survive, measured
by `applying_every_schema_again_keeps_rows_extensions_and_counters`. The one
exception is `DEFINE SEQUENCE IF NOT EXISTS`, because redefining a sequence
restarts it. The second is everything below a `-- recompute` line: it is not a
definition, and it is not applied to a workspace being created — it is what a
workspace that already carried this module does about rows written under a rule
this file has just replaced.

**Every schema change raises `schema_version`.** Blue-green deployment needs
the number to move with the file (approved 2026-12-05): a binary rolled
back on purpose applies its own, older text at the same number, and only a
raised number says never go back past this. A change to `schema.surql` or
`extends.surql` raises the module `schema_version` by one, and
`src/platform/tests/schema_versions.rs` refuses a file whose hash moved while
its number did not. `just schema-versions` writes the table it compares with;
after a refusal, raise the number in `module.toml` and run it. The table also covers the three schemas applied outside `src/modules` ("platform", "identity" and the signing app's "qualified"), whose number is a named `SCHEMA_VERSION` beside the text.

**A schema change only adds.** A change may add a field (optional or with a
default), a new table or a new index. Removing, renaming or tightening a
field, a type or a rule waits for the release after: the expand-and-contract
rule, so an older and a newer build can run side by side over one workspace.

**A field added to a table that already has rows.** SurrealDB writes a
`DEFAULT` when a row is created and never after, and an `UPDATE` of a row
that lacks a typed field is refused (3.3.5, measured): a workspace from bce99de
lost every customer from `partners.list`, which filters on a `relation` its
rows did not have. So the schema step fills them (`xlarge_platform::schema`,
its `defaults`). Before a file is sent it notes each field with a `DEFAULT`
that old rows of an existing table lack — a field new to the table, or one
whose type refuses `NONE` — and once the definitions are in it gives those
rows the default, once. It moves `version` where the table's event demands
it, lifts `READONLY` and lets the table's other typed fields be `NONE` for
the length of the fill, and leaves a row its own guard refuses as it was,
logging the count and the code. A field already defined as `option<…>` is not
touched: its `NONE` may be somebody's choice. The decisions are kept in
`_default_filled`, so a large table is read once and a fill stopped half way
is finished at the next boot. A field the file writes itself in an
`UPDATE … SET` is left to the file, whose value often comes from another
field; the file's statements on rows run after the fill. A field the module's
own code assigns after the schema, finding old rows by `field = NONE` (a
row's company taken from what it is about), is named to
`schema::apply_leaving` and left to that code. So, adding a field:

- give a field whose type refuses `NONE` a `DEFAULT`, or write its backfill
  below `-- recompute`;
- on a table whose guard keeps old rows as they were (a sealed entry, an
  append-only log, a final state), let the default through the guard — compare
  `($before.company ?? type::record('company', 'the'))`, as
  `ticket_message_is_kept` does — or read the field as `field ?? <default>`
  everywhere and name it in `KEPT` in
  `src/apps/server/src/main_walks/old_rows.rs`, with the reason.

That walk is the guard. It applies the bce99de schema, writes a row in every
table that build had, runs this build's boot, and fails on an old row that
lacks a field with a default, saying which of the two to write.

Every `decimal` column gets one rule more than the file says: its value stays
below 10^15, either way from nought, because a sum past a decimal's range ends
the database process on SurrealDB 3.3.5 (`surql::decimals_bounded`). Redefining
the field does not change an old row. An upgrade therefore reads the stored
columns, never computed ones, and logs each value already outside the bound;
the value is left intact. A total that could read one must refuse it by name
before any arithmetic, as `invoice.total` does with `invoice.amount_too_large`.
A total that multiplies two columns inside a `math::sum` needs a write rule of
its own too.

`schema_version` has two jobs. A workspace at a higher number than a binary
knows is never touched by that binary. And every change to `schema.surql` or
`extends.surql` raises it, checked by `src/platform/tests/schema_versions.rs`
and written by `just schema-versions`, so an older build started by accident
cannot re-apply its own text.

**A new dependency** goes in `[workspace.dependencies]` at the root with its
version, then `foo = { workspace = true }` in your module — one version of
anything across the product. That root line is the one edit outside your folder
besides the two, and the pull request says in a sentence why the crate is
needed.

**Trying it locally.**

```bash
XLARGE_DB=mem:// just dev     # the server, on a database that dies with it
just web                      # the client, on http://127.0.0.1:1420
```

Nothing is granted by hand. An in-memory database is empty at every boot, so the
server makes what it needs on the way up: the `dev` workspace — of the build's
first own kind, and of no kind in the community build, which brings none
since the laboratory left (spec 207 step 2.5) — every schema, every community
module, yours among them, and one owner account,
`dev@localhost`. `XLARGE_DEV_PASSWORD` chooses the password; without it the
server draws one and writes it to its own log. Leave `XLARGE_DB` out and `just
dev` talks to a real SurrealDB, the one `just db` starts on `127.0.0.1:8001`
(`just db stop` stops it), where a workspace made before your module existed
does not have it. The first `just db` draws that database's password and keeps
it, with the address, in `.env`, which git ignores and the database recipes
read: any web page open on your machine can reach a database on `127.0.0.1`,
so it never runs on a password somebody else knows. `just tenant create --tenant dev` grants every
community module this build carries and is safe to run twice — except a
vertical's own, which come with `--vertical <its kind>` in a build that carries
it; a kind of business
(`--vertical cafe`, spec 081) is given its own modules and what they depend on
instead. In the product, the owner switches modules on the Modules screen; the
one module at a time form for an operator is
`cargo run --bin xlarge-server -- admin entitlement grant --tenant dev --module <key>`.
An installed `OwnKind` may name modules of any edition. Boot checks each name
against this build. On a server of your own the grant records `kind:<key>`.
A hosted plan or free list still decides which modules the workspace gets.
A module a kind or bundle in `src/verticals/presets` should bring goes in that
list, and off `coming.toml` if it was waiting there. A vertical's module goes
in no core list: the vertical declares its own bundles, and its modules for a
core bundle of the same key, as `[[bundle]]` in its `vertical.toml`, which the
kind registry hands the server (`OwnKind::bundles`, spec 207 step 2.2).

**A customer's portal is its own door.** A permission `<module>.portal` is for
a customer following a link and nobody else, and a portal session holds that
and nothing else but the shell's own description (`permission::allows_for`,
which the registry and the menu both ask). A permission on the account, and a
delegation while it holds, are read the same way. A module that shows a customer
something gives that action a `.portal` permission and reads only the
customer the session names (`ctx.principal().portal`); `customer_portal` is the
first.

**A read open to anybody** (spec 032, ADR 0032). A permission
`<module>.public` opens a read to anybody, with no session: a product's
opening hours, its list of shops. It must be a read — the registry refuses a
write that carries it (`registry.public_write`), so the server does not
start. The action runs as a stranger (`ctx.principal().is_stranger()`, named
`public` in the log), never as the system, and is told nothing about who
asked. The door counts a stranger's calls by address and answers
`door.slow_down` above the product's `stranger_calls` (600 a quarter of an
hour unless it says otherwise). A product that answers its own action route
calls `xlarge_door::http::answer_a_stranger` for the same answer.

**A guest at a table** (spec 032, ADR 0032). A product lets somebody with no
account in by checking what they bring — a table's code — in a door action of
its own, then opens them a pass to one record with
`identity::open_guest_pass(handle, record, lasts)`: as long as the product
says, never more than twelve hours. A permission `<module>.guest` is for a
pass and nobody else, the owner included, and a pass calls that and what is
open to anybody, nothing more. The action is handed the pass's record as
`input.record` by the platform; a request that names another one is refused
(`guest.not_yours`), so the action reads `record` and never another field for
it. Rows a guest writes say `ctx.actor()`, which is `guest:<pass>@<record>`:
never a name the guest typed. Closing the record ends its passes
(`identity::end_guest_passes`). The door counts a pass's calls by the pass,
not by address, against the product's `guest_calls` (300 a quarter of an
hour); a product that answers its own action route calls
`xlarge_door::http::count_a_guest` before the registry.

**Something worth guessing is counted before it is checked** (spec 080, ADR
0010). A door action that checks what a caller brings — a table's code, a
customer's decision code, a link — counts the attempt first
(`xlarge_platform::door::attempt`, which turns the caller away past twenty a
quarter of an hour) and takes a right one back (`door::came_in`). Reading the
count before a slow check and writing it after let a burst of two hundred
through untouched. A product that checks a person's second answer itself
counts a wrong one against the account's lock with
`identity::count_failure`. `door::is_shut` and `turned_away` remain for the
products that call them, and do not hold under a burst.

**A record somebody follows** (spec 032, ADR 0032). A module names the records
that may be followed as they change, in its `module.toml`:

```toml
[[follows]]
table = "table_session"
reads = ["live.table", "live.table_mine"]
changed_by = [{ table = "table_line", link = "session" }]
```

`reads` are the read actions that read one such record; a follower is
checked by calling the one they name, as them, with `{ id, record }` (the id
and the whole `table:id`), so the module's own rule for reading it is the rule
for following it. `changed_by` are the tables whose rows change it, each by a
`record<…>` link to it; the record's own row changes it too. Every name is a
plain word. The door then serves `GET /api/v1/follow?record=&read=` (with a
session, or `&ticket=` from `notify.ticket` or, for a guest,
`notify.guest_ticket`): an event stream that says `changed` with the record's
name and nothing of it, every time one of those tables is written for it,
until the follower's authority ends. A screen about one record says
`follows = true` beside its `about` and `query`; the web client then follows
it and reads the screen again when told, keeping what was being typed. A
screen about the one record a module always has, such as the crisis
centre's board, says `subject = "the"` as well (spec 126): opened from the
menu, about nothing, it is opened on that record, so it can be followed; a
job of the module rewrites the record when what it shows has changed.

**What a person may lend an agent** (spec 033, ADR 0013, ADR 0033). A
module names sets of actions a person may lend the assistant of their own
rights, in its `module.toml`:

```toml
[[lends]]
name = "sales.drafting_quotes"
summary = "Draft quotes: find customers, products and prices, start a quote and add its lines"
actions = ["partners.list", "products.list", "sales.price_of", "sales.create_quote", "sales.add_line"]
rate = 60   # calls an hour
days = 30   # how long a lending of it holds
```

The name is the module's own (`<module>.<word>`); every action is in the
build and of the module or one it `depends_on`; none is a stranger's, a
guest's or a portal's. An action that asks to be confirmed may be named: the
agent proposes it and the person takes it. The registry refuses an agent
outside its set (`agent.not_lent`), at every call once the lending is taken
back or ended, and over its calls this hour. A set's words are
`agents.rights.<name>` in the module's dictionary. Review a set when the
module's actions grow: a set that quietly becomes the whole surface undoes
ADR 0013.

**A write that calls another write.** Any call may be behind an approval, so a
success is not always a write that was made. `calling().call(..)` and
`once::call` are the safe way: when the call leaves an approval request, the
write whose handler made it waits for that request too, at any depth, and the
handler does nothing about it. A handler that goes on by itself after such a
call says so with `dispatch`, and only then is its own outcome its own:

```rust
let did = calling().dispatch(&ctx, "sales.create_quote", input).await?;
if let Some(request) = did.approval {
    // Nothing of the quote is stored yet. This write goes on without it.
}
```

Whoever counts what was done (a job, an import, a runner) uses `dispatch` and
counts `approval` as waiting. A call made in a context of its own
(`Ctx::for_one_call`, or a task of its own) is not the caller's to wait for.

**Who asked for a write.** An approved write runs as the person who gave the
last yes. `ctx.asked_by()` returns the other accounts involved, once each,
first asker first. For a direct write it is empty. To keep checking separate
from entering, record the actor as well as the accounts that asked.

```rust
let me = &ctx.principal().user;
let entered = [vec![me.clone()], ctx.asked_by()].concat(); // none of these may check it
```

The registry resolves the list before guards run. The handler, hooks, audit
entry and recovery of an unfinished write use that list. A decision that runs
a module effect passes it as `$asked_by`, an array of `app_user` records.
`$asker` is still the direct requester. If A asks, B's agent proposes the
decision and C approves, the effect gets A and B. A gated action executed
after the decision has its own call and entry. Nested writes inherit the
accounts, including those behind proposals, import starts and loads.

A rule runs as its author and carries the accounts behind its setup and
the triggering write. A workspace script carries its version's writers,
approval and subscription accounts plus the trigger. An event stores the
raising write's accounts, including its human actor, outside the payload.
A subscriber sees this origin even if one of those people drains the queue.
Draining events or passing over waiting rules adds nobody. Pressing
`jobs.run_now` adds the caller to that run. A timer adds nobody.

A website visit without a session carries only a public visitor label.
The waiting card names the known accounts behind the request. The person
who triggered it and everyone who requested or approved a preceding
approval must stand aside, including through lent authority. Keep these
accounts separate from setup authors through events and retries.
A rule or script author may decide another person's trigger. Without an
external trigger the rule author or script setup account stands behind it.
A fresh direct asker always needs somebody else. Accepting one's own
agent proposal or loading an import one started alone counts as a direct
request, even if another person leaves later. Proposals and import
jobs carry the same approval participants as an approved write. In a
company of two, if an operator asks and the owner approves, a second
request for a manager can still be approved by that owner. The owner is
running the approved write and nobody else qualifies. This exception
does not let one person sign two steps of the same request. An initiator or earlier
participant may take a step only if no independent choice leaves enough
people for every remaining role. Each person can sign once. A loan
uses both the delegate and the lender. Refuse a request before queuing
it if the company cannot fill all the steps. An account limited to other
apps cannot decide or lend authority for this action. Platform actions
like starting an import remain available under the same app limits as
at the door. Each imported row still needs access to its own app. Only active,
unlocked accounts count. An invitation alone does not qualify. Being away does not
remove authority. The initiator's card names the alternatives or explains
the exception, which the step and decision history record as well.

Only a yes needs a plan for the remaining signatures. Anyone who could
take any open role on its own can reject the request now. Within the
company, the requester, the person who triggered the request and earlier
signers can open the pending card and stop the request, even as staff or
after losing app access. This right cannot be lent. If a departure makes approval impossible,
the card names the role to assign to another person in the company.

Rules and script subscriptions saved before version 120 have no record
of who requested their setup. Keep any known author and trigger accounts
and show the missing history as unknown. Older machine and script requests
with no stored people also show unknown. An unattended timer with no
account behind it is an automatic request. Never infer a requester from
the queue runner, payload or current owner.
Portal and guest events carry a customer or guest label. Never copy a
pass or portal subject into the card. Document details still come from
the module read under the viewer’s permissions.

Script, portal, guest and machine identities remain audit actors. Modules
get no separate indication of a non-account asker. Only platform records
supply these lists. The workspace-wide audit reader has the same access
as before. Deleted accounts retain their ids and display as deleted.

At upgrade, waiting requests and imports keep their direct asker and recover earlier accounts only from surviving links within the company. Old events have no origin.
Rules and script subscriptions created before the upgrade have no record of who requested them.

Use `approval::outcomes(ctx.handle(), &ids)` to read the requests your
module raised. One query follows further approvals, with a budget of 200
distinct ids including follow-ups. Only the requested ids appear in the map.
A missing, inaccessible, cyclic or incomplete chain has no entry. Treat an
absent entry as unknown.

- `Waiting` means a decision is still outstanding.
- `Rejected` means a person said no.
- `Ran { record }` names the record if its id was saved. An older row or
  an effect that supplied no id gives `None`.
- `Refused { code }` carries the reason the approved write failed.
- `ExecutionUnknown` means a person approved the write and no result is
  recorded. It may still be running, or the server may have stopped before
  or after the write. Check what happened before attempting it again.

For pending inputs under one subject, `approval::waiting_under_with_company`
adds the company to the id and input available through `approval::waiting_under`.
Both reads and each link in an outcome chain respect the calling module,
the person's access and the inbox's company rule. A write gated as itself
is visible only in the current company. A guest or stranger sees no requests.

Say in your `actions.rs`, beside `SUBJECTS`, whose managers each gated write
asks: `COMPANIES`, a `registry::WriteCompanies`. Only a write that changes
the record its `id` names, takes it by no other name, and has a line in
`SUBJECTS`, needs none.

- `records`: the write hangs on another record. Give the action, the field
  that holds the parent's id and the parent's kind:
  `("project.log_hours", "task|id", "project_task")`, with both names where
  the field has an alias. The company is found by the platform's one rule, so
  a parent with no company of its own needs one line in `REACHED_THROUGH` in
  `company.rs`. A field left empty is the current company.
- `lookups`: the module has to read the parent itself, because a code or a
  second field names it. Write a `registry::WriteCompany`, name only the
  fields the lookup needs, and reuse the write's own read of the account,
  shelf or other source. A record named by its number is found here. Return
  `None` only for the current company, and where
  `registry::tells_companies_apart` says that the workspace has one.
- `current`: the write makes something new that hangs on nothing, or changes
  what every company shares. The asker's current company is asked.

`every_gated_write_says_which_company_is_asked` names a write that says
nothing, and one that also reads its record from a field `COMPANIES` does not
say. It cannot see that a field takes a number as well as an id: give such a
write a row in `a_request_waits_in_its_records_company_by_every_name`.
An unknown or inaccessible source must fail before the request is queued.
A field named `company` has no special meaning. On leads and visits it
holds the name a person typed. The mail action `mail.set_reply_to`
explicitly declares that field as the workspace company. Stock movements
follow their internal shelf. A draft transfer needs two internal shelves
in the same company.

The request transaction checks that the chosen workspace company still
exists. At approval the registry resolves the destination again before
running the write's guards, hooks or handler. A different destination
gives `approvals.write_company_changed`, including on older requests.
An undeclared write runs with the approver's own company memberships.
The module must check the company of each record it uses. Approval
does not protect a record whose module omits that check.

**What the card of a prepared write shows** (ADR 0033). The person reads the
write's own fields before they press. Where one of them is an id, or a figure
the action works out was left out, the module names a read that answers the
same input with what a person would check:

```toml
[[reviews]]
action = "sales.add_line"     # a write of this module
reads = "sales.line_price"    # a read of this module, given the write's input

[[reviews.fields]]
field = "unitPrice"           # the write's field the card shows it as
from = "unitPrice"            # the field of the read's answer
label = "sales.field.unit_price"
format = "decimal"            # optional: a price keeps every place it has
currency = "currency"         # optional: the answer's field with the currency
```

A field no read answers for is shown by a record's name when the build says it
holds one: `input = "record"` or `"records"` on the form's field, or a column
bound with `review_field` that has no `format` or names a `review_lookup`. The
field a write's subject is in counts too, unless a form says otherwise. Where no
form has the field and a person decides about the record in it (a merge, a link,
a move, a removal, an assignment), the module says so itself:

```toml
[records]
"partners.merge" = ["id", "other"]     # a write of this module: its fields
"sales.set_team_members" = ["members"] # a list of ids; `rows.field` for a row's
```

Any other field is shown exactly as it will be stored. When the whole of it is
the id of a record this person can read a name of, that name stands beside the
value, under `records` in the preview, and never in its place. A card has no
press when a declared field holds a record nobody can name
(`agents.card_unnamed`), and also when a field that nothing describes does. A
field that a form describes as words keeps its press: the id is what is stored.

An input is spelled as the browser sends it (`streetNumber`). A field given in
the screen file's spelling (`street_number`) is put right before the card is
drawn. One with an underscore that no form has is marked on the card, which then
has no press (`agents.card_unknown_field`). The registry does not know what each
action reads, so another misspelled field is shown and not refused.

The read runs as the person, with their role and company. Its answer goes to
the card alone: the model is not told it and the write's input does not change.
What the person may read is shown in full, also a field named in `personal`;
a field a read policy hides from their role is not, and then the card has no
press. When the read refuses, the card says so and has no press.

The whole answer is what the person approved, not only the fields named here.
A press works it out again and is refused with `agents.review_moved` when
anything in it differs, so the answer holds nothing that changes by itself, such
as the time. The action holds itself to it as well, with the values it is about
to write, so that nothing moves in between:

```rust
xlarge_platform::review::agree("sales.add_line", &shown)?;
```

`shown` serialises as the read's answer does. Outside a press the call does
nothing. `every_reviewed_action_has_a_proof_that_it_holds_to_its_card` lists
the actions with an entry; a new one adds its own proof there.

Every module also has a generated set, `<module>.agent_writes` (spec 211),
which a module does not declare and may not name for itself: every write of
the module that a person makes (none open to a stranger, a guest or a portal,
none of `platform.admin`), made once every action is in, so a new write is in
it without anybody listing it. It is what a connector's scope
`xl.write.<module>` lends, 120 calls an hour for thirty days; a module with no
such write has no set and no scope. The in-app assistant is not offered it.
The person's role still decides: the set lends nothing their role refuses.
A gated write stays in the set: an agent's call of it is kept as a proposal,
never run (below).

**What only a person may run: the `gate`** (spec 211 §3, ADR 0035). Every
action has an approval class, `Gate::None`, `Money`, `Legal` or `Outgoing`.
A module names its gated writes in a `[gates]` table of its `module.toml`:

```toml
[gates]
money = ["invoice.issue", "invoice.record_payment"]
outgoing = ["invoice.send"]
```

An action the table does not name is `Gate::None`; one with `confirm: true`
is gated all the same. The class is declared beside the module's action list
rather than as a field of `ActionDef`: about two thousand `ActionDef`
literals exist and none has a default, and the class is the module's to say.
The registry reads the table once every action is in (`Registry::gate_actions`)
and answers `Registry::gate(name)` and `Registry::is_gated(def)`. A name that
is no registered action, a read, another module's write (the platform's own
manifest names the platform's), a write marked `script_safe`, or one named
twice stops the boot; a class misspelt in the table fails to parse. So a typo
can never ungate anything.

A gated action is never script-safe. **For an agent, a gated action is a
proposal** (spec 211 §3, `xlarge_platform::proposal`): any principal of kind
`agent`, one on this machine holding its person's whole authority and no
lending (`xlarge user agent-token`) as much as one under a lending. The call spends one of the lending's calls, if it holds one,
runs nothing of the action (no guard, no
hook, no handler), keeps the action, its input and the agent's one-line reason
(the `agentReason` argument, taken out of the input) in a `proposal` row
with its chain entry, and answers
`{"status":"waiting_for_approval","proposal":"<id>"}`. A connector is offered
the action, its description saying it drafts and a person approves. A person
holding the action's own permission, in the company it was proposed in,
decides it from their own session with `agents.proposal_approve` or
`agents.proposal_reject` (`{"proposal":"<id>"}`), with the second step the
action would ask for when run directly; an agent, an API key or a script is
refused (`identity.person_only`), and the person the agent acts for may
approve their own agent's proposal. Approved, the action runs through the
registry as the approver, its guards, hooks and chain entry included, and the
approval's entry names the proposal's entry and the proposer. A proposal
waits seven days, then reads `expired` and can no longer be approved.
`agents.proposals` lists what this person could approve now, with what the
action would be called with as the agent sent it: the recipient, the words,
the amount (secrets stay hidden). Read by an agent, the list hides the
action's personal fields as the chain does. The in-app
assistant shows a gated write as waiting for the person, who runs it from
their own session. A person's own session runs a gated action as before.
The boot test, `gate_walks::every_money_legal_and_outgoing_write_is_gated` in
the server, fails and names each one when a write of `bank`, `payment`,
`invoice`, `edocument`, `einvoice`, `esign` or `payroll`, or a write that
sends mail, SMS or WhatsApp out of the workspace (its `SENDERS` list), is
`Gate::None`, or when a gated action is script-safe. A new module whose writes
move money, bind in law or leave the workspace lists them in `[gates]`, and
a new sender goes on that list too, a new write elsewhere that pays, posts or
spends credits on its `PAYERS` list. A write whose name says it deletes
(`delete`, `erase`, `purge`, `destroy`) must be gated too. A vertical's
build holds the same rule in its own boot test.

A list can miss one, so what an agent's write *does* decides as well. The code that posts to the ledger (`accounting`'s journal and
its adjustments), spends credits (`partners::credits::spend`), charges or
refunds a card (`payment`), queues a mail that is not a draft
(`outgoing::queue`), sends an SMS or a social post (a WhatsApp reply is a
person's own already), or
puts a page, listing, post, posting, forum, partner or reference on the
public site calls `xlarge_platform::gate::reached(Gate::…)` on the line
before it does. Under an agent's write that line refuses with
`agent.needs_the_person`, before anything of it happened, whatever the
action is called and whether or not `[gates]` names it; for anybody else it
says nothing. An automation rule a write sets off is its author's standing
word and runs as after anybody's write. Saving a rule (`automation.put`) or
turning one back on (`automation.set`) is in the platform's `[gates]
outgoing`, so an agent's rule is a proposal and every rule is a person's word.
A module that adds such a line of its
own calls `reached` there. `gate_walks::every_write_an_agent_calls_is_a_proposal_or_moves_nothing`
calls every write of the build as an agent and finds nothing posted, paid,
spent, sent or published.

**Actions a person may ask for in words** (ADR 0051). Add one optional
`[[spoken]]` table per action in `module.toml`. For example,

```toml
# turkish-on-purpose: the example needs a phrase in each supported language.
[[spoken]]
action = "partners.get"
screen = "partners.partner"
phrases = { en = ["open customer {id}"], tr = ["{id} müşterisini aç"], de = ["Kunden {id} öffnen"] }
fields = { id = "record:partners.list" }
```

Use an existing screen and the module's own action. Gated actions, actions
requiring confirmation or renewed sign-in, and writes without `script_safe`
stop the build. The list grants no rights.

Give each language in `i18n::LANGUAGES` at least one phrase and use no
other language. Each phrase needs words outside its placeholders. Each
`{name}` must occur at most once per phrase and refer to a declared input
field. Use every field at least once in each language. Two actions must be
distinguishable after Unicode composition, lowercasing and whitespace
normalisation. A placeholder takes one or more words. A whole sentence
must match at most one action (ADR 0051).

Use `fields = {}` for no inputs. Use `"text"` or `"record:module.list"`
for a field. The registry knows the fields submitted by forms, the
subject of a screen query and `query` for a searchable table. A field
that no screen sends to that action stops startup, including when no
inputs are known. A record source must be a read used as a paged screen
query without a subject, owned by this module or one in `depends_on`.
It must require no fresh sign-in. The person's permissions still apply.
Both the server and mounted products check the declarations at startup
and list them through `Registry::spoken()`.

The reader matches the whole sentence in the person's language. It accepts
up to 1,024 UTF-8 bytes, composes Unicode (NFC), lowercases using the
language's rules and collapses whitespace. Write each placeholder as a
separate word. It captures one or more words with their original spelling
and byte range. Distinct splits require clarification. A captured value
is never read as another instruction. Number and date fields remain
unsupported and fail declaration checks.

`shell.ask` accepts `text` from a signed-in person. A read opens the
declared screen. For a record, the door pages the declared list as that
person and compares whole names (or titles), including Turkish apostrophe
suffixes. Return an `id` and a `name` or `title` per row, and a `code` to
distinguish namesakes. Only visible rows count. Record lookups share a
750 ms budget per sentence. If a list cannot be read in time, the palette
asks for clarification and discards partial results. A list that may grow
past a few thousand rows answers by whole name from an index (below). It offers up to
five choices and counts the rest. Missing names are identified by their
range in the current input. No typed text goes into a screen address.
A write offers only its empty screen and creates no proposal. A person
without permission gets the same answer as for an unknown sentence.

**A list that answers by whole name: `answers_by_name`.** Reading every page
of a large list takes longer than the sentence's budget. Name the module's
own paged list at the top of `module.toml`, above the tables:

```toml
answers_by_name = ["partners.list"]
```

The door then sends such a list `named`, the whole name in the sentence, and
reads only the rows that may have it. A list not named here is paged as
before. An action that is not one of the module's paged lists stops startup
with `registry.named_not_list`. To answer `named`:

- keep a key beside the name and index it:
  `DEFINE FIELD OVERWRITE name_key ON <table> TYPE string DEFAULT '' VALUE
  fn::name_key(name);` and `DEFINE INDEX OVERWRITE <table>_name_key ON <table>
  FIELDS name_key;`. The default lets the platform give older rows their key.
- take `named` as an optional input. Add `names::NAMED` to the list's own
  conditions and `names::named_binds` to its binds, so the caller's rights,
  the company wall and what the list leaves out stay the list's.

One key may cover different names, and a name Unicode can spell in two ways
is answered whatever was asked. The caller compares the names, as the door
does. Do not call `fn::name_key` in a condition: SurrealDB 4.1.4 then reads
the whole table instead of the index.

**What an outside agent is never shown: `special`** (spec 211 §6, KVKK
art. 6). A `[[personal]]` entry may mark its fields a special category of
personal data:

```toml
[[personal]]
table = "ohs_incident"
fields = ["hurt_employee", "hurt_other", "injury"]
of = "hurt_employee"
special = "health"
```

The set is closed: `health`, `biometric` or `criminal`
(`xlarge_platform::special::Special`). Any other value stops the boot with
`module.special_unknown`, naming the module, the table, the value and the
known ones, so a typo can never leave a health field unmarked. The registry
keeps the marked fields (`Registry::declare_special`), and a connector's
answer (`connector::shown_to_the_agent`) shows each of them, at any depth and
however it is spelled, as `[masked]` at every level the owner may choose,
"whole" included, whatever it holds, nothing included. A field is shown only
once its category is open (`special::is_open`), which needs all three of: the
owner opened the category for connectors by a chained act carrying the art. 6
text, the person's role may read it, and the connector's consent screen named
it. That path is not built: the art. 6 text waits for the lawyer, so every
category is closed today, and on the hosted service (`XLARGE_PLANS=on` or a
free list) it stays closed whatever the owner's act says. The in-app
assistant and a person's own session are not affected by the mark.

A read that answers amounts nobody marked personal, such as a payroll run's
salaries, names them for outside agents in the module's `[agent]` table:

```toml
[agent.masked_outside]
"payroll.run" = ["gross", "net", "total_pay"]
```

A connector at the owner's masked level (the default) sees each of them as
`[masked]`; at "whole" it sees them. The in-app assistant and a person's own
session see them as before. An action that is not this module's, or not an
action, stops the boot (`Registry::mask_outside`).

**A write sent twice lands once** (spec 032, ADR 0032). Any write may carry
an `Idempotency-Key` header; the same key from the same caller within a day is
answered `{ "id": <what the first call wrote>, "repeated": true }` and writes
nothing, so a write that answers with a record should answer with its `id`.
The same key for another action is refused (`once.other_action`), and one
sent again while the first still runs is told `once.in_flight`. A product that
answers its own action route calls `xlarge_platform::once::call` with the
header (`xlarge_door::http::retry_key`) instead of `registry.call`. Nothing
of the request is kept, so a key sent again for the same action with another
body is taken for a repeat: **a client draws a new key of at least 128 random
bits for every new intent** (an order, a line, a payment noted) and sends the
same key only when it sends the same thing again.

What became of a write stands beside its answer, in `x-xl-outcome`: `done`,
`waiting` (an approval is asked for and nothing is written), `approved`,
`refused` or `unknown` (the approval was given, and nobody knows whether the
write behind it was done), and `; repeat` after it on a repeat. A module may give its answer
fields of those names; no client takes them for this. A client that sent a key
and finds no such header does not know what became of the write: it sends the
same key again to ask.

**An error may leave the outcome open.** `db.outcome_unknown` and
`db.unreachable` from a write say that the connection broke, not that nothing
was written (`AppError::outcome_is_unknown`). Code that takes something back
when a write fails (a claim, a place in a day's allowance, goods off a shelf)
asks this first and takes nothing back then: it looks for what it wrote, or
leaves the claim. Taking it back does the same thing twice.

## The rules a module must satisfy

1. **Rules live in the schema.** If the database can refuse it, the database
   refuses it. Application code that checks something the schema could have
   checked is a second code path waiting to be forgotten, which is exactly how
   the previous system lost invariants (the private legacy gaps notes, section 3.1).
2. **Every rule has a test that tries to break it.** A test that only proves the
   happy path proves nothing about the rule.
3. **Nothing derivable is stored.** A total is computed from the ledger. The
   answer to a slow list is paging and an index, never a cached number.
4. **Lists page.** Every list action takes a cursor and a limit.
5. **Updates carry the version they read.** No silent overwrite.
6. **Money and quantity are decimal, never floating point,** and cross the wire
   as strings.
7. **The module speaks codes.** `{code, params, field}`, translated by the
   client from the module's own dictionary. No sentence in the code, no sentence
   in a `THROW`.
8. **A module may open a menu group of its own.** A nav entry names a `group`;
   if no other module uses that name, it is a new heading. The words for it go
   in the module's own dictionary under `shell.group.<name>` — dictionaries
   merge, so a module needs nothing from the shell to add a section to the menu.
   `every_label_a_screen_shows_has_words_in_every_language` refuses a group, a
   nav entry, a screen title or a column header with no words in any language.
   A label with no words is worse than an error code with none: it is on the
   screen every day rather than on a bad day, and the person who added the
   column is the last one who would notice.

9. **Screens are data.** A module ships surface definitions; it does not ship
   components. If a screen needs something the catalog lacks, the component is
   added to the catalog with a renderer test, for everyone. What a surface may
   hold is written beside the code, one doc comment each: the components and a
   button's `action`, `variant`, `icon`, `version`, `when` and `unless` in
   `src/catalog/src/surface.rs` and its `component` module, a field's inputs
   (`text`, `decimal`, `money`, `date`, `datetime`, `choice`, `flag`, a picker
   …) in the `input` module of `src/catalog/src/lib.rs`. To copy: `uom`'s
   surfaces for a list and a form, `pos`'s `sale.toml` for one record's screen
   with its lines and its buttons.
10. **A module reads and writes its own tables. It reaches another module's
    only through what that module publishes.**

    A module owns the tables its own `schema.surql` defines; the platform owns
    the tables in `src/platform/schema/` and its bookkeeping (`_schema_version`,
    `_seeded`). No statement a module writes may target another owner's table
    — in Rust, `schema.surql`, `extends.surql` or an approval effect alike —
    whether the table is named, built with `type::record('other', …)`, written
    `other:id`, or held in a variable. The reason is the owner's: if nobody can
    list who reads a table, nobody can safely change it.

    The owner publishes three kinds of thing instead:

    - **Actions**, through the registry, for anything done on a person's
      behalf.
    - **Lookups**, in a `published` module of its crate: read-only functions
      that turn what a person types — a SKU, a unit's code — into the id and the
      few fields another module needs. A caller depends on the owner's crate
      and imports nothing else from it. They run before the caller's write, and
      that is enough, because whatever must still be true at write time is
      checked in the write (below). A core module does not depend on a
      sector's crate (spec 207): it asks the sector's lookup by name through
      `xlarge_platform::lookup::ask("<module>.<lookup>", question)`, guarded by
      `Ctx::workspace_has` for a module it `uses`. The owner answers in its
      `lookups` module (`lookup::answer`), with its published type as JSON,
      and the build that carries the owner mounts that answer (`wire()`, once,
      as the community server mounted the laboratory's until spec 207 step
      2.5). A lookup nobody in the build answers is `None`.
    - **Fields**, listed under `[publishes] fields` in `module.toml`, which
      another module may read through a link. An entry naming a field the
      owner's schema does not define fails the owner's build, so renaming a
      published field breaks the owner, never a rule somewhere else.

    **A link** is how a module's rows point at another module's rows. A module
    may store one (`record<product>`, written with
    `type::record('product', $id)`), compare with it, require it to exist with
    `ASSERT record::exists($value)` (ADR 0014, idiom 11), and follow it to a
    field the owner publishes — further only while every hop is published. It
    may not follow an id it built itself, read a whole foreign row (`.*`), or
    `FETCH`.

    **An extension** is a field, index or event added to a table the module
    lists under `[extends] schema`, and its name starts with the module's key.
    Writing its own field on another module's row is the one write a module may
    make to a table it does not own, in exactly one shape:
    `UPDATE type::record('<table>', $id) SET <key>_… [, version += 1] [WHERE …]`.
    The owner's schema events run on that write; its hooks and audit do not, so
    a rule that protects the owner's row belongs in the owner's schema.

    **A module defines no database function**, and every name any file
    defines — table, field, index, event, sequence, function — is defined in
    exactly one file of the build. `DEFINE … OVERWRITE` replaces an existing
    definition without a word (measured), so without this one line anywhere
    could switch off another module's guard.

    **A rule that must hold at write time lives in the schema**: an `ASSERT`,
    or an event that reads through declared links (ADR 0014, idioms 11 and 12).
    A read inside the writing transaction does not stop a concurrent writer —
    SurrealDB notices two transactions writing one key, never one reading what
    the other wrote — so a rule that must hold while two people write at once
    either names the key both sides write, as the stock guard's `stock_on_hand`
    row does, or says why the order the two writes land in cannot matter.

    **An approval effect** uses only what the platform hands it — `$input`,
    `$about`, `$asker`, `$asked_by`, `$request_id`, `$decider`, `$today` — and its own `LET`s, and is
    bound to the one subject whose policy decides it. What runs when the request
    is refused or withdrawn (`stopped`) is handed the same names but
    `$asked_by`, and changes only a row still waiting on `$request_id`. A
    request asks only for its own module's work: its subject and action start
    with the same key.

    **`depends_on` is derived, not chosen.** It lists exactly the modules this
    one links to, extends, dereferences, whose crate it uses, and whose
    actions, events or screens it names; never the platform. The build migrates
    a module after everything it depends on, and there is no cycle. A module it
    reaches only where the workspace has it goes in `uses` instead (spec 081):
    sales quotes a test panel where the laboratory's methods are on, and is
    never granted with them. A module it uses may be one this build does not
    carry at all, a vertical's (spec 207 step 2.5: the laboratory's, in
    `xlarge-lims`); the core's tests leave its pickers, fills and articles to
    the vertical's build. Check the workspace as described below before
    reaching one. The door leaves off a form whose required picker reads a
    module the workspace does not have (an optional picker alone). A module is
    in one list or the other, never both.

    A wired port takes the caller's `Ctx`. For new work or a control, ask
    `ctx.workspace_has`. For what happened, ask `ctx.workspace_keeps_records`
    once per call. A module never installed has no tables and answers like an
    unwired port. A present module answers reads even when read-only. A module
    switched off keeps its records, including costs and payments. An unknown
    cost stays unknown. If a required write cannot be made correctly, refuse
    and name the module to switch on.

    `just module check` holds everything above except the paragraph on two
    writers, which is a judgement each rule's author writes down beside the
    rule and a reviewer reads — no scan can tell whether an argument about
    order is right. `src/platform/tests/module_boundary.rs` decodes every string
    literal in a module's sources, fills `format!` templates from the crate's
    constants, tokenizes the SurrealQL, and applies an allow-list of targets,
    with a corpus of every way round it found so far — by a design review, and
    by an attack on its first version that found twenty more. It does not read test code, the platform's own
    Rust, or runtime text such as alert rules, and says so at the top of the
    file. A plain name nobody's schema defines is not a finding: it reaches no
    module's table, and it is what English looks like in an action's summary.
11. **A screen is opened by `screen:<name>`, an action by its own name.** They
    are different namespaces because they answer different things: an action
    answers with data an agent can use, a screen answers with messages a client
    can draw. A third, `export:<screen>?shape=<shape>`, is a screen taken away
    as a file — `csv`, `xlsx`, `pdf`, or `label` for a label printer, one row
    to a sticker with a QR code of its first column — or `xml`, a file the
    screen's action writes itself and hands over as `printed.xml` with its
    `filename` (an invoice's UBL-TR, spec 020), or `file`, an uploaded file the
    action names as `printed.file`, read as the download route reads one (a
    document's, spec 021). A button naming one is a
    download; the browser asks `/api/v1/export/<screen>` with the session's
    token, in the reader's language, about the record the screen is about, so
    the file is the screen and there is no file-shaped copy of its rows. A
    printed page may be arranged by its document (spec 038): the answer's
    `printed.columns` names which of the screen's columns it prints and in
    what order, `printed.blocks` its parts in theirs (`lines`, `table`,
    `totals`, `text`, `signatures`, labels as dictionary codes), and
    `printed.watermark` a word across a page that is not the document
    itself; a spreadsheet keeps every column. The same route asked with
    `POST` and a JSON body (`shape`, `language`, `about`, `draft`) draws what
    a person has not saved yet — a layout's live preview — and the action is
    handed the `draft` and the reader's `language`; a draft may be about no
    record, and the action says what it draws then. A screen of several
    tables each reading a part of its query's answer (`rows =
    "/performance/analysts"`) is taken away as one spreadsheet with a sheet
    for each, named by its card's title, or one table at a time as CSV with
    `&table=<id>`. A
    reference to a screen or a shape nobody offers is a failing test.
12. **Every row of `docs/invariants.md` that names this module's tables and
    that this edition owes is either enforced here or listed as later work
    with the phase named.** Owed means its `v1` column says `yes` and it is not
    enterprise-only. A `deferred` row was put off with its module; the module
    that builds its tables moves it to `yes` and holds it, unless it also names
    another module's table — then it stays deferred, with a comment in the
    manifest naming the module it waits for (`CONTRIBUTING.md`).
    This is not kept by remembering. `module.toml` carries an `[invariants]`
    block — `legacy_tables`, `held`, `later`, `refuted`, `quantities` — and
    `just module check <key>` refuses a module that leaves a row out, a rule
    claimed as `held` with no test that tries to break it, or a refusal written
    as a phase rather than a reason. The check works from the whole legacy table
    list, so dropping a table from `legacy_tables` moves its rules to
    `docs/invariants-parked.md` or fails the build; it cannot make them
    disappear. A rule is not kept by being listed.

    The four questions the block answers, and how each is checked:

    - `legacy_tables` — the previous system's tables this module is the home of.
      An empty list is a real answer: a module the previous system never had
      owes nothing. It is measured rather than trusted, so a legacy table named
      after the module has to be accounted for even so.
    - `held` — enforced here, each with a test marked `// invariant <n>` that
      does the forbidden thing. A rule the platform already holds structurally,
      such as one workspace not seeing another's rows, may still be claimed here
      when this module writes its own test that tries to break it — two
      workspaces, this module's rows, this module's actions. What it may not be
      is claimed on the platform's evidence; a rule is held by whoever can show
      a test failing when it goes.
    - `later` — the phase that will hold it (`"P4"`), or the module it really
      belongs to (`"employees"`). The value is the phase or the module and
      nothing else; the reason goes in a comment above it. Name the module, not
      the domain: `employees` is a module of this phase, `hr` is a folder in the
      parked list that opens much later.
    - `refuted` — a reason, never a phase, for a rule this edition deliberately
      does not keep. "The legacy did X and this does Y, because …".

    A table is claimed by a module or parked in `docs/invariants-parked.md`,
    never both. Two places saying who owes a table's rules is one too many:
    drop the table from the module and the parked row still reads as covering
    it, so nothing is owed by anybody and no check notices.

13. **A number a module stores is a `decimal`, never a float, and it is
    declared.** In the schema `TYPE decimal`, in Rust `rust_decimal::Decimal`,
    on the wire a string. Every numeric column is listed in `quantities` as
    `table.column`, counters included — `every_number_a_module_stores_is_one_it_declared`
    reads the schema and refuses a number nobody listed, a listed column no
    schema has, and a `float` anywhere. Counters are listed too, because a list
    with exceptions is a list nobody keeps. A
    float cannot hold 0.1, so a hundred lines of it come to 9.999999999999998
    and an invoice is a cent out for a reason nobody can point at; no rounding
    recovers a digit that was never stored. `cargo test -p xlarge-platform
    --test it numbers::` refuses a float anywhere in the product and proves the
    database counts in base ten too — `math::sum` over a hundred tenths answers
    exactly ten, which matters because every stock figure and every invoice
    total is a sum the database does, not one Rust does.

    An amount that is money is `Money`, which carries its currency and refuses
    to be added to another one. An amount of something is `Quantity`, which
    carries its unit and refuses to be added across categories. Neither has a
    `+`: adding can fail, and an operator that can fail either hides the
    failure or panics, so they are `plus` and `minus` and they return a
    `Result`.

14. **A number that is made shorter names the rule that shortened it.**
    `Rounding::HalfUp`, `HalfEven`, `Down` or `Up` — bankers' rounding for a
    ledger that must not drift, half-up for a price a person reads, down for a
    quantity issued to work. There is no default and no bare `.round()`; the
    same test refuses one.

15. **A day belongs to the workspace, not to the server.** "Today", "this
    month", "past its due date" are questions about a calendar day, and a day
    begins where the tenant is. Ask `ctx.today()` for the day and `ctx.now()`
    for the instant — the workspace's timezone, on the clock the server was
    given — never `Utc::now().date_naive()`, and in a schema rule never
    `time::now()`: an action writes the day on the row and the rule compares
    days (ADR 0014, idiom 19). A
    server in Frankfurt counting a laboratory in Istanbul closes its month two
    hours early, and nobody notices until two figures are compared. A time
    a person typed (`2026-10-09T14:30`, from a date-and-time box) is read with
    `clock::instant(text, ctx.timezone())`, in the workspace's timezone and
    never the browser's; a list sorted by an instant pages with
    `SortKey::Time`. Taking the
    clock as a `Clock` is also what lets a test examine an expiry at one minute
    past midnight instead of waiting until tomorrow.

16. **A record is put away, not deleted.** Anything another module or a
    printed document could already point at — a partner named on an invoice, a
    department on last year's employee record — outlives the day somebody stops
    using it. The column is `archived TYPE bool DEFAULT false`, named after what
    the action does, so nobody inverts a flag in their head at every query. The
    actions are `<key>.archive` (`confirm: true`, because it takes the row out
    of every list) and `<key>.restore` (`confirm: false`, because asking twice
    before an undo is what makes people stop reading the question). An archive
    nobody can undo is a delete with extra steps. There is no delete action at
    all — not one that refuses, an absence — and a test names the ones that must
    not exist.

    A list takes `includeArchived` and leaves it off: a list is what a person
    can still choose. The archived row is not gone, and the list that asks for
    it still has it.

17. **An update writes only the fields the caller named.** A client that sends
    `{id, version, name}` gets its name changed and nothing else. Never write a
    whole record back from a payload: the previous system did, and an edit that
    did not repeat the description erased it (`docs/invariants.md` 505 and 509).

    Emptying a field needs a third answer, because serde reads an absent key and
    an explicit `null` as the same `None` — so a plain `Option` per field cannot
    tell "not mentioned" from "clear this", and whichever way the handler reads
    it, it is wrong for half its callers and silent about it. Declare the field
    one `Option` deeper and read it through `xlarge_platform::wire::mentioned`:
    outer `None` is untouched, `Some(None)` is cleared, `Some(Some(v))` is
    replaced. A blank string is nobody writing anything rather than a value that
    is empty, so it goes through `wire::tidy` and clears too — a column with two
    ways to be empty has two answers to "is this set?".

    The test is an update that leaves a field out and asserts the field is still
    there afterwards. The template ships it; keep it and add a case per field.

18. **An action that names one row reads it first.** `ctx.remember(&row)` with
    the row as it was, before the write. Without it the audit entry records what
    a field now is and never what it was, which is no use to the person asking
    how something came to be wrong. `<key>.get` is what every write uses and
    what a screen uses to open one.

19. **A field that is somebody's personal data is declared so, on every action
    that takes or answers it.** `ActionDef.personal` names it, and the registry
    then writes into the audit chain whether it was set, cleared, changed or
    left alone — never the value — and never hands it to another module's hook.
    The chain cannot be edited, so a value written there could never be erased
    when the person asks or leaves. Per action rather than one list for the
    build, because a phone is personal on an employee's card and a company's
    switchboard on a partner's. A module that holds personal data also refuses
    a key its write types do not know (`deny_unknown_fields`): ignored, a key
    is still in the caller's input, and the input is what the chain keeps.
    So an action reads its whole input into one type: an update's `Change`
    carries its own `id` and `version` rather than a second type reading them
    from the same input, which would refuse the other's keys. A name in
    `ActionDef.personal` and in `[[personal]] fields` is compared folded
    (`workPhone`, `work_phone` and `WORK-PHONE` are one name), so the wire's
    spelling and the column's both match. `employees` is the first; its tests
    show both.

## Done

A module is done when `just check`, `just test`, `just e2e` and
`just module check <key>` are green, the README lists every rule, and the
invariant rows for its tables are closed — held with a test, deferred with a
phase, or refused with a reason.
