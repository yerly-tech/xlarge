+++
id = "stock.ship"
module = "stock"
lang = "de"
title = "Einen Kundenauftrag liefern"
screens = ["sales.order", "stock.order_delivery", "stock.deliveries", "stock.delivery"]
asks = ["Ware an den Kunden versenden", "Wo bekomme ich den Lieferschein als PDF?", "Teillieferung eines Auftrags"]
+++
Für einen bestätigten Kundenauftrag reserviert das Lager, was in den Regalen liegt, und erstellt eine Pickliste. Wenn Sie liefern, geht die Ware an den Kunden, und ein Lieferschein wird geschrieben.

## So geht es
1. Öffnen Sie den Auftrag in der Liste **Kundenaufträge**. Die Karte **Reserviert und geliefert** zeigt je Position **Bestellt**, **Reserviert**, **Geliefert** und **Zu liefern**.
2. Ist nach der Bestätigung neue Ware eingetroffen, klicken Sie auf **Freien Bestand reservieren**, um die Reservierung aufzufüllen.
3. Die Pickliste sagt, wie viel aus welcher Charge und von welchem Lagerplatz zu nehmen ist. Entnehmen Sie die Ware danach.
4. Bei einem Auftrag mit Frachtführer füllen Sie **Gewicht (kg)** und **Pakete** aus. Klicken Sie auf **Pickliste liefern**, dann auf **Ja, fortfahren**.
5. Der geschriebene Lieferschein erscheint in der Karte. Klicken Sie darauf und laden Sie ihn mit **Herunterladen** als PDF.
6. Alle Lieferscheine finden Sie im Menü unter **Kaufmännisch** bei **Lieferscheine**.

## Gut zu wissen
- Nur für einen bestätigten Auftrag wird reserviert oder geliefert.
- Die Pickliste berücksichtigt zuerst die Chargen, die am frühesten ablaufen. Abgelaufene Chargen fehlen auf der Liste. Sind beim Produkt Entnahmetage angegeben, zählen Sie diese vom Ablaufdatum zurück. Ab diesem Tag entfällt die Charge auf der Pickliste. Sie bleibt im Regal und kann noch ausgesondert werden.
- Eine Position liefert nie mehr, als sie noch braucht. Was fehlt, kann später mit einer weiteren Lieferung folgen, sobald die Ware da ist.
- Ein Lieferschein wird wie IRS-2026-0001 nummeriert, einmal geschrieben und nie geändert.
- Ein Auftrag mit bereits gelieferter Ware kann nicht storniert werden.
- Wählen Sie im Entwurf in der Währung des Arbeitsbereichs unter **Versandzeile hinzufügen** einen Frachtführer. Die Frachtkosten lassen sich einmal hinzufügen. Ohne Preisregel gilt der Listenpreis. Preisregeln lassen sich hier noch nicht einrichten. Der Lieferschein zeigt Frachtführer, Gewicht, Paketanzahl und eine Testnummer zur Sendungsverfolgung. Der Frachtführer erhält keinen Auftrag.

Geben Sie den Versandtag ein oder lassen Sie das Datum für heute frei. Für frühere Tage muss der Monat offen sein. Ist der laufende Monat geschlossen, wird die heutige Warenbewegung erfasst und die Buchung wartet auf die Wiedereröffnung. Das Rechnungsdatum bleibt unverändert. Prüfen Sie vor erneutem Speichern, ob eine spätere Inventur die Bewegung schon erfasst hat.

Für einen anderen Auftrag reservierte Waren fehlen auf der Kommissionierliste. Eine abgelaufene Charge oder eine nach ihrem Entnahmetag gilt nicht als frei und wird für keinen Auftrag reserviert.
