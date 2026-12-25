# xlarge-qualified

Qualified electronic signatures on a PDF. The private key never comes here,
this crate opens no socket, and neither community server depends on it.

`issue` signs with a card that answers through this product. The rest of this
page is the second road: a person downloads our PDF, signs it with any program
on their own computer, and loads it back.

## The question

Is the loaded file ours, whole, and signed by the right person with a
certificate that was good at that moment? And can the same file answer that
again in ten years, with nothing but itself and the listed roots?

## The four calls

| Call | What it does | Network |
|---|---|---|
| `check_loaded` | compares the file with the original bytes, checks the signature, the certificate, the person and the revocation answers | through the caller's `Answers` |
| `make_lasting` | the same check, then writes the evidence (DSS) and a document timestamp over it: PAdES B-LTA | `Answers` and `Stamper` |
| `renew` | adds the evidence for the last stamp and a further stamp, before the last stamp's certificate ends | `Answers` and `Stamper` |
| `check_carried` | checks a lasting file from what it carries, at the time its stamps prove | none |

`Trust` holds the roots, any extra intermediates and the accepted timestamp
policies. They are the caller's configuration. Nothing here fetches a root.

## What is decided

1. **The file.** The original is an unchanged prefix. What follows is read as
   whole revisions, byte by byte: objects, a cross-reference that names exactly
   those objects, a trailer. A byte that belongs to nothing is refused, and so
   is an object nothing uses. An object under an old number may differ only
   where a signature must touch it: the catalog's form and evidence, one page's
   list of annotations, the form's list of fields, the structure tree's entry
   for the field, and the dates and producer in the document information.
   Metadata may be rewritten when its title, author and description stay. An
   old object gets no reason from a new reference to it: the same place led to
   it before and it is still the same kind of thing, or its number was free.
   After the signature the information and the metadata may still be written
   again where they were, because programs built on iText do that each time
   they save, also when they only add evidence.
   A second check asks for no reasons. It follows everything a page shows or
   runs from the page tree of the original, and refuses when any of it is not
   the same bytes with the same meaning in a later revision.
2. **What a reader sees.** A signature drawn on the page is refused, because a
   drawing can cover a result. It is allowed only in an empty signature field
   the original already had.
3. **The signature.** Exactly one approval signature. Its byte range covers the
   whole revision except its own contents. After it only evidence and document
   timestamps may come. A certifying signature is refused.
4. **Algorithms.** RSA of 2048 bits and up with PKCS#1 v1.5 or PSS, ECDSA on
   P-256 and P-384, SHA-256, SHA-384 and SHA-512. SHA-1 signs nothing here. An
   OCSP question still names its certificate by a SHA-1 hash, because that is
   the form every responder answers (RFC 6960). It is a name, not a proof.
5. **The certificate.** A chain through intermediates to a listed root, each
   link with its dates, its right to sign certificates and its path length. The
   signer's certificate is for signing, says it is qualified, is not a seal's,
   and carries the national id of a named person. If it insists on extended
   purposes (critical), one of them has to be signing documents, e-mail or
   anything. An authority below the root has to say that its key signs
   certificates, and the purposes it names hold for everybody under it. What
   a listed root leaves out is the caller's decision.
6. **Revocation.** An OCSP answer or a CRL counts when the issuer signed it, or
   a responder the issuer delegated, when it is about this certificate, and
   when it is in date for the moment it is asked about. No usable answer means
   "could not be checked". Every certificate below the root is asked about.
   When an answer says since when the key is thought to have been stolen, the
   earlier one of that day and the day of the revocation counts. An answer
   with a part that has to be understood and is not is no "good" from
   anybody. A list of changes only is not a list.
7. **Time.** Without a stamp we trust, the moment is now. With one, it is the
   time the stamp proves: a certificate revoked after that time still signed
   validly, one revoked before did not.
8. **Stamps.** An RFC 3161 request with a nonce. The reply must carry the same
   nonce and imprint, an accepted policy, a certificate that is for time
   stamping only, and a chain to a listed root.
9. **Hostile input.** Sizes, nesting, counts and offsets are bounded and
   nothing panics. A value that is not what it should be is a refusal and
   never something to go on without: what says how a stream opens is written
   in the stream's own dictionary, a reference names its object by both
   numbers, and a classic table does not follow a stream.
10. **Work.** The file is hashed once for each algorithm and each answer, list
   and link between certificates is checked once, however many stamps lean on
   it. The sum is counted, and a file that needs more than about a second and
   a half of one core is refused, on every machine or on none. Its limits:
   96 MiB, 64 revisions, 512 pieces of evidence, 24 MiB for one list, 128 KiB
   for one OCSP answer (real ones are a few kilobytes), 8 MiB for one string
   and so for one signature, 250,000 added values, and 256 KiB for the
   metadata.

Each refusal has its own key and a sentence in Turkish, English and German.

## Not here

Screens, a provider's name or account, e-seals, mobile signatures, keys on a
server and the program that signs.

Limits to know:

- No real qualified certificate has been tried, Turkish or European: the tests
  hold none. The rules above follow RFC 5280 and ETSI EN 319 412.
- A program that rewrites the PDF instead of appending to it is refused: its
  file is no longer the one we handed out. So is one that leaves unused objects
  behind. No real signing program or provider has been tried yet.
- A file `issue` signed is checked by `check_signed_pdf`, not by these calls.
- The issuer may delegate its answers to a responder. Whether that responder's
  own certificate was revoked is not asked.
- The addresses in `Answers` come from a certificate that reaches a listed
  root. The caller still decides what its network may reach.
- `make_lasting` and `renew` use one paid stamp each.

## How it is proved

Every file, certificate, answer and stamp is minted in the tests.

- [x] one good file per algorithm, and one byte changed in each region
      (`loaded::tests`, `signed_data::tests`, 2026-12-24)
- [x] another person's certificate, an ended one, an unknown root
      (`loaded::tests::a_certificate_that_is_not_the_right_one_is_refused`,
      2026-12-24)
- [x] revoked before the stamp, and revoked after it
      (`loaded::tests::a_revoked_certificate_signs_only_before_and_only_with_proof`,
      2026-12-24)
- [x] a stale OCSP answer, one signed by a stranger, a silent source
      (`loaded::tests`, `revocation::tests`, 2026-12-24)
- [x] an update that hides or replaces content, and a second signature
      (`pdf::tests`, 2026-12-24)
- [x] truncated and random files
      (`pdf::tests::truncated_and_random_files_are_refused_and_nothing_panics`,
      2026-12-24)
- [x] a lasting file, its renewal, and its check years later without a network
      (`lasting::tests`, 2026-12-24)
- [x] OpenSSL 4.1.1 agrees on the extracted signature, timestamps and answers, and
      this crate takes what OpenSSL signs, answers and stamps
      (`just test-lib xlarge-qualified "openssl_tests -- --ignored --nocapture"`,
      2026-12-25)
