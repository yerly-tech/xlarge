+++
id = "invoice.withholding"
module = "invoice"
lang = "en"
title = "Withholding on an invoice line"
screens = ["invoice.invoice", "invoice.withholding"]
asks = ["withholding on an invoice", "how much the customer withholds", "tevkifat code"]
+++
A line can name a withholding code. The customer then owes the invoice total less the VAT that code withholds.

## How to do it
1. Under **System**, open **Withholding codes**. The Türkiye country package loads the official list.
2. You can’t select a withholding code in **Add a line** yet.
3. The invoice shows **Withheld** and **Open**. Open is the total less what was withheld, less what was paid and what came back. A payment above open is refused.

## Good to know
- The withheld amount is that fraction of the line's VAT, rounded the same way as the VAT: half up, at the currency's places.
- An export line keeps exemption 301 and cannot also carry withholding.
- The UBL file of a withheld invoice is type TEVKIFAT and carries WithholdingTaxTotal from the line's code. The amount payable is the total less what was withheld.
- Posting waits until the posting profile's withheld line names an account. This build names none.
