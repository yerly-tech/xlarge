+++
id = "accounting.statements"
module = "accounting"
lang = "en"
title = "Trial balance, balance sheet and partner statement"
screens = ["accounting.trial_balance", "accounting.balance_sheet", "accounting.income_statement", "accounting.partner_statement"]
asks = ["profit and loss report", "customer account history with running balance", "where is the trial balance"]
+++
The trial balance, balance sheet, income statement and partner statement are worked out from the journal each time they are opened. None of them is stored, so a new entry shows at once.

## How to do it
1. In the menu, under **Commercial**, open **Trial balance**. Choose the **From** and **To** days and click **Show**. Every account that moved in that range is listed with its debits, credits and balance.
2. Open **Balance sheet**, choose a day under **On** and click **Show**. Assets, liabilities and equity appear as of that day, with the result up to that day.
3. On **Income statement**, choose a range of days; income, expenses and the net result are listed.
4. On **Partner statement**, choose the **Partner** and a range of days and click **Show**. It opens with the opening balance, shows the balance after each movement, and ends with the closing balance.

## Good to know
- Totals are the last rows of each table.
- The opening balance is worked out from the movements before the first day chosen.
- The closing balance is for the last day chosen in the selected ledger. The partner's own screen shows today's VUK balance.
- The statements hold only documents already posted. A newly issued invoice shows here once it is posted at night; to post it sooner, click **Post now** on the **Ledger check** screen.
- Choose **Closing** when clearing accounts at year end and **Opening** when bringing balances forward, including the first balances you enter. Leave ordinary transactions unmarked. The balance sheet counts every opening. It counts a closing once the balances are brought forward in the same company and ledger. It shows this year’s result separately from earlier years. The income statement excludes both marks. Below each statement, check the count and open any excluded entry by its number. The ledger and trial balance include every entry.
