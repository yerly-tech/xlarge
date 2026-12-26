+++
id = "invoice.despatch"
module = "invoice"
lang = "en"
title = "The e-despatch switch"
screens = ["invoice.identity", "invoice.partner_fiscal"]
asks = ["turn e-despatch on", "e-despatch series", "mark a partner as an e-despatch user"]
+++
The fiscal identity holds the series a delivery's files are numbered from, and a switch that ships off. A partner can be marked as an e-despatch user by hand. The note's own file is downloaded from the note. The e-despatch advice is a separate UBL-TR 1.2 file, written from the delivery and checked. This build does not send either file.

## How to do it
1. Open **Invoice identity** under **System**. The series starts as **EIR**. Three letters, then the year and nine digits, the same shape as an invoice number.
2. The switch **e-Despatch is on** is off. Leave it off until this workspace should send. Turning it on does not send a delivery note. There is no send in this build.
3. On a partner's card, **e-Despatch user** is off. Check the tax authority's list before ticking it. Who changed it, and when, is kept in the log. This build does not look the partner up.

## Good to know
- The note's own file uses this product's names. The advice uses the UBL-TR 1.2 names spec 184 names: profile TEMELIRSALIYE, type SEVK, the driver or the carrier, and the plate. Before a number is taken it asks for what is missing: the customer's tax number, district, city and postcode, and who carries the goods.
- The delivery note keeps its IRS number and its PDF. Those do not wait for the switch.
- No published upload path is in this repository, so nothing is sent and no bill line is drawn.
