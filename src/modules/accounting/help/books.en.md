+++
id = "accounting.books"
module = "accounting"
lang = "en"
title = "The e-Defter file and VAT return are prepared outside XL"
screens = ["accounting.trial_balance"]
asks = ["download the berat", "e-ledger for a closed month", "sign the berat"]
+++
XL does not prepare or submit the e-Defter (e-ledger) file or the VAT return (KDV-1). An approved provider makes the e-Defter file and its berat. XL keeps the journal, and for a month this screen gives the trial balance.

Ba-Bs forms are no longer filed for September 2024 or later periods.

## How to do it
1. Open **Trial balance**.
2. Choose the days and show the rows. Take the screen away as a spreadsheet or a printed page, as before.
3. Give it to your accountant. The e-Defter file and its berat come from an approved provider, not from this screen.

## Good to know
- Nothing here is signed. This build holds no signing key, and the server does not sign.
- There is no send button. The download on this screen is the trial balance, and it draws no credit.
- An open month is not turned into a file either. The books can still change.
