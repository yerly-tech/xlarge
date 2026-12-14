+++
id = "odoo.about"
module = "odoo"
lang = "en"
title = "Import from Odoo"
screens = ["odoo.load"]
asks = ["how do I load an Odoo export"]
+++
Import from Odoo is the owner's screen for a Community export already taken out of Odoo 17 or 18. Attach the partners, the products, the chart, the invoices, a zip of invoice PDFs, and the opening balances. Type the opening day. The day is not in the file.

## How to do it
1. Open **Import from Odoo**.
2. Attach each export. A spreadsheet is a CSV, an .xls or an .xlsx. The invoice PDFs are one zip.
3. Type the **Opening day**.
4. Press **Dry run**. It lists what would be created, left, refused or skipped, and it writes none of it.
5. Press **Load**. It writes only what that dry run of the same files accepted.

## Good to know
- Only the owner can dry-run or load, and not while a delegation is in their hand.
- A second load of the same files leaves those rows and does not post the opening entry again.
- A file that changed, or a different opening day, needs a new dry run before it can be loaded.
- A dry run is loaded in the company it was made in. After switching to another company, dry-run the files there.
- A credit note is refused and listed. A vendor bill is skipped. It is not loaded as a purchase invoice.
- An invoice keeps its number. It has at most 40 characters: capital letters A to Z, digits, dots, dashes and slashes, starting with a letter or a digit. The dry run refuses any other number, and one another invoice of the file or the company already has.
- The partner on an invoice must be a customer or both. The dry run refuses a partner that is only a supplier, also when this load would create it.
- An account code that is not three digits, then dots, is refused. It is not rewritten.
- In a spreadsheet, keep the code, tax number, barcode and phone columns as text. A number a spreadsheet stored has already lost its leading zeros.
