# documents

The laboratory's controlled documents and its contracts (spec 021).

## What it holds

- **Documents** (`document`, `document_revision`), `DOK-2026-0001`: a title,
  a category, a partner it concerns, a note, and its content — the file
  itself, uploaded through the platform's attachments, and/or a reference to
  where the original is. A file is PDF, Office, a picture or text, recognised
  from its bytes, and always handed back as a download. What a document says —
  its title, its file, its reference — changes only by publishing a new
  version, which keeps the one before exactly as it was; the database refuses
  any other change. A document is recalled once, with a reason, and then takes
  no new version and is never deleted. Thirty days before its review date the
  managers are told, once per date.
- **Folders** (`document_folder`, `document_in_folder`): a tree; a document is
  filed in several folders, once in each, and filing it touches nothing about
  it. A folder cannot sit inside itself or inside a folder under it, and two
  moves at once cannot close a cycle. A tree deeper than 64 levels is refused.
  A deleted folder's subfolders move to the root, and a document filed
  only there is on the list of documents in no folder — never lost.
- **Required reading** (`document_reading`): the version in force handed to a
  person, or to everybody with a role at that moment, once each; each person
  finds it under "My reading" and acknowledges it on the document's screen,
  once — nobody else can. The document shows how many were handed it, read it
  and are still to, counted from the rows.
- **Signature requests** (`signature_request`): somebody named, with an
  address, asked to sign a document; pending, then signed with the time or
  declined, each only from pending. A tracker — the enterprise e-signature
  (P5) adds the signing.
- **Contracts** (`contract`, `contract_amendment`), `SZL-2026-0001`: a
  customer's or a supplier's agreement with a partner, its dates, value and
  currency, renewal, and the document that holds its wording. A draft, then
  in force, expired (and renewed) or terminated, and nothing else; a step
  moves nothing with it. Past the draft, every change of terms keeps the terms
  before in its trail, written by the database. Expiring soon — in force and
  ending within thirty days — is worked out when asked, and the managers are
  told thirty days ahead, once per end date. Automatic terms repeat on
  their end date by the confirmed number of months. Whole calendar
  terms are suggested on the form. An end edit resets the anchor.
  Missing lengths, including older contracts, require manual review.

- **Posted and printed** (`dispatch`): the provider's reference and state of a
  letter or a printed sales order. It belongs to the company of the order, of
  the record the letter is about, or else of the file it posts (spec 189).

## Screens

Documents (`documents.documents`, by state, and a new one with its file),
the documents in no folder (`documents.unfiled`), one document
(`documents.document`: its details, a new version, folders, handing out,
signatures, recall, the download), an earlier version (`documents.revision`),
folders (`documents.folders`) and one folder (`documents.folder`), my reading
(`documents.my_reading`), one signature request (`documents.signature`),
contracts (`documents.contracts`, by state, kind and expiring soon) and one
contract (`documents.contract`), and a card of a partner's contracts on its
screen (`documents.partner_contracts`).

## Not here yet

- The knowledge base: year two.
- A signature with legal weight: the enterprise e-signature, P5.
- Search inside the files: year two.
