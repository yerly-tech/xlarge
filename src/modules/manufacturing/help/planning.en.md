+++
id = "manufacturing.planning"
module = "manufacturing"
lang = "en"
title = "Planning: what to make or buy before it runs out"
screens = ["manufacturing.planning"]
asks = ["what should we order", "how much of the kit to make", "set a safety stock", "why is this product suggested"]
+++
**Planning** looks at every product that has a reorder point and says what to make or buy now: those whose stock on hand and on order are below the point.

## How to do it
1. Give a product its **reorder point** on stock's card of the product.
2. In **Planning** (the **Daily work** group), **Set the planning** of a product: its **Safety stock** above the point, the **Lot multiple** a suggestion is rounded up to, and whether it is **Made** or **Bought** (made where it has an active bill, unless you say).
3. The suggestions list each product below its point with the working: on hand, on order, the point, what is needed (point plus safety, less on hand and on order) and what is suggested (the need rounded up to the multiple).
4. **Turn into an order or a request**: a made product becomes a draft manufacturing order by its bill; a bought one a material request. Either is then on order, and the suggestion goes.

## Good to know
- What is on order is the open manufacturing orders for a made product, and the open material requests and purchase orders for a bought one.
- In a workspace of several companies, planning is for the company you have open: its shelves, orders and settings. To plan another, open that company.
- A suggestion is worked out when you look and never kept; a product whose need is nothing is left out.
- A product that falls to its reorder point tells the managers once, and again only after it has risen above it and fallen again.
