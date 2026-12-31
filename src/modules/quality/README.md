# quality

The daily half of the laboratory's quality management system (spec 022, ADR
0027): what is measured and how it went, what went wrong, what customers
complained of, and the checklists people run.

## What it holds

- **Check points and checks** (`check_point`, `quality_check`): something
  measured on the way in or on the floor, with its unit and its tolerance — a
  minimum, a maximum or both. A check records a value; whether it passes is
  worked out by the server, the ends included, and the tolerance is copied
  onto the check, so a later change to the point rewrites no check. A failing
  check opens a nonconformity in the same write, once. A check is never
  changed or deleted. The point may name an accreditation scope item by
  id. An empty name means it is not bound. The accreditation module
  refuses an id that is not a scope item.
- **Nonconformities** (`nonconformity`, `UYG-2026-0001`) and **incidents**
  (`incident`, `OLY-2026-0001`), numbered per year: a nonconformity goes open
  → being investigated → closed with what was done, or is cancelled with why
  by a manager; an incident is closed, or escalated once to a nonconformity
  that carries its words and severity. Each step is taken from the state on
  the screen. A nonconformity is owned by somebody of its company. A laboratory result out of specification opens a major
  nonconformity through `lab_results.out_of_spec`, once per test, in the
  company the event names in `company`, or the first when it names none — the
  laboratory's modules know nothing of this one, and this one only uses
  theirs where the workspace has them (spec 081): a workshop keeps its
  checks, complaints and checklists without a laboratory.
- **Complaints** (`complaint`, `SK-2026-0001`): from a partner or somebody
  named, about something, with our answer. New → in review → investigating →
  action → resolved → closed, one step at a time, or rejected with a reason
  by a manager; closed stamps `closed_at`, and closed or rejected, nothing
  changes. Every call, mail, letter or meeting is logged (`complaint_message`)
  and never changed.
- **Checklists** (`checklist_template`, `checklist_item`, `checklist_run`,
  `checklist_run_item`): a template's items in order, required or not; a run
  copies them as they are when it starts, its items are ticked by number with
  a note, and it is completed once every required item is ticked. A template
  put away starts no run.

## Companies

Checks, nonconformities, incidents, complaints and checklist runs belong to
one company (spec 189). Check points and checklist templates are shared
definitions; complaint messages and run items are reached through their
company-tagged parent.

## Screens

Nonconformities, incidents and complaints, each a list by state and a screen
of its own; check points (`quality.points`) and one point with its checks;
checklists (`quality.templates`), one template with its runs, and one run.

## Not here

- CAPA and its bridges, internal audits, management reviews, the risk
  register, objectives, customer satisfaction and the annual report: `qms`,
  a community module since spec 207 step 3.C (ADR 0027, amended). A
  nonconformity and a complaint keep the place where a CAPA is said to be
  opened; `qms` asks this module to mark it, and reads a record's title, the
  nonconformity a check or a result opened, and the complaint counts, all
  through `published` (contract rule 10). The mark is written in
  `capa_link.rs`.
- The trend of a check point: P7, with the chart. The crisis dashboard: P8.
