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
4. Klicken Sie auf **Pickliste liefern** und dann auf **Ja, fortfahren**.
5. Der geschriebene Lieferschein erscheint in der Karte. Klicken Sie darauf und laden Sie ihn mit **Herunterladen** als PDF.
6. Alle Lieferscheine finden Sie im Menü unter **Kaufmännisch** bei **Lieferscheine**.

## Gut zu wissen
- Nur für einen bestätigten Auftrag wird reserviert oder geliefert.
- Die Pickliste berücksichtigt zuerst die Chargen, die am frühesten ablaufen. Abgelaufene Chargen fehlen auf der Liste. Sind beim Produkt Entnahmetage angegeben, zählen Sie diese vom Ablaufdatum zurück. Ab diesem Tag entfällt die Charge auf der Pickliste. Sie bleibt im Regal und kann noch ausgesondert werden.
- Eine Position liefert nie mehr, als sie noch braucht. Was fehlt, kann später mit einer weiteren Lieferung folgen, sobald die Ware da ist.
- Ein Lieferschein wird wie IRS-2026-0001 nummeriert, einmal geschrieben und nie geändert.
- Ein Auftrag mit bereits gelieferter Ware kann nicht storniert werden.
- Ein Frachtführer auf einem Auftragsentwurf setzt eine Versandzeile, einmal. Ohne Preisregel nimmt die Zeile den Listenpreis dieses Produkts. Eine Regel ist eine feste Gebühr, Gewichtsstufen in Gramm, Betragsstufen in Kuruş oder frei ab einem Betrag: dieser Preis ist die Zeile, in ganzen Kuruş, und er wird neu gerechnet, wenn sich die Zeilen ändern, solange der Auftrag ein Entwurf ist. Der Lieferschein nennt dann den Frachtführer, die Sendungsnummer, das Gewicht und die Pakete. Die Sendungsnummer kommt vom inländischen Frachtführer, und der ruft niemanden an.
