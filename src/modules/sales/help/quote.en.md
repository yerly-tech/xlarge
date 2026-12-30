+++
id = "sales.quote"
module = "sales"
lang = "en"
title = "Preparing and sending a quote"
screens = ["sales.quotes", "sales.quote_form", "sales.quote", "sales.quote_line"]
asks = ["how do I make a price offer for a customer", "send a customer an estimate as PDF", "change prices on a quote I already sent"]
+++
A quote tells a customer what you offer, line by line, in one currency.

## How to do it
1. In the menu, under **Commercial**, open **Quotes** and click **New quote**.
2. Choose the **Customer** (supplier-only cards are excluded), and if you wish a **Currency**, **Valid until** and **Note**; without a currency, the workspace's own is used. Click **Save**: a draft numbered like TKF-2026-0001 opens.
3. Add lines with **Add a test panel**, **Add a product** or, for words of your own, **Add a line**, and fill in the quantity, **Unit price**, **Discount (%)** and **VAT**.
4. Click a line to correct it; on its screen, **Remove line** takes it off.
5. Pass the quote on with **Download PDF**, then click **Mark as sent**.
6. When the customer answers, click **Customer accepted** or **Customer rejected**, then **Yes, go ahead**.

## Good to know
- If the product or panel has a list price and the quote is in the workspace's own currency, an empty unit price and VAT come from it.
- You can send a quote with lines and record acceptance through the last valid day. Any requested advance must be above zero. Once sent, its customer, currency, lines and note no longer change.
- An optional line is shown on the quote and stays out of the total until you or the customer add it. You can make an order once at least one line counts toward the total, and only those lines are copied.
- A quote template fills a draft's lines. Its note and how many days it stays valid are written onto the quote only when those are still empty.
- Extra PDF pages uploaded on a draft are appended to the printed quote, in the order you set. A sent quote keeps the pages it had.
- **Revise** opens a new draft. A sent quote becomes **Revised**. A rejected quote stays **Rejected**. You can’t revise an accepted quote.
- When a quote is accepted, the owner and managers are told; **Make the order** turns it into a sales order, once.
- A sales team, its leader and its members, can be named on the quote. The quote's screen shows the team's name.
- A line's margin is its net minus its cost, a whole number of the currency's smallest unit. No cost, or a quote in another currency, is Unknown, never 0. Zero means the line was sold at cost.
