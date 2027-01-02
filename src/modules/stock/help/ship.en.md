+++
id = "stock.ship"
module = "stock"
lang = "en"
title = "Shipping a sales order"
screens = ["sales.order", "stock.order_delivery", "stock.deliveries", "stock.delivery"]
asks = ["send goods out to a customer", "where do I get the dispatch note", "ship part of an order now and the rest later"]
+++
For a confirmed sales order, stock sets aside what is on the shelves and draws up a pick list. When you ship it, the goods go out to the customer and a delivery note is written.

## How to do it
1. Open the order from the **Sales orders** list. The **Reserved and shipped** card shows each line's **Ordered**, **Reserved**, **Shipped** and **To ship**.
2. If new goods reached the shelves after the order was confirmed, click **Reserve what is free** to top up what is held for it.
3. The pick list says how much to take from which batch and which shelf. Pick the goods by it.
4. If the order has a carrier, enter **Weight (kg)** and **Parcels**. Click **Ship the pick list**, then **Yes, go ahead**.
5. The delivery note written is listed on the card. Click it to open it, and **Download** it as a PDF.
6. For every delivery note, open **Delivery notes** in the menu under **Commercial**.

## Good to know
- Only a confirmed order is reserved for or shipped.
- The pick list takes the earliest expiries first and skips expired batches. If the product specifies removal days, count back that many days from expiry. From that day, the batch leaves the pick list but stays on the shelf and can still be scrapped.
- A line never ships more than it still needs. What is missing can go in a later shipment once the goods arrive.
- A delivery note is numbered like IRS-2026-0001, written once and never changed.
- An order whose goods have been shipped cannot be cancelled.
- On a draft in the workspace currency, choose a carrier under **Add the shipping line**. You can add the charge once. It uses the list price unless a price rule applies. You can’t set these rules on screen yet. The delivery note shows the carrier, weight, parcel count and a test tracking number. No booking goes to the carrier.

Enter the day the goods left or leave the date blank for today. A past date needs an open month. If this month is closed, today’s goods still move and the accounting entry waits until it reopens. The invoice keeps its own date. If a later count is shown, check whether it already included this movement before submitting again.

The pick list leaves out goods held for another order. An expired batch, or one past its removal day, is not free: it is not reserved for an order.
