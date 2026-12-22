+++
id = "imports.load"
module = "imports"
lang = "de"
title = "Aus einer Tabelle laden"
screens = ["imports.jobs", "imports.new", "imports.paste", "imports.job", "imports.rejected"]
asks = ["Kundenliste aus Excel übernehmen", "viele Artikel auf einmal hochladen", "warum wurden Zeilen beim Import abgelehnt"]
+++
Statt Kunden oder Artikel einzeln einzugeben, können Sie sie aus einer CSV-Datei, einer Excel-Arbeitsmappe (`.xlsx`) oder aus eingefügten Zeilen laden. Jede Zeile durchläuft die Prüfungen, die sie bei Eingabe von Hand durchliefe.

## So geht es
1. Öffnen Sie **Importe** in der Gruppe **System** und drücken Sie **Tabelle laden**; haben Sie Zeilen kopiert, nutzen Sie **Zeilen einfügen**.
2. Wählen Sie unter **Was die Datei enthält**, was Sie laden, und fügen Sie die Datei hinzu.
3. Drücken Sie **Datei prüfen**: Jede Zeile wird versucht, abgelehnte werden mit Grund aufgelistet.
4. Passt alles, drücken Sie **Zeilen laden**; zum Abbrechen **Aufgeben**.

## Gut zu wissen
- Sie können nur laden, was Sie auch von Hand anlegen dürften.
- **Dieser Ladevorgang** zeigt geladene, wartende und abgelehnte Zeilen und den Grund jeder Ablehnung.
- Korrigieren Sie abgelehnte Zeilen und laden Sie sie erneut; bereits geladene werden nicht doppelt geschrieben.
- Ein Kontoauszug kann einmal pro Firma geladen werden. Gehören Sie mehreren Firmen an, zählt Ihr Ladevorgang für alle. Eine Datei mit gemeinsamen Daten wie Kunden wird einmal pro Arbeitsbereich geladen.
- Nur wer allen Zielfirmen angehört, kann einen Ladevorgang sehen und fortsetzen. Wer gemeinsame Daten laden darf, sieht alle Ladevorgänge für diese Daten. Zum Fortsetzen brauchen Sie auch Zugriff auf die Quelldatei. Ohne Zugriff erhalten Sie die Meldung, dass die Datei nicht mehr vorhanden ist.
- Kreuzen Sie **Nicht geladene Zeilen als Datei zurückgeben** an und wählen Sie die Sprache: Ist der Ladevorgang beendet, gibt **Nicht geladene Zeilen herunterladen** sie mit dem Grund jeder Zeile zurück, zum Korrigieren und erneuten Laden. Auch bei gemeinsamen Daten können nur Mitglieder der Firma der Quelldatei abgelehnte Zeilen herunterladen.
