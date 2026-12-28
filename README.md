<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/yerly-xl-logo-dark.svg">
    <img src="docs/brand/yerly-xl-logo.svg" width="220" alt="Yerly XL">
  </picture>
</p>
<h3 align="center">The open-source ERP where people and AI agents work side by side. Built in Rust.<br>Run it free on your own server, or let us host it.</h3>
<p align="center">
  <a href="https://xl.yerly.app">Website</a> ·
  <a href="docs/self-host.md">Self-host</a> ·
  <a href="docs/apps.md">Modules</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="README.tr.md">Türkçe</a>
</p>
<p align="center">
  <img alt="CI" src="https://github.com/yerly-tech/xlarge/actions/workflows/ci.yml/badge.svg">
  <img alt="Licence: FSL-1.1-ALv2" src="https://img.shields.io/badge/licence-FSL--1.1--ALv2-0b2a4a">
  <img alt="Rust" src="https://img.shields.io/badge/built%20with-Rust-b7410e">
  <a href="https://ratatui.rs/"><img alt="Built With Ratatui" src="https://img.shields.io/badge/Built_With_Ratatui-000?logo=ratatui&logoColor=fff"></a>
</p>

Support is GitHub Issues, GitHub Discussions and
[info@yerly.tech](mailto:info@yerly.tech). The commercial parts, such as the
laboratory vertical, run only in the hosted service.

## Why Yerly XL

- **Made for Türkiye.** e-Invoice and e-Archive documents (UBL-TR), the uniform
  chart of accounts, VAT and payroll are in the core, in Turkish, English and
  German.
- **One binary, your server.** Rust, axum and SurrealDB, with a SolidJS web
  client; every workspace gets a database of its own. Free to run for your own
  company.
- **64 modules.** Sales, stock, point of sale, invoicing, the ledger,
  manufacturing, quality, projects, helpdesk, HR and payroll.
- **Yours to shape.** Write your own rules in sandboxed Rhai scripts; the
  installer speaks MCP, so an AI agent can run it for you.

## Modules

| Area | What is in it |
|---|---|
| Operations | Sales, purchasing, stock, point of sale, quality, e-signatures, procedures, recalls, vehicles, visitors, weighbridge |
| Finance | Invoicing, e-invoice and e-documents, accounting, expenses, payments |
| Manufacturing | Production, work orders, subcontracting, instruments and calibration |
| Services | Projects, field service, inspection, helpdesk, appointments, website |
| Relations | CRM, dealers, campaigns, customer portal |
| People | HR, payroll (beta), attendance, recruitment, trainings, OHS |

One module per folder under `src/modules/`; [`docs/apps.md`](docs/apps.md)
groups them into the apps a buyer sees. Laboratory work is not in this
repository: it is the private `xlarge-lims` vertical, which runs only in the
hosted service (spec 207).

## Status

Early (0.1): no company runs its daily work on it yet, the first signed
release is still to come, and it has had no independent security audit. Most
of the code is written by AI coding agents under one maintainer's direction
and checked by 4,900+ tests and automated gates; [`SECURITY.md`](SECURITY.md)
says how to report a problem. Payroll is marked beta. Until 1.0 a release may
change the schema and the API; `CHANGELOG.md` says what each release changed,
and the decisions are in `docs/adr/`.

## Try it

Running it needs Docker with Compose v2, OpenSSL and 4 GB of memory (12 GB, or
8 GB and a 4 GB swap file, to build the image; `docs/self-host.md` says why).
From a clone of this repository:

```sh
(
set -eu
umask 077
[ -e deploy/.env ] || {
  root=$(openssl rand -hex 32)
  sed '/^XLARGE_DB_PASSWORD=/d' deploy/.env.example > deploy/.env
  echo "XLARGE_DB_PASSWORD=$root" >> deploy/.env
}
mkdir -p deploy/secrets
chmod 700 deploy/secrets
[ -s deploy/secrets/db_password ] || openssl rand -hex 32 > deploy/secrets/db_password
printf "USE NS yerly;\nDEFINE USER OVERWRITE xlarge ON NAMESPACE PASSWORD '%s' ROLES OWNER;\n" \
  "$(cat deploy/secrets/db_password)" > deploy/secrets/namespace.surql
[ -e deploy/secrets/smtp_url ] || : > deploy/secrets/smtp_url
chmod 644 deploy/secrets/*
docker compose -f deploy/docker-compose.yml up -d --build
printf 'E-mail: '
read -r owner
docker compose -f deploy/docker-compose.yml exec server \
  xlarge-server admin tenant create --tenant acme --name Acme --owner "${owner:?}"
)
```

The last command asks for your e-mail address, makes a workspace with every
community module and prints a sign-in code. On the same machine, open
http://127.0.0.1:3001, choose "I have a code", and sign in with the address and
the code. [`docs/first-day.md`](docs/first-day.md) goes on from there, and
[`docs/self-host.md`](docs/self-host.md) says what each line does.

## Run it on your own server, free

Anyone may run the core on their own server for their own company, at no
charge.
[`docs/self-host.md`](docs/self-host.md) is the path from an empty machine
through the first backup and the first upgrade. The settings behind that path
are in [`deploy/README.md`](deploy/README.md).

[`xlarge`](docs/installer.md) is the terminal installer for that path. It
checks the machine, installs this edition with Docker, and shows status,
logs, backups and updates. `xlarge fleet` reads every server that already
runs it, from this machine. One core has three faces: a terminal UI, a command
line with `--json`, and an MCP server. The terminal UI is built with Ratatui.

The first signed release is not out yet; until it is, install from source as
[`docs/self-host.md`](docs/self-host.md) says. The installer refuses a release
it cannot check, and there is none to check yet.

## Support

Community's support is GitHub Issues, GitHub Discussions, and e-mail at
[info@yerly.tech](mailto:info@yerly.tech). A vulnerability is not a public issue. Report it the way
[`SECURITY.md`](SECURITY.md) says.

## Hosted

Yerly Tech also runs the core for you as a hosted service, for a small
subscription: the same code, with the servers, backups and upgrades taken
care of. Sign-up is closed until the legal terms are published
([`docs/plans.md`](docs/plans.md)). Today
[xl.yerly.app](https://xl.yerly.app) is the public demo: a laboratory sandbox
that is gone by the next day, not a workspace to keep. To ask about the hosted
service, write to [info@yerly.tech](mailto:info@yerly.tech); more is at
[xl.yerly.app](https://xl.yerly.app).

The commercial offerings are hosted too: the hosted operation (hosting,
support, compliance and the contracted connections to providers) and the
sector verticals (`xlarge-lims` for laboratories). Modules any sector can
use, such as electronic signatures, the quality management system, recalls,
controlled procedures and statistics, are in this repository. The commercial
offerings run only in the hosted service; the one exception is the
self-hosted e-document add-on (spec 184). Their source is private and is not
included in this repository or covered by its licence.

## Contributing

Issues, ideas and pull requests are welcome. [`CONTRIBUTING.md`](CONTRIBUTING.md)
is the way in; your first pull request is merged once you have accepted the
Yerly XL CLA (`CLA.md`).

## Start here

| You are | Read |
|---|---|
| an AI agent | [`AGENTS.md`](AGENTS.md) |
| an AI agent installing Yerly XL on a machine | [`AGENTS-SELFHOST.md`](AGENTS-SELFHOST.md) |
| a human | [`docs/`](docs/) |
| a Claude Code or Gemini CLI user | [`CLAUDE.md`](CLAUDE.md) and [`GEMINI.md`](GEMINI.md): each only points your tool at `AGENTS.md` |
| an agent working in this folder | [`.mcp.json`](.mcp.json): starts the MCP server (`xlarge-server mcp`) with `cargo run`, on the dev database `just db` starts (`XLARGE_DB`, default `ws://127.0.0.1:8001`) and the `dev` tenant; `just agent-token` issues its `XLARGE_TOKEN` |
| a VS Code user | [`.vscode/settings.json`](.vscode/settings.json): hides tool files and folders such as `.github`, `.gitignore` and `graphify-out` from the file list; nothing else |
| about to design something | [`docs/adr/0007-cross-cutting-rules.md`](docs/adr/0007-cross-cutting-rules.md) |

## Build and test

The figures below are for the whole test suite; one module's tests need much
less: `cargo test -p xlarge-module-uom`.

You need git, [Rust](https://rustup.rs) (`rust-toolchain.toml` picks the
version, with rustfmt and clippy), a C compiler, [Node.js](https://nodejs.org)
22.12 or newer for the web client, and [just](https://just.systems). The
machine needs room too: a full `just contributor-check` leaves about 100 GB in
`target/` (114 test binaries of about 500 MB each), so keep 120 GB of disk
free. For memory, this is what was measured on 2026-12-12, and nothing is
promised for a machine not named here. The heaviest target is the server crate's
unit tests (`-p xlarge-server --lib`, 613 tests in one process). On an Apple-silicon
laptop with 24 GB they peaked at 7.2 GB with four test threads and 6.4 GB with
one. On a clean Linux aarch64 virtual machine with 8 GB they went past 7 GB with
four; with `RUST_TEST_THREADS=1` and a 4 GB swap file they passed, at 6.5 GB.
Building takes as much care there: one linker alone peaked at 5.2 GB, and with
`CARGO_BUILD_JOBS=2` and no swap a linker was killed for memory. The whole check
has passed on a 24 GB machine, and has no finished run on 8 GB yet.
After a fresh clone, run one command:

```bash
just contributor-check
```

It says what is missing, in a sentence each, then builds, runs the core's
tests, clippy and rustfmt. `CONTRIBUTING.md` is the rest of the way in.

```bash
just check       # type-check and lint every crate and target (just clippy)
just test-fast   # the suite the commit hook runs, without doctests
just test        # the whole suite, doctests included
just lint        # clippy, rustfmt and the web client's TypeScript
```

Every Rust test opens its own in-memory SurrealDB, so no database has to be
running. `just e2e` runs the Playwright walks and needs a browser installed.

## Commands

```bash
just                         # list everything
just contributor-check       # are the tools there, and is the tree green?
```

## Acknowledgements

Yerly XL is built on the work of these projects. Thank you.

- [SurrealDB](https://surrealdb.com): the database.
- [Solid](https://www.solidjs.com): the web interface.
- [A2UI](https://a2ui.org): the open protocol every screen travels in, between the server and each client.
- [Rust](https://www.rust-lang.org), [Tokio](https://tokio.rs) and [axum](https://github.com/tokio-rs/axum): the server.
- [Typst](https://typst.app): invoices, reports and every printed document.
- [Ratatui](https://ratatui.rs/): the `xlarge` installer's screen.
- [Rhai](https://rhai.rs): scripts users write.
- [candle](https://github.com/huggingface/candle): AI models that run on your own machine.
- [Vite](https://vite.dev), [Tailwind CSS](https://tailwindcss.com) and [Playwright](https://playwright.dev): building and testing the web app.

## Licence

Yerly XL is © 2026 Yerly Tech. It is source-available under the Functional
Source License 1.1 with the Apache 2.0 future licence (`FSL-1.1-ALv2`, in
`LICENSE`): you may use, change and run it for your own company, teach and
research with it, and provide services to its users; you may not offer it, or
a product that does the same job, to others as a commercial product or
service. Each release becomes available under the Apache License 2.0 two years
after it is published (its text is in `LICENSES/Apache-2.0.txt`). To offer
Yerly XL as a hosted service to others, write to
[info@yerly.tech](mailto:info@yerly.tech) about a commercial licence or the
partner programme.

Contributions are accepted under the Yerly XL CLA (`CLA.md`), as
`CONTRIBUTING.md` says. The limits on the names and logos are in
`TRADEMARKS.md`, and `NOTICE` says what the product is built with. To report a
vulnerability, see `SECURITY.md`.

This product is built with SurrealDB, which is licensed under the Business
Source License 1.1. You may not use SurrealDB as a Database Service as defined
in that license.

Every third-party component of a build is listed with its licence in
`THIRD-PARTY-LICENSES.txt`, and SurrealDB's licence is in full in
`SurrealDB-BUSL-1.1.txt`. A release carries both beside its files
(`just release-licences <tag>`), the container image under `/licenses`, and
`just third-party-licences` writes them for a checkout. `just licences` checks
every crate's licence against `deny.toml`, and `just advisories` checks the
same crates against the RustSec advisory database, as CI does.
