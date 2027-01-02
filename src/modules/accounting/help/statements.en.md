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
- Use **Initial balances** for balances from before XL, **Closing** to clear accounts and **Opening** to carry them forward. The balance sheet counts ordinary entries and initial balances. Reversals follow the original entry. Choose the first month of your financial year to separate this year’s earnings from earlier earnings after distributions. Opening entries in the first month are compared together with the previous year’s closing position. Differences appear beside the entry numbers, by asset and liability account and for equity including earnings. The income statement also counts initial balances, including income and expenses brought in during the year. Open excluded entries by number below either statement. The journal, ledger and trial balance show every entry.
- The balance sheet saves the first month only when you change it, for the company you opened the sheet for. A combined sheet uses each company’s own year.
- The income statement starts on the first day of the financial year its end date falls in. Change or clear the end date and click **Show**: the start follows. A start you typed stays until you clear it.
- Between parts of a split opening in the first month, the sheet waits to compare them until the last part is included. A reversed opening no longer delays the comparison.
- Record a year-end tax provision as an ordinary entry, not a closing entry.
