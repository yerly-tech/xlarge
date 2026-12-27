+++
id = "edocument.about"
module = "edocument"
lang = "en"
title = "What e-documents are for"
screens = ["edocument.drafts"]
asks = ["what is an e-document", "where is the invoice pdf"]
+++
E-documents checks the e-invoice file the product already writes, keeps an incoming file as a draft, and shows the invoice PDF and the delivery PDF. It also writes and checks the UBL-TR 1.2 despatch file for a delivery, with its driver or carrier and the plate, and it says in words what a file lacks before the tax authority would refuse it. Sending stays with the paid connection: this build does not send.

The draft list shows the net amount in the invoice currency. New UBL-TR drafts keep whole yen (JPY), two places for Turkish lira (TRY) and three for Kuwaiti dinars (KWD). Confirmation uses the same amounts. Older drafts and Peppol files keep their original hundredths.
