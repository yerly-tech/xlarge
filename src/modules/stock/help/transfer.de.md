+++
id = "stock.transfer"
module = "stock"
lang = "de"
title = "Bestand zwischen Regalen umlagern"
screens = ["stock.transfers", "stock.transfer_document"]
asks = ["Wie lagere ich Bestand von einem Regal in ein anderes um?", "Wo ist eine versendete Umlagerung?", "Umlagerung abbrechen", "Umlagerung zwischen zwei Unternehmen"]
+++
Eine Umlagerung bringt Ware in zwei Schritten von einem Regal zu einem anderen: Sie versenden sie, und wer die Ware bekommt, empfängt sie später. Dazwischen ist die Ware unterwegs und in keinem Regal.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Umlagerungen** und klicken Sie auf **Neue Umlagerung**.
2. Wählen Sie bei **Von** das Regal, aus dem die Ware kommt, bei **Nach** das andere Regal, schreiben Sie bei Bedarf eine **Notiz** und klicken Sie erneut auf **Neue Umlagerung**. Die Umlagerung, etwa TRF-2026-0001, öffnet sich als **Entwurf**.
3. Klicken Sie für jedes Produkt auf **Zeile hinzufügen** und geben Sie **Produkt**, bei chargenweiser Führung die **Charge** und **Wie viel** ein.
4. **Versenden** erscheint nach der ersten Zeile. Ist die Liste vollständig, klicken Sie auf **Versenden** und dann auf **Ja, fortfahren**. Die Ware verlässt das erste Regal, und die Umlagerung steht auf **Unterwegs**.
5. Kommt die Ware an, öffnen Sie die Umlagerung unter **Umlagerungen**, klicken Sie auf **Empfangen** und dann auf **Ja, fortfahren**. Die Ware erreicht das zweite Regal, und die Umlagerung steht auf **Empfangen**.

## Gut zu wissen
- Eine Umlagerung geht von einem Ihrer Regale zu einem anderen. Vor dem Versenden braucht sie mindestens eine Zeile.
- Nur die Zeilen eines Entwurfs ändern sich: was versendet wurde, kommt an. Ein Entwurf lässt sich mit **Umlagerung abbrechen** aufgeben; eine versendete Umlagerung lässt sich nicht abbrechen, nur empfangen.
- Ein Regal kann nicht mehr versenden, als es enthält.
- Solange eine Umlagerung unterwegs ist, liegt ihre Ware in keinem Regal und kann nicht ausgegeben werden. Bestand kommt nur mit einer Umlagerung an diesen Ort und wieder heraus.
- Die Ware behält die Kosten, die sie beim Verlassen des ersten Regals hatte. Ein Zugang, der während der Fahrt geschieht, ändert nicht, mit welchen Kosten sie ankommt.
- **Versendet** und **Empfangen** zeigen den Tag des jeweiligen Schritts.
- Eine Umlagerung gehört zum Unternehmen des Regals, aus dem sie kommt, und nur Personen dieses Unternehmens sehen oder bewegen sie. Sie starten eine nur von einem Regal eines Unternehmens, in dem Sie arbeiten.
- Beide Regale müssen zum selben Unternehmen gehören. Zwischen den Regalen zweier Unternehmen wird eine Umlagerung beim Start und bei jedem Schritt abgelehnt, ebenso eine Bewegung von Hand. Ein Regal ohne Lager zählt zum ersten Unternehmen. Um Ware von einem Unternehmen an das andere zu geben, verkaufen Sie sie.
- Ein Regal, das leer sein muss, nimmt alle Positionen einer Lieferung oder Umlagerung zusammen auf. Sobald die Umlagerung unterwegs ist, ist das Regal dafür reserviert. Bei der Inventur wird weiterhin der tatsächliche Bestand erfasst.
- Verhindert die Regalregel eine Genehmigung, bleibt der Antrag offen. Wer den Bestand bearbeiten darf, kann die Regel ändern. Versuchen Sie erneut, denselben Antrag zu genehmigen, sobald die Ware ins Regal darf.
