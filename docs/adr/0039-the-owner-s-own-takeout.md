# 0039 — the owner's own takeout

**Status:** accepted
**Date:** 2026-10-13
**Relates to:** builds on [0014](0014-how-a-rule-is-kept-in-the-database.md)
(a rule over several rows, kept in one statement) and on the operator's
takeout, `tenant export` and `tenant import`.
**Measured on:** surrealdb 3.3.0 and object_store 0.14.2 (its multipart
upload and streamed read, read from its source on this machine), 2026-10-13:
eight asks at once for one workspace left one takeout in every round with the
unique index and more without it (`platform/tests/takeout.rs`, in memory, with
a pause between the check and the row); on surrealkv, `just rehearse takeout`,
four rounds of eight over two servers, one taken and seven refused in each,
and the one made downloaded, in the chain and restored by `tenant import`.

## Context

KVKK and the GDPR give a business its data in a structured, machine-readable
form. Until now only the operator's command made a takeout. The previous
system built CSVs in memory, up to 200 MB, once, straight into the browser.

## Decision

- **The same file the operator's command writes**, the one `tenant import`
  restores (`tenant::export_to`), with what no takeout carries left out
  (`door::KEPT_OUT`). No CSVs beside it: every list already downloads as one.
- **The owner alone** asks, reads and downloads (`tenant.admin`): a takeout is
  everybody's work in the workspace.
- **Kept by the platform, outside the workspace.** The rows are the platform
  database's `owner_takeout`; the file is `takeouts/<workspace>/<id>.xlarge`
  in the file store, never among the workspace's own files, so no takeout
  carries another and a restore brings none back. Kept seven days, then the
  file is removed and the row says so. A workspace deleted takes its takeouts
  with it.
- **One a workspace a day**, the workspace's own day, kept by the unique index
  on the workspace and the day: the second of two asks at once is refused by
  the statement that writes it. One at a time follows, and the ask also says
  so while one is being made.
- **Made by the server, one at a time**, on a loop of its own beside the jobs:
  claimed by a write that holds only while the takeout is free, with a lease
  another server takes over if the first stops. The workspace is written to a
  file on the server's disk and put in the store a part at a time; the
  download is streamed from the store. A server never holds the file whole.
  Only the server whose lease is still current finishes it: one whose lease
  ran out leaves the row and the file to the server that took it over. A row
  says when its owner was told, so a server that stopped between the file and
  the bell says so at its next round. The rows are written as the database
  sends them (ADR 0012, 2026-10-27). A
  restore still reads the first line whole, so a workspace whose rows are
  larger than the memory of whoever puts it back is still a reason to move
  that half.
- **Downloaded through the file route** (`/api/v1/export/<screen>?shape=file`),
  whose screen's action names the takeout (`printed.takeout`); the door counts
  the download and writes `takeout.downloaded` in the workspace's chain before
  a byte leaves. The bell and a mail say it is ready; the mail names no
  address to open.
- **A server setting**, `XLARGE_OWNER_TAKEOUTS`, on by default. Off, the menu
  has no entry for it, its actions refuse and nothing is made: the hosted
  service, the laboratory and the demo keep it off until the privacy notice
  says what happens to the file.

## Consequences

- A product built on the door can offer the same takeout with its own screens
  and a loop that calls `takeout::claim` and `takeout::make`.
- The takeout's rows are not in any workspace's takeout, and a restore starts
  with none.
- The memory a takeout needs is the nightly takeout's: one at a time per
  server keeps it to one workspace's.
