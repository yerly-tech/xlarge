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
5. Öffnen Sie bei einer normalen Buchung den Eintrag unter **VUK**. Klicken Sie auf **Stornieren**. Lassen Sie **Datum** für heute leer. Der **Grund** ist nur bei einer Ledger-Anpassung Pflicht. Nach der Bestätigung entsteht ein neuer Buchungssatz mit vertauschtem Soll und Haben.

## Gut zu wissen
- Ein erfasster Buchungssatz wird nie geändert oder gelöscht; die einzige Korrektur ist das Storno. Jeder Buchungssatz wird nur einmal storniert.
- Das Storno eines Basis-Buchungssatzes storniert sein Paar. Das Storno einer Ledger-Anpassung schreibt dagegen nur in ihrem Ledger die Gegenbuchung und verlangt einen Grund.
- Für einen abgeschlossenen Monat brauchen Sie vom Inhaber eine Ausnahme für jedes betroffene Ledger. Das gilt auch für Stornos.
- Die Seite eines Buchungssatzes zeigt seine Zeilen mit Soll und Haben, wer ihn erfasst hat und gegebenenfalls sein Storno.
- Die Spalte **Herkunft** sagt, ob er **Manuell**, aus einem Beleg **Gebucht**, eine **Ledger-Anpassung** oder ein **Storno** ist.
- Fehlt ein Konto, fügen Inhaber oder Manager es unter **Kontenplan** mit **Konto hinzufügen** hinzu oder laden alle amtlichen Konten mit **Einheitskontenrahmen laden**. Das Laden fügt nur eine fehlende Nummer hinzu; ein gesetzter Name bleibt. Die Nummer folgt dem Einheitskontenrahmen: drei Ziffern, Unterkonten nach Punkten. Ein Konto wird archiviert, nie gelöscht.
