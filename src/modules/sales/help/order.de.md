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
1. Zählt im angenommenen Angebot mindestens eine Position zur Summe, klicken Sie auf **Auftrag anlegen**, um die berücksichtigten Positionen zu übernehmen.
2. Oder öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Kundenaufträge**, klicken Sie auf **Neuer Auftrag**, füllen Sie **Kunde** (reine Lieferanten erscheinen hier nicht) aus und klicken Sie auf **Speichern**. Ein Entwurf wie SIP-2026-0001 öffnet sich.
3. Fügen Sie mit **Prüfpaket hinzufügen**, **Produkt hinzufügen** oder **Position hinzufügen** Positionen hinzu.
4. Klicken Sie bei Bedarf auf **Kunde**, **Währung**, **Notiz** oder **Verkäufer**, um den Wert zu korrigieren.
5. Ist der Auftrag fertig, klicken Sie auf **Bestätigen**.
6. Für einen Auftrag, der entfällt, klicken Sie auf **Auftrag stornieren**.

## Gut zu wissen
- Nach der ersten Position können Sie den Auftrag bestätigen. Danach können Sie hier keine Position hinzufügen. Bis zur Rechnung können Sie eine Position öffnen und die **MwSt.** ändern. Ein stornierter Auftrag lässt sich nicht ändern.
- Bei der Bestätigung wird für jedes Lagerprodukt so viel reserviert, wie frei ist; an fehlendem Bestand scheitert die Bestätigung nie. Die Karte **Reserviert und geliefert** zeigt, was reserviert und geliefert ist.
- Ein Auftrag mit bereits gelieferter Ware kann nicht storniert werden. Die Reservierungen eines stornierten Auftrags werden wieder frei.
- Ein Angebot wird nur einmal zum Auftrag.
- **Verkäufer** ist, wer den Auftrag geschrieben hat; im Entwurf lässt sich das ändern. **Verkaufsleistung** zählt bestätigte Aufträge je Verkäufer.
- Ein auf dem Angebot genanntes Verkaufsteam wird auf den daraus geschriebenen Auftrag kopiert. Der Auftragsbildschirm zeigt den Namen des Teams.
- Die Marge einer Position ist ihr Netto abzüglich der Kosten, eine ganze Zahl der kleinsten Währungseinheit. Ohne Kosten, oder bei einem Auftrag in einer anderen Währung, steht Unbekannt, nie 0. Null heißt, die Position wurde zum Einstand verkauft.
