+++
id = "sales.subscription"
module = "sales"
lang = "en"
title = "Starting a subscription"
screens = ["sales.subscriptions", "sales.subscription"]
asks = ["set up a monthly recurring order for a customer", "customer gets the same product every year", "end a customer's monthly contract"]
+++
A subscription is a customer taking one product at a set price every month or every year. While it is active, each period's sales order is written by itself as a draft.

## How to do it
1. In the menu, under **Commercial**, open **Subscriptions** and click **New subscription**.
2. Choose the **Customer** (supplier-only cards are excluded), **Product** and **Quantity**; enter the **Unit price** and **VAT**.
3. Under **Every**, choose **Month** or **Year**, enter the **First day** and click **New subscription**. A draft numbered like ABO-2026-0001 is made.
4. Open the subscription from the list and click **Start**.
5. To write a period's order without waiting for its day, click **Write the next order now**.
6. When the subscription ends, click **Cancel the subscription**.

## Good to know
- Periods whose day has come are looked for every hour, and their orders are written as drafts. You check the price and VAT and confirm the order yourself.
- If one subscription's order cannot be written, for example because its VAT rate was put away, it is skipped and the others go on. It is tried again every hour, and its order is written once the cause is put right.
- Each period gets one order only; the subscription's screen lists the orders it wrote, with their periods.
- While the subscription is open, click **Quantity**, **Unit price**, **Every** or **Note** to change them.
- A cancelled subscription no longer changes or writes orders; start a new one if needed.
- The list shows the **Recurring revenue a month** of active subscriptions; a yearly one counts as a twelfth.
