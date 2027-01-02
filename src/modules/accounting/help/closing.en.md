+++
id = "accounting.closing"
module = "accounting"
lang = "en"
title = "Posting documents and closing a month"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles", "accounting.deferrals"]
asks = ["how to do month end close", "invoice not showing in the books yet", "reopen a closed period"]
+++
Issued invoices, payments and returns are posted every night. After checking the ledger, the owner can close the month.

## How to do it
1. In the menu, under **Commercial**, open **Ledger check**. Documents not posted, posted at another amount, or waiting because their month is closed are listed here, errors first. So are shelves below zero, where goods were sold before they were entered. An offline sale that arrived after its shelf was counted is listed too: count that shelf again.
2. To post before the nightly run, click **Post now** and confirm.
3. **Posting profiles** shows which accounts each document posts to. If a line goes to the wrong account, click **Change an account**, choose the **Document**, type the number under **Line** and select the right **Account**. Once you confirm, future postings use that account.
4. To close a month, open **Periods**, type it into **Month** (such as 2026-09) and click **Close the month**. Confirm the closure.
5. To open a closed month again, type the **Month** and **Why**, then click **Reopen the month**. Confirm reopening.
6. If one person needs to post to a closed month, the owner enters the month, the person's email address, the **Ledger**, the last allowed day and the reason, then clicks **Grant a lock exception** and confirms. The exception cannot be changed or deleted.

## Good to know
- Only the owner sees the forms to close or reopen a month or grant an exception. The reason for reopening stays on record.
- An exception lasts through the chosen day in the workspace's time zone. For an ordinary entry the person needs an exception for both VUK and TFRS/IFRS. A single-ledger adjustment needs an exception only for that ledger.
- Choose the last day carefully. The same person cannot get a second exception for the same ledger and month. If time runs out, the owner can reopen the month.
- Posting again never posts a document twice. A posted invoice that is cancelled is reversed.
- When a posted document changes or is undone after its month closed (a voided payment, for example), its reversal and its new amount are written together on the day of the posting run; the closed month stays as it was. If the run's own month is closed too, nothing is written and the document waits.
- Money given back to a customer is a document of its own. It is posted on the day it was given back, with its own exchange difference, and the payment's entry is not touched. If that day's month is closed, the refund waits.
- A document never posted whose day falls in a closed month is not posted; it waits as a finding on the check. Reopen the month, or ask the accountant.
- Only the owner or a manager changes profiles. Existing entries stay as they are.
- The ledger is checked twice a day; when errors are found, the owner and the accountant are told.
- If a deferral cannot be posted, the run lists its description, month and reason and continues with other schedules. Run it again after resolving the issue.
- Closed depreciation months share one notice per reader. If the company has no active owner or accountant, the workspace owner receives it.
