+++
id = "bank.matching"
module = "bank"
lang = "de"
title = "Kontoauszüge Rechnungen zuordnen"
screens = ["bank.accounts", "bank.lines", "bank.line", "bank.suggestion", "bank.rules"]
asks = ["Bankabgleich mit offenen Rechnungen", "Zahlungseingang einer Rechnung zuweisen", "Firmenkonto mit IBAN anlegen"]
+++
Welche Rechnung ein Zahlungseingang begleicht, halten Sie fest, indem Sie Zeilen des Kontoauszugs zuordnen. Wird eine Zuordnung bestätigt, wird die Zahlung von selbst auf der Rechnung erfasst.

## So geht es
1. Beim ersten Mal legt der Inhaber oder ein Manager unter **Kaufmännisch** bei **Bankkonten** mit **Bankkonto hinzufügen** das Konto an: **Name**, **Bank**, **IBAN** und **Sachkonto**.
2. Öffnen Sie **Kontoauszüge** und erfassen Sie mit **Kontoauszugszeile hinzufügen**, was die Bank meldet: **Bankkonto**, **Datum**, **Betrag**, **Ein- oder Ausgang**, **Beschreibung**, **Gegenpartei**. Viele Zeilen laden Sie als Tabelle über **Importe** unter **System**.
3. Klicken Sie auf eine offene Eingangszeile. Offene Rechnungen mit gleichem Betrag und gleicher Währung werden vorgeschlagen, jede mit einer **Punktzahl** dafür, wie gut der Name der Gegenpartei passt.
4. Klicken Sie auf den richtigen Vorschlag, dann auf **Zuordnung bestätigen**, und bestätigen Sie.
5. Für eine Zeile ohne Bezug zu einer Rechnung klicken Sie auf **Beiseitelegen**; **Wieder öffnen** holt sie zurück.

## Gut zu wissen
- Nur ein Eingang bezahlt eine Rechnung, und eine Rechnung in anderer Währung wird nie vorgeschlagen.
- Eine bestätigte Zuordnung erfasst eine Zahlung per **Überweisung** auf der Rechnung, mit der Zeilen-ID der Bank. **Zuordnung aufheben** storniert diese Zahlung und öffnet die Zeile wieder. Wurde von dieser Zahlung schon etwas erstattet, lässt sich die Zuordnung nicht mehr aufheben.
- Eine Zeile, deren Bank-ID für das Konto schon erfasst ist, wird nicht doppelt angelegt.
- Eine IBAN mit falscher Länge oder falschen Prüfziffern wird nicht gespeichert.
- Mit **Sammelzuordnung** bestätigen Inhaber oder Manager alle Vorschläge ab der angegebenen **Mindestpunktzahl**.
- Eine CSV-, CAMT.053- oder MT940-Datei lädt ihre Zeilen auf das Konto. Eine schon erfasste Zeile wird übersprungen, und der Bildschirm sagt, wie viele hinzugefügt und wie viele übersprungen wurden. Schreibt die Bank in jede Zeile dieselbe Referenz (NONREF, 0, 9999999999), wird eine Zeile an Tag, Betrag, Text und ihrem Platz unter gleichen Zeilen erkannt. Ein Betrag wird halb auf die Stellen der Währung gerundet.
- Eine MT940-Datei muss aufgehen: Anfangssaldo und Zeilen ergeben Seite für Seite den Schlusssaldo. Sonst wird nichts geladen, und die Meldung nennt den Auszug und die Differenz.
- **Abgleichsregeln** schlagen aus dem Verwendungszweck, dem Betrag oder beidem ein Sachkonto und einen Partner vor. Das Bestätigen eines Vorschlags hält diese Wahl fest. Es schreibt keine Zahlung.
