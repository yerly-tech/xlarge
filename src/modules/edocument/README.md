# edocument

The community e-document core (spec 184). It checks the UBL-TR 1.2 file `invoice` already writes, keeps an incoming file as a draft, and shows the invoice and delivery PDFs the product already prints. Confirming a draft, and only when a purchase order is named, enters the supplier invoice `purchase` already has. This crate wires no provider, so send is refused and no host is dialed.

Enterprise modules run only in the hosted service (ADR 0005). The e-document connection is the one exception, since 2026-11-12: a self-hosted customer may buy it as a monthly line on our bill. The customer chooses Nilvera or Mysoft, enters their own integrator key, and buys kontör from the integrator. This module does not store that key. The enterprise `einvoice` module does, and it is not in this checkout. Nilvera stays first and Mysoft second, on that module, against the provider trait this one owns. The UBL-TR 1.2 despatch advice, including the trailer plate, is written from a delivery and checked here. Sending it stays with the enterprise module. Live paths, and accept or reject against a real host, stay unimplemented until the written answers are in the repository. The fake covers the suite.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | purchase |
| Uses | invoice, stock, partners, currency |
| Schema version | 5 |

## The rules the database keeps

A draft needs a supplier name, a number and a UUID, each non-blank. Net and VAT cannot be negative. New UBL-TR drafts store header and line amounts in whole minor units of the invoice currency. The header keeps the number of places for both. Confirmation and the draft list use that saved scale. A missing scale means hundredths for older drafts and Peppol amounts under EN 16931. The upgrade leaves those rows untouched. The same UUID cannot be kept twice. A line needs a name, and its amounts cannot be negative. A write that does not move `version` by one is refused. Archiving sets `archived`; there is no delete. Confirming without a named order does not insert `purchase_invoice`.

A delivery's e-despatch number is stored once, with the plate the file was written with. The number is three letters, the year and nine digits. A second download is the same file. Sending stays enterprise.
