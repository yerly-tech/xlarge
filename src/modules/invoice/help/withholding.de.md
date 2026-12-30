+++
id = "invoice.withholding"
module = "invoice"
lang = "de"
title = "Quellensteuer auf einer Rechnungsposition"
screens = ["invoice.invoice", "invoice.withholding"]
asks = ["Quellensteuer auf einer Rechnung", "wie viel der Kunde einbehält", "Tevkifat-Code"]
+++
Eine Position kann einen Quellensteuer-Code nennen. Der Kunde schuldet dann die Rechnungssumme abzüglich der MwSt., die dieser Code einbehält.

## So geht es
1. Öffnen Sie unter **System** die **Quellensteuer-Codes**. Das Länderpaket für die Türkei lädt die amtliche Liste.
2. Unter **Position hinzufügen** können Sie noch keinen Quellensteuer-Code auswählen.
3. Die Rechnung zeigt **Einbehalten** und **Offen**. Offen ist die Summe abzüglich des Einbehaltenen, der Zahlung und der Rückgabe. Eine Zahlung über den offenen Betrag wird abgelehnt.

## Gut zu wissen
- Der einbehaltene Betrag ist dieser Anteil der MwSt. der Position, gerundet wie die MwSt.: kaufmännisch, auf die Stellen der Währung.
- Eine Exportposition behält den Befreiungscode 301 und kann nicht zusätzlich eine Quellensteuer tragen.
- Die UBL-Datei einer Rechnung mit Quellensteuer ist vom Typ TEVKIFAT und trägt WithholdingTaxTotal aus dem Code der Position. Der zahlbare Betrag ist die Summe abzüglich des Einbehaltenen.
- Das Buchen wartet, bis die Quellensteuer-Zeile des Buchungsprofils ein Konto nennt. Diese Fassung nennt keines.
