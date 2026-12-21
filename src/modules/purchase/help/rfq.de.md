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
2. Geben Sie **Produkt** und **Menge** ein, wenn Sie möchten auch **Benötigt bis** und eine **Notiz**, und klicken Sie erneut auf **Neue Angebotsanfrage**. Ein Entwurf öffnet sich.
3. Für ein weiteres Produkt klicken Sie auf **Zeile hinzufügen** und geben **Produkt**, **Menge** und **Einheit** ein.
4. Klicken Sie auf **Für Angebote öffnen**. Soll ein Lieferant sie sehen, klicken Sie auf **Anfrage per E-Mail senden**, wählen den **Lieferant** und senden für jeden weiteren Lieferanten erneut.
5. Antwortet ein Lieferant, klicken Sie auf **Angebot hinzufügen**. Wählen Sie den **Lieferant**, geben Sie **Einzelpreis**, **Lieferzeit (Tage)** und eine **Notiz** ein und klicken Sie erneut auf **Angebot hinzufügen**. Jedes Angebot erscheint in der Liste; **Zeile für Zeile** zeigt sie nebeneinander, in der Spalte **Günstigstes** ist das niedrigste markiert.
6. Klicken Sie auf ein Angebot und dann auf **Dieses Angebot wählen**. Die Anfrage wird **Vergeben**, und das Angebot erscheint als **Gewählt**.
7. Klicken Sie zurück in der Anfrage auf **Bestellung anlegen**. Für den gewählten Lieferanten öffnet sich ein Bestellentwurf, in dessen Notiz die Nummer der Anfrage steht.
8. Eine Anfrage, die Sie nicht mehr brauchen, wird mit **Schließen** geschlossen.

## Gut zu wissen
- Die Liste zeigt die neueste zuerst und lässt Anfragen im Status **Geschlossen** weg. Um sie zu sehen, wählen Sie einen **Status** (**Entwurf**, **Offen für Angebote**, **Vergeben**, **Geschlossen** oder **Alle**) und klicken auf **Anzeigen**.
- Weitere Zeilen werden nur hinzugefügt, solange die Anfrage ein Entwurf ist.
- Angebote werden nur angenommen, solange die Anfrage **Offen für Angebote** ist. Ein Angebot bepreist auch jede weitere Zeile. Preis und Tage dürfen nicht unter null liegen.
- Statt des ersten Angebots kann ein anderes gewählt werden, solange die Bestellung nicht angelegt ist; die Wahl geht dann auf dieses über. Ist sie angelegt, bleibt die Wahl. Ohne gewähltes Angebot wird die Bestellung abgelehnt.
- Die Bestellung wird nur einmal und nur aus einer Anfrage im Status **Vergeben** angelegt. Sie ist ein Entwurf; ihre Zeilen tragen die Preise des gewählten Angebots, und sie geht wie jede Bestellung zur Freigabe.
- Eine Angebotsanfrage wird aufbewahrt, nie gelöscht. Sie wird stattdessen geschlossen. Eine geschlossene Anfrage nimmt keine Angebote mehr an und lässt sich nicht wieder öffnen.
- **Anfrage per E-Mail senden** geht nur, solange die Anfrage **Offen für Angebote** ist.
- Hat jemand die Anfrage geändert, während Sie sie ansahen, sollen Sie sie erneut öffnen.
- Die Bildschirme zu sehen braucht das Leserecht im Einkauf; Anlegen, Öffnen, Angebote, Wählen, Bestellen und Schließen brauchen das Schreibrecht im Einkauf.
- Eine Anfrage gehört der Firma, in der sie angelegt wurde. Eine andere Firma listet sie nicht und öffnet sie nicht.
