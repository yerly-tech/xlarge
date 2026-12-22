# inspection

Inspections for a customer and an item (spec 158): planned for a day, in a
region, under a scheme, given to an inspector authorised for both, started
on a phone, done against a checklist copied at the start, and frozen as a
report. A photo is a file on one item.

| | |
|---|---|
| Edition | community |
| Group | commercial (My inspections today is under daily work) |
| Depends on | partners, employees |
| Schema version | 3 |

## The rules the database keeps

- An inspection is numbered once (`INS-2026-0001`, the workspace's gapless series). The first report carries that number. An amendment takes the next number, names the first, and marks the previous file replaced.
- It moves planned → in progress → done, or is cancelled from planned or in progress. Done only when every required copied item has a verdict. Nothing is deleted.
- The checklist is copied when the inspection starts. The copied text, its position and whether it is required stay. A line is written only while the inspection is in progress.
- The inspector, when one is named, has an account and an authorisation for the scheme and for the region. The two refusals stay distinct.
- Once it is done or cancelled, the record stays. The conclusion may still be written until a report exists.
- A photo row stays once a report exists. The report's file, digest and number stay. One report occupies one revision of an inspection. A signature is set once.
- Every new report has a purpose and a finite retention expiry. Its frozen customer, inspector and photo-taker names are declared personal. Expiry removes the PDF and those snapshots while the anonymous number and digest stay.
- A report from before schema version 3 is `legacy`. It appears in the retention review queue and is never removed by the ordinary expiry sweep.
- A legal hold records both its basis and its own expiry. While current, only the owner or an account granted `inspection.retention` may read the inspection or download the PDF. Approved erasure removes an unheld report and marks a held one to expire when the hold ends.

## The rules in Rust

- A manager plans, gives, changes the item or the site, cancels and amends. The inspector starts, records verdicts, adds a photo, writes the conclusion and completes their own inspection. A manager may do that work too. The owner or a designated retention reviewer issues with a purpose and expiry, reviews legacy reports and records legal holds.
- The person an inspection is given to, and the person it is taken from, are told, except the one who made the change. A failed notice does not undo the write.
- A photo is an image kept under the regulated retention. Anything else is refused. The bytes are not stripped of a kind this module did not receive as a picture.
- Issuing draws one page — the checklist, the photos, the conclusion — and stores the file with its digest, name snapshots and retention policy. The file starts as scratch and becomes regulated with `inspection.read` in the report's write; a refused write removes it, so a lost race leaves no regulated orphan. An amendment inherits the current policy, draws a second page that names the first number and the reason, and consumes the next number in the same write, so a refused write puts the number back.
- The nightly retention sweep expires due files and restores ordinary inspection readers when a hold ends before retention. The `erasure.done` subscriber applies the same rules after an approved erasure; repeating either pass changes nothing more.
- Restore repeats erasures made since the takeout. A legal hold placed after the takeout is missing from the restored workspace, so a repeated erasure can expire that report. Place those holds again. Keep the takeout file until you have checked the holds because it still contains the report.
- The assignment (the card, the account, the item, the region, the scheme, the number, the state) is published for a later edition. This edition keeps no independence type.

## Screens

Inspections; one inspection (give, start, the copied checklist, a photo, the conclusion, complete, issue with purpose and expiry, amend, cancel); My inspections today, at a phone's width; regions, schemes, checklists and authorisations; the legacy retention queue and a report's retention decision.

## Tested

`tests/rules.rs` (each refusal, the copy, the photo, the frozen file, the amendment, today, finite retention, legacy review, hold-only reads, erasure and repeat expiry), `src/platform/tests/files.rs` (the module reader rule on `files.get`) and `src/apps/web/tests/inspection.spec.ts` (at a phone's width and a laptop's).
