+++
id = "assets.about"
module = "assets"
lang = "de"
title = "Anlagen: das Verzeichnis, die Verwahrung und die Abschreibung"
screens = ["assets.list", "assets.asset", "assets.categories", "assets.category"]
asks = ["einen Laptop als Anlage erfassen", "wer hat den Beamer", "was ist diese Maschine jetzt wert", "die Abschreibung dieses Monats buchen"]
+++
Eine **Anlage** ist etwas, das dem Unternehmen gehört und jahrelang genutzt wird: eine Maschine, ein Fahrzeug, Möbel, ein Computer. Jede hat einen Code, eine Art, den Tag der Anschaffung, die Anschaffungskosten, was sie am Ende noch wert ist (ihren Restwert) und ihre Nutzungsdauer in Monaten.

## So geht es
1. Öffnen Sie **Anlagen** in der Gruppe **Kaufmännisch** und drücken Sie **Neue Anlage**. Geben Sie **Code**, **Name**, **Art**, **Angeschafft am**, **Anschaffungskosten**, **Restwert** und **Nutzungsdauer (Monate)** an und drücken Sie **Neue Anlage**.
2. Auf dem Bildschirm der Anlage gibt **Übergeben** sie ab einem Tag einer Mitarbeiterin oder einem Mitarbeiter; wer sie hatte, gibt sie an diesem Tag zurück. **Zurücknehmen** beendet die Verwahrung. **Wer sie hatte** listet alle, von wann bis wann.
3. **Zur Reparatur** und **Wieder im Einsatz** markieren sie als in Reparatur und zurück. **Ausmustern** nimmt sie ab einem Tag außer Gebrauch.
4. **Abschreibungsplan** zeigt sie Monat für Monat: was jeder Monat abschreibt, was bis dahin abgeschrieben ist, was sie dann wert ist und welche Monate gebucht sind.

## Gut zu wissen
- Der Plan ist linear: Anschaffungskosten weniger Restwert, geteilt durch die Nutzungsdauer, auf die kleinste Einheit der Währung des Arbeitsbereichs gerundet, ab dem Monat nach der Anschaffung; der letzte Monat nimmt den Rest, damit die Monate genau aufgehen.
- Jede Nacht wird der gerade beendete Monat den Büchern gemeldet, einmal je Anlage und Monat: das Aufwandskonto ihrer Art (770, wenn der Inhaber nichts anderes sagt) gegen die kumulierte Abschreibung (257). Eine Führungskraft kann einen Monat mit Namen buchen, mit **Abschreibung eines Monats buchen** unter **Anlagearten**.
- Ausgemustert wird eine Anlage ab dem Monat ihrer Ausmusterung nicht mehr abgeschrieben. Ist ein Monat gebucht, ändern sich Anschaffungskosten, Restwert, Nutzungsdauer, Tag und Art nicht mehr; Name und Notiz schon.
- Ein Code ist einer, wie auch immer er geschrieben wird: DB-001 und db-001 sind dieselbe Anlage.
