# Contributing

Thank you for looking. This is an ERP for small companies, rewritten from an
earlier system that never ran for real users but taught us what goes wrong.
This one has not run for real users yet either: its source opens first;
0.1.0, its first signed release, comes later. Most of what is written down here
is a scar.

## Reporting a bug

Do not open a public issue for a security problem. Report it the way
`SECURITY.md` says, through GitHub's private vulnerability reporting.

For anything else, open a GitHub issue and pick a template: a bug, a feature,
or a question (`.github/ISSUE_TEMPLATE/`). For a bug, say what you did, what
you expected, what happened, and the version or commit. If you run it
yourself, name the commit the binary was built from.

You can also write to [info@yerly.tech](mailto:info@yerly.tech). Community's
support is GitHub Issues, GitHub Discussions, and that address (ADR 0029,
step 5).

## Your first run

You need git, [Rust](https://rustup.rs) (`rust-toolchain.toml` picks the
version), a C compiler, [Node.js](https://nodejs.org) 22.12 or newer with npm,
and [just](https://just.systems) (`cargo install just --locked`). To try one
module first, which needs far less time and disk than the whole workspace:

```bash
git clone https://github.com/yerly-tech/xlarge && cd xlarge
just module check uom
RUST_MIN_STACK=16777216 cargo test -p xlarge-module-uom --test it
```

The first line of the two checks the module's boundaries, invariants and menu
entries, and compiles the server for it; the second runs the module's own tests.

For everything, keep 120 GB of disk free and run:

```bash
just contributor-check
```

It checks those tools first and says, in a sentence each, what is missing and
where to get it. Then it builds the workspace, runs the core's tests, clippy
and rustfmt, and ends with `contributor check passed`. Each step's output goes
to `target/contributor-check.log`; a failing step prints its last lines and
stops there. The first run compiles everything and takes a while.

To send a change you need no write access: fork the repository on GitHub, push
your branch to your fork, and open the pull request against `main` here.

## Running the tests

```bash
just test          # the workspace tests; each opens its own database in memory
```

`just test` is the suite. Nothing else has to be running: no database to
install, no service to start, no fixtures to load. If it is green you have a
working copy.

`just test-fast` is the same suite without the doctests. The pre-commit hook
runs it, with the check that source is English; `prek install` (or
`pre-commit install`, which reads the same `.pre-commit-config.yaml`) puts the
hook in place. The doctests still run in `just test` and in CI.

`just lint` type-checks the web client too, and installs its packages
(`npm ci` in `src/apps/web`) the first time it finds none.

The checks to run before you open a pull request are listed under "Before you
open a pull request" below. Contributions are accepted under the Yerly XL
CLA (`CLA.md`); see the last section.

## The shape of the thing

One Rust binary. A **platform** crate that owns tenancy, identity, permissions,
the audit chain, files, jobs and notifications; a set of **modules** under
`src/modules/`, each a crate that owns a few tables; a **server** that composes
whichever modules this build contains; and a web client that draws screens the
server sends as data.

A tenant is a database. Not a column on every row — a database. So one
workspace's rows are not reachable from another's by a query that forgot a
filter, and there is no filter to forget.

The previous system put the tenant in a column and guarded it with row-level
security on twenty-six of two hundred and forty-three tables. Those twenty-six
did **not** leak: they were measured on the old schema, and they
fail closed, raising `22P02` rather than returning another workspace's rows. The
argument here is not that they were broken. It is that a guarantee resting on a
predicate somebody has to add to two hundred and forty-three tables is a
guarantee somebody eventually does not add, and that the remaining two hundred
and seventeen had nothing at all. `docs/adr/0007` is the decision;
`src/platform/tests/tenant_boundary.rs` is what keeps it true.

## Adding a module

```bash
just module new samples
```

That copies the template, replaces the key, and compiles what it made. Then two
lines: a dependency in `src/apps/server/Cargo.toml`, and the module's name in
`modules_in_this_build!` in `src/apps/server/src/modules.rs`. Those two are the
only references to a module in the server's code, and a test keeps it two.

A few files outside the folder still name it, and `just test` says which one
you forgot. In the order you will meet them:

1. **Where it is offered.** A kind of business or a bundle that should bring
   it names it in `src/verticals/presets/` (a workspace made as no kind is
   given every community module already). If the module was
   waiting in `src/verticals/presets/coming.toml`, it comes off that list, and
   its three `workspace.coming.<key>` words off the presets' dictionaries.
2. **Its name and its help.** Every dictionary carries `<key>.module_name` and
   `<key>.module_about` (the Modules screen shows them), and every module ships
   at least one help article in every language (`help/`, listed in `HELP`).
   The template has both; keep them and write them.
3. **The API document.** `just api` writes `docs/api/openapi.json` again, and
   a test refuses a build whose actions it does not describe.
4. **Two rows of every list.** `every_list_action_hands_out_a_page_and_a_way_to_the_next`
   in `src/apps/server/src/screen_walks/list_actions.rs` makes two rows of each list a
   build has, then pages through them: add your module's `create` to it.
5. **The ledger's rows.** A table the previous system had is claimed in
   `module.toml` and its row taken out of `docs/invariants-parked.md` (below).

The previous system's tables are listed in `docs/legacy/legacy-tables.txt`,
and the rules it enforced on them are in `docs/invariants.md`. Those rules say
what a module must do; the columns are yours to design: this is a rewrite, not
a copy.

Then read **`docs/module-contract.md`**, all nineteen rules. They are short. Four
of them catch most first attempts:

- **Rules live in the schema.** If the database can refuse it, the database
  refuses it. Application code that checks something the schema could have is
  one refactor away from being gone, and that is how the previous system lost
  invariants without anybody noticing.
- **Every rule has a test that tries to break it.** Not a test that walks the
  happy path. Do the forbidden thing and assert the refusal. A test that would
  still pass with the rule deleted is worth nothing.
- **Nothing derivable is stored, except where the books need it.** A stock
  figure is a sum over the move ledger, not a column somebody keeps in step. The
  exception is the moving average the books post: `stock_cost` keeps the
  product's running cost so a sale is valued at the moment goods left
  ([ADR 0036](docs/adr/0036-the-moving-average-in-the-books.md)).
- **A module never reads another module's tables.** It calls an action the
  owning module publishes. `uom.convert` is what purchase will use to turn two
  tonnes into two thousand kilograms.

### A good first issue

A new module is not where to start. `docs/labels.md` lists small first
issues, each inside one folder and each naming a file already in the tree
to copy: a walk for a module that has none, a test that tries to break a
rule, a help article. On GitHub they carry the `good first issue` label.

A new module, when you get there, asks for no other module's lookups beyond
what it names, holds a person's data only where it says so (`[[personal]]`,
spec 030), and is walked at a phone's width and a laptop's
(`src/apps/web/tests/`).

## What a module inherits

A module with no table from the previous system owes nothing here.

The previous system enforced 1,128 business rules, and `docs/invariants.md`
lists them with the test that proved each one. They do not arrive with the
tables. Your module says, in its `module.toml`, what it does with every rule
naming its tables that this edition owes: a row whose `v1` column says `yes`
and that is not enterprise-only. A row that says `deferred` was put off when
its module was a year away; the module that builds its tables moves the row to
`yes` and holds it. A deferred
row that also names another module's table stays deferred, with a comment in
your `module.toml` saying which module it waits for: moving it would make that
module owe it too, and only that module's manifest can say so.

```toml
[invariants]
legacy_tables = ["samples"]
held = [412, 413]          # enforced here, each with a `// invariant <n>` test
[invariants.later]
418 = "P4"                 # will be, and by when
[invariants.refuted]
420 = "the previous system did X and this one deliberately does Y, because …"
```

```bash
just module check samples
```

refuses a rule that is none of the three, and a rule claimed as `held` with no
test that tries to break it. It works from the whole legacy table list rather
than from what your module chose to mention, so a rule cannot vanish by being
left out. A table is claimed or parked, never both: when you claim one, take
its row out of `docs/invariants-parked.md`, and any row there for a table only
your module had.

A guarantee about two writers at once is proved against a real database, not
the in-memory one: copy `scripts/rehearse/pos.sh` to
`scripts/rehearse/<name>.sh`, add the name to `rehearse`'s list in `stack.just`,
and run `just rehearse <name>`. The walk at a phone's width and a laptop's is a
Playwright file beside `src/apps/web/tests/pos.spec.ts`, run by `just e2e`.

## Things that will surprise you

Each of these cost somebody a day.

- **`#[tokio::test]` is single-threaded.** A race written that way proves almost
  nothing. Concurrency tests say
  `#[tokio::test(flavor = "multi_thread", worker_threads = 8)]` and give each
  writer its own session.
- **The in-memory database is not a correctness oracle for concurrency.** It
  lets a second row past a unique index about once in fifty races. Guarantees
  about two writers meeting are proved in `just rehearse`, against a real
  server.
- **A log line is wanted or not once for the whole process.** Another test that
  reaches the line first, with nobody listening, can switch it off for the test
  that listens, and a test that says a secret is in no line then passes without
  having read one. Read the log with `xlarge_platform::test_support::log`
  (`read`, `listen`, `listen_everywhere`); a test refuses any other way.
- **A check and the write it guards must be one statement.** Two `query()` calls
  are two transactions — `query("BEGIN")` answers `Ok` and does nothing. Use
  `Handle::guarded`, which wraps a body in `BEGIN … COMMIT` and sends it as one.
- **`TYPE record<product>` is not a foreign key.** It checks the table name, not
  that the row exists. A reference that must exist carries
  `ASSERT record::exists($value)`.
- **A move guarded by `$before.state != $after.state` lets the same move through
  twice.** Checking somebody in who is already in changes nothing that guard
  reads. Give each move its own instant (`arrived_at`, `cancelled_at`) and
  refuse a row whose state stayed while an instant moved.
- **A table's events run in the order of their names, not the order they are
  defined.** Which refusal a person reads, when two events would both refuse,
  depends on what the events are called.
- **An amount is never a float.** A float cannot hold 0.1. Money is `Money`,
  quantities are `Quantity`, both `rust_decimal::Decimal` underneath, and a test
  refuses a float anywhere in the product.

`docs/adr/0007` decided the stack these rest on and `docs/adr/0014` records how a
rule is kept in the database; the float and rounding measurements are in
`src/platform/tests/numbers.rs`, which is where they run. (This line used to
point at 0014 for all five. 0014 does not mention floats.)

## Unsafe code

Unsafe code is denied across the workspace (`unsafe_code` in the root
`Cargo.toml`). A deliberate use puts `#[allow(unsafe_code)]` on the smallest
item that needs it, a function or an `extern` block, with a one-line
`// unsafe_code: <why this needs unsafe>` beside it; every unsafe block inside
still carries its `// SAFETY:` comment. A new allow is a question in review,
not a formality.

## AI-assisted contributions

Code written with an AI agent is welcome, on the same terms as any other code:

- **The person who opens the pull request is responsible for it.** You have read
  every line, you can explain it in review, and you answer for it afterwards.
  An agent is not a co-author who can be asked.
- **Tests are required.** A behaviour change comes with a test that fails
  without it, and `just contributor-check` passes. An agent's word that the
  code works is not evidence.
- **Say when an agent wrote it.** One line in the pull request description is
  enough: which parts, and with what tool. A `Co-Authored-By:` trailer in the
  commit does it too.

Agents working in this repository read `AGENTS.md` for its commands and rules.

## Before you open a pull request

Add one file per change to your pull request at `changes/<section>-<short-name>.md`
and leave `CHANGELOG.md` alone. Use `added`, `changed`, `removed`, `fixed` or
`security` for the section and join lowercase words with hyphens, as in
`fixed-invoice-total.md`. Write the entry exactly as it should appear in
`CHANGELOG.md`, starting with `- `, so `just changelog-fold` can add it at release time.

```bash
just fmt                # apply rustfmt; the check below only says what it would change
just contributor-check  # the build, the tests, clippy and rustfmt, as after a fresh clone
just module check       # every module, the platform, and the fixture
```

The pull request template asks for the same. Commit messages say what changed and
why, start with `feat:`, `fix:`, `docs:`, `chore:`, `test:`, `refactor:` or
`ci:`, and are in English — as is every comment and every file under `docs/`.

A change to the dependencies also needs `just licences` (every crate's licence
against `deny.toml`) and `just advisories` (every crate against the RustSec
advisory database); CI runs both. They use cargo-deny:
`cargo install cargo-deny --version 0.22.3 --locked`. An advisory that does not
reach this product gets a row with its reason in `docs/advisories.toml`, and its
id in `deny.toml`.

## What we will ask you about in review

Not style; the linter has that. We will ask:

- Can the database refuse this instead of the code?
- What happens when two people do it at the same moment?
- Which test fails if somebody deletes this rule tomorrow?
- If this number is wrong, how would anyone find out?

A change that answers those four is a change we can merge, whatever it looks
like. The long form — every question a reviewer asks, and the scar behind each
one — is `docs/review-checklist.md`. Who reviews yours is
`docs/module-owners.md`.

## Things we will say no to

- A rule enforced only in Rust when the schema could hold it.
- A stored figure that could be computed.
- A new dependency with no sentence saying why.
- Documentation nobody asked for. Comments explain *why*; the code says *what*.
- A test that passes whether or not the feature works.

## Where to look first

| | |
|---|---|
| Why the stack is what it is | `docs/adr/` |
| What a module must satisfy | `docs/module-contract.md` |
| What a reviewer will ask | `docs/review-checklist.md` |
| Who answers for which module | `docs/module-owners.md` |
| What the previous system enforced | `docs/invariants.md` |
| What each release changed | `CHANGELOG.md` |
| A small module to read end to end | `src/modules/uom/` |
| A module that reaches into another one | `docs/examples/module-hello/` |
| Running it on your own machine | `deploy/README.md` |
| Trying every screen like a user | [docs/screen-map.md](docs/screen-map.md) |

## Licence and the CLA

Yerly XL is licensed under FSL-1.1-ALv2 (`LICENSE`). Before your first pull
request is merged, accept the Yerly XL CLA (`CLA.md`; companies:
`CLA-corporate.md`) by commenting on the pull request:
`I have read the Yerly XL CLA 1.0 and I agree to it.` Contributors living in
Türkiye sign the CLA as a PDF instead (qualified e-signature or by hand; Turkish
law asks for written form), as `CLA.md` §10 says. A maintainer then adds
you to `.github/cla-signers.txt`. The CLA lets us change the project's licence
later; its section 4 promises that every release containing your work stays
available under that release's licence or a more permissive one. The English
texts of `LICENSE`, `CLA.md` and `CLA-corporate.md` are the binding ones.

When you send a contribution, the name, GitHub username and e-mail address you give, and the date you accepted the CLA, are processed to show whom the contribution belongs to (KVKK art. 5/2-f) and are kept for as long as your contribution stays in the code. This information is public on GitHub and is kept outside Turkey. You may use GitHub’s “noreply” address if you wish.

**Türkçe**

Yerly XL, FSL-1.1-ALv2 lisansıyla yayımlanır (`LICENSE`). İlk pull request'iniz birleştirilmeden önce Yerly XL Katkıcı Lisans Sözleşmesi'ni (`CLA.md`; şirketler için `CLA-corporate.md`) kabul edersiniz: yurt dışındaysanız pull request'e yukarıdaki cümleyi yorum olarak yazarak, Türkiye'deyseniz sözleşmeyi PDF olarak nitelikli elektronik imzayla ya da elle imzalayıp info@yerly.tech adresine göndererek (FSEK m. 52 yazılı şekil ister). Bağlayıcı olan İngilizce metindir.

Katkı gönderirken verdiğiniz ad, GitHub kullanıcı adı ve e-posta adresi ile CLA'yı kabul ettiğiniz tarih, katkının kime ait olduğunu göstermek için işlenir (KVKK m. 5/2-f) ve katkınız kodda kaldığı sürece saklanır. Bu bilgiler GitHub’da herkese açıktır ve yurt dışında tutulur. İsterseniz GitHub’ın “noreply” adresini kullanabilirsiniz.
