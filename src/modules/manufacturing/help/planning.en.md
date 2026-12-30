+++
id = "manufacturing.planning"
module = "manufacturing"
lang = "en"
title = "Planning: what to make or buy before it runs out"
screens = ["manufacturing.planning"]
asks = ["what should we order", "how much of the kit to make", "set a safety stock", "why is this product suggested"]
+++
Managers and the owner can open **Planning**. It suggests what to make or buy when stock on hand and on order together fall below the reorder point.

## How to do it
1. Set the **Reorder point** under **Stock** on the product.
2. Under **Daily work**, open **Planning** and click **Set the planning**. Set **Safety stock** and **Lot multiple**. Choose **Made** or **Bought**.
3. Planning adds safety stock to the shortfall and rounds up to the lot multiple. Below the company’s minimum, it suggests at least enough to reach the maximum. These limits can’t be set on screen yet.
4. **Turn into an order or a request**: a made product becomes a draft manufacturing order by its bill; a bought one a material request. Either is then on order, and the suggestion goes.

## Good to know
- What is on order is the open manufacturing orders for a made product, and the open material requests and purchase orders for a bought one.
- In a workspace of several companies, planning is for the company you have open: its shelves, orders and settings. To plan another, open that company.
- A suggestion is worked out when you look and never kept; a product whose need is nothing is left out.
- A product that falls to its reorder point tells the managers once, and again only after it has risen above it and fallen again.
