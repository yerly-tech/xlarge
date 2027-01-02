+++
id = "pos.about"
module = "pos"
lang = "en"
title = "Selling over the counter"
screens = ["pos.sales", "pos.sale", "pos.tills"]
asks = ["sell at the till", "take cash and card", "a sale was wrong, undo it", "how much did we take today"]
+++
A counter sale is sold in one step: you add what the customer buys, take the payment, and the goods leave the till's shelf while the books are told the revenue, the VAT, the cash and the card.

## How to do it
1. Once, a manager adds a till under **Commercial**, **Tills**: its name and the shelf it sells from, one of the company you are working in.
2. In **Counter sales**, click **Open the session** if the till is closed. Choose an active till without an open session and enter **Opening cash**.
3. Click **Start a sale** and choose an active till with an open session. The customer is optional. You can choose any listed partner, including a supplier.
4. Type or scan each product's code, its quantity, and click **Add**. The price is the product's list price.
5. Click **Take payment**, type what was paid in **Cash**, by **Card**, or both, and confirm. The sale is numbered and the change, if any, is shown.
6. From the sale, **Print the 80 mm receipt** or **Print on A4**. The page carries the sale's number, its lines, the VAT by rate and the payments. It is not a fiscal receipt. Sending it by SMS requires Communication.
7. Where invoicing is on and the completed sale names an eligible customer and has no invoice, **Make an invoice** writes an e-Archive draft with the sale's lines, already paid by the sale. A customer abroad or an e-invoice user is refused: write that invoice from the invoice screen. One invoice per sale.

## Good to know
- A product with no list price or VAT rate cannot be sold here; set them on the product first.
- Only a manager or the owner sells at another price than the list's.
- If the shelf does not have a line's quantity, the sale is not completed and nothing leaves the shelf.
- A completed sale is never changed. Before the session closes, a manager or the owner can reverse it with a reason: the goods go back on the shelf and the money comes out of the books, all of it or none. If the shelf refuses a line, the sale stays completed.
- Before finishing an older reversal, check the shelf. If all the goods are already back in stock, choose **Finish without changing stock**. Both choices complete the accounting entries and keep the original reason.
- Reversing a sale leaves three things to you: the loyalty points it earned stay on the card, an invoice made from it stays, and a payment by link is not sent back.

- A till is open only in a session: the cash counted in, the sales, then the cash counted out. One session per till, and a closed session's Z report never changes.
- Cash, card and transfer may share the payment; they must add up to the total, and the change comes out of the cash.
- Use **Give a discount** for a line or the whole receipt. Discounts above the till’s limit (0% on new tills) need approval. They’re refused until the owner adds a tier for **Point-of-sale discount** under **System**, **Approval tiers**.
- A cashier with a PIN signs in to the till with it, and the receipt prints the cashier's name. Five wrong tries lock the PIN for fifteen minutes.
- **Quick keys** lists product codes and names. Enter or scan the code to add a product.
- The receipt prints in your screen language.
- A counter kiosk is the menu with no table. The guest chooses eat in or take away, pays by the pay-link code or at the counter, and is given an order number. The order waits for staff. The screen returns to idle after ninety seconds.
- While a sale's pay link is open, or has expired without being cancelled, the sale is held: no line is added or taken off, no discount or tip is given, and the bill is not split. The guest is paying the amount the link shows. With Payment connected, **Payment received** checks even an expired link. Once the link is cancelled, the sale can be changed again.

- Offline sales use the workspace date after correcting the till clock. If the time is missing, in the future, over 30 days old, outside a session, or in or before a closed month, the sale shows why it took the day it arrived. The session shows sales received after the count separately.

- Waiting for approval does not move the sale date. If the month closes after numbering, the sale keeps its number and is recorded on the day it finishes. The session shows the corrected cash difference beside the original. The daily total already includes sales added later.

- A sale made offline is recorded even when the shelf has fewer than it sold, because the goods have already left. The shelf then shows a quantity below zero. You find it under **On hand** and in the **Ledger check**. Enter the goods that arrived and it is right again. Products kept by batch or serial number stay in the till's queue.
