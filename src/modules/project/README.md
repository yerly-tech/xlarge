# project

Projects for customers (spec 089): their tasks on a board of three lists, the
hours people log on them, where each project stands, and the hours not yet
billed made a draft sales order at the project's hourly rate.

| | |
|---|---|
| Edition | community |
| Group | commercial (its menu entries are under daily work) |
| Depends on | partners, products; uses sales to bill, employees for the hour cost, attendance for a work row of logged hours |
| Schema version | 10 |

## The rules the database keeps

- Every project and child row belongs to one company. A project opened from a
  sales line takes that order's company; tasks, hours, shares, updates and links
  inherit it, while tags and templates stay per company (spec 199).
- A project is active or closed; a task is to do, doing or done; a new one
  starts active, a new task to do (docs/invariants.md 1118, 1123, 1124).
- A task belongs to a project of this workspace, and a line of hours to a
  task of it (1091, 1092); a closed project takes no new task and no new
  hours.
- A project is not closed while one of its tasks is doing.
- A project owns its stages. Each stage folds into to do, doing or done, and
  a task's state moves with its stage (spec 183). A task may sit one level
  under another task of the same project, carry tags, and be given to several
  people; the first of them is the assignee the rest of the module already reads.
- A project can name a purchase order, a transfer, a manufacturing order or
  an expense. The id and the label are stored as given. Those tables are not
  read.
- A task waits on another task of the same project, not on itself and not in
  a circle. It is not marked done while one it waits on is still open
  (spec 183).
- A milestone is a named day on a project. A task may stand on one of its
  own project. A milestone stores no amount and bills nothing.
- A task repeats by the day, the week or the month, a whole number of steps
  from 1 to 366, until a day. Marking the open one done opens the next and
  moves the rule onto it. Past the last day the rule ends and nothing opens.
- A template is a named list of tasks. A line may sit one level under an
  earlier line. Applying it fills an active project with those tasks. No
  rate is stored.
- Hours logged, corrected or removed are copied onto an attendance work row
  when the workspace has attendance. The row is hours, not pay.
- A project that names a customer can be shared on the portal. The customer
  reads its tasks and how many are done. The share stores no rate and no hours.
- Hours are in quarters, from a quarter to 24; one person's hours on one day
  never pass 24, held by the person's day row (`project_day`) that every
  line moves in its own transaction.
- A billed line keeps its hours and its words, and is never deleted.
- Every write names the version it read.

## The rules in Rust

- Nothing derived is stored: tasks done of all, hours planned against logged
  by person, the unbilled hours and the tasks past their deadline are read
  from the tasks and the hours each time (1070). Hours left on a task are
  its planned hours minus what is logged, and hours over are the part past
  the plan (or zero). No employee hourly cost is kept, so hours are not
  turned into a project cost.
- A person logs their own hours; a manager or the owner logs anybody's, and
  the line names who wrote it. A line is corrected by its writer on the day
  they wrote it, and by a manager or the owner after.
- A line removed a second time answers that nothing was removed (1077).
- A project's manager and the people of its tasks are of the project's company.
- The person a task is given to is told on their bell, once for each task.
- Billing (`project.bill`) needs a customer, an hourly rate, a service product
  and a workspace with sales. The unbilled hours up to a day are claimed with
  a pending draft id, then become one resumable draft sales order, a line per
  task at the rate, in the project's company, through sales'
  `draft_order_with_id`. Confirming the claim
  marks the hours with that order's id and refuses if any was billed meanwhile.
  A retry resumes a pending claim, so a crash cannot draft the hours twice.
  Cancelling the order (`sales.cancel_order`) unbills its hours through this
  module's hook.
- A service line of a draft sales order can be marked (`project.arm_sale_line`)
  to open a project. Confirming the order opens one project and one task for
  that line, each recording the line, and the line recording both. A line that
  was not marked, and a line that is not a service, opens nothing. Marking the
  same line again changes nothing. Billing the project's hours is separate.
  Hours on a project a service line opened become one draft invoice line
  each, at that sales line's price, in the project's company, and only once. The project shows what
  those hours cost (the hand-entered hourly cost) against what was invoiced.

## Screens

Projects; a project (its card corrected in place, the board, where it
stands, its hours, and billing); a task (corrected in place, its hours
logged); a line of hours (corrected in place, removed); My timesheet (a
week of one's own hours, each day's total, a line logged). Where the
workspace keeps staff cards, each day of the timesheet also carries the
hand-entered cost of one hour of that person's time, in whole kuruş. That
figure is not the project's billing rate.

## Tested

`tests/company.rs` (two companies, raw record-session writes and migration),
`tests/rules.rs` (each rule tried and refused, two workspaces, eight writers
at once), `src/apps/server/src/project_walks.rs` (from hours to the draft
order and back), `just rehearse timesheets` (eight lines of four hours at once
on a real database, over two servers) and `src/apps/web/tests/projects.spec.ts`
(at a phone's width and a laptop's).
