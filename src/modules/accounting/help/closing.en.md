+++
id = "accounting.closing"
module = "accounting"
lang = "en"
title = "Posting documents and closing a month"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles"]
asks = ["how to do month end close", "invoice not showing in the books yet", "reopen a closed period"]
+++
Issued invoices, payments and returns are posted to the ledger every night. When a month is over, the ledger is checked and the month is closed; nothing more is posted into it.

## How to do it
1. In the menu, under **Commercial**, open **Ledger check**. Documents not posted, posted at another amount, or waiting because their month is closed are listed here, errors first.
2. To post without waiting for the night, click **Post now**.
3. See on **Posting profiles** which accounts each kind of document moves. To send a line to another account, click **Change an account** and choose the **Document**, **Line** and **Account**.
4. To close a month, open **Periods**, type it into **Month** (such as 2026-09) and click **Close the month**.
5. To open a closed month again, type the **Month** and **Why**, then click **Reopen the month**.
6. For a narrow exception, the owner chooses the **Ledger**, person, closing month, last allowed day and reason under **Grant a lock exception**. The grant is kept and cannot be edited or deleted.

## Good to know
- Only the owner closes and reopens a month; the reason for reopening stays on the record.
- A lock exception opens only its named ledger for that person until midnight in the workspace's time zone at the end of the chosen day. A single-ledger adjustment needs only that ledger's grant; an ordinary base pair needs a grant for both VUK and TFRS/IFRS.
- If the server clock ran ahead and an entry was stamped past the cutoff, correcting the clock does not reopen the exception. The owner can reopen the month or, if no exception has yet been granted for that person, ledger and month, grant one ending after that stamp.
- Posting again never posts a document twice. A posted invoice that is cancelled is reversed.
- When a posted document changes or is undone after its month closed (a voided payment, for example), its reversal and its new amount are written together on the day of the posting run; the closed month stays as it was. If the run's own month is closed too, nothing is written and the document waits.
- Money given back to a customer is a document of its own. It is posted on the day it was given back, with its own exchange difference, and the payment's entry is not touched. If that day's month is closed, the refund waits.
- A document never posted whose day falls in a closed month is not posted; it waits as a finding on the check. Reopen the month, or ask the accountant.
- A profile change applies to postings from then on; entries already written stay. The owner or a manager changes profiles.
- The ledger is checked twice a day; when errors are found, the owner and the accountant are told.
