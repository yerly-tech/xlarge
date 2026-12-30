+++
id = "accounting.entry"
module = "accounting"
lang = "de"
title = "Einen Buchungssatz erfassen und stornieren"
screens = ["accounting.entries", "accounting.entry"]
asks = ["manuelle Buchung eintragen", "falsche Buchung rückgängig machen", "neues Konto im Kontenrahmen anlegen", "nur TFRS IFRS oder VUK anpassen"]
+++
Ausgestellte Rechnungen, Zahlungen und Rückgaben gelangen von selbst ins Journal. Für alles andere, etwa den Anfangsbestand der Kasse oder eine Korrektur, erfassen Sie einen Buchungssatz von Hand.

Eine normale Buchung erscheint in **VUK** und **TFRS/IFRS**. Eine Anpassung für nur eines der beiden Ledger können Sie hier noch nicht erfassen.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Journal** und klicken Sie auf **Buchung erfassen**.
2. Geben Sie das **Datum** ein (leer bedeutet heute) und eine **Beschreibung**.
3. Wählen Sie **Soll-Konto** und **Haben-Konto** aus dem Kontenplan und geben Sie den **Betrag** ein.
4. Klicken Sie erneut auf **Buchung erfassen** und dann auf **Ja, fortfahren**. Der Buchungssatz erhält eine Nummer wie YEV-2026-000001.
5. Stornieren Sie eine Buchung nur, um einen Fehler zu korrigieren. Wählen Sie bei einer normalen Buchung im **Journal** das Ledger **VUK**. Öffnen Sie die Buchung und klicken Sie auf **Stornieren**. Lassen Sie **Datum** für heute leer. Geben Sie bei einer Ledger-Anpassung auch den **Grund** an. Nach der Bestätigung entsteht eine neue Buchung mit vertauschtem Soll und Haben. Erfassen Sie dann die richtige Buchung.

## Gut zu wissen
- Ein erfasster Buchungssatz wird nie geändert oder gelöscht; die einzige Korrektur ist das Storno. Jeder Buchungssatz wird nur einmal storniert.
- Das Storno eines Basis-Buchungssatzes storniert sein Paar. Das Storno einer Ledger-Anpassung schreibt dagegen nur in ihrem Ledger die Gegenbuchung und verlangt einen Grund.
- Es zählt das Stornodatum. Ist der laufende Monat offen, lassen Sie **Datum** leer, um eine Buchung aus einem abgeschlossenen Monat heute zu stornieren. Nur wenn die neue Buchung in einen abgeschlossenen Monat fällt, brauchen Sie vom Inhaber eine Ausnahme für jedes betroffene Ledger.
- Die Seite eines Buchungssatzes zeigt seine Zeilen mit Soll und Haben, wer ihn erfasst hat und gegebenenfalls sein Storno.
- Die Spalte **Herkunft** sagt, ob er **Manuell**, aus einem Beleg **Gebucht**, eine **Ledger-Anpassung** oder ein **Storno** ist.
- Fehlt ein Konto, fügen Inhaber oder Manager es unter **Kontenplan** mit **Konto hinzufügen** hinzu oder laden alle amtlichen Konten mit **Einheitskontenrahmen laden**. Das Laden fügt nur eine fehlende Nummer hinzu; ein gesetzter Name bleibt. Die Nummer folgt dem Einheitskontenrahmen: drei Ziffern, Unterkonten nach Punkten. Ein Konto wird archiviert, nie gelöscht.
