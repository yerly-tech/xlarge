+++
id = "departments.manage"
module = "departments"
lang = "de"
title = "Eine Abteilung anlegen und schließen"
screens = ["departments.list", "departments.form", "departments.department", "departments.closed"]
asks = ["neues Team oder neuen Bereich anlegen", "Kürzel einer Abteilung ändern", "aufgelöste Abteilung entfernen"]
+++
Abteilungen sind Bereiche eines Betriebs wie Qualität, Produktion oder Labor.

## So geht es
1. Öffnen Sie im Menü unter **Organisation** den Eintrag **Abteilungen** und klicken Sie auf **Abteilung hinzufügen**.
2. Füllen Sie **Code**, **Name** und bei Bedarf **Beschreibung** aus und klicken Sie auf **Speichern**.
3. Um Name oder Beschreibung zu korrigieren, klicken Sie in der Liste auf die Abteilung und auf der Seite **Abteilung** auf den Wert.
4. Für eine Abteilung, die aufgelöst wird, klicken Sie dort auf **Schließen**. Sie verlässt diese Liste. Klicken Sie auf **Mit geschlossenen**, öffnen Sie die Abteilung und holen Sie sie mit **Wieder öffnen** zurück.
5. Wenn Sie **Mitarbeiter** nutzen, sehen Sie auf der Abteilungsseite **Leitung und Personen**.

## Gut zu wissen
- Ein Code hat höchstens 24 Zeichen, ist im Arbeitsbereich eindeutig und wird in Großbuchstaben gespeichert; „qa“ und „QA“ sind derselbe Code.
- Ein vergebener Code lässt sich nicht ändern. Ist er falsch, schließen Sie die Abteilung und legen eine neue an; auch der Code einer geschlossenen Abteilung bleibt vergeben.
- Eine Abteilung wird nie gelöscht, nur geschlossen, und bleibt gespeichert. **Mit geschlossenen** zeigt sie in der Liste.
- Ändern zwei Personen dieselbe Abteilung gleichzeitig, wird das spätere Speichern abgelehnt; öffnen Sie die Seite neu und versuchen Sie es erneut.
- Unten auf der Seite steht, wer wann was geändert hat.
