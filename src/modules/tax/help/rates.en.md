+++
id = "tax.rates"
module = "tax"
lang = "en"
title = "Managing tax rates"
screens = ["tax.list", "tax.form", "tax.rate"]
asks = ["add a new VAT percentage", "the VAT rate went up, what do I do", "hide an old tax rate we don't use"]
+++
Tax rates set the VAT of quote, order, purchase and invoice lines. A workspace starts with KDV20, KDV10, KDV1 and KDV0 for selling, and KDV20A, KDV10A, KDV1A and KDV0A for buying. Everybody can see the rates; only the owner and managers add or put them away.

## How to do it
1. In the menu, under **System**, open **Tax rates**.
2. Click **Add tax rate**; the **New tax rate** form opens.
3. Enter a **Code** (such as KDV18), a **Name** and the **Rate (%)**.
4. Under **For**, choose whether the rate is for **Selling** or for **Buying**.
5. Click **Save**.
6. To retire a rate, open it from the list and click **Put away**. To restore it, tick **Put away** in the list, search, open the rate and click **Bring back**.

## Good to know
- A code is kept in capitals and used once; a second rate with the same code is refused.
- A rate is a per cent between 0 and 100.
- A formula, when the rate has one, is the tax amount instead of the per cent. It may name base, quantity, unit_price, rate, weight, volume and category. A formula that cannot be read, or that names anything else, is refused when the rate is saved. The amount is rounded to the currency's minor unit, half up. The formula never changes afterwards; a new formula is a new rate.
- A rate's per cent and what it is for never change afterwards; its name and its declaration tag can be corrected. The tag names the line a return will sum. It is not a KDV-1 box: XL does not fill in the VAT return. When a rate changes, add a new one and put the old one away. That way every document written at the old rate keeps its meaning.
- Changing the declaration tag on a rate leaves existing invoice lines unchanged. In **Invoices**, use **Rewrite a tax tag** to replace the old tag on all this company's invoices issued on or after a date you choose. VAT totals by tag exclude untagged lines. These totals are not shown on screen.
- A rate put away leaves the default list and every picker, but the documents that used it keep it.
- Selling documents offer only the selling rates, and purchase orders only the buying rates.
