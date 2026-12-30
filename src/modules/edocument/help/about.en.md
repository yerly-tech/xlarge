+++
id = "edocument.about"
module = "edocument"
lang = "en"
title = "What e-documents are for"
screens = ["edocument.drafts", "edocument.despatch", "edocument.despatch_file"]
asks = ["what is an e-document", "where is the invoice pdf"]
+++
**E-documents** lists incoming invoice drafts. You cannot import or confirm a supplier file here yet. For a PDF, open the invoice and click **Download as PDF**, or open the delivery and click **Download**.

In **E-despatch**, search by delivery number and select the delivery to create the UBL-TR 1.2 file. XL does not send it to the tax authority.

The draft list shows the net amount in the invoice currency. New UBL-TR drafts keep whole yen (JPY), two places for Turkish lira (TRY) and three for Kuwaiti dinars (KWD). Older drafts and Peppol files keep their original hundredths.
