+++
id = "accounting.books"
module = "accounting"
lang = "en"
title = "e-Defter, the VAT return and Ba-Bs are made outside XL"
screens = ["accounting.trial_balance"]
asks = ["download the berat", "e-ledger for a closed month", "sign the berat"]
+++
XL does not make the e-Defter (e-ledger) file, the VAT return (KDV-1) or the Ba-Bs forms, and it sends none of them. An approved provider makes the e-Defter file and its berat. XL keeps the journal, and for a month this screen gives the trial balance.

## How to do it
1. Open **Trial balance**.
2. Choose the days and show the rows. Take the screen away as a spreadsheet or a printed page, as before.
3. Give it to your accountant. The e-Defter file and its berat come from an approved provider, not from this screen.

## Good to know
- Nothing here is signed. This build holds no signing key, and the server does not sign.
- There is no send button. The download on this screen is the trial balance, and it draws no credit.
- An open month is not turned into a file either. The books can still change.
