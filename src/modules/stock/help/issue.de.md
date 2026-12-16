+++
id = "stock.issue"
module = "stock"
lang = "de"
title = "Bestand ausgeben"
screens = ["stock.issue", "stock.list", "stock.on_hand"]
asks = ["Material aus dem Lager an die Produktion geben", "Wie viel haben wir noch auf Lager?", "Beschädigte Ware verschrotten"]
+++
Eine Ausgabe bewegt ein Produkt von einem Ort an einen anderen: vom Regal in die Produktion, zu einem Kunden oder in den Ausschuss.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Bestand ausgeben**.
2. Wählen Sie das **Produkt**. Wird es in Chargen geführt, tippen Sie den Code der **Charge** ein oder scannen Sie ihn vom Etikett.
3. Wählen Sie die beiden Orte unter **Von** und **Nach**, zum Beispiel von STOCK nach PRODUCTION.
4. Geben Sie unter **Wie viel** die Menge in der Einheit des Produkts ein; fügen Sie bei Bedarf eine **Referenz** hinzu.
5. Klicken Sie auf **Ausgeben**. Sie landen in der Liste **Chargen**.
6. Was übrig ist, zeigt **Bestand**: je Produkt **Am Lager**, **Reserviert**, **Frei** und **Unterwegs** und jede Charge nach Lagerort. Chargen werden angezeigt, wenn sie innerhalb der für das Produkt festgelegten Vorwarnzeit ablaufen. Ohne Angabe gilt eine Vorwarnzeit von dreißig Tagen.

## Gut zu wissen
- Ein Regal fällt nie unter null. Wer mehr verlangt, wird abgewiesen und erfährt, wie viel da ist.
- Ein Produkt mit Chargenführung bewegt sich nicht ohne seine Charge.
- Eine abgelaufene Charge geht weder in die Produktion noch an einen Kunden; aussondern lässt sie sich noch.
- Der Inventurort wird nur über eine freigegebene Inventurdifferenz erreicht oder verlassen. Eine Dienstleistung hat keinen Bestand.
- Eine erfasste Bewegung ändert sich nie; korrigieren Sie eine falsche mit einer Gegenbewegung.
- Tragen Sie auf der Produktseite in der Karte **Bestand** einen **Meldebestand** ein, werden die Manager täglich benachrichtigt, solange das Produkt darauf oder darunter liegt.
