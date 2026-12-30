+++
id = "invoice.issue"
module = "invoice"
lang = "en"
title = "Issuing an invoice"
screens = ["invoice.invoices", "invoice.invoice", "invoice.identity"]
asks = ["how do I bill a customer", "turn an order into an invoice", "cancel an invoice I issued by mistake"]
+++
An invoice tells a customer what you bill them for. It starts as a draft; issued, it takes its number and changes no more.

## How to do it
1. In the menu, under **Commercial**, open **Invoices**.
2. To bill an order, click **Invoice a sales order** and choose the **Sales order**; its lines, currency and note come with it. Otherwise click **New invoice** and enter the **Customer** (supplier-only cards are excluded) and **Days to pay**.
3. On the draft, use **Add a line** to enter a **Product** or **Description**, **Quantity**, **Unit price** and **VAT**.
4. For an invoice in another currency, type the day's rate into **Central Bank buying rate**.
5. Once the sale has a line, click **Issue the invoice**, then **Yes, go ahead**. The invoice takes a number like EAR2026000000001.
6. Take the issued invoice with **Download as PDF** or **Download the UBL-TR file**.

## Good to know
- Use **Rewrite a tax tag** to replace a declaration tag on invoices issued on or after a day you choose, and the log records which lines changed.
- Under **Work with this partner**, set **Receives e-invoices**, **e-Fatura profile** and the **Country** just above **Fiscal position**. The invoice type is **e-Fatura** for e-invoice users, **Export** for goods sold abroad and **e-Arşiv** otherwise. **Registered export** makes the draft IHRACKAYITLI.
- On one line, **Quantity** times **Unit price**, before any discount, must stay below 1,000,000,000,000,000 (1,000 trillion). A larger line is not added: lower the quantity or the price, or split it into several lines.
- An e-Fatura needs the tax number, **City** and **District** of both companies, and **First name** and **Family name** for a person. When one is missing, issuing says whose and which, and takes no number. A draft is saved whatever it lacks.
- An e-Arşiv invoice needs your own company name and tax number under **Invoice identity**, and one of two things about the customer: the tax or identity number, or the **First name** and **Family name**. With the two names and no number, the file carries 11111111111, the number for a buyer who gave none.
- Before a number is taken, the file about to be made is held to the tax authority's rules, whichever kind it is, and so is a credit or debit note. What it would be refused for is said in words, with the line or the party; put that right and issue again.
- A line without VAT needs a reason. In **Fiscal positions**, open a position with the right **Exemption** and select it by name under **Fiscal position** on the partner. You can’t enter new exemption codes on these screens yet.
- A free sample or a line discounted in full has no VAT either, whatever its rate. When nothing else on the invoice is charged at that rate, it needs a code too: 351, not an exemption, is the usual one.
- Code 555 goes only on an invoice where every line has VAT: not beside a line without VAT, not to a public body. With cash rounding on, the difference stands in the totals and not on a line. A **Registered export** carries no withholding, and code 702 cannot be sent yet: a line has no place for the buyer's permit line code it asks for. Codes 801 to 812, for a sale with a special tax base, cannot be issued here yet either.
- On an export draft, choose **Incoterm** and **How it travels** and click **Save delivery terms**: the export file needs both, the product's customs code, the customer's **City** and your own **Tax office**. When one is missing, issuing asks for it and takes no number. With cash rounding on, the difference stands in the export's totals and not on a line, because a line would need a customs code.
- A service sold abroad is not an export: when every line's product is a service, the invoice is an e-Arşiv one with exemption 302 and is not asked for delivery terms. A customer in a free zone who receives e-invoices gets an e-Fatura.
- With **Automatic posting** set to **On the chosen day**, and **Post future drafts on their day** on for the partner, a draft is issued by itself. Saving either one says what the partner lacks for an e-Fatura. A draft refused on its day stays a draft, says why at the top, and tells the managers; the other drafts and the suppliers' bills go on, and it is tried again the next day.
- Before a customer pays an order's down payment, the product asks for everything its invoice will need, so nobody is charged for an invoice that cannot be issued. If the invoice is refused all the same, the money is kept on record: put right what the message names, then confirm the order again. A down payment without VAT takes its exemption code from the customer's **Fiscal position**.
- New down payments are recorded automatically on the down-payment invoice and deducted once from the final invoice. If the receipt is still due, you can refund part of the payment only once the receipt is recorded. You can still refund the full amount. If the order is already confirmed, the down-payment invoice stays open; cancel it yourself if it is not needed. For older payments, check your books before recording anything by hand.
- An invoice to a customer abroad carries no VAT. The export fiscal position sets the zero rate and fills in exemption 301, or 302 for a service; a partner or a country can name another position.
- An invoice to another company of the workspace gives that company its bill in the same moment it takes its number, with the same lines, net, VAT, rounding, total, withholding, dates and currency; nothing is calculated again. An invoice that is not issued leaves no bill, and cancelling the invoice cancels the bill while it is a draft. A bill the other company has already posted is never changed: if it is for another customer or has other amounts, the invoice is not issued and the message names that company.
- An issued invoice is never changed or deleted; a wrong one is cancelled with **Cancel the invoice** and keeps its number, once any payment or return on it is voided. A payment refunded in full does not stand in the way. A price note blocks cancellation. **Issue a debit note** needs an issued sale with a positive line other than a down payment.
- An issued invoice keeps the net, VAT and withholding of each line as they were shown when it was issued; changing whether prices include VAT, the rounding, or a product later changes nothing on it, nor the VAT it declared. A draft follows today's settings.
- The tax authority’s file holds two decimals, so an invoice in a currency with three, such as the Kuwaiti dinar, is rounded to two from the draft on. The screen, the file and the books show the same amounts. An advance or a discount with a third decimal is refused, and the message names its line.
- **Throw the draft away** discards a draft; its order can then be invoiced again.
- The company details invoices print are entered by the owner or a manager on **Invoice identity**, under **System**.
- The bank account the Peppol, XRechnung, CII and Factur-X files ask the customer to pay into is the company's own: its one account in the invoice's currency that is not archived, under **Bank accounts**, which the owner or a manager adds with **Add a bank account**. It is copied onto the invoice when it is issued and stays as it was printed, whatever changes later. An account recorded on a partner is never the seller's. With two such accounts in that currency, or none, the files name no account.
