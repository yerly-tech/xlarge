# Yerly XL, documented

English. The exported tree is checked by `scripts/fresh-history.sh`. The specs
are private pages that are not part of the public repository; a page that
refers to one cites it by its number only.

If you are here to understand why this product is shaped the way it is, read
`adr/`. Every decision that would be expensive to reverse is one file: what the
situation was, what was chosen, and what it costs. They are written to be read
by somebody who was not in the room, including the person who made the decision,
a year later.

| Page | What it holds |
|---|---|
| `adr/` | the decisions, one file each, numbered, newest last |
| `specs/` | private, and not in the public repository: the company's design notes, one per piece of work bigger than a small fix (each phase has one; 005 and 006 are not phases): what is being built, how it is checked, what is not being built |
| [first-day.md](first-day.md) | a small company on its first day: sign in, put the company details on its documents, sell, invoice, collect the money, and invite the team |
| [demo-checklist.md](demo-checklist.md) | the same first day as a table to check the demo against, at both widths and in both languages |
| `editions.md` | which repository builds what since spec 207, the core-only build (`just clean-core`), and the compatibility manifest's format |
| `agents-from-claude-ai.md` | adding a workspace to claude.ai as a custom connector, and what Claude may do there |
| `agents-on-your-machine.md` | Claude Desktop or Claude Code on your own machine, reaching a demo workspace over MCP (`just try-mcp`) |
| `installer.md` | `xlarge`, the installer and console: its terminal UI, its `--json` command line and its MCP server |
| `self-host.md` | a workshop's path from an empty machine to its first day's work, backup and upgrade (the reference behind it is `deploy/README.md`) |
| `invariants.md` | the business rules the previous system enforced, as a checklist a module is measured against |
| `invariants-parked.md` | the rules no module has claimed yet, each with the phase that opens it and why it waits |
| `platform-auth.md` | canonical passkey origins, one-time registration ceremonies and credential storage |
| `module-contract.md` | what a module folder must contain and satisfy |
| `module-owners.md` | who answers for each module |
| `labels.md` | the issue labels, and the good first issues a newcomer can pick up |
| `review-checklist.md` | what a reviewer asks of a change that the tests cannot see |
| `testing.md` | property tests, mutation testing and what each is for |
| `audit-lenses.md` | the questions an audit of this codebase asks |
| `core-requests.md` | what the modules that joined the core with spec 207 still need from it |
| `api/` | the HTTP interface, as OpenAPI (`openapi.json`); the language registry and how a request's language is chosen (`languages.md`) |
| `apps.md` | the apps a buyer understands, by category (spec 145), generated from `src/catalog` |
| `plans.md` | hosted billing, the price list, and the trial (spec 146, spec 145) |
| `upstream.toml` | what this product is built on, and what to read when it moves |
| `standards.toml` | the public pages a laboratory is judged by, and the last identifier a person accepted (spec 161). `just standards` compares saved pages and opens a review; it moves no pin |
| `legacy/legacy-tables.txt` | every table the previous system created; the rule checks are measured against it |

## The decisions so far

| # | Decision | In one line |
|---|---|---|
| 0003 | A rewrite, and two editions | The previous system is read-only reference; this one is rebuilt with a free edition and a paid one. |
| 0004 | What gets a version number | Only what somebody installs or depends on; not every document. |
| 0005 | Editions and the boundary rule | Open code, paid operation (spec 207 amendment 1): what two or more verticals can use is the core's and community, CAPA, electronic signatures, procedures, recalls and statistics included; a laboratory's ISO/IEC 17025 accreditation is the private `xlarge-lims` vertical's, hosted only; `xlarge-cloud` (renamed from `xlarge-enterprise` on 2026-11-25) is the hosted operation only. The core, `xlarge-cloud` and each vertical are their own repositories, pinned to one immutable core tag and named by a compatibility manifest. |
| 0006 | Year one scope and the first slice | The laboratory first, commercial modules after, and when this repository goes public. Since spec 207 (2026-11-23) the core is the general community ERP, and laboratory work is the private, hosted `xlarge-lims`, not self-hosted. |
| 0007 | Cross-cutting rules | Time, money, error codes, roles, the ledger, costing, agents, customisation, identifiers — the rules no module may re-argue. |
| 0008 | Repository layout and the stack | Rust and axum in one binary, SurrealDB with a database per workspace, SolidJS and A2UI, proven in phase 0 before anything was built on it. |
| 0009 | A module is a folder, and a screen is a file | A module is a crate with a manifest, a schema, surfaces and tests; the platform knows no module's name. |
| 0010 | Who is asking | People, sessions, agents and portal tokens as one model, so that authority is a single question. |
| 0011 | One door, one check, one chain | Every way in goes through the action registry, permission is checked in exactly one place, and every mutation lands in a hash-linked chain. |
| 0012 | A screen is not an action | Drawing a screen and doing a thing are different calls, and opening a screen is checked by the same permission as the action behind it. |
| 0013 | What an agent may do | An agent gets a named subset of one person's rights, with a rate ceiling, and the chain records that an agent used it. |
| 0014 | How a rule is kept in the database | A check and the write it guards travel as one `BEGIN … COMMIT` string, and SurrealDB's missing constraints are replaced by named idioms. |
| 0015 | How an agent asks this product a question | A model chooses a question — an action, or a structured input the server turns into a query — and never composes a query or a screen. |
| 0016 | This product does not phone home | No edition sends anything anywhere; what an agent did and how well it answered stay in the workspace's own database. |
| 0017 | What this database is used for beyond tables | Full-text search, graph edges in three places, vectors and live queries, each because something here needs it. |
| 0018 | The shell: what a person sees, and what they choose | The chat is a surface like any other, home is what needs you today, and the menu is ordered, never hidden. Basit / Gelişmiş is spec 153. |
| 0019 | What a thing in stock is worth | A receipt records what it cost, a move carries no unit cost, and the weighted average is derived, not stored. |
| 0020 | The formula engine | A hand-written evaluator over decimals with a closed grammar, exact until the decimal runs out of digits, and saying where. |
| 0021 | How a rule is proved here | A module declares what it does with every rule naming its tables, and the build refuses a rule nobody has accounted for. |
| 0022 | The action key | The key stays a `module.verb` string, and the build checks every string instead of the compiler. |
| 0023 | A request signs in as the workspace it is answering for | Every workspace's database has a user of its own with a derived password, and a request is answered through it. |
| 0024 | What a module may assume | The list of what the platform gives every module, and a tenth extension point only through an ADR of its own. |
| 0025 | A slot in a screen | A screen names a slot, and a granted module fills it from its own folder without editing the screen. |
| 0026 | Which workspace a request is for | The host names the workspace, and an address that names none is refused by code before any database is opened. |
| 0027 | Which edition quality management is in | Daily quality work (`quality`) and the management system a certification or an accreditation asks for (`qms`, CAPA included) stay two modules; since spec 207 amendment 1 both are community. |
| 0028 | Where the look lives | Colours are tokens in one file; the server says what a group, an entry or a state means, and the client says how it looks. |
| 0029 | The licence, and going public | The community edition is FSL-1.1-ALv2 (each release Apache-2.0 two years after it ships) with a contributor licence agreement, private code lives in private repositories (since spec 207 amendment 1: `xlarge-cloud`, never opened, and the verticals, Business Source License 1.1 when opened), and the repository goes public as source first, then comes the signed 0.1.0. |
| 0030 | A wrong code spends the code, not the account | Five wrong sign-in codes delete the person's live codes; the account's lock belongs to the password alone. |
| 0031 | The door as a crate | The routes, the screens and which-workspace-is-this are `xlarge-door`, behind a `Product` trait a build implements once. |
| 0032 | Strangers, guests at a table, and following a record | A stranger is a principal of its own that may call public reads and nothing else. |
| 0033 | How the assistant reaches a model | The model sits behind a trait of our own, every call goes through the egress rule, and a workspace with no model runs no model code. |
| 0034 | YerlyBot help and the company door | Help articles are files a module ships, searched in memory; the company door is closed by default. |
| 0035 | A workspace as a connector | Each workspace is its own OAuth authorization server and MCP resource at its own address. |
| 0036 | The moving average in the books | Stock is worth its moving weighted average, written in each move's own transaction, and the books post that. |
| 0037 | The owner switches the modules | The owner switches community modules on and off; the server keeps what a module depends on. |
| 0038 | The hosted service's free modules and sign-up | The free list is a server setting checked at boot; a module not on it is paid. Amended 2026-12-11: on the hosted service `plans.md` supersedes it (the core plus one app free, each further app priced, a trial at sign-up); the free list stays for a server of one's own. Amended 2026-12-14: `XLARGE_PLANS` and the free list are never set together, hosted sign-up needs no free list, and the hosted stack's files are not in this repository. |
| 0039 | The owner's own takeout | The owner downloads the same file a restore reads, kept outside the workspace for seven days. |
| 0040 | A group of workspaces, and the one door across | Workspaces form a group by each owner's consent, and one door reads across it. |
| 0041 | The dealer door | A `dealers` module and a `/dealer/v1/` door that Yerly's server calls; off until `XLARGE_DEALER_DOOR=on`. |
| 0042 | Own scripts: Rhai | Rhai 1.27.0 in `xlarge-scripts`, sandboxed, off until `XLARGE_SCRIPTS=on`. |
| 0043 | A datetime index keeps nanoseconds | A range scan reads a nanosecond companion column, written by one helper. |
| 0044 | The installer: one core, three faces | The installer is one core crate with a terminal UI, a `--json` command line and an MCP server over it. |
| 0045 | The meaning model | granite-embedding-97m-multilingual-r2 stays the default meaning model, as measured. |
| 0046 | The mobile apps | Native apps that draw the server's screens. Amended 2026-12-06: built on nsh with A2UI (spec 214), no wrapped web view; SwiftUI, Compose and the Capacitor fallback are superseded. The client's first screens are in `src/apps/phone`; it is in no store yet. |
| 0047 | The desktop apps | One install with the local signer, serial devices and printing. Amended 2026-12-06: built on nsh with A2UI (spec 214), not Tauri around the web client. Not built yet. |
| 0048 | A product mounts modules | A product outside this workspace mounts `xlarge-module-*` crates by git through the door's mount helper. |
| 0049 | The installer everywhere | The installer is `xlarge`, the server `xlarge-server`, and the server runs in Docker or as a native service. |
| 0050 | Sales reads a cost through its own port | Sales asks a `UnitCost` port; stock answers it with the moving average. |

Two of these carry the product's whole security posture, and they are short
enough to read in five minutes: **0011** (one door, one check, one chain) and
**0013** (what an agent may do). A model has no database connection and no query
language; it asks for a tool, and a tool is an action that runs as the person
the agent acts for, is refused whatever that person is refused, and is written
down.
