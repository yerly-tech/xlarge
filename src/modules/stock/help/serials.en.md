+++
id = "stock.serials"
module = "stock"
lang = "en"
title = "Serial numbers"
screens = ["stock.lot", "stock.receive"]
asks = ["how do I keep a product by serial number", "why is a serial refused", "how do I receive units with serials"]
+++
Each unit has its own serial number. You can’t yet set up a product to use serial numbers on screen. To receive several units, leave **Batch** blank and enter one number per line in **Serial numbers**, one for each unit.
An empty-only shelf accepts all serial numbers in one receipt together. If any unit is refused, none of them is received.

## Receiving one unit
1. In **Receive stock**, enter a quantity of 1.
2. Enter the serial number in **Batch**. **Batch** takes only a number that is already registered, and not one that is on a shelf.
3. If the number is new, receive the unit from its purchase order line and enter the number in **Supplier's batch**.

Enter the day the goods arrived or leave the date blank for today. A past date needs an open month. If this month is closed, today’s goods still move and the accounting entry waits until it reopens. The supplier’s bill keeps its own date.
