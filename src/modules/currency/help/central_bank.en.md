+++
id = "currency.central_bank"
module = "currency"
lang = "en"
title = "Reading the Central Bank's rates"
screens = ["currency.central_bank"]
asks = ["fetch exchange rates automatically", "daily central bank FX rates", "why did today's rates not update"]
+++
Instead of typing exchange rates one by one, you can have them read from the Central Bank's daily bulletin. Reading is off, and nothing is called, until the workspace saves an address. This screen is for the owner and managers.

## How to do it
1. In the menu, under **System**, open **Central Bank rates**.
2. The **The bank's own address** row shows a suggested address. Type it, or the address you want to use, into **Address**.
3. Click **Save the address**.
4. If your base currency is lira, click **Read now** after saving the address.
5. The **Last bulletin** and **Read at** rows show what was read last. If something went wrong, the **Last time** row says what.

## Good to know
- Once an address is saved, the rates are read by themselves once a day, in the afternoon.
- Only the currencies offered for documents get a rate: the bank's forex buying rate, for the bulletin's day.
- A rate typed in by hand for that day is replaced by the bank's.
- The Central Bank's rates are in lira; in a workspace that keeps its books in another currency, reading is refused.
- Emptying **Address** and saving turns reading off.
- The rates read appear in the **Exchange rates** table on each currency's screen, with **Central Bank** as their source.
