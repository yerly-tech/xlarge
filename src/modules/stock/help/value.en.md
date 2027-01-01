+++
id = "stock.value"
module = "stock"
lang = "en"
title = "What stock is worth"
screens = ["stock.value", "shell.overview"]
asks = ["what is my stock worth", "stock valuation on a day", "FIFO value of the warehouse", "why does a product say it has no price"]
+++
The **Stock value** screen lists every product in stock on a day with what is on hand, its moving weighted average, its value at that average, and its value first in, first out beside it. The books use the average; FIFO is there for the accountant who asks.

## How to do it
1. In the menu, under **Commercial**, open **Stock value**.
2. Choose a period and click **Show**. The day read is the period's last day, never after today.
3. The totals are at the top: the value at the average, the value by FIFO, and how many products hold stock with no price.

## Good to know
- Each receipt with a price averages into what is on hand; what leaves goes out at the average of its moment. A move between two of your own shelves changes nothing.
- What was paid carries the sign of the goods. A receipt takes a value of zero or more. Goods going back to a supplier take theirs as a negative value, such as -100, which takes it back out of the average. The other sign is refused, and nothing moves.
- Goods that arrived with no price are counted at nothing and said so, never shown as free.
- A delivery note tells the books what it cost at the average of its moment, in the same step that writes it (621 against 153). Goods back from a customer onto a shelf put their cost back.
- The books hold this from the day this version reached your workspace. Deliveries and receipts before it are not posted after the fact: what was on the shelves then is the opening entry your accountant writes.
- Approved stocktake differences and scrap are posted at cost. A manual receipt without a supplier or an ordinary issue to scrap makes no entry. The stock screens can’t record scrap yet.
- The management overview shows the value at the end of its period against the end of the period before.
- A day's total includes all movements and charges through that day. A late receipt changes the average when you enter it. A late shipment uses the cost known when you enter it. Earlier deliveries keep their costs.

The daily stock check compares saved totals with movements and charges. If they differ, it rebuilds the totals and lists the product in the audit log and the ledger check.
