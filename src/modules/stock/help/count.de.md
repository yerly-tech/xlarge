+++
id = "stock.count"
module = "stock"
lang = "de"
title = "Eine Inventur durchführen"
screens = ["stock.counts", "stock.count", "stock.adjust_form"]
asks = ["Lagerbestand zählen, wie geht das?", "Gezählte Menge weicht vom System ab", "Wer genehmigt Bestandsdifferenzen?"]
+++
Eine Inventur vergleicht, was im Regal liegt, mit dem Buchbestand. Eine Differenz wird nicht sofort gebucht: Sie gelangt erst in den Bestand, wenn jemand anderes sie freigibt.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Inventuren** und klicken Sie auf **Inventur eröffnen**.
2. Wählen Sie den **Lagerplatz** und klicken Sie erneut auf **Inventur eröffnen**. Die Inventur, etwa SAY-2026-0001, öffnet sich mit dem Buchbestand dieses Lagerplatzes und der Orte darin.
3. Klicken Sie für alles, was Sie zählen, auf **Zeile zählen** und geben Sie **Produkt**, bei einer Größe die **Variante**, gegebenenfalls **Charge**, einen **Lagerplatz** dieser Inventur und **Gezählt** ein.
4. Sind Sie fertig, klicken Sie auf **Abschließen und Differenzen beantragen** und dann auf **Ja, fortfahren**. Jede abweichende Zeile geht als Inventurdifferenz zur Freigabe.
5. Wer entscheidet, öffnet **Freigaben** unter **Tagesgeschäft**, klickt auf **Entscheiden** und wählt die Anfrage sowie **Freigeben** oder **Ablehnen**.

## Gut zu wissen
- Jede Variante wird in einer eigenen Zeile gezählt: Eine Größe und das Produkt selbst sind zwei Zeilen, und eine Differenz bei einer Größe ändert nur diese Größe. Lassen Sie **Variante** leer, um das Produkt selbst zu zählen.
- Die Differenz besteht zwischen Zählung und Buchbestand im Moment des Zählens; ein späterer Ein- oder Ausgang ändert sie nicht.
- Sofern der Arbeitsbereich nichts anderes festlegt, entscheidet ein Manager. Wer die Differenz beantragt hat, kann nicht darüber entscheiden. Solange sie wartet, bewegt sich nichts.
- Eine Inventur gehört zum Unternehmen des Lagerplatzes, den sie zählt. Nur Personen dieses Unternehmens sehen, zählen, schließen oder brechen sie ab, und Sie eröffnen eine nur auf einem Lagerplatz eines Unternehmens, in dem Sie arbeiten.
- Eine abgeschlossene oder abgebrochene Inventur ändert sich nicht; eröffnen Sie für eine neue Zählung eine neue. Eine offene lässt sich mit **Inventur abbrechen** aufgeben.
- Öffnen Sie für eine einzelne Differenz **Inventurdifferenz**. Geben Sie Produkt, beide Orte und Menge an. Falls angezeigt, tragen Sie unter **Charge** die Chargen- oder Seriennummer ein und wählen die gezählte **Variante**. Bleibt **Variante** leer, wird die Differenz beim Produkt selbst gebucht, nicht bei einer Größe. Klicken Sie auf **Weiter**, dann auf **Beantragen**.

Die Differenz gilt am Abschlusstag der Inventur. Ist der Monat inzwischen abgeschlossen, gilt der Tag der Freigabe.
