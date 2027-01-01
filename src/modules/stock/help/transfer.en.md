+++
id = "stock.transfer"
module = "stock"
lang = "en"
title = "Moving stock between shelves"
screens = ["stock.transfers", "stock.transfer_document"]
asks = ["how do I move stock from one shelf to another", "where is a transfer that was sent", "cancel a transfer", "transfer between two companies"]
+++
A transfer moves goods from one shelf to another in two steps: you send it, and later whoever gets the goods receives it. In between, the goods are on their way and on no shelf.

## How to do it
1. In the menu, under **Commercial**, open **Transfers** and click **New transfer**.
2. Choose the shelf it leaves in **From** and the other shelf in **To**, add a **Note** if you like, and click **New transfer** again. The transfer, numbered like TRF-2026-0001, opens as a **Draft**.
3. For each product, click **Add a line** and enter the **Product**, its **Batch** if it is kept in batches, and **How much**.
4. **Send** appears after the first line. When the list is complete, click **Send**, then **Yes, go ahead**. The goods leave the first shelf and the transfer reads **On its way**.
5. When the goods arrive, open the transfer from **Transfers** and click **Receive**, then **Yes, go ahead**. The goods reach the second shelf and the transfer reads **Received**.

## Good to know
- A transfer goes from one of your shelves to another, different one. It needs at least one line before it can be sent.
- Only a draft's lines change: what was sent is what arrives. A draft can be dropped with **Cancel the transfer**; a transfer that was sent cannot be cancelled, only received.
- A shelf cannot send more than it holds.
- While a transfer is on its way, its goods are on no shelf and cannot be given out. Stock enters or leaves that place only through a transfer.
- The goods keep the cost they had when they left the first shelf. A receipt that happens while they are on their way does not change what they arrive at.
- **Sent** and **Received** show the day of each step.
- A transfer belongs to the company of the shelf it leaves, and only people of that company see or move it. You can start one only from a shelf of a company you work in.
- Both shelves must belong to the same company. Between two companies' shelves, a transfer is refused when it is started and again at each step, and so is a move by hand. A shelf with no warehouse counts as the first company's. To pass goods from one company to the other, sell them.
- An empty-only shelf takes all lines of one delivery or transfer together. Once a transfer is on its way, the shelf is reserved. A count still records what is physically there.
- If the shelf refuses an approval, the request stays pending. Someone with stock write access can change the rule. Try approving the same request again when the shelf can take the goods.
