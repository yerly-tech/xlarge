+++
id = "stock.issue"
module = "stock"
lang = "en"
title = "Giving stock out"
screens = ["stock.issue", "stock.list", "stock.on_hand"]
asks = ["take materials out of the warehouse for production", "how much do I have left in the warehouse", "write off damaged goods as scrap"]
+++
Giving stock out moves a product from one place to another: from a shelf to production, to a customer or to scrap.

## How to do it
1. In the menu, under **Commercial**, open **Give stock out**.
2. Choose the **Product**. If it is kept in batches, type the **Batch** code or scan it from the label.
3. Choose the two places under **From** and **To**; for example from STOCK to PRODUCTION.
4. Type **How much**, in the product's unit; add a **Reference** if you wish.
5. Click **Give it out**. You land on the **Batches** list.
6. To see what is left, open **On hand**. It shows each product's **On hand**, **Reserved**, **Free** and **In transit**, and every batch by place. **Free** is what an order could hold today: a batch that has expired, or is past its removal day, is on hand and not free. It flags batches expiring within the product's alert window, which defaults to thirty days.

## Good to know
- A shelf never goes below nought. Asking for more is refused, and you are told how much is there.
- A product kept in batches does not move without its batch.
- An expired batch is not issued to production or to a customer; it can still be scrapped.
- Stock reaches or leaves the stocktake place only through an approved stocktake difference. A service has no stock.
- A recorded movement never changes; correct a wrong one with a new movement the other way.
- Set the **Reorder point** under **Stock** on the product. Managers get one alert when stock reaches or falls below it. They get another only after stock rises above it and falls again.
