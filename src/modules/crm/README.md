# crm

Sales before the quote (spec 091): leads in the workspace's own pipeline,
their activities, won to a customer and a quote, lost with a reason, the
pipeline's figures, and the website's inquiry form.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | partners; uses sales for a won lead's quote |
| Schema version | 14 |

## The rules the database keeps

- Every CRM row belongs to one legal company (spec 199). A lead or deal takes
  the creator's current company; its `company` field remains the prospect's
  employer, while `company_ref` is the boundary. Activities, WhatsApp rows,
  merges and tags follow their lead or deal. Pipelines, stages, teams,
  assignment, forms, reveal settings and activity plans are per-company
  configuration. Reads, writes, forecasts and aggregates include only the
  person's allowed companies. A lead, a deal, an activity, a team and a plan's
  step are given to people of their own company. Existing rows read as `company:the`.
- A lead is active, won or lost, apart from its stage; it moves active to
  won or lost and back to active, nothing else (docs/invariants.md 356); lost,
  it names a reason or says one in words.
- A lead is in a stage of this workspace's (365); an archived stage takes no
  new lead; a stage a lead is or was in is never removed.
- A new lead is worth nought and unlikely unless somebody said (367).
  Its priority starts at low. Who referred it is a name, erased with the
  contact (spec 196).
- An activity is on a lead or a deal of this workspace's, and only one of them (351).
- A stage belongs to a pipeline. Sales is the default. A deal stays in its pipeline.
- A deal names a customer (or a partner who is both), an amount that is not below nought, and a stage. No deal is written for a lead won or lost before this.
- A deal is active, won or lost, apart from its stage. It moves active to won or lost, and back to active, nothing else. Lost, it names a reason from the list a lead already uses; a note may come with it, and a note alone is refused. Won or lost keeps the workspace's day. The stage stays, so a reopen is back where it was. A closed deal's stage does not change.
- The stage robot names one of remind, to-do or a quote draft, after a whole number of days, and acts once for that stay, and only while the deal is active. A closed deal is skipped, including the night it closes and a later night when the mark was never written. To-dos already there stay. Choosing none stores no action; the screen reads that choice back as none.
- Reopening starts a new stay only as a move already does: `entered_on` becomes the workspace's day and `robot_on` is cleared. The stage does not change. The same day keeps the stay; a later day is a new one.
- The website's form takes two hundred a day, counted in the statement that
  keeps one.
- A WhatsApp message is kept once, by Meta's id, through the inbound door.
  The chain records that it arrived, not its words. The form's daily cap
  does not apply to it. With the switch off, the door keeps nothing. The
  number, the user id, the profile name and the text are personal: erased
  with the lead, the title kept, and carried by a takeout.
- Every write names the version it read.
- Two leads join into the one opened first (spec 178, A36). An empty field is filled from the other. Worth and likelihood of nought count as empty. Where both are filled and they differ, the lead written later wins. Notes, activities, files and tags are joined. The other lead is not deleted: it keeps the id it was merged into, and one merge row stores the pair. A tag is a name a person types. A state the books refuse (won into lost, or lost into won) stays as it is, and the merge row keeps the state that was not applied.
- An assignment rule names a team and, optionally, a region (spec 178, A36). The rules are those of the lead's or deal's own company. The first rule in the user's sequence wins, including a rule that names no region. The team's members are taken in the order they were named, one assignment at a time. A lead or a deal with no region matches only a rule that names none.
- Monthly recurring revenue is an amount typed on a deal, kept in whole minor units of the workspace's currency with the places they were counted at (one kept before schema 14 was counted at two, and is read at the currency's own places without being rewritten). It is not the deal amount, and the deal amount is not divided by twelve. The figure adds won deals only. The won/lost report is separate: worth or amount in whole minor units of the workspace's currency, by stage and lost reason, over the days they were decided.
- A recurring plan is monthly, yearly or a number of months the owner names (spec 196). A deal keeps one plan and the amount one period comes to, in the same minor units; its monthly figure is that amount over the plan's months, half up. A deal from before the plans keeps its monthly figure and is given no plan.
- A meeting is planned from a deal through the port this module declares (spec 196, ADR 0050). The meetings module answers it; with no answer the deal shows no meetings and nothing fails, and planning one is refused in words. A deal lists its planned meetings and shows the next one on its card and in the deals list.
- An activity plan is a named list of steps (spec 196). A step says the kind, the words, how many days after the plan is applied it is due, and whether the lead's salesperson or one named person is given it. Applying writes every step on a lead in one transaction; a merged lead or an empty plan is refused.
- The forecast counts active leads with an expected closing day in that day's month, per salesperson and team (spec 196). Pipeline and forecast use one money rule (spec 200): convert each lead's worth to whole minor units of the workspace's currency, multiply by likelihood, round that lead half up to one of them, then sum. The pipeline's grouped sums run in the database with the platform's half-up rule; grouping does not change a total, and an unrepresentable amount is `crm.amount_overflow`. Forecast totals count a lead once even when its person is in two teams.
- A lead is offered the active leads and the partners that share its e-mail, its phone as E.164 or its company name (spec 196). Nothing is merged until a person picks one and uses the merge action already here.

## The rules in Rust

- A new lead goes into the first stage, the open one lowest in the order,
  read rather than kept (343, 348, 370); none before any is sown (368).
- Four stages are sown (`crm.stage.new` … as dictionary codes, read in every
  reader's language) with four reasons and the form switched off, each only
  where none is there yet.
- A stage added after another moves the ones after it down.
- The figures (342, 347): by stage, the active leads' count, worth and worth
  weighted by likelihood; won and lost by month for twelve months; lost by
  reason.
- A lead's card shows a predicted score, a whole percent, from how often
  leads of its source were already won among those won or lost (spec 178).
  With none of that source decided, it uses the workspace's own rate. With
  nothing decided, it shows none. It is counted as it is read and never
  stored. The likelihood a person typed stays as they typed it.
- An activity due on a day tells its person on that day's morning, once
  (the job `crm.activities_due`).
- A won lead with no customer makes one on yes from its company or contact,
  e-mail and phone (partners' `new_customer`); with one, a deal in the
  pipeline picked (Sales when none) and, where sales is on, an unsent quote
  draft. Making the customer opens that deal too. A partner's screen shows
  their leads. `crm.quote` still opens a draft.
- A deal for a customer the workspace already has needs no lead.
- Deal figures are counted as they are read: active deals by pipeline and
  stage, won and lost apart with the database's decimal sums. The list
  shows active deals unless won or lost is asked. Amounts use the money
  form. Lead figures stay on Sales. A row from before the state field
  reads as active; applying the schema twice is one result.
- The stage robot (`crm.stage_robot`, daily 05:10 UTC) runs as
  `script:crm-stage-robot` through the script door, granted only
  `crm.robot_remind`, `crm.robot_todo` and `crm.robot_quote`. It does not
  send, write to a customer, or post. The workspace's own day is counted
  outside the script.
- The contact, e-mail, phone and the website's message are personal data
  on a lead and on a deal: never in the chain, erased when asked, the title
  kept.

## The website's form

`/form/inquiry` on the workspace's address, drawn by the server as plain
HTML with no script (`src/apps/server/src/inquiry_form.rs`), answered only
where the workspace has leads and the owner switched it on. Ten an hour per
caller, two hundred a day per company, a field a person never sees; a
refusal answers the same page with a sentence and keeps nothing. A message
becomes a lead in the first stage with the source "website", and the
managers are told.

## Tested

`tests/company.rs` (two companies' leads, deals, contacts, messages, forecasts
and totals; refused cross-company writes and references; raw record-session
proof; the old employer field and `company:the` migration),
`tests/rules.rs` (carry-over with no deal for an old win, a deal absent from
the other pipeline, a won lead's one deal, the robot's three grants, choosing
none stores no action, every win lose and reopen and the refusals, the list
and the figures, a row from before the state),
`src/apps/server/src/crm_walks.rs` (won to a customer and a quote, an unsent
draft, the robot once and the refusals, a closed deal quiet on the night it
closes and after a crash, erasure of a lead and of a deal, the form through
its door) and `src/apps/web/tests/crm.spec.ts` (at a phone's width and a
laptop's, including winning a deal, losing one with a reason, and reopening
it).
