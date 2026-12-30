+++
id = "sales.quote"
module = "sales"
lang = "de"
title = "Ein Angebot erstellen und senden"
screens = ["sales.quotes", "sales.quote_form", "sales.quote", "sales.quote_line"]
asks = ["Kostenvoranschlag für einen Kunden erstellen", "Angebot als PDF an den Kunden schicken", "Preis in einem schon versendeten Angebot ändern"]
+++
Ein Angebot sagt einem Kunden Position für Position und in einer Währung, was Sie anbieten.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Angebote** und klicken Sie auf **Neues Angebot**.
2. Füllen Sie **Kunde** (reine Lieferanten erscheinen hier nicht) aus, bei Bedarf auch **Währung**, **Gültig bis** und **Notiz**; ohne Währung gilt die eigene des Arbeitsbereichs. Klicken Sie auf **Speichern**: Ein Entwurf mit einer Nummer wie TKF-2026-0001 öffnet sich.
3. Fügen Sie Positionen mit **Prüfpaket hinzufügen**, **Produkt hinzufügen** oder, für freien Text, **Position hinzufügen** hinzu und füllen Sie Menge, **Einzelpreis**, **Rabatt (%)** und **MwSt.** aus.
4. Klicken Sie auf eine Position, um sie zu korrigieren; dort entfernt **Position entfernen** sie.
5. Geben Sie das Angebot mit **PDF herunterladen** weiter und klicken Sie dann auf **Als gesendet markieren**.
6. Antwortet der Kunde, klicken Sie auf **Kunde hat angenommen** oder **Kunde hat abgelehnt** und bestätigen Sie.

## Gut zu wissen
- Hat das Produkt oder Prüfpaket einen Listenpreis und ist das Angebot in der eigenen Währung, kommen ein leerer Einzelpreis und die MwSt. daher.
- Bis einschließlich zum letzten gültigen Tag können Sie ein Angebot mit Positionen senden und die Annahme erfassen. Eine verlangte Anzahlung muss größer als null sein. Danach ändern sich Kunde, Währung, Positionen und Notiz nicht mehr.
- Eine optionale Position steht auf dem Angebot und bleibt aus der Summe, bis Sie oder der Kunde sie hinzufügen. Ein Auftrag ist möglich, sobald mindestens eine Position zur Summe zählt, und übernimmt nur diese Positionen.
- Eine Angebotsvorlage füllt die Positionen eines Entwurfs. Notiz und Gültigkeitstage werden nur übernommen, wenn sie auf dem Angebot noch leer sind.
- Zusätzliche PDF-Seiten, die auf einem Entwurf hochgeladen werden, werden in der gesetzten Reihenfolge an das gedruckte Angebot angehängt. Ein gesendetes Angebot behält die Seiten, die es hatte.
- **Überarbeiten** öffnet einen neuen Entwurf. Ein gesendetes Angebot erhält den Status **Überarbeitet**. Ein abgelehntes bleibt **Abgelehnt**. Angenommene Angebote lassen sich nicht überarbeiten.
- Bei einer Annahme werden Inhaber und Manager benachrichtigt; **Auftrag anlegen** macht daraus einmal einen Kundenauftrag.
- Ein Verkaufsteam, mit Leitung und Mitgliedern, kann auf dem Angebot stehen. Der Angebotsbildschirm zeigt den Namen des Teams.
- Die Marge einer Position ist ihr Netto abzüglich der Kosten, eine ganze Zahl der kleinsten Währungseinheit. Ohne Kosten, oder bei einem Angebot in einer anderen Währung, steht Unbekannt, nie 0. Null heißt, die Position wurde zum Einstand verkauft.
