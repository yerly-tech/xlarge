+++
id = "stock.count"
module = "stock"
lang = "en"
title = "Doing a stocktake"
screens = ["stock.counts", "stock.count", "stock.adjust_form"]
asks = ["how do I do an inventory count", "shelf count doesn't match the system", "who approves an inventory difference"]
+++
A stocktake compares a shelf with the books. A difference reaches the stock only when somebody else approves it.

## How to do it
1. In the menu, under **Commercial**, open **Stocktakes** and click **Open a stocktake**.
2. Choose the **Shelf** to count and click **Open a stocktake** again. The stocktake, numbered like SAY-2026-0001, opens listing what the books hold on that shelf and the places inside it.
3. For everything you count, click **Count a line** and enter the **Product**, its **Variant** if it is a size, its **Batch** if any, the **Shelf** within this stocktake and what was **Counted**.
4. When you are done, click **Close and ask for the differences**, then **Yes, go ahead**. Each line that differs is sent for approval as a stocktake difference.
5. The person who decides opens **Approvals** under **Daily work**, clicks **Decide**, and chooses the request and **Approve** or **Reject**.

## Good to know
- Each variant is counted on its own line: a size and the product itself are two lines, and a difference found on a size changes only that size. Leave **Variant** empty to count the product itself.
- The difference is between the count and the books at the moment the line was counted; a receipt or an issue afterwards does not change it.
- Unless the workspace says otherwise, a manager decides a difference. Whoever asked for it cannot decide it. Nothing moves while it waits.
- A stocktake belongs to the company of the shelf it counts. Only people of that company see, count, close or cancel it, and you can open one only on a shelf of a company you work in.
- A closed or cancelled stocktake does not change; open a new one to count again. An open one can be dropped with **Cancel the stocktake**.
- For one difference, open **Stocktake difference**. Enter the product, both places and the quantity. Where shown, enter the batch or serial number in **Batch** and choose the **Variant** you counted. If you leave **Variant** empty, the difference goes to the product itself, not to a size. Click **Next**, then **Ask for it**.

An approved difference uses the closing day. If that month has since closed, the difference uses the approval day.
