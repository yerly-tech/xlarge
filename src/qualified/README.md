# xlarge-qualified

Qualified electronic signatures on a PDF, checked against somebody who wants us
to take a paper that says something else. That attacker has the PDF we handed
out and loads a file back to us. They can write any bytes they like after ours,
in any order and as often as they like, before the signature and after it, and
they can buy timestamps or make their own. They cannot change what we handed
out: the caller gives us the original from its own store, it was written by our
own typesetter, and a file that was not is refused before anything else is
looked at. They cannot sign as the person we named, and they cannot make a
listed root vouch for them. A person who really signs is not trusted either:
what they sign has to be our report and nothing beside it.

The private key never comes here, this crate opens no socket, and neither
community server depends on it.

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

Each of them first asks whether the original is a file of ours, by its shape.

Before a page is handed out, `ready_to_sign` asks the same of it, so that
nobody signs a page that would be refused when it comes back.
`with_signature_place` asks it too and puts an empty place for the signature on
a page of the report. The product uses neither yet.

`Trust` holds the roots, any extra intermediates and the accepted timestamp
policies. They are the caller's configuration. Nothing here fetches a root.

## What is decided

1. **The original.** Only a file our own typesetter wrote is an original. Its
   shape was measured on the reports, invoices, labels, rolls and long lists the
   product writes, with typst 0.15.1:
   - the header typst writes, then the objects 1 to n in that order with nothing
     between them, each once, none packed, all of generation 0;
   - one classic cross-reference, written the one way typst writes it, and a
     trailer with `/Size`, `/Root`, `/Info` and `/ID`, where `/Size` is one
     more than n; then the end of the file;
   - no form, no field and no annotation but links, and at most one empty place
     for a signature, exactly as `with_signature_place` writes it;
   - nothing that a viewer which rebuilds the file would find beside that: no
     `4 0 obj`, no `trailer <<` and no `/Root 1 0 R` in a title or a picture.

   The printer keeps that promise and not the reader. A title such as "Lot 4 0
   objects" is a good title, so `xlarge_platform::report` writes it in
   hexadecimal digits, which say the same and look the same. It finds the words
   with the code this check uses (`xlarge-pdf-words`). A JPEG with such words in
   its comments or its record of where it was taken loses those texts and keeps
   its colour profile and the way up. If they are still in it, or in any other
   stream, the same bytes are written in digits behind `/ASCIIHexDecode`. A page
   without such words is what typst wrote, byte for byte.
   In the metadata, which is XML, the letters of such words are written as
   numbers, only where they are text: `&lt;` is one letter, and a tag stays as it
   is. A reader of XML finds the same title, author and keywords.
   One thing cannot be said in other words: a name in somebody else's PDF whose
   pages were added to ours, such as a drawing called `/Info`. `ready_to_sign`
   refuses that page before it goes out (`qualified.cannot_go_out`).

   Everything else is `qualified.not_written_here`. A test typesets every kind
   and checks it (`pdf::ours::tests::what_typst_writes_has_the_shape_of_ours`),
   so a typst that writes another shape fails there and not at a customer.
2. **The file.** The original is an unchanged prefix. What follows is read as
   whole revisions, byte by byte: objects, a cross-reference that names exactly
   those objects, a trailer. A byte that belongs to nothing is refused, and so
   is an object nothing uses. An object under an old number may differ only
   where a signature must touch it: the catalog's form and evidence, one page's
   list of annotations, the form's list of fields, the structure tree's entry
   for the field, and the dates and producer in the document information.
   Metadata may be rewritten when its title, author, description and keywords
   stay, and what it says of rights. An old object gets no reason from a new reference to it: the same place led to
   it before and it is still the same kind of thing, or its number was free.
   What programs write beside a signature is measured (below) and taken as it
   is: the length of the metadata as a number of its own, the order of the tab
   key on the page, the structure's list of numbers as a new object with the old
   numbers in it (they rise, none is there twice, and a list that says which it
   begins and ends with is right), the keywords a second time one by one, a font that is only
   called one, and a note that covers nothing and is on no page. pyHanko's first
   object begins right behind our last word. A viewer that rebuilds the file may
   miss it and then shows the page without it, which is the page as it was.
   After the signature the information and the metadata may still be written
   again where they were, because programs built on iText do that each time
   they save, also when they only add evidence.
   A second check asks for no reasons. It follows everything a page shows or
   runs from the page tree of the original, and refuses when any of it is not
   the same bytes with the same meaning in a later revision.
   **Two readings, one document.** A viewer that stumbles over the
   cross-reference rebuilds the file from the objects and trailers it finds.
   So the file is read twice: as its cross-references say, and as such a viewer
   does it. The second reading takes every heading of an object, every trailer
   and every packed object that Poppler, pdf.js or MuPDF would take, and the
   last of each number counts. Both readings have to find the same objects at
   the same places and the same root. Any difference is a refusal. A word that
   makes no object and no trailer is no difference, so a certificate may give
   `/stream.crl` as an address and a reason may speak of a trailer.
   **Every stream after our bytes is what it says.** A signature brings streams
   of few kinds: a certificate, an answer or a list, each read to its last
   byte; metadata; the drawing of a signature; packed objects and the
   cross-reference. Any other stream is refused, and so is one whose `/Type`
   says something else.
   **A cross-reference after our bytes is written one way.** Its `/Size` is one
   more than the highest number in the file, no less and no more: a viewer that
   cannot make room for more gives the cross-reference up and rebuilds the file.
   Every object has generation 0. Compressed, it has `/FlateDecode` or no filter,
   no `null` in a list, columns no wider than one, five and two bytes, and free
   rows that point inside the file. As a table it has no room in it. The end is
   `startxref`, the number, `%%EOF` and at most two line ends.
   **What says what an object is stands in the object.** A type, a subtype, a
   field type or a flag behind a reference is refused and never passed over.
3. **What a reader sees.** A signature drawn on the page is refused, because a
   drawing can cover a result. It is allowed only in an empty signature field
   the original already had, and only for the one signature. Nothing that is
   filled or added after it may be seen, and a timestamp never: anybody can buy
   one. The form may gain how fields are drawn (`/DA`, `/DR`): PDFBox writes both
   into every form it opens, and nothing in a report of ours listens to them.
   After the signature the form gains nothing else but its fields and its
   signature flags. The place for the signature may gain what programs write
   into it: its page, a name, a border, a colour, how it looks while it is
   pressed, which fields it locks, its element in the structure, a picture, and
   the flags that make it print, read-only and locked or not (4, 68, 132 or 196).
   A place with nothing to see may be locked and not printed (128), as iText 8
   writes it.
   A border is nought or one wide. A place
   that was added hidden is not shown later. A picture is seen only in the place
   of ours, and only its own description is checked, not what it draws.
   **What a reader hears.** A screen reader, and a program that takes the text
   out of a page, follow the structure and not the drawing. An element that
   came after our bytes says where the place of a signature is and has no words
   of its own. It names its type, its kind (`/Form`), the element that really has
   it among its kids, the page and its kids. A kid is a reference to the
   signature's widget: `/Type /OBJR`, `/Obj` and at most the page that lists the
   widget. It may stand behind one reference, and none leads further. Any other
   key is a refusal, in the element and in its kids. The elements that were
   there keep all they say, and so do the language, the names of the kinds
   (`/RoleMap`, `/ClassMap`) and the title.
   Once the file is signed, the field of a stamp brings no text but the name
   every field has to have (`/T`) and the word `Timestamp`, with which pyHanko
   describes it (`/TU`). The stamp itself gives no name, reason, place or
   contact. The person who signs may say all that, because they sign it.
4. **The signature.** Exactly one approval signature. Its byte range covers the
   whole revision except its own contents. After it only evidence and document
   timestamps may come. A certifying signature is refused. A timestamp kept beside
   the notes on a signature (`/VRI` with `/TS`) is read and has to be a timestamp
   token to its last byte, but it proves no time here.
5. **Algorithms.** RSA of 2048 bits and up with PKCS#1 v1.5 or PSS, ECDSA on
   P-256 and P-384, SHA-256, SHA-384 and SHA-512. SHA-1 signs nothing here. An
   OCSP question still names its certificate by a SHA-1 hash, because that is
   the form every responder answers (RFC 6960). It is a name, not a proof.
6. **The certificate.** A chain through intermediates to a listed root, each
   link with its dates, its right to sign certificates and its path length. The
   signer's certificate is for signing, says it is qualified, is not a seal's,
   and carries the national id of a named person. If it insists on extended
   purposes (critical), one of them has to be signing documents, e-mail or
   anything. If it only mentions them, one has to be a person's: a certificate
   for a web server and nothing else signs no report. An authority below the
   root has to say that its key signs certificates, and the purposes it names
   hold for everybody under it, whether it insists on them or not: signing
   documents, e-mail, logging on or anything. What a listed root leaves out is
   the caller's decision.
   The person's number may be written alone or as ETSI EN 319 412-1 does,
   `PNOTR-` or `IDCTR-` before the eleven digits. A number of another country
   is compared with its front, as it is written.
7. **Revocation.** An OCSP answer or a CRL counts when the issuer signed it, or
   a responder the issuer delegated, when it is about this certificate, and
   when it is in date for the moment it is asked about. No usable answer means
   "could not be checked". Every certificate below the root is asked about.
   One rule holds for the dates of both kinds: the certificate began, then
   comes the time the answer is of, then it was signed, then it is used, and
   then it ends. Whoever signed it was in date when signing and when it is
   used. Two clocks may be five minutes apart. An answer in any other order is
   no answer.
   When an answer says since when the key is thought to have been stolen, the
   earlier one of that day and the day of the revocation counts. An answer
   with a part that has to be understood and is not is no "good" from
   anybody. A list of changes only is not a list.
8. **Time.** Without a stamp we trust, the moment is now. With one, it is the
   time the stamp proves: a certificate revoked after that time still signed
   validly, one revoked before did not. This is ETSI EN 319 102-1 V1.3.1,
   5.5.4, step 4 a: without a trusted time the best time known is now, so a
   key that was stolen counts as stolen from the start. When an answer says that
   a key was stolen but not since when, the same rule holds with the day of the
   revocation: a signature stamped before that day stands, because it is the
   earliest day anybody named.
9. **Stamps.** An RFC 3161 request with a nonce. The reply must carry the same
   nonce and imprint, an accepted policy, a certificate that is for time
   stamping only, and a chain to a listed root.
10. **Hostile input.** Sizes, nesting, counts and offsets are bounded and
   nothing panics. A value that is not what it should be is a refusal and
   never something to go on without: what says how a stream opens is written
   in the stream's own dictionary, and a classic table does not follow a stream.
11. **Work.** The file is hashed once for each algorithm and each answer, list
   and link between certificates is checked once, however many stamps lean on
   it. An answer costs the signatures it makes us check, at most five, and a
   string its bytes; what one revision left as it was is not copied for the
   next. A signature and a stamp may be written in pieces of two bytes, one
   inside the other, so each of their bytes costs as much as forty-eight that are
   only hashed. The sum is counted, both readings and the look at the original in
   it, and a file that needs more than about a second and a half of one core is
   refused, on every machine or on none. Its limits: 96 MiB, 64 revisions, 20 of
   them after the signature (files in use have fewer than ten, and each renewal
   takes two), 512 pieces of evidence, 24 MiB for one list, 128 KiB for one OCSP
   answer (real ones are a few kilobytes), 8 MiB for one string and so for one
   signature, 250,000 added values, and 256 KiB for the metadata.

Each refusal has its own key and a sentence in Turkish, English and German.

## Not here

Screens, a provider's name or account, e-seals, mobile signatures, keys on a
server and the program that signs.

## What is still refused

Each of these may be a good signature. The product says that it could not take
it, and what to do where there is something to do.

- A certificate chain with a rule we do not follow yet: names an authority may
  not certify (name constraints, critical or not), policies that have to match
  (policy constraints, inhibit any policy), or any other extension marked as
  one that must be understood. The person reads that the product cannot check
  it yet, and not that the signature is wrong.
- Keys on other curves: P-521, the brainpool curves, Ed25519 and Ed448. The
  same sentence. RSA-PSS with a salt that is not as long as its hash is refused
  as an algorithm outside the list.
- A signature or a stamp that is drawn on the page, except the signature in the
  place the report has for one.
- A place whose picture keeps its size or its direction when the page is zoomed
  or turned (the flags "no zoom" and "no rotate"), because it then leaves its
  place and may cover a result. The person signs in the place without changing
  how it behaves, or signs without a picture.
- An empty field that was added and that nobody signed. It says that one more
  person should sign, and one report has one signer here. OpenPDF leaves one
  behind when it is told to sign in a field without a size: it adds a second
  field instead. The person signs in a field that has a size and is ours, or
  adds none.
- A second person's signature. One report has one signer here.
- A file that was saved in another shape: rewritten as a whole, or with
  comments or wide gaps between its parts. The person signs the downloaded
  file again and saves it with the signing itself, not with "save as" or
  "print".
- A file with more than 20 revisions after the signature. The person loads the
  file as it was right after signing.
- An original that our typesetter did not write as it stands. An invoice with its
  Factur-X data inside is one: another library writes that file again. A page
  with somebody else's PDF behind it, in which a drawing is called `/Root` or
  `/Info`, is another. The person prints that PDF into a new PDF
  and adds the new one; `ready_to_sign` says so before anybody signs.
- A table after a compressed cross-reference, or both at once (`/XRefStm`): a
  viewer follows the one or the other, and they may name two files. Our own files have
  a classic table, and iText 5, OpenPDF and PDFBox add a classic table to such a
  file. A compressed cross-reference after our table, as Acrobat may write it, is
  taken. So the refused order comes up only when a second program saves the file
  after one that compressed. The person signs the downloaded file with one
  program. No program we measured writes either into a file of ours.
- A `/Size` that leaves room for numbers nobody uses. A viewer that cannot make
  that room rebuilds the file. No program we measured writes one. The person signs
  the downloaded file with another program.
- A program that adds a file, a script, a layer or any other stream of its own
  beside the signature. The person turns that off, or signs with another
  program.
- A stamp behind the signature that says why or where it was given, or whose
  field is described in words of its own. No program we measured writes that. The
  person loads the file as it was right after signing.
- A reason, a place or a title that holds the heading of an object, such as
  "4 0 obj", or a trailer with its dictionary. The person signs again with
  another text.
- A signature checked in the first hours of a certificate, while the newest
  revocation list is older than the certificate. It is taken as soon as there
  is a newer list or an OCSP answer.
- A revocation answer from somebody whose own certificate has ended by the time
  the answer is used.

Limits to know:

- No real qualified certificate has been tried, Turkish or European: the tests
  hold none. The rules above follow RFC 5280 and ETSI EN 319 412.
- A program that rewrites the PDF instead of appending to it is refused: its
  file is no longer the one we handed out. So is one that leaves unused objects
  behind, but for the two iText 7 leaves.
- Every field needs a name, and its maker chooses it. A viewer that finds no
  description may read the name of a stamp's field aloud. The producer in the
  document information is as free: iText writes it again with each save.
- What real programs write was measured on 2026-12-26 with PDFBox 2.0.37 and
  3.0.8, OpenPDF 1.4.4 and 2.4.1, iText 5.5.13.7, 7.2.7 and 8.0.7, and pyHanko
  0.38.2, on three pages of ours, each with our place for a signature and
  without: seen in the place and not seen, signed at once and into a field that
  was added first, and saved again with evidence, with a stamp and with both.
  Of 576 files 474 are taken. The others are 48 with a drawing where the report
  has no place for one, 24 with an empty field and no signature yet, and 30 in
  which OpenPDF left an empty field behind. Not measured is Acrobat, which has no
  library to run: its files in the tests are written as we know them. No program
  or provider of Turkey has been tried. Kamu SM's own is built on PDFBox since
  2021 and was built on iText before.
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
- [x] every kind of file the typesetter writes has the shape of an original, and
      a file with any other shape is refused at once (`pdf::ours::tests`,
      2026-12-26)
- [x] an update that hides or replaces content, and a second signature
      (`pdf::tests`, 2026-12-24)
- [x] truncated and random files
      (`pdf::tests::truncated_and_random_files_are_refused_and_nothing_panics`,
      2026-12-24)
- [x] a lasting file, its renewal, and its check years later without a network
      (`lasting::tests`, 2026-12-24)
- [x] a second document hidden for a viewer that rebuilds the file, each rule
      alone and all together (`pdf::hidden`, 2026-12-26)
- [x] the second reading finds what Poppler, pdf.js and MuPDF find
      (`xlarge-pdf-words`, 2026-12-26)
- [x] every page the product prints can be signed, whatever words stand in its
      title, its names, its lines and its pictures, chosen and at random
      (`pdf::printed`, `xlarge-pdf-words`, 2026-12-26)
- [x] an element, a field and a stamp that came after our bytes bring no words,
      key by key, with the signature, in the place that was there and behind the
      signature; the numbers of the structure rise (`pdf::spoken`, 2026-12-26)
- [x] a reader of XML finds the same title, author and keywords in 20,000 random
      packets before and after the words are written as numbers
      (`xlarge-pdf-words`, 2026-12-26)
- [x] sixteen files that PDFBox, OpenPDF, iText and pyHanko wrote after a page of
      ours have a shape that is taken, the twelve of them without a stamp are
      made to last, and one step away from each new shape is a refusal
      (`pdf::real`, `fixtures/programs`, 2026-12-26)
- [x] a report of ours signed and saved as iText 5, OpenPDF, PDFBox and Acrobat
      do it is taken and made to last
      (`pdf::honest::a_page_of_ours_signed_by_any_program_is_taken_and_lasts`,
      2026-12-26)
- [x] 770,000 random changes to good files in fifteen minutes, a third of them
      to a compressed cross-reference and the streams it leads to: none panics,
      none takes 0.01 s, and Poppler shows nothing new for the 14,364 that are
      taken (`pdf::forged::random_changes_are_refused_or_change_nothing`,
      ignored, release build, 2026-12-26)
- [x] the heaviest uploads take less than half a second on an Apple laptop, the
      second reading in it
      (`heavy::the_heaviest_uploads_stay_within_time_and_memory`, ignored,
      release build, 2026-12-26)
- [x] OpenSSL 4.1.1 agrees on the extracted signature, timestamps and answers, and
      this crate takes what OpenSSL signs, answers and stamps
      (`just test-lib xlarge-qualified "openssl_tests -- --ignored --nocapture"`,
      2026-12-25)
