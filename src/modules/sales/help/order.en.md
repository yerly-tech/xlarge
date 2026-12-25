+++
id = "sales.order"
module = "sales"
lang = "en"
title = "Writing and confirming a sales order"
screens = ["sales.orders", "sales.order_form", "sales.order", "sales.order_line"]
asks = ["enter an order a customer placed", "turn an accepted quote into an order", "customer called off their order, how to cancel"]
+++
A sales order holds what the customer asked to be delivered. It is written from an accepted quote or on its own; once confirmed, stock sets aside what the shelves have for it.

## How to do it
1. On an accepted quote's screen, click **Make the order**; the quote's lines are copied into it.
2. Or, in the menu under **Commercial**, open **Sales orders**, click **New order**, choose the **Customer** and click **Save**. A draft numbered like SIP-2026-0001 opens.
3. Add lines to the draft with **Add a test panel**, **Add a product** or **Add a line**.
4. If needed, click the **Customer**, **Currency**, **Note** or **Salesperson** value to correct it.
5. When the order is ready, click **Confirm**.
6. For an order that is called off, click **Cancel the order**.

## Good to know
- An order with no lines cannot be confirmed. Once confirmed, its customer, currency, note and salesperson stay. A new line can still be added, and that line's VAT can change. Quantity, price and the rest stay as confirmed. A cancelled order changes nothing. An order that already has an invoice keeps its lines, VAT included.
- On confirming, as much as is free on the shelves is reserved for each stocked product; confirming is never refused for want of stock. The **Reserved and shipped** card on the order shows what is held and shipped.
- An order whose goods have been shipped cannot be cancelled. A cancelled order's reserved goods are free again.
- A quote becomes an order only once.
- The **Salesperson** is whoever wrote the order and can be changed on a draft. **Sales performance** counts confirmed orders by salesperson.
- A sales team named on the quote is copied onto the order written from it. The order's screen shows the team's name.
- A line's margin is its net minus its cost, a whole number of the currency's smallest unit. No cost, or an order in another currency, is Unknown, never 0. Zero means the line was sold at cost.
