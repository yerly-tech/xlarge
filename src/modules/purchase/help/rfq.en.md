+++
id = "purchase.rfq"
module = "purchase"
lang = "en"
title = "Asking several suppliers for a price and picking one"
screens = ["purchase.rfqs", "purchase.rfq", "purchase.rfq_quote"]
asks = ["how do I compare prices from suppliers", "how do I ask several vendors for an offer", "how do I pick the best offer and order from it", "can I change the offer I picked"]
+++
A request for quotation asks several suppliers to price the same goods. Compare their offers side by side, pick one, and raise a purchase order from it.

## How to do it
1. In the menu, under **Commercial**, open **Requests for quotation** and click **New request for quotation**.
2. Enter the **Product** and **Quantity**, and optionally the **Unit**, **Currency**, **Needed by** day and a **Note**, then click **New request for quotation** again. A draft opens.
3. For a further product, click **Add a line** and enter its **Product**, **Quantity** and **Unit**.
4. Click **Open for offers**. If you want a supplier to see it, click **E-mail the request**, choose the **Supplier** from those with an email address and send it again for each further supplier.
5. Click **Add an offer** and choose the **Supplier**. Enter the first product’s **Unit price**, then a price for each further product under its name. **Discount %**, **Days to deliver** and **Note** are optional. Click **Add an offer** again. **Line by line** marks the **Cheapest** offer for each product.
6. Click an offer, then **Pick this offer**. The request becomes **Awarded** and the offer is shown as **Picked**.
7. Before raising the order, choose a VAT rate for any products without an active buying rate on the product or its category. Back on the request, click **Raise the purchase order**. A draft purchase order opens for the picked supplier, with the request's number in its note.
8. A request you no longer need is closed with **Close**.

## Good to know
- The list shows newest first and leaves out the **Closed** ones. To see them, choose a **State** (**Draft**, **Open for offers**, **Awarded**, **Closed** or **All**) and click **Show**.
- More lines are added only while the request is a draft.
- You can add offers only while the request is **Open for offers**. Prices and days cannot be negative.
- Another offer may be picked in place of the first as long as the purchase order is not raised; the choice then moves. Once it is raised, the choice stays. Before any offer is picked the order is refused.
- The offer defaults to the request currency. If the supplier quotes in another currency, select it on the offer. The draft keeps that currency. The comparison uses discounted prices in the workspace currency at the rates available on the day. If a rate is missing, no offer is marked cheapest. A blank price uses the supplier’s list price for the quantity in the product’s own unit, converted to the requested unit. The offer discount also applies to this price. The draft marks these lines. Zero means free. If both prices are missing, add the list price first.
- A request is kept, never deleted. It is closed instead. A closed request takes no more offers and cannot be opened again.
- **E-mail the request** works only while the request is **Open for offers**.
- If somebody else changed the request while you were looking, you are told to open it again.
- Seeing the screens needs the purchasing read permission; writing, opening, offers, picking, ordering and closing need the purchasing write permission.
- A request belongs to the company it was written in. Another company does not list it or open it.
