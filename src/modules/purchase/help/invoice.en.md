+++
id = "purchase.invoice"
module = "purchase"
lang = "en"
title = "Entering a supplier's invoice"
screens = ["purchase.order", "purchase.supplier_invoice", "purchase.payment"]
asks = ["how do I enter a supplier invoice", "the invoice price differs from the order", "where does the purchase VAT go", "the same invoice was entered twice", "how do I pay a supplier"]
+++
A supplier's invoice is entered on the purchase order whose goods it bills. It bills everything that arrived on the order and was not billed before, and tells the books its VAT and any difference in price.

## How to do it
1. Open the purchase order. Once goods have arrived for it, **Enter the supplier's invoice** appears.
2. Type the invoice's **number** and **day** as the paper says.
3. Leave **Goods, without VAT** and **VAT** empty when the paper says what the order did: the goods that arrived at the order's prices, and the lines' VAT rates. Type the paper's figures where they differ.
4. Save. The invoice is listed under **Supplier's invoices** on the order, with what it asks above what was received and what is still open.
5. Click the invoice's row. While something is still open, click **Record a payment** and enter **Paid on**, **Amount**, **How it left** (**Cash**, **Bank transfer**, **Card**, **Cheque** or **Other**) and a **Reference**.
6. Save. The payment is listed on the invoice. Click it to see it. A manager or the owner voids a mistake there with **Void the payment**, giving a reason; the payment stays.

## Good to know
- The VAT is posted to 191 against 320, owed to the supplier. What the invoice asks beyond what the goods were received at is added to their cost (153) and to their stock value; what it asks below comes off both. Goods still on the shelf carry the whole difference. When none are left, or a cheaper invoice takes off more than they are worth, the rest goes to the cost of goods sold (621).
- One supplier's invoice number is entered once, however it is typed; goods once billed cannot be billed again. Two people entering it at the same moment leave one.
- An order in another currency is turned into yours at the rate of the invoice's day.
- The receipt itself already put the goods in the books at their value without VAT (153 against 320).
- An invoice is kept as entered. A payment is in the invoice's currency, is never more than is still open, and is never changed or deleted. Cash posts to 100, a transfer or a card to 102, and a cheque given to the supplier to 103. What is still open is worked out when it is shown.
- A return that names this invoice comes off it at the invoice's own prices.
- A payment term on the invoice works out the installments from the invoice's own day. Each is a whole number of the currency's minor units, and what is left is on the latest. Applying the term again replaces that schedule. The invoice's own figures stay.
