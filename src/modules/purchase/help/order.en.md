+++
id = "purchase.order"
module = "purchase"
lang = "en"
title = "Ordering from a supplier and receiving the goods"
screens = ["purchase.orders", "purchase.order", "purchase.order_line"]
asks = ["how do I order from a vendor", "goods arrived, how do I book them in", "why is my order stuck waiting for approval"]
+++
A purchase order says what you are buying from a supplier. It starts as a draft and is sent for approval; once approved, arriving goods are received onto a shelf line by line.

## How to do it
1. In the menu, under **Commercial**, open **Purchase orders** and click **New purchase order**.
2. Choose the **Supplier** and, if needed, the **Currency**, then click **New purchase order** again. A draft numbered like SAS-2026-0001 opens.
3. With **Add a line**, enter the **Product**, **Quantity**, **Unit price** and buying **VAT**.
4. After adding a line, click **Send for approval**, then **Yes, go ahead**. If no approval is needed the order is **Approved** at once; otherwise it is **Waiting for approval** and decided under **Approvals**.
5. When goods arrive, open a line with units still due. Enter the **Quantity**, the **Shelf** and any **Supplier's batch** and **Expires**, then click **Receive**.

## Good to know
- A workspace starts with one approval tier: from nought, a manager decides. Tiers are changed under **Approval tiers** in **System**. Nobody approves an order they sent.
- If an approved order's price, quantity, currency or supplier changes, it waits for approval again.
- A waiting order goes back with **Take back to draft**. An order is never removed; it is cancelled with **Cancel the order** before anything arrives. Anyone who may change the order can do both, even if a colleague sent it, and the approval request closes with it.
- **E-mail the order** appears after approval if the supplier has an email address. A cancelled order cannot be unlocked.
- A line never receives more than was ordered. A receipt is written once; a wrong one is corrected with a stock movement.
- Goods of a variant, such as a size, are counted on that variant when they arrive, and a return to the supplier takes them off it. A line on the product itself counts on the product.
- An order in another currency needs that currency's rate entered first.

Enter the day the goods arrived or leave the date blank for today. A past date needs an open month. If this month is closed, today’s goods still move and the accounting entry waits until it reopens. The supplier’s bill keeps its own date.
