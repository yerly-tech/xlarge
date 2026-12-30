+++
id = "tax.rates"
module = "tax"
lang = "de"
title = "Steuersätze verwalten"
screens = ["tax.list", "tax.form", "tax.rate"]
asks = ["Neuen Mehrwertsteuersatz anlegen", "Umsatzsteuer hat sich geändert, was tun?", "Alten Steuersatz ausblenden"]
+++
Steuersätze bestimmen die MwSt. der Positionen in Angeboten, Aufträgen, Bestellungen und Rechnungen. Ein Arbeitsbereich beginnt mit KDV20, KDV10, KDV1 und KDV0 für den Verkauf sowie KDV20A, KDV10A, KDV1A und KDV0A für den Einkauf. Alle können die Sätze sehen; nur Inhaber und Manager fügen sie hinzu oder legen sie weg.

## So geht es
1. Öffnen Sie im Menü unter **System** den Eintrag **Steuersätze**.
2. Klicken Sie auf **Steuersatz hinzufügen**; das Formular **Neuer Steuersatz** öffnet sich.
3. Geben Sie **Code** (etwa KDV18), **Name** und **Satz (%)** ein.
4. Wählen Sie unter **Für**, ob der Satz für den **Verkauf** oder den **Einkauf** gilt.
5. Klicken Sie auf **Speichern**.
6. Um einen Satz nicht mehr zu verwenden, öffnen Sie ihn in der Liste und klicken Sie auf **Weglegen**. Zum Wiederherstellen markieren Sie **Weggelegt** in der Liste und suchen den Satz. Öffnen Sie ihn und klicken Sie auf **Wiederherstellen**.

## Gut zu wissen
- Ein Code wird in Großbuchstaben gespeichert und kommt nur einmal vor; ein zweiter Satz mit demselben Code wird abgelehnt.
- Ein Satz ist ein Prozentsatz zwischen 0 und 100.
- Eine Formel, wenn der Satz eine hat, ist der Steuerbetrag anstelle des Prozentsatzes. Sie darf base, quantity, unit_price, rate, weight, volume und category nennen. Eine Formel, die sich nicht lesen lässt oder einen anderen Namen nennt, wird beim Speichern abgelehnt. Der Betrag wird auf die Untereinheit der Währung halb aufgerundet. Die Formel ändert sich danach nicht; eine neue Formel ist ein neuer Satz.
- Prozentsatz und Verwendung eines Satzes ändern sich nachträglich nicht; Name und Erklärungskennzeichen lassen sich korrigieren. Das Kennzeichen benennt die Zeile, die eine Meldung summiert. Es ist kein KDV-1-Feld; XL füllt die Umsatzsteuererklärung nicht aus. Ändert sich ein Satz, fügen Sie einen neuen hinzu und legen den alten weg. So behalten alle Belege mit dem alten Satz ihre Bedeutung.
- Eine Änderung des Erklärungskennzeichens am Satz lässt bestehende Rechnungszeilen unverändert. Mit **Steuerkennzeichen umschreiben** unter **Rechnungen** ersetzen Sie das alte Kennzeichen auf allen Rechnungen, die diese Firma ab dem gewählten Datum ausgestellt hat. Zeilen ohne Kennzeichen zählen nicht zu den Steuersummen je Kennzeichen. Diese Summen werden am Bildschirm nicht angezeigt.
- Ein weggelegter Satz verschwindet aus der Standardliste und aus jeder Auswahl, aber Belege, die ihn verwendet haben, behalten ihn.
- Verkaufsbelege bieten nur Verkaufssätze an, Bestellungen nur Einkaufssätze.
