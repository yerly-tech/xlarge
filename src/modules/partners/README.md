# partners

Customers and suppliers. Every commercial document and every laboratory sample
points at one of these, which is why it is the first module built: in the
previous system thirty-two tables across twenty modules referenced it.

| | |
|---|---|
| Edition | community |
| Group | master data |
| Depends on | nothing |
| Schema version | 16 |

## What it holds

A partner has a code unique inside the tenant, a name, a kind (customer,
supplier, or both), an optional tax number, e-mail, telephone, postal address,
district and city, a person's first and family name as an e-invoice writes them
apart, an archive flag, and a version used for optimistic concurrency. The
address and city are published through the link (`partner.address`,
`partner.city`): a laboratory's report prints the customer's address.

## What another module may ask

`published::by_code` — the partner a customer code names, in any case. It is
how a laboratory's specification line, loaded from a spreadsheet, names the
customer it is for without reading this module's table (contract rule 10).
`published::gln_of` is the GLN stored on one partner, and
`published::gln_for_tax_number` is a GLN of a partner who carries a tax
number. An invoice asks both when it is issued, and keeps them.

## The rules the database keeps

- A code is unique per tenant, and a tenant is a database, so the index is
  simply unique. There is no filter to forget.
- A tax number, where one is given, is one partner's. The unique index is
  what two creates at once collide on. No tax number is not a number, and
  many partners may have none.
- A name cannot be blank or whitespace.
- A kind is one of three values.
- An e-mail address, where one is given, has the shape of an address. The form
  declares `checks = ["email"]` so the browser can say so without a round trip,
  and the importer refuses a bad one in a spreadsheet; the database refuses it
  at every door, with the same `field.not_an_email` on the same box. Blank is
  not a bad address — it is no address, and the column holds nothing.
- `created_at` is read-only once written.
- Codes come from a sequence, not from counting rows: two requests arriving
  together cannot receive the same code.
- An update carries the version it read. If someone else wrote in between, the
  update fails with `partners.stale` instead of overwriting their work.

## Its screen

A row of the list opens the partner (`partners.partner`, spec 009). There is
no Edit button: the name, the kind, the tax number, the address and the rest
are each corrected by clicking the value, one field at a time at the version
the screen read, and a typo in a customer's name is a click and a keystroke.
The code is what documents name it by and is only read. Archiving and
restoring are offered in turn, by what the partner says, and its history is
read back from the audit chain: which fields each write moved, never what the
name, the tax number or the contact were, because for a sole trader those are
a person's and the chain is never rewritten (spec 030). Somebody who may only
read partners reads the same screen with nothing on it to click.

## Bank accounts

A supplier's bank account is where the company's money goes when it pays that
supplier, so `partners.add_bank` and `partners.archive_bank` are money
changes. Both are in `[gates] money`: an agent only
proposes them and no script is granted them. The seed puts both behind a
manager's yes (`action:partners.add_bank`, `action:partners.archive_bank`);
the owner changes or removes that tier on the approvals screen. Both are in
the partner's own history, the IBAN only as set or unchanged.

## Not here

Deleting. A partner that is referenced by any document is archived, never
removed. Its personal data is erased by the platform (spec 030): the owner
asks from the partner's screen, a second person approves, and the fields this
module declares in `[[personal]]` are cleared while the code, the kind and the
documents issued to it stay.

At first sign-in the workspace name replaces the default company's placeholder.
The linked partner is named in the same transaction if it still has a placeholder.
On older workspaces, startup repairs a linked placeholder from an already
named company. A correction already made on the partner stays. Later edits use the ordinary
partner card and leave issued documents unchanged.
