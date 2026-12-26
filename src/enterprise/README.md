# src/enterprise

Nothing is checked out here any more. Until spec 207 step 3.0 (2026-11-25) an
enterprise build checked the private repository out in this folder; that
composition and its recipes (`just enterprise`, `just sweep-enterprise`) are
gone, and the old checkout was moved out of this tree. This README is the only
file the community repository tracks from this folder. `.gitignore` still
keeps anything else here out of a commit, and `just clean-core` refuses a
clone with a `Cargo.toml` here.

Where the code is now (spec 207 and its amendment 1; `docs/editions.md`):

- What two or more verticals can use is the core's, in `src/modules/` here:
  `esign`, `qms`, `recall`, `procedures` and `stats` (steps 3.B and 3.C);
  `filing` when it is built.
- The laboratory, its daily work and its ISO 17025 depth, is the private
  `xlarge-lims`.
- The hosted operation (the hosted composition, metering and billing,
  entitlements, the contracted adapters such as `einvoice`, abuse rules) is
  the private `xlarge-cloud`, renamed from `xlarge-enterprise` on
  2026-11-25.

Each builds in its own repository against one immutable core release tag,
named by a compatibility manifest; none patches the core. A needed core change
is made here first, released, and reaches them as a pin bump.

The e-document connection is the one exception to enterprise running only in
the hosted service (2026-11-12, spec 184): a self-hosted customer may buy it as a monthly line, chooses Nilvera or
Mysoft, enters their own integrator key and buys kontör from the integrator.
The trait lives in community `edocument`; the adapter, `einvoice`, is
`xlarge-cloud`'s. `einvoice_credential` stays `PERMISSIONS NONE` and is not
copied into a community table.

Filing is not built (spec 186). KDV-1 and e-Defter belong to the module
`filing`, which depends on `accounting` and `country`; by amendment 1 it comes
to the core when it is built. This repository does not contain that crate, a
form box, or a berat byte, and it does not claim to file or to send. The trial
balance download and the journal stay in community. Germany (`de`) is a
refused package id in community `country`.
