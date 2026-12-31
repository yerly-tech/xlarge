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

Both ECDSA P-384 (SHA-384) and ML-DSA-65 sign the exact UTF-8 bytes of
the one-line JSON `statement` returned by `esign.verify`. The public page
and API check both signatures, the SHA-256 of the complete public key line
against the key id, and the workspace's indexed `esign.generate_key` audit
entry for that id. Both signatures must hold under the same key.

The statement binds the format, signature id and kind, key id, algorithms,
document digest, document kind and id, printed issuer (when present),
signer's name, meaning and UTC time to the nanosecond.
`signerAccountIdSha256` and `companyIdSha256` each hold the lowercase hex
SHA-256 of the signature id, one LF byte and the respective private id,
all in UTF-8. The ids themselves stay off the public page. Someone who
knows a candidate id can still test it. The link to the signing audit
entry is assigned after signing and is outside the statement.

A successful lookup shows that the workspace key signed that statement.
It cannot tell whether the document in a reader's hands matches the digest.
`signing::check` (also `published::check`) compares the SHA-256 of the supplied
bytes with the signed digest. For an offline check, use a trusted copy of the
workspace public key, verify both signature parts over the exact statement
and compare the document digest. The key and signature encodings are in
`src/halves.rs`.

The workspace signs on behalf of an account. This check cannot establish
who was at the keyboard or independently establish a person's identity.
It trusts the workspace audit records and checks membership by subject
without revalidating the entire chain or an external audit head. Someone
who can rewrite the audit history can falsify key provenance. Someone who
can write past database rules and holds the server's sealing key can also
use the workspace's private signing key. Both are outside this check.

### Earlier signatures

Earlier rows have no algorithm, digest algorithm or key reference. They
use this workspace's original Ed25519 key at `signing_key:the`. A signing
entry naming a newer key rules out that classification. The public lookup
checks the record and encoding only. It returns a `notice` explaining that
the original document is required. With that document, the check compares
the digest and verifies Ed25519 over the bytes alone. The adjacent signer,
time, meaning and other metadata were never signed. This format relies on
the original stored public key and has no signed key id.

### Key changes

The first signature after an upgrade generates a new key automatically.
Manual and automatic generation record the key id before installation.
A lost reply cannot leave an installed key without its entry. A competing
writer can leave an entry for a generated key that never came into use.
Only one key signs at a time (`signing_key_in_use`). The chain and historical
public keys travel with a takeout, so verification survives a rename or
a move to another server.

Both private halves are sealed together. The operator command
`xlarge-server admin tenant reseal-signing-keys` changes the seal, counts
each key it moves and checks that the new server key opens the active key.
If the seal is damaged or unavailable after a restore, signing reports
`esign.key_elsewhere`. “Generate the key” installs a replacement.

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
