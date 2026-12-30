+++
id = "content_templates.about"
module = "content_templates"
lang = "en"
title = "Ready texts: what you write again and again"
screens = ["content_templates.texts", "content_templates.text", "sales.quote"]
asks = ["save our quote terms as a ready text", "insert the terms into a quote", "which placeholders can I use"]
+++
A **ready text** is a text you use again and again — a quote's terms, a reminder, a thank-you — for one kind of record, in one language, with **placeholders** filled from that record.

## How to do it
1. Open **Ready texts** in the **System** group and press **New ready text**: a **Title**, what it is **For** (a quote, an invoice, a partner...), its **Language** and its **Text**.
2. Write placeholders in braces: {quote.partner}, {quote.code}, {today}. The text's screen lists every placeholder its kind may use.
3. On a draft quote, click **Note** and choose a text under **Insert a ready text**. Check the filled text before leaving the box.

## Good to know
- A placeholder the kind does not have is refused when the text is saved.
- A placeholder nothing fills — a quote with no day it is good until — stays as written, and the screen names it so you fill it in by hand.
- Leaving the box saves the changed note.
