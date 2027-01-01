+++
id = "manufacturing.about"
module = "manufacturing"
lang = "en"
title = "Bills of materials and manufacturing orders"
screens = ["manufacturing.bills", "manufacturing.bill", "manufacturing.orders", "manufacturing.order", "manufacturing.centres", "manufacturing.procedures", "manufacturing.procedure", "manufacturing.batches", "manufacturing.batch"]
asks = ["how do I set up what a product is made of", "how do I make goods from components", "what does a manufacturing order cost", "why can I not complete an order"]
+++
A bill of materials says what a product is made of and how: its components for a run that makes so many, and its operations, each at a work centre for so many minutes. A manufacturing order makes so many of the product by its bill.

## Setting it up
A manager or the owner sets up work centres and bills of materials and can create, confirm, split, merge or cancel orders.
1. In the menu, under **Daily work**, open **Work centres** and add each one with what an hour there costs.
2. Open **Bills of materials**, click **New bill**, and give the product's code, a name and how many **A run makes**.
3. On the bill's screen, **Add a component** with its code and how many **A run uses**, and **Add an operation** at a work centre for so many minutes.

## Making goods
1. On an active bill with a shelf available, click **Make an order** with the quantity. The order is a draft.
2. For a bill with components that isn’t a kit, **Confirm** copies the bill onto the order, scaled to the quantity. Changing the bill later changes no confirmed order.
3. **Start**, then **Complete**. For a component kept by batch, write the batch it comes from as CODE=BATCH; the batches on the shelf are shown, the earliest to expire first. Write the **Scrap** if any.

## Good to know
- Completing takes the components off the order's stock place and puts the goods made onto it, in a batch of their own where the product is kept by batch, at what they cost: the components at their average plus the operations' minutes at their centres' cost.
- The books are told what the operations added. A component the shelf has not got refuses the completion, and nothing moves.
- A finished order can be **taken apart** once. The goods leave the shelf and the components return in the batches they were used from. The operations' books entry is reversed once, for the same amount. The component moves carry no value. By-products stay where they are.
- Use **Split** to divide a draft or **Merge** to choose another draft by number with the same bill and shelf. The order shows how much of each component is on hand.
- The product's screen shows the bills that make it and the ones that use it.
- The shelf rule counts what remains after the order takes its parts or, when you take it apart, its finished goods. It checks the finished goods and by-products together, or all returned parts together when you take an order apart. A refusal leaves the order and stock unchanged.
- Two orders can use the same batch code for the same product. Each adds its own quantity and cost to that batch. When you join a batch, its expiry date stays the same. You will see a message if you entered a different date or the batch is on hold or recalled.

## The batch record
A batch procedure is a numbered list of steps. Release appears after the first step. A released procedure takes no more steps. On **Batch records**, open a record against a manufacturing order's code: the steps are copied, and the procedure's code and version stay on the record. Choose a step by number and instruction, then enter its reading. Only another person can verify a recorded step. Verified steps stay fixed. Finish appears once every required step has a number. The record is not deleted.
