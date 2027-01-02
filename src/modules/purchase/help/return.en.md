+++
id = "purchase.return"
module = "purchase"
lang = "en"
title = "Sending goods back to a supplier"
screens = ["purchase.returns"]
asks = ["how do I send goods back to a supplier", "return goods from a receipt", "where is the return invoice", "how much of a receipt can go back"]
+++
Goods that arrived on a receipt can go back to their supplier. The **Returns to suppliers** screen lists every return, newest first, and the return writes the invoice that goes with it.

## How to do it
1. In the menu, under **Commercial**, open **Returns to suppliers** and click **Send back to the supplier**.
2. In **Receipt**, choose the receipt whose goods are going back. The picker shows the order, the product, the quantity and the day it was received, newest first.
3. Type the **Quantity** that goes back, in the receipt's unit. It is never more than is left of that receipt.
4. Type **Why**, then the supplier's own **Supplier's invoice number** and **Supplier's invoice day** for the goods.
5. Save. The return takes a number like TIA-2026-0001 and is listed with its supplier, order, product, quantity, **Cost out** (in the workspace's currency) and **Sent back on**.
6. The return writes a draft invoice of kind **Return to a supplier (IADE)**. Under **Invoices**, search the supplier's name and open the draft; its **Supplier's invoice** is the one the return names. Click **Issue the invoice**, then **Yes, go ahead**. The issued invoice takes its number and changes no more.

## Good to know
- One return covers one receipt. A receipt is one line's goods, so goods from two receipts go back in two returns.
- A receipt line may go back up to what the receipt brought, less everything already returned from it. A receipt whose goods all went back stays in the picker with nothing left.
- The goods leave the shelf and batch the receipt put them on, when it had a batch. In the workspace's own currency they leave at the return invoice's total without VAT: at the billed price, when the supplier's invoice it names asked another price than the order. In another currency they leave at the cost they came in at, prorated by the quantity. **Cost out** always shows the cost they came in at. When the last of the goods leaves and the shelf was worth more or less than that, the difference goes to the cost of goods sold (621), once.
- In the ledger, the issued return invoice lowers what you owe the supplier (320) by its total, and the stock account (153) by what the goods left the shelf at. When the order is in another currency and the rate has moved since the goods arrived, the difference is posted in the same entry: a gain on 646 or a loss on 656.
- The return invoice carries one line, as the goods were bought: the price after the line's discount, its VAT rate and the quantity sent back, in the order's currency. When the supplier's invoice it names is entered here with another price or VAT than the order, the line takes that invoice's: goods that all go back leave nothing of it to pay. When the paper's VAT is not the line's rate, the line shows the rate that VAT comes to. It is sealed: its supplier, currency and lines are not changed by hand, and its draft is not thrown away. Its note says the return's number and why.
- A return that names the supplier's invoice lowers what is still open on that supplier invoice by the return invoice's total. One that names another number does not.
- A return happens whole or not at all. When any part of it is refused, the goods stay on the shelf, no invoice is written and no return number is used, so you can put right what the message names and send it again. A supplier whose card no longer says supplier is one such reason: there is nobody to write the return invoice to.
- More than is left is refused with **More than is left of the receipt: … may still go back.** A quantity of nought or less is refused with **A quantity is more than nought.** The why and number cannot be left empty (**This cannot be left empty.**), and a day that is not a date is refused with **Write the day as a date.**
- A return belongs to the order's company. Another company does not list it or open it (**There is no such return.**), is not offered its receipt, and cannot send it back (**There is no such receipt.**).
