+++
id = "stock.serials"
module = "stock"
lang = "de"
title = "Seriennummern"
screens = ["stock.lot", "stock.receive"]
asks = ["wie führe ich ein Produkt nach Seriennummer", "warum wird eine Seriennummer abgelehnt", "wie nehme ich Einheiten mit Seriennummern an"]
+++
Jede Einheit hat eine eigene Seriennummer. Die Seriennummernverfolgung lässt sich hier noch nicht einschalten. Für mehrere Einheiten lassen Sie **Charge** leer und tragen unter **Seriennummern** für jede Einheit eine Nummer pro Zeile ein.
Ein Regal, das nur leer Ware annimmt, nimmt alle Seriennummern eines Wareneingangs zusammen an. Wird eine Einheit abgelehnt, wird keine gebucht.

## Eine Einheit annehmen
1. Geben Sie im **Wareneingang** die Menge 1 ein.
2. Tragen Sie die Seriennummer unter **Charge** ein. Das Feld **Charge** nimmt nur eine bereits erfasste Nummer an, und keine, die schon in einem Regal liegt.
3. Ist die Nummer neu, nehmen Sie die Einheit über die Zeile der Bestellung an und tragen die Nummer unter **Lieferantencharge** ein.

Geben Sie den Eingangstag ein oder lassen Sie das Datum für heute frei. Für frühere Tage muss der Monat offen sein. Ist der laufende Monat geschlossen, wird die heutige Warenbewegung erfasst und die Buchung wartet auf die Wiedereröffnung. Das Rechnungsdatum bleibt unverändert.
