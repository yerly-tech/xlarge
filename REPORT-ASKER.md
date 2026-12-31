# Who asked for a write that waited

**What a module calls:** `ctx.asked_by()` (`src/platform/src/context.rs:548`),
account ids, first asker first, without whoever it runs as. An approval effect
reads the same people as `$asked_by` (`approval.rs:416`).

**How it is kept:** `asked_before` on `approval_request`, `proposal` and
`import_job`, `asked_by` on `automation_wait`, `audit_open` and `audit`.
Identity schema 119, all optional, no old row rewritten.

Tests are in `src/platform/tests/asked_by.rs`; each was red before the code,
except the three marked *, written after it.

| Road | Where | Test |
|---|---|---|
| Gated action, its guards, hooks, inner calls | `registry/call.rs:536` | `a_gated_write_and_all_it_calls…` |
| Proposal, one yes and with a gate behind | `registry/call.rs:479` | `a_proposal_names…` |
| Assistant's card | same as gated | `a_card_an_assistant_made…` |
| Second question, three deep | `approval/request.rs:170` | `a_write_three_questions_deep…` |
| Module's own approval | `approval.rs:416`, `call.rs:388` | `an_effect_is_told…` |
| Asked again, read-only module | `approval/request.rs:375` | `a_request_asked_again…` |
| Import: start, load, both, rows too, carried on, hours later | `import/load.rs:91` | six `an_import_…` |
| Lent approval authority | `approval.rs:416` | `a_yes_on_lent_authority…` |
| Only that write; two at once | `Ctx` alone carries it | `a_write_nobody…`, `two_equal_questions…` |
| Deleted account | `audit.rs` `read_back` | `a_deleted_account…` |
| Write cut off half way * | `audit.rs` `close_row` | `a_write_cut_off…` |
| Upgrade, twice | `identity.rs` | `a_request_waiting_since…` |

**Roads the list lacked, covered:** a workspace script (it writes under its own
name), an automation rule and one left for the next pass *, and an agent that
proposes rows of somebody else's import *.

**To decide:** a script's or a rule's write names whoever ran it or set it off
even when nobody had to say yes, as an import does. `Ctx::set_going_by` is the
one place to change that.

**Left:**
- An event's subscriber runs later as the machine and is told of nobody.
- A script or portal customer that asked appears by its own name, not an account.
- Rights lent to an agent take the proposal road; there is no separate test.
- The audit log's answer has `askedBy`; no screen shows it.
- The private background files were not read: the rules close them to me.

**Suite:** run once, in two parts, because `just test-fast` stops at the first
failing crate. Three tests fail, all in code this change does not touch, and all
on fixed 2026 dates that passed at midnight on 1 January 2027:
`rules::a_year_s_quotes_in_figures` and
`rules::a_years_won_value_takes_off_the_loyalty_discount` (sales), and
`every_field_of_every_form…` (server), which types the form's own example day
(`accounting.example.until`) and stops there, so the forms after it were not
checked. They will fail on every branch until their
dates are moved. Clippy ran on the platform and server crates only.
