+++
id = "mail.sent"
module = "mail"
lang = "en"
title = "Sent mail: what the workspace mailed, and drafts"
screens = ["mail.list", "mail.one"]
asks = ["did the customer get the report", "why was a mail not sent", "send a mail again", "correct a draft before sending", "how many mails can we send", "where do replies go"]
+++
Every mail the workspace sends to somebody outside it is listed here, newest first: a test report to a customer, for example. The owner and the managers open this screen.

## How to do it
1. In the menu, under **System**, open **Sent mail**. At the top you see how many went this hour and this month, against the limits where there are any.
2. Press a mail to open it: its address, its words, how many times it was tried and why it failed, if it did.
3. A **Draft** waits for you. Press **Correct** to change the address, the subject or the text, then **Send**.
4. A mail **Given up** or **Held back** is sent again with **Send again**.
5. To have customers' answers come to your own address, press **Replies go to** and type it. It is set for the company you are working in: only that company's mail carries it.

## Good to know
- When the mail server is down, a mail waits and is tried again after a minute, ten minutes, an hour and six hours; after the fifth try it is given up and the owner is told.
- When a mail server says an address does not exist, that address is held back: later mail to it is not sent until you send one again.
- The same report is never mailed twice to the same address.
- An address is cleared from this list 90 days after its mail went; erasing the person it is for clears the address and the words at once.
- Sign-in codes and invitations are not listed here: they go at once.
- A letter that arrives at an alias whose app is switched off or read-only is not filed: it waits in the mailbox and is filed when the app is open again.
- If an alias changes while a letter waits, the owner can approve it for the next read. If the letter already created a record, its files go on that record. The owner can still leave the letter while it waits, even if no read reaches it again.
- A file on a letter that cannot be kept as it is, such as a photo cut off half way, is left out: the letter is filed with its other files, and in that file's place there is a short text file with the same name and `.txt` added, saying why it was left out. The file itself is not kept.
- A letter that cannot be filed for a reason of its own does not hold back the letters after it: they are filed in the same read, and that letter is tried again at the next read. The read counts it as failed.
- A mail belongs to one company: the company of the record it is about, or else the company its sender was working in. A manager of some of the companies sees, corrects and sends only those companies' mail; the owner sees every company's.
- Each company of the workspace has its own reply address. A manager sets it only for a company they belong to, never for another one; a mail goes with the address of the company it belongs to.
