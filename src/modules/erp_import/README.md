# Import from another ERP

The module reads exports from another ERP: CSV, .xls and .xlsx workbooks, the
other system's own field names, a recorded JSON-RPC reply, and a zip of PDFs.

The owner's load of an export from another ERP (spec 164). The
dry run reads CSV, `.xls` and `.xlsx`, a recorded JSON-RPC `search_read`
reply, and a zip of PDFs, and writes no partner, product, account,
invoice, journal line or PDF. The reply is a file already on disk. The
reader opens no socket, and a method other than `search_read` is refused
so a write is never sent. It remembers
the digest of each file it read. The commit writes the partners,
products, accounts and open customer invoices that dry run accepted,
stores a PDF with the invoice it names, and posts one opening entry on
the day the owner types. A second load of the same files leaves them
and does not post the entry again. A credit note is refused. A vendor
bill is skipped. The dry run and load share the invoice module’s
`check_brought` check for customer status, number format and availability,
payment date and total under the workspace’s tax policy. New partners use
the kind in the file. Existing partners keep their stored kind even when
the file disagrees. Only accepted invoices contribute to the opening
receivable. The screen attaches those files, takes the opening
day, and calls the same dry run and the same commit.

| | |
|---|---|
| Edition | community |
| Group | system |
| Depends on | partners, products, uom, accounting, invoice, tax, currency |
| Schema version | 4 |

## The rules the database keeps

`erp_import_link` remembers one External ID per kind, and `erp_import_preview` remembers
the digest of a file already dry-run. A write that does not move `version`
by one is refused. The dry run writes the digest and no link. The commit
writes a link for each partner, product, account, invoice or opening
day it creates, and the receivable or payable side of an account.
A row that disagrees is refused and left as it was. A PDF is a file on
the invoice, not a link. `erp_import_screen` keeps the attachment ids of the
last dry run the screen could read, and `erp_import_report` keeps the rows
that screen lists. A later commit with no files reads those ids.
`erp_import_preview`, `erp_import_screen` and `erp_import_report` belong to the company the
dry run was made in: each read and write names the company the
owner is working in, so a dry run made in one company is neither listed
nor loaded in another.
