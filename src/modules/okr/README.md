# okr

Objectives and key results (spec 124): an objective for a year or a
quarter with an owner (a staff card), active, achieved and back, or
archived; its key results each with a start, a target and the value now,
every value written kept with its day; how far each has come, and the
objective, read from them.

| | |
|---|---|
| Edition | community |
| Group | organisation |
| Depends on | employees |
| Schema version | 4 |

## The rules the database keeps

- A new objective is active; it moves active → achieved → active, or
  active → archived; every write names the version it read; it is never
  deleted.
- A key result's target is never its start; the day of the value now is
  `YYYY-MM-DD`, as a history row's day is; a value written is never changed.
- Removing a key result removes the values written for it.
- An objective and its key results belong to one company (spec 189); history
  is reached only through a key result the session may read.

## The rules the code keeps

- An owner is a staff card of the workspace that has not left (through
  employees' door).
- Progress is (current − start) ÷ (target − start), between 0 and 1,
  exact, and an objective's the mean of its key results', read each time;
  the count of its key results too.
- Changing an objective's words, period or owner never moves its state.
- The value now is the one of the latest day written; a removal of a key
  result takes its history with it, and a second removal is no fault.
- The owner's account writes the values of their own objective
  (`okr.own`); whoever writes objectives writes any.

## Screens

Objectives, one objective with its key results, one key result with its
values.

## Tested

`tests/rules.rs` (two key results at 50 % and 100 % showing 75 %, a count
down, the moves, an owner of another workspace, a removal twice, two
workspaces and companies) and `src/apps/web/tests/okr.spec.ts` (at a phone's width and a
laptop's).
