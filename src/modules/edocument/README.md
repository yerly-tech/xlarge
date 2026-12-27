# edocument

The community e-document core (spec 184). It checks the UBL-TR 1.2 file `invoice` already writes (TR1.2 or TR1.2.1), keeps an incoming file as a draft, and shows the invoice and delivery PDFs the product already prints. Confirming a draft, and only when a purchase order is named, enters the supplier invoice `purchase` already has. This crate wires no provider, so send is refused and no host is dialed.

Enterprise modules run only in the hosted service (ADR 0005). The e-document connection is the one exception, since 2026-11-12: a self-hosted customer may buy it as a monthly line on our bill. The customer chooses Nilvera or Mysoft, enters their own integrator key, and buys kontör from the integrator. This module does not store that key. The enterprise `einvoice` module does, and it is not in this checkout. Nilvera stays first and Mysoft second, on that module, against the provider trait this one owns. The UBL-TR 1.2 despatch advice, with its driver or carrier and the plate, is written from a delivery and checked here. Sending it stays with the enterprise module. Live paths, and accept or reject against a real host, stay unimplemented until the written answers are in the repository. The fake covers the suite.

| | |
|---|---|
| Edition | community |
| Group | commercial |
| Depends on | purchase |
| Uses | invoice, stock, partners, currency |
| Schema version | 8 |

## The rules the database keeps

A draft needs a supplier name, a number and a UUID, each non-blank. Net and VAT cannot be negative. New UBL-TR drafts store header and line amounts in whole minor units of the invoice currency. The header keeps the number of places for both. Confirmation and the draft list use that saved scale. A missing scale means hundredths for older drafts and Peppol amounts under EN 16931. The upgrade leaves those rows untouched. The same UUID cannot be kept twice. A line needs a name, and its amounts cannot be negative. A write that does not move `version` by one is refused. Archiving sets `archived`; there is no delete. Confirming without a named order does not insert `purchase_invoice`.

A delivery's e-despatch number is stored once, with the plate, the hour, the driver and the carrier the file was written with. The number is three letters, the year and nine digits. Two who ask for it at the same moment get one number and one file: the one that came first. The file itself is kept as it was first written (version 8), so a second download is the same bytes even after the customer's card, the seller's identity or the delivery has changed. A number taken before version 8 keeps what was stored with it: its next download writes the file from that and from the cards of that day, as far as it can be written, and keeps it from then on when nothing is missing. It is never refused for a rule that came later. One that is still not whole is not kept: the answer (`state` is `incomplete`, `missing` lists it) and the screen say so, in words, with each thing it lacks and the screen to put it right on, and the next download writes it again. The driver's name and identity number are personal data, and so are the carrier's: a carrier may be a person. Sending stays enterprise.

## GİB's own rules

`rules.rs` of the `invoice` module holds what GİB's schematron asks of the files this product writes, from the package dated 2026-12-23, and this module reads it from there: an invoice is held to it before its number is taken, and a despatch the same. Each rule has GİB's rule name, GİB's sentence and a sentence of ours that names the party, the line or the code that breaks it. Both checkers run them. An incoming file is read more leniently: it is somebody else's, and a draft of it is still wanted.

A despatch is refused before its number is taken when the file cannot go without something: the customer's tax number, city, district or five-digit postcode, the driver or the carrier, the plate with a driver. A plate that is not shaped like a Turkish one is refused until the person says that the vehicle is foreign: a typing mistake is not declared as a foreign plate.

Some of GİB's assertions are written in XPath 2.0, which the common XML tools do not run. `rules.rs` has those a file of ours can meet: the shapes of the number, the UUID, the currency code and an amount, the type beside a withholding tax total, the way an export travels, the IBAN of a public body's invoice, the day and the address of a despatch, the two plate schemes, and the days in a file (not ahead of today, not before 2005). It leaves out those about files this product does not write: energy charging (three), investment incentive and medicine lines (`TMC`, four), a passenger sale's customs party, the user account report (seven), the equipment and packaging codes of a shipment (three), and the withholding tax type 4171.

`tests/gib.rs` issues every kind of file from the product, holds each to the rules, and breaks each rule once. It leaves the files in `target/gib`. `tests/combinations.rs` walks the profiles, types, codes, rates, roundings, withholdings and buyers together, several hundred of them, and shows that no number is taken for a file the rules refuse and that what they allow is issued. `just gib-xsd <folder>` holds those to GİB's XSD, given the package's `xsdrt` folder: the package is not in this repository. The signature and `UBLExtensions` are the integrator's to add, so the files left there carry a placeholder for the two.
