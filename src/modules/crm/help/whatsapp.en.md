+++
id = "crm.whatsapp"
module = "crm"
lang = "en"
title = "WhatsApp on the lead and the deal"
screens = ["crm.whatsapp", "crm.lead", "crm.deal"]
asks = ["how do I answer a customer on WhatsApp", "how long can I reply to a WhatsApp message", "who pays for WhatsApp messages", "how do I set up WhatsApp", "why can't I see Send"]
+++
WhatsApp puts a customer's messages on the lead that number belongs to and on the deal that lead opened. A number the workspace does not know becomes a lead in the first stage, with the source **WhatsApp**, and the managers are told once. The same thread does not appear on another deal.

## Setting it up
1. In the menu, under **System**, open **WhatsApp**.
2. A manager or the owner ticks **Switched on**. Enter the HTTPS address under **This server's public address**. Fill in **Phone number ID**, **Access token** and **App Secret** from Meta. Choose your own **Verify token** and enter the same value in Meta's webhook settings. Click **Save**.
3. The tokens and App Secret are hidden after saving. If the server cannot store them securely, the setup form is hidden. With the connection off, **Write on WhatsApp** is available if there is a phone number.

## Who pays
- The workspace pays Meta directly on the WhatsApp Business account it opened. XL does not sell messages and never sends through an account of Yerly's.
- The workspace needs a payment method on its Meta account, or its replies may not be delivered.
- The setup screen says that since 1 October 2026 the first 1,000 replies per number each month are free. Meta charges for later replies. Customers' own messages are free.
- Rates can change quarterly. Check **Meta's rate table** on the setup screen.
- Meta requires that the customer gave their number and agreed to be messaged. That agreement is the workspace's duty.

## The 24-hour window
- A reply can go only within 24 hours of the customer's last message. Each new message from them opens the window again.
- Open the lead or its deal. With the connection on, the card shows the time left. Type your reply and click **Send**. When time runs out, the form disappears and you can no longer send a reply here.
- For a first message or after 24 hours, **Write on WhatsApp** opens WhatsApp if a number is available.

## Who wrote
- Meta may name the person by phone number, by a business-scoped user id, or by both. The thread keeps both. A number that arrives later is written onto the same thread and lead, and never opens a second one.
- A reply goes to the user id when the thread has one, else to the number.
- A thread with no number shows the profile name the message carries, and draws no **Write on WhatsApp** link, because that link needs a number.

## Personal data
- The number, the user id, the profile name the message carries, and the text are personal. They are declared, kept in a takeout, and erased with the lead; the lead's title stays.
- The chain records that a message was received or sent, never its words.

Only a person can send a reply. It is never sent automatically.
