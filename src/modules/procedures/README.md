# procedures

Versioned procedure templates and their executions, approved by a second
person (spec 107).

| | |
|---|---|
| Edition | community (the core's since spec 207 step 3.B) |
| Group | quality |
| Depends on | nothing |
| Schema version | 2 |

It came from the old commercial tier with amendment 1 of spec 207 ("what two
or more verticals can use belongs to the core"). A controlled procedure and
its approved run serve any business that works to written instructions.

## The rules

- A procedure is opened as a **draft** with its steps, one `instruction |
  check` a line, numbered as they are added (at most forty).
- **Activate** freezes it: an active procedure takes no more steps, and the
  schema refuses a step written behind the action's back
  (`procedures.active`). **Revise** opens the next version as a draft with
  the steps copied; one draft at a time per code.
- An **execution** starts only from an active version, takes a number from
  the `procedures.execution` series (`EXE-0001`), and copies the steps and
  the version, so a later version does not change it.
- The operator who started it records each check once
  (`procedures.already_checked`; the schema keeps it, `procedures.kept`) and
  completes it when every step is checked.
- **Review** and **approve** are somebody else's: the action and the schema
  both refuse the operator's name (`procedures.four_eyes`). An approved
  execution is kept as it is.

Nothing is deleted.

## Tested

`tests/it.rs`: an active procedure freezes and an execution copies its
version; an execution is approved by somebody else and a recorded check is
kept, through the actions and against direct writes. The unit tests parse the
manifest, the four screens and the help article in three languages.
