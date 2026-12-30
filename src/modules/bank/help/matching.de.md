+++
id = "bank.matching"
module = "bank"
lang = "de"
title = "Kontoauszüge Rechnungen zuordnen"
screens = ["bank.accounts", "bank.lines", "bank.line", "bank.suggestion", "bank.rules"]
asks = ["Bankabgleich mit offenen Rechnungen", "Zahlungseingang einer Rechnung zuweisen", "Firmenkonto mit IBAN anlegen"]
+++
Ordnen Sie Eingänge Kundenrechnungen zu. Wenn Sie den Einkauf hier führen, können Sie auch Ausgänge Lieferantenrechnungen zuordnen.

## So geht es
1. Beim ersten Mal legt der Inhaber oder ein Manager unter **Kaufmännisch** bei **Bankkonten** mit **Bankkonto hinzufügen** das Konto an: **Name**, **Bank**, **IBAN** und **Sachkonto**.
2. Öffnen Sie **Kontoauszüge** und erfassen Sie mit **Kontoauszugszeile hinzufügen**, was die Bank meldet: **Bankkonto**, **Datum**, **Betrag**, **Ein- oder Ausgang**, **Beschreibung**, **Gegenpartei**. Viele Zeilen laden Sie als Tabelle über **Importe** unter **System**.
3. Öffnen Sie eine offene Zeile. Vorgeschlagen werden Rechnungen derselben Firma mit genau diesem offenen Betrag in derselben Währung. Die **Punktzahl** zeigt, wie gut die Namen übereinstimmen.
4. Klicken Sie auf den richtigen Vorschlag, dann auf **Zuordnung bestätigen**, und bestätigen Sie.
5. Für eine Zeile ohne Bezug zu einer Rechnung klicken Sie auf **Beiseitelegen**; **Wieder öffnen** holt sie zurück.

## Gut zu wissen
- Eine bestätigte Zuordnung erfasst eine Zahlung per **Überweisung** auf der Rechnung, mit der Zeilen-ID der Bank oder ersatzweise der Beschreibung. Erfassen Sie die Zahlung nicht noch einmal auf der Rechnung. **Zuordnung aufheben** storniert diese Zahlung und öffnet die Zeile wieder. Wurde die Zahlung schon auf der Rechnung storniert, öffnet es nur die Zeile. Wurde von dieser Zahlung schon etwas erstattet, lässt sich die Zuordnung nicht mehr aufheben.
- Eine Zeile, deren Bank-ID für das Konto schon erfasst ist, wird nicht doppelt angelegt.
- XL prüft die Länge und die Prüfziffern der IBAN.
- Bei **Sammelzuordnung** geben Inhaber oder Manager die **Mindestpunktzahl** ein und bestätigen. XL nimmt für jede offene Zeile den besten Vorschlag, der diese Punktzahl erreicht, und erfasst die Zahlung auf der Rechnung. Schlägt eine Zuordnung fehl, werden die übrigen weiterbearbeitet.
- Für CSV, CAMT.053 oder MT940 klicken Sie auf **Auszugsdatei laden**. Wählen Sie Konto und **Dateiformat** und fügen Sie den Text unter **Auszug** ein. Eine schon erfasste Zeile wird übersprungen, und der Bildschirm sagt, wie viele hinzugefügt und wie viele übersprungen wurden. Schreibt die Bank in jede Zeile dieselbe Referenz (NONREF, 0, 9999999999), wird eine Zeile an Tag, Betrag, Text und ihrem Platz unter gleichen Zeilen erkannt. Ein Betrag wird kaufmännisch auf die Nachkommastellen der Währung gerundet.
- Eine MT940-Datei muss aufgehen: Anfangssaldo und Zeilen ergeben Seite für Seite den Schlusssaldo. Sonst wird nichts geladen, und die Meldung nennt den Auszug und die Differenz.
- **Abgleichsregeln** zeigt nur die Liste. Regeln anzulegen oder ihre Vorschläge zu bestätigen ist hier noch nicht möglich.
