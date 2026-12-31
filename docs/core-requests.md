# Core requests

What a module that joined the core (spec 207, amendment 1) still needs from
the core before everything it brought runs against a core build alone. Each
entry says what did not come across, why, and what would let it come.

## esign: the signature walk (spec 207 step 3.B)

**Not moved:** `walk-esign.spec.ts`, the old commercial tier's Playwright walk
of the signature screens (from `xlarge-enterprise` at `fc935dd5`). It is not
in `src/apps/web/tests/`.

**Why.** The walk makes something to sign by creating a laboratory sample
(`lab_samples.ask`, `lab_samples.decide`, `lab_samples.receive`) and signs
that sample's report. In a core build there is no such module, and there is
nothing else to sign either:

- a `report` is what the host's `esign::reports::ReportSource` answers, and
  the community server wires none (`src/modules/esign/src/reports.rs`), so
  every report is `esign.no_such_document`;
- a `certificate`, `validation`, `calibration` or `notebook` is the frozen
  document the same source answers (`ReportSource::frozen`), and with none
  wired there is none; the modules that keep those documents are
  `xlarge-lims`'s.

So the key, the matrix, the list and the verification page's "not found" run
in the core, but no signature can be made there, and the walk's signing half
and its "found" verification cannot pass.

**What would let it come.** A document of the core's own that esign can
sign: a core module that answers a `ReportSource` wired in the community
server (a quality record, say, through the one-line port pattern of ADR
0050). Then the
walk signs that instead of a sample and joins the core's web walks. Until
then the walk belongs with the vertical that wires a source (`xlarge-lims`,
through its `lims_bridge`), which is where a laboratory report is signed.

Since step 3.C the core does sign one document of its own: `qms`'s annual
quality report, through esign's published `sign_bytes`, which needs no
source. The qms walk (`src/apps/web/tests/qms-report.spec.ts`) makes that
signature in a core build. The esign walk's list, one-signature and
verification screens could be walked over it; that rewrite is not done here.

## qms and recall: what `lims_bridge` must now do (spec 207 step 3.C)

**Moved:** everything of `qms` and `recall`, and `walk-qms-102.spec.ts` (as
`qms-report.spec.ts`). Nothing stayed out. Three laboratory ties were cut on
the way, and the laboratory keeps its behaviour only if `lims_bridge` takes
each up in `xlarge-lims`:

- **A result says whose it is.** Quality opens the nonconformity in the
  company the event names: the payload of `lab_results.out_of_spec` carries
  `company`, the id of the sample's company. With none it is the workspace's
  first company's.
- **A result out of specification opens one CAPA.** The tier's `qms`
  subscribed to `lab_results.out_of_spec`; the core names no vertical's
  event. Quality still opens the nonconformity from that event.
  `lims_bridge` subscribes to the same event, after quality's subscriber,
  and calls `xlarge_module_qms::bridges::follow_result(ctx, sample_test)`
  with the payload's `sampleTest`. A second call opens nothing more.
- **A customer rates their own report.** The tier asked
  `lab_samples.partner_of`; the core asks `qms.owner_of_report`
  (`{ id }` → the customer's partner id, or null). `lims_bridge` answers it
  with `lookup::answer`, from the sample's partner.
- **The ISO/IEC 17025 audit clauses.** The core's bank is sown with ISO
  9001:2015's headings. A laboratory that audits against 17025 adds its
  clauses with `qms.add_question`; `lims_bridge` may sow them once.

`recall` needs nothing new: its `evidence` port is the one step 3.3 made, and
`lims_bridge` already wires it.
