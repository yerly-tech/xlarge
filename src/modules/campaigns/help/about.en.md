+++
id = "campaigns.about"
module = "campaigns"
lang = "en"
title = "Campaigns: mail to those who said yes"
screens = ["campaigns.list", "campaigns.campaign", "campaigns.consents", "campaigns.sms"]
asks = ["send our new price list to customers", "record that a customer agreed to mail", "why was this address skipped", "what did the campaign bring", "check IYS evidence for an SMS"]
+++
A **campaign** is one e-mail sent to many: the customers of a city, or addresses you type. It goes only to those whose **consent** to be written to you have recorded.

## How to do it
1. Under **Mail consents**, **Record a consent** for each address: the day it was given and how (a box ticked on an order form, a signed paper).
2. Under **Commercial**, open **Campaigns** and press **New campaign**. Enter **Title**, **Subject**, **Text**, **Purpose** and **Erase personal content at**. **Cost** is optional.
3. On the campaign, **Add recipients**: partners of a kind and a city that have an address, or addresses one a line.
4. Use **Schedule** to set the earliest sending time. Each address is checked for consent before the mail is queued. **Skipped** entries show the reason.
5. Use **A lead it brought** to link a lead. **What it brought** includes the expected value even before a sale. **Return on its cost** is calculated only if **Cost** is above zero.
6. For marketing SMS, open **SMS campaigns**. Under **İYS consent evidence**, use **Check İYS** for a current answer or **Import İYS evidence** with its reference, status, check time and validity. A send needs approved evidence that is still valid.

## Good to know
- Mail waits until **Sending is on** under **Mail consents**. Only the owner can change this setting.
- Every mail ends with a link; whoever follows it gets no more campaign mail, from that day.
- After the chosen expiry, nightly cleanup removes recipient details and keeps counts.
- When a withdrawn consent's address is erased, evidence of the withdrawal is kept for three years from withdrawal.
- Erasing a customer clears the address, name and partner they left on every campaign recipient and mailing list; the campaign and list counts stay.
- Campaigns share a daily mail allowance, normally a quarter of the daily limit. Remaining recipients wait until capacity is available, up to the expiry time.
- **New SMS campaign** creates a draft. Adding SMS recipients, sending the SMS and testing two email subjects are not on the screens yet.
