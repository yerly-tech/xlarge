+++
id = "sales.order"
module = "sales"
lang = "de"
title = "Einen Kundenauftrag schreiben und bestätigen"
screens = ["sales.orders", "sales.order_form", "sales.order", "sales.order_line"]
asks = ["Bestellung eines Kunden eingeben", "Aus angenommenem Angebot einen Auftrag machen", "Kunde hat storniert, Auftrag zurücknehmen"]
+++
Ein Kundenauftrag hält fest, was der Kunde geliefert haben möchte. Er entsteht aus einem angenommenen Angebot oder für sich; nach der Bestätigung reserviert das Lager, was die Regale dafür haben.

## So geht es
1. Klicken Sie auf der Seite eines angenommenen Angebots auf **Auftrag anlegen**; die Positionen des Angebots werden übernommen.
2. Oder öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Kundenaufträge**, klicken Sie auf **Neuer Auftrag**, füllen Sie **Kunde** aus und klicken Sie auf **Speichern**. Ein Entwurf wie SIP-2026-0001 öffnet sich.
3. Fügen Sie mit **Prüfpaket hinzufügen**, **Produkt hinzufügen** oder **Position hinzufügen** Positionen hinzu.
4. Klicken Sie bei Bedarf auf **Kunde**, **Währung**, **Notiz** oder **Verkäufer**, um den Wert zu korrigieren.
5. Ist der Auftrag fertig, klicken Sie auf **Bestätigen**.
6. Für einen Auftrag, der entfällt, klicken Sie auf **Auftrag stornieren**.

## Gut zu wissen
- Ein Auftrag ohne Positionen kann nicht bestätigt werden. Danach bleiben Kunde, Währung, Notiz und Verkäufer. Eine neue Zeile kann noch hinzukommen, und deren Umsatzsteuer kann sich ändern. Menge, Preis und der Rest bleiben, wie bestätigt. Ein stornierter Auftrag ändert sich nicht. Ein Auftrag, der schon eine Rechnung hat, behält seine Zeilen, einschließlich der Umsatzsteuer.
- Bei der Bestätigung wird für jedes Lagerprodukt so viel reserviert, wie frei ist; an fehlendem Bestand scheitert die Bestätigung nie. Die Karte **Reserviert und geliefert** zeigt, was reserviert und geliefert ist.
- Ein Auftrag mit bereits gelieferter Ware kann nicht storniert werden. Die Reservierungen eines stornierten Auftrags werden wieder frei.
- Ein Angebot wird nur einmal zum Auftrag.
- **Verkäufer** ist, wer den Auftrag geschrieben hat; im Entwurf lässt sich das ändern. **Verkaufsleistung** zählt bestätigte Aufträge je Verkäufer.
- Ein auf dem Angebot genanntes Verkaufsteam wird auf den daraus geschriebenen Auftrag kopiert. Der Auftragsbildschirm zeigt den Namen des Teams.
- Die Marge einer Position ist ihr Netto abzüglich der Kosten, eine ganze Zahl der kleinsten Währungseinheit. Ohne Kosten, oder bei einem Auftrag in einer anderen Währung, steht Unbekannt, nie 0. Null heißt, die Position wurde zum Einstand verkauft.
