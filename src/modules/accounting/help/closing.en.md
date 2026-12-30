+++
id = "accounting.closing"
module = "accounting"
lang = "en"
title = "Posting documents and closing a month"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles"]
asks = ["how to do month end close", "invoice not showing in the books yet", "reopen a closed period"]
+++
Issued invoices, payments and returns are posted every night. After checking the ledger, the owner can close the month.

## How to do it
1. In the menu, under **Commercial**, open **Ledger check**. Documents not posted, posted at another amount, or waiting because their month is closed are listed here, errors first.
2. To post without waiting for the night, click **Post now**.
3. In **Posting profiles**, click **Change an account**. Choose the **Document**, type the number shown under **Line** and select the new **Account**.
4. To close a month, open **Periods**, type it into **Month** (such as 2026-09) and click **Close the month**.
5. To open a closed month again, type the **Month** and **Why**, then click **Reopen the month**.
6. Under **Grant a lock exception**, the owner selects the **Ledger** and enters the closed month, the person's email address, the last allowed day and the reason. The exception cannot be changed or deleted.

## Good to know
- Only the owner sees the forms to close or reopen a month or grant an exception. The reason for reopening stays on record.
- An exception lasts through the chosen day in the workspace's time zone. For an ordinary entry the person needs an exception for both VUK and TFRS/IFRS.
- If a posting was already recorded past the deadline, correcting the clock does not extend the exception.
- Posting again never posts a document twice. A posted invoice that is cancelled is reversed.
- When a posted document changes or is undone after its month closed (a voided payment, for example), its reversal and its new amount are written together on the day of the posting run; the closed month stays as it was. If the run's own month is closed too, nothing is written and the document waits.
- Money given back to a customer is a document of its own. It is posted on the day it was given back, with its own exchange difference, and the payment's entry is not touched. If that day's month is closed, the refund waits.
- A document never posted whose day falls in a closed month is not posted; it waits as a finding on the check. Reopen the month, or ask the accountant.
- A profile change applies to postings from then on; entries already written stay. The owner or a manager changes profiles.
- The ledger is checked twice a day; when errors are found, the owner and the accountant are told.
