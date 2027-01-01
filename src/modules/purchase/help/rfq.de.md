+++
id = "purchase.rfq"
module = "purchase"
lang = "de"
title = "Mehrere Lieferanten nach einem Preis fragen und einen wählen"
screens = ["purchase.rfqs", "purchase.rfq", "purchase.rfq_quote"]
asks = ["Wie vergleiche ich die Preise von Lieferanten?", "Wie hole ich Angebote von mehreren Lieferanten ein?", "Wie wähle ich das beste Angebot und bestelle dort?", "Kann ich das gewählte Angebot ändern?"]
+++
Mit einer Angebotsanfrage bitten Sie mehrere Lieferanten um Preise für dieselben Waren. Vergleichen Sie die Angebote nebeneinander, wählen Sie eines aus und legen Sie daraus eine Bestellung an.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Angebotsanfragen** und klicken Sie auf **Neue Angebotsanfrage**.
2. Geben Sie **Produkt** und **Menge** ein, wenn Sie möchten auch **Einheit**, **Währung**, **Benötigt bis** und eine **Notiz**, und klicken Sie erneut auf **Neue Angebotsanfrage**. Ein Entwurf öffnet sich.
3. Für ein weiteres Produkt klicken Sie auf **Zeile hinzufügen** und geben **Produkt**, **Menge** und **Einheit** ein.
4. Klicken Sie auf **Für Angebote öffnen**. Soll ein Lieferant sie sehen, klicken Sie auf **Anfrage per E-Mail senden**, wählen unter **Lieferant** einen Anbieter mit E-Mail-Adresse und senden für jeden weiteren Lieferanten erneut.
5. Klicken Sie auf **Angebot hinzufügen** und wählen Sie unter **Lieferant** den Anbieter. Geben Sie den **Einzelpreis** für das erste Produkt ein, dann den Preis unter jedem weiteren Produktnamen. **Rabatt %**, **Lieferzeit (Tage)** und **Notiz** sind freiwillig. Klicken Sie erneut auf **Angebot hinzufügen**. Unter **Zeile für Zeile** zeigt **Günstigstes** den niedrigsten Preis je Produkt.
6. Klicken Sie auf ein Angebot und dann auf **Dieses Angebot wählen**. Die Anfrage wird **Vergeben**, und das Angebot erscheint als **Gewählt**.
7. Wählen Sie vor dem Bestellen den Umsatzsteuersatz für Produkte aus, für die weder am Produkt noch in der Kategorie ein aktiver Steuersatz für den Einkauf hinterlegt ist. Klicken Sie zurück in der Anfrage auf **Bestellung anlegen**. Für den gewählten Lieferanten öffnet sich ein Bestellentwurf, in dessen Notiz die Nummer der Anfrage steht.
8. Eine Anfrage, die Sie nicht mehr brauchen, wird mit **Schließen** geschlossen.

## Gut zu wissen
- Die Liste zeigt die neueste zuerst und lässt Anfragen im Status **Geschlossen** weg. Um sie zu sehen, wählen Sie einen **Status** (**Entwurf**, **Offen für Angebote**, **Vergeben**, **Geschlossen** oder **Alle**) und klicken auf **Anzeigen**.
- Weitere Zeilen werden nur hinzugefügt, solange die Anfrage ein Entwurf ist.
- Angebote können Sie nur im Status **Offen für Angebote** hinzufügen. Preise und Tage dürfen nicht negativ sein.
- Statt des ersten Angebots kann ein anderes gewählt werden, solange die Bestellung nicht angelegt ist; die Wahl geht dann auf dieses über. Ist sie angelegt, bleibt die Wahl. Ohne gewähltes Angebot wird die Bestellung abgelehnt.
- Das Angebot übernimmt die Währung der Anfrage. Gibt der Lieferant eine andere Währung an, wählen Sie diese im Angebot aus. Der Entwurf behält die Angebotswährung bei. Der Vergleich berücksichtigt Rabatte und rechnet mit den am jeweiligen Tag verfügbaren Kursen in die Währung des Arbeitsbereichs um. Fehlt ein Kurs, wird kein Angebot als günstigstes markiert. Bei einem leeren Preisfeld gilt der Listenpreis für die Menge in der Produkteinheit, umgerechnet in die angefragte Einheit. Der Rabatt gilt auch für diesen Listenpreis. Der Entwurf kennzeichnet diese Zeilen. Null bedeutet kostenlos. Fehlen beide Preise, tragen Sie zuerst den Listenpreis ein.
- Eine Angebotsanfrage wird aufbewahrt, nie gelöscht. Sie wird stattdessen geschlossen. Eine geschlossene Anfrage nimmt keine Angebote mehr an und lässt sich nicht wieder öffnen.
- **Anfrage per E-Mail senden** geht nur, solange die Anfrage **Offen für Angebote** ist.
- Hat jemand die Anfrage geändert, während Sie sie ansahen, sollen Sie sie erneut öffnen.
- Die Bildschirme zu sehen braucht das Leserecht im Einkauf; Anlegen, Öffnen, Angebote, Wählen, Bestellen und Schließen brauchen das Schreibrecht im Einkauf.
- Eine Anfrage gehört der Firma, in der sie angelegt wurde. Eine andere Firma listet sie nicht und öffnet sie nicht.
