+++
id = "stock.value"
module = "stock"
lang = "de"
title = "Was der Bestand wert ist"
screens = ["stock.value", "shell.overview"]
asks = ["Was ist mein Lager wert?", "Bestandsbewertung an einem Tag", "FIFO-Wert des Lagers", "Warum hat ein Produkt keinen Preis?"]
+++
Der Bildschirm **Lagerwert** listet jedes Produkt, das an einem Tag auf Lager ist, mit dem Bestand, seinem gleitenden gewogenen Durchschnitt, seinem Wert zu diesem Durchschnitt und daneben seinem Wert nach FIFO. Die Bücher verwenden den Durchschnitt; FIFO ist für den Steuerberater da, der danach fragt.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den **Lagerwert**.
2. Wählen Sie einen Zeitraum und klicken Sie auf **Anzeigen**. Gelesen wird der letzte Tag des Zeitraums, nie ein Tag nach heute.
3. Oben stehen die Summen: der Wert zum Durchschnitt, der Wert nach FIFO und wie viele Produkte Bestand ohne Preis haben.

## Gut zu wissen
- Jeder Eingang mit Preis geht in den Durchschnitt des Bestands ein; was hinausgeht, geht zum Durchschnitt seines Augenblicks. Eine Umlagerung zwischen Ihren eigenen Regalen ändert nichts.
- Was bezahlt wurde, trägt das Vorzeichen der Ware. Ein Eingang nimmt einen Wert von null oder mehr. Ware, die an einen Lieferanten zurückgeht, trägt ihn als negativen Wert, etwa -100, und nimmt ihn so wieder aus dem Durchschnitt. Das andere Vorzeichen wird abgelehnt, und nichts bewegt sich.
- Ware, die ohne Preis kam, zählt mit null und wird so genannt, nie als kostenlos gezeigt.
- Ein Lieferschein meldet den Büchern im selben Schritt, in dem er geschrieben wird, was er zum Durchschnitt seines Augenblicks gekostet hat (621 an 153). Ware, die von einem Kunden ins Regal zurückkommt, bringt ihre Kosten zurück.
- Die Bücher führen das ab dem Tag, an dem diese Version Ihren Arbeitsbereich erreicht hat. Frühere Lieferungen und Eingänge werden nicht nachträglich gebucht: was damals in den Regalen lag, ist die Eröffnungsbuchung Ihres Steuerberaters.
- Freigegebene Inventurdifferenzen und Ausschuss werden zu Einstandskosten gebucht. Manuelle Eingänge ohne Lieferanten und normale Lagerausgänge zum Ausschuss lösen keine Buchung aus. In den Lageransichten lässt sich Ausschuss noch nicht erfassen.
- Die Management-Übersicht zeigt den Wert am Ende ihres Zeitraums gegenüber dem Ende des Zeitraums davor.
- Der Tageswert enthält alle Bewegungen und Kosten bis einschließlich dieses Tages. Ein nachgetragener Eingang ändert den Durchschnitt bei der Erfassung. Für eine nachgetragene Lieferung gelten die bei der Erfassung bekannten Kosten. Die Kosten früherer Lieferungen bleiben gleich.

Die tägliche Bestandsprüfung vergleicht die gespeicherten Summen mit Warenbewegungen und Kosten. Bei Abweichungen berechnet sie die Summen neu und meldet den Artikel im Protokoll und in der Buchungsprüfung.
