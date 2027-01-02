+++
id = "purchase.order"
module = "purchase"
lang = "de"
title = "Beim Lieferanten bestellen und die Ware annehmen"
screens = ["purchase.orders", "purchase.order", "purchase.order_line"]
asks = ["Wie bestelle ich bei einem Händler?", "Ware ist angekommen, wie einbuchen?", "Warum hängt meine Bestellung in der Genehmigung?"]
+++
Eine Bestellung sagt, was Sie bei einem Lieferanten kaufen. Sie entsteht als Entwurf, geht zur Freigabe, und nach der Freigabe wird eintreffende Ware Position für Position ins Regal gebucht.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Bestellungen** und klicken Sie auf **Neue Bestellung**.
2. Wählen Sie **Lieferant** und bei Bedarf **Währung** und klicken Sie erneut auf **Neue Bestellung**. Ein Entwurf wie SAS-2026-0001 öffnet sich.
3. Geben Sie mit **Position hinzufügen** **Produkt**, **Menge**, **Einzelpreis** und die Einkaufs-**USt.** ein.
4. Fügen Sie eine Position hinzu und klicken Sie auf **Zur Freigabe senden** und dann auf **Ja, fortfahren**. Ist keine Freigabe nötig, ist die Bestellung sofort **Freigegeben**; sonst **Wartet auf Freigabe**, und entschieden wird unter **Freigaben**.
5. Öffnen Sie bei Ankunft der Ware eine Position mit ausstehender Menge. Geben Sie **Menge**, **Regal** und, falls vorhanden, **Lieferantencharge** und **Verfällt** ein und klicken Sie auf **Wareneingang buchen**.

## Gut zu wissen
- Ein Arbeitsbereich beginnt mit einer Freigabestufe: ab null entscheidet ein Manager. Stufen ändern Sie unter **Freigabestufen** in **System**. Niemand gibt eine eigene Bestellung frei.
- Ändern sich Preis, Menge, Währung oder Lieferant einer freigegebenen Bestellung, wartet sie erneut auf Freigabe.
- Eine wartende Bestellung geht mit **Zurück in den Entwurf** zurück. Eine Bestellung wird nie gelöscht; vor dem ersten Eingang wird sie mit **Bestellung stornieren** storniert. Wer die Bestellung ändern darf, kann beides, auch wenn ein Kollege sie gesendet hat; der Freigabeantrag wird dabei geschlossen.
- **Bestellung per E-Mail senden** erscheint nach Freigabe, wenn der Lieferant eine E-Mail-Adresse hat. Eine stornierte Bestellung lässt sich nicht entsperren.
- Eine Position nimmt nie mehr an, als bestellt wurde. Ein Wareneingang wird einmal geschrieben; ein falscher wird mit einer Lagerbewegung korrigiert.
- Ware einer Variante, etwa einer Größe, wird beim Eingang auf dieser Variante gezählt, und eine Rücksendung an den Lieferanten nimmt sie von dort. Eine Position auf dem Produkt selbst zählt auf dem Produkt.
- Für eine Bestellung in Fremdwährung muss deren Kurs zuvor eingegeben sein.

Geben Sie den Eingangstag ein oder lassen Sie das Datum für heute frei. Für frühere Tage muss der Monat offen sein. Ist der laufende Monat geschlossen, wird die heutige Warenbewegung erfasst und die Buchung wartet auf die Wiedereröffnung. Das Rechnungsdatum bleibt unverändert.
