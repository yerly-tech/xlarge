# Import from Odoo

Odoo is a trademark of Odoo S.A.; Yerly XL is not affiliated with or endorsed
by it. This module reads files exported from Odoo.

The owner's load of an Odoo 17 or 18 Community export (spec 164). The
dry run reads CSV, `.xls` and `.xlsx`, a recorded JSON-RPC `search_read`
reply, and a zip of PDFs, and writes no partner, product, account,
invoice, journal line or PDF. The reply is a file already on disk. The
reader opens no socket, and a method other than `search_read` is refused
so a write is never sent. Odoo Online is not a target. It remembers
the digest of each file it read. The commit writes the partners,
products, accounts and open customer invoices that dry run accepted,
stores a PDF with the invoice it names, and posts one opening entry on
the day the owner types. A second load of the same files leaves them
and does not post the entry again. A credit note is refused. A vendor
bill is skipped. Each invoice is asked of the invoice module through
`check_brought`, the check its write makes: the partner is a customer or
both (also when this load creates it), the shape of its number, the number
free in the company, no payment dated after today, and the total under the
workspace's tax policy. A partner already in the database whose file
changes its kind is refused and left as it was, and the invoice follows the
stored kind. The screen attaches those files, takes the opening day, and
calls the same dry run and the same commit.

| | |
|---|---|
| Edition | community |
| Group | system |
| Depends on | partners, products, uom, accounting, invoice, tax, currency |
| Schema version | 3 |

## The rules the database keeps

`odoo_link` remembers one External ID per kind, and `odoo_preview` remembers
the digest of a file already dry-run. A write that does not move `version`
by one is refused. The dry run writes the digest and no link. The commit
writes a link for each partner, product, account, invoice or opening
day it creates, and the receivable or payable side of an account.
A row that disagrees is refused and left as it was. A PDF is a file on
the invoice, not a link. `odoo_screen` keeps the attachment ids of the
last dry run the screen could read, and `odoo_report` keeps the rows
that screen lists. A later commit with no files reads those ids.
`odoo_preview`, `odoo_screen` and `odoo_report` belong to the company the
dry run was made in: each read and write names the company the
owner is working in, so a dry run made in one company is neither listed
nor loaded in another.
