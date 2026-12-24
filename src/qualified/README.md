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
   Metadata may be rewritten when its title, author and description stay.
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
   and carries the national id of a named person.
6. **Revocation.** An OCSP answer or a CRL counts when the issuer signed it, or
   a responder the issuer delegated, when it is about this certificate, and
   when it is in date for the moment it is asked about. No usable answer means
   "could not be checked". Every certificate below the root is asked about.
7. **Time.** Without a stamp we trust, the moment is now. With one, it is the
   time the stamp proves: a certificate revoked after that time still signed
   validly, one revoked before did not.
8. **Stamps.** An RFC 3161 request with a nonce. The reply must carry the same
   nonce and imprint, an accepted policy, a certificate that is for time
   stamping only, and a chain to a listed root.
9. **Hostile input.** Sizes, nesting, counts and offsets are bounded and
   nothing panics.

Each refusal has its own key and a sentence in Turkish, English and German.

## Not here

Screens, a provider's name or account, e-seals, mobile signatures, keys on a
server and the program that signs. A program that rewrites the PDF instead of
appending to it is refused: its file is no longer the one we handed out.

## How it is proved

- [ ] one good file per algorithm, and one byte changed in each region
- [ ] another person's certificate, an ended one, an unknown root
- [ ] revoked before the stamp, and revoked after it
- [ ] a stale OCSP answer, one signed by a stranger, a silent source
- [ ] an update that hides or replaces content, and a second signature
- [ ] truncated and random files
- [ ] a lasting file, its renewal, and its check years later without a network
- [ ] OpenSSL agrees on the extracted signature, timestamps and answers
