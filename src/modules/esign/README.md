# esign

A workspace's signing key and the signatures on its documents (spec 098).
A signature records the digest, the signer, the meaning and the chain entry,
and is never changed.
It belongs to the company of the record it is on (spec 189), found by the
record's id alone; one on a document that is no record yet belongs to the
company it was signed in. The key, who may sign and a person's lock after wrong
passwords are the workspace's.

| | |
|---|---|
| Edition | community (the core's since spec 207 step 3.B) |
| Group | quality |
| Depends on | nothing |
| Schema version | 6 |

It came from the old commercial tier with amendment 1 of spec 207 ("what two
or more verticals can use belongs to the core"): any vertical signs. An
accredited provider's qualified signature, if one is contracted, is not here
(`kind = 'qualified'` is reserved and unused).

## Two ways, and which key

A new signature is made with ECDSA P-384 (SHA-384) and with ML-DSA-65, and
holds only when both do. It names its key, its algorithms and its digest
(SHA-256 of the document). What both halves sign is one line of JSON, the
`statement` that `esign.verify` answers: those names, the digest, and the kind,
document, issuer, signer, meaning and time. So nothing in a signature can be
renamed, and a check without the server needs the public key, the statement and
the document. A key and a signature are one line of text, one part an algorithm
(`src/halves.rs`): a third algorithm is a new name and needs no new table.

A workspace has several keys over time and signs with one
(`signing_key_in_use`). A key's id is the SHA-256 of its public half. The public
half is never changed or deleted. Both private halves are sealed together with
the server's sealing key, and `xlarge-server admin tenant reseal-signing-keys`
seals them again under a new one. It counts what the new one opens, and is an
error when the key that signs is not among them.

A signature from before names none of this. It is Ed25519 over the document's
own bytes, made with the key `the`, and is read and checked as it was. The
upgrade changes neither. The first signature after it makes the workspace's new
key, written in the chain as `esign.generate_key`, and nobody is asked
anything. From then on the database refuses a signature made the old way.
Whether a key works here is asked by opening it. A workspace restored where its
key cannot be opened, or with a damaged seal, says so (`esign.key_elsewhere`),
and "Generate the key" makes a new one.

`signing::check` (`published::check` for another module) also takes the
document's bytes and refuses when the signature is not theirs.

## Where the signed bytes come from

When a signed JSON document carries the printed issuer in its top-level
`companyName`, the signature keeps that name for public verification, up to
the 200 characters a signer's name has. A name that is not text is left out.
Other formats and earlier signatures omit it. Public certificate and
calibration lookups can supply the same field from the frozen document.
The current workspace name never substitutes for a missing issuer.

A report's bytes come from the `reports::ReportSource` a host wires at boot
(`reports::wire`, spec 207 step 3.2). esign names no vertical's crate. With
no source wired there is no report to sign: `esign.no_such_document`. The
community server wires none; a vertical that writes reports wires its own in
its build, and signs a real report in its own tests.

A certificate, a validation, a calibration certificate and a notebook page
are the frozen documents another module stores (spec 099). In the tier esign
read them from that module's tables by name; in the core a module reads only
its own tables (contract rule 10), so they come through the same source,
`ReportSource::frozen(kind, subject)`, whose default answers that there is
no such document. A vertical that keeps them answers them in its source. A
review has no loader yet.

A module that makes a document of its own signs its bytes through
`published::sign_bytes`, with the same matrix, password and lock as
`esign.sign` and no source: `qms`'s annual quality report is signed this way
(spec 102, spec 207 step 3.C), so a core build can make a signature.

## Who may sign

The matrix (`esign.rights`, `esign.grant`, `esign.revoke`) names a role or a
person for one kind and one meaning. A signature outside it is refused
(`esign.not_allowed`), and that refusal is not a wrong password. Three wrong
passwords or app codes lock signing for fifteen minutes without touching the
account's own lock.

## Tested

`tests/two_ways.rs`: each half forged alone, a downgrade, an old signature after
the upgrade, two keys made at once, a key sealed again, and a damaged seal. `src/halves.rs`
measures what one signature costs. `tests/rules.rs`, against a fake report source: the private half is sealed,
a report signed as reviewed keeps the source's bytes and a digest that
changes when a byte does, the chain is whole, a report the source does not
have is not signed, three wrong passwords lock signing without locking the
account, and a made-up signature is not found. The public key checks the
signature offline. A frozen certificate the source keeps is signed over its
bytes, and a kind the source keeps none of is no document. A manager with the right signs; someone without it is
refused, and that refusal does not lock signing.

The screens are the signature list, one signature, and the matrix. Help
`esign.about` is in English, Turkish and German. The server's public
verification page (`/verify/signature/…`, `src/apps/server/src/verify.rs`)
answers `esign.verify` for anyone, with no session. The web walk
`walk-esign.spec.ts` did not come with the module; `docs/core-requests.md`
says why.
