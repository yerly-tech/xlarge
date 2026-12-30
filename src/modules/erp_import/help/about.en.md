+++
id = "erp_import.about"
module = "erp_import"
lang = "en"
title = "Import from another ERP"
screens = ["erp_import.load"]
asks = ["how do I load an export from another ERP"]
+++
The owner can import partners, products, accounts, invoices, invoice PDFs and opening balances from another system.

## How to do it
1. Open **Import from another ERP**.
2. Attach each export. A spreadsheet is a CSV, an .xls or an .xlsx. The invoice PDFs are one zip.
3. For opening balances, enter the **Opening day** here.
4. Press **Dry run**. It lists what would be created, left, refused or skipped, and it writes none of it.
5. Press **Load** and confirm. XL checks the files from the last dry run again before importing.

## Good to know
- Only the owner can dry-run or load, and not while a delegation is in their hand.
- A second load of the same files leaves those rows and does not post the opening entry again.
- A file that changed, or a different opening day, needs a new dry run before it can be loaded.
- A dry run is loaded in the company it was made in. After switching to another company, dry-run the files there.
- A credit note is refused and listed. A vendor bill is skipped. It is not loaded as a purchase invoice.
- The partner must be a customer or both a customer and a supplier. The dry run also checks partners this import would create.
- Keep the original invoice number. Use up to 40 characters from A–Z, 0–9, dots, dashes and slashes. Start with a letter or digit. The dry run refuses a number already used in this company or repeated in the file.
- The dry run refuses a partly paid invoice dated after today. It also refuses totals that disagree with the lines after applying the workspace’s tax and rounding settings.
- An account code starts with three digits. Separate any further groups of letters or digits with dots. Invalid codes are refused.
- In a spreadsheet, keep the code, tax number, barcode and phone columns as text. A number a spreadsheet stored has already lost its leading zeros.
