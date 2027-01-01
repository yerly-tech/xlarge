+++
id = "manufacturing.about"
module = "manufacturing"
lang = "de"
title = "Stücklisten und Fertigungsaufträge"
screens = ["manufacturing.bills", "manufacturing.bill", "manufacturing.orders", "manufacturing.order", "manufacturing.centres", "manufacturing.procedures", "manufacturing.procedure", "manufacturing.batches", "manufacturing.batch"]
asks = ["wie lege ich fest, woraus ein Produkt besteht", "wie fertige ich Ware aus Komponenten", "was kostet ein Fertigungsauftrag", "warum kann ich einen Auftrag nicht abschließen"]
+++
Eine Stückliste sagt, woraus ein Produkt besteht und wie: seine Komponenten für einen Lauf, der so viele ergibt, und seine Arbeitsgänge, jeder an einem Arbeitsplatz für so viele Minuten. Ein Fertigungsauftrag fertigt so viele des Produkts nach seiner Stückliste.

## Einrichten
Manager oder Inhaber richten Arbeitsplätze und Stücklisten ein. Sie können Aufträge anlegen, bestätigen, teilen, zusammenlegen und stornieren.
1. Öffnen Sie im Menü unter **Tagesgeschäft** die **Arbeitsplätze** und legen Sie jeden mit seinen Kosten je Stunde an.
2. Öffnen Sie **Stücklisten**, klicken Sie auf **Neue Stückliste** und geben Sie den Code des Produkts, einen Namen und wie viel **Ein Lauf ergibt** an.
3. Auf der Seite der Stückliste **Komponente hinzufügen** mit Code und wie viel **Ein Lauf braucht**, und **Arbeitsgang hinzufügen** an einem Arbeitsplatz für so viele Minuten.

## Fertigen
1. Wenn ein Lagerplatz verfügbar ist, klicken Sie auf der aktiven Stückliste auf **Auftrag anlegen** mit der Menge. Der Auftrag ist ein Entwurf.
2. Bei einer Stückliste mit Komponenten, die kein Set ist, kopiert **Bestätigen** die Stückliste in den Auftrag, auf die Menge umgerechnet. Eine spätere Änderung der Stückliste ändert keinen bestätigten Auftrag.
3. **Beginnen**, dann **Abschließen**. Für eine Komponente, die in Chargen geführt wird, schreiben Sie die Charge als CODE=CHARGE; die Chargen im Regal werden gezeigt, die zuerst ablaufende zuerst. Geben Sie den **Ausschuss** an, falls es einen gibt.

## Gut zu wissen
- Abschließen nimmt die Komponenten vom Lagerort des Auftrags und legt die gefertigte Ware dorthin, in eigener Charge, wenn das Produkt in Chargen geführt wird, zu ihren Kosten: die Komponenten zu ihrem Durchschnitt plus die Minuten der Arbeitsgänge zu den Kosten ihrer Arbeitsplätze.
- Die Buchhaltung erfährt, was die Arbeitsgänge hinzugefügt haben. Eine Komponente, die das Regal nicht hat, verhindert den Abschluss, und nichts bewegt sich.
- Ein fertiger Auftrag kann einmal **zerlegt** werden. Die Ware verlässt das Lager und die Komponenten kehren in den Chargen zurück, aus denen sie kamen. Die Buchung der Arbeitsgänge wird einmal um denselben Betrag zurückgebucht. Die Komponentenbewegungen tragen keinen Wert. Nebenprodukte bleiben, wo sie sind.
- Mit **Teilen** teilen Sie einen Entwurf, mit **Zusammenlegen** wählen Sie den zweiten Entwurf mit derselben Stückliste am selben Lagerort nach Nummer. Der Auftrag zeigt den Bestand je Komponente.
- Die Seite des Produkts zeigt die Stücklisten, die es fertigen, und die, die es verwenden.
- Für die Regalregel zählt, was nach der Entnahme der Teile oder beim Zerlegen nach der Entnahme der fertigen Ware im Regal bleibt. Das fertige Produkt und die Nebenprodukte werden zusammen geprüft, beim Zerlegen alle zurückgegebenen Teile. Bei einer Ablehnung bleiben Auftrag und Bestand unverändert.
- Zwei Aufträge können für dasselbe Produkt denselben Chargencode verwenden. Jeder Auftrag bringt seine eigene Menge und seine Kosten in die Charge ein. Beim Zugang zu einer bestehenden Charge bleibt ihr Verfallsdatum bestehen. Bei einem abweichenden Datum oder einer gesperrten oder zurückgerufenen Charge erscheint ein Hinweis.

## Der Chargenbericht
Eine Chargenanweisung ist eine nummerierte Liste von Schritten. Die Freigabe erscheint nach dem ersten Schritt. Nach der Freigabe lässt sich kein weiterer Schritt hinzufügen. Unter **Chargenberichte** wird ein Bericht gegen den Code eines Fertigungsauftrags geöffnet: die Schritte werden kopiert, und Code und Fassung der Anweisung bleiben auf dem Bericht. Wählen Sie den Schritt anhand von Nummer und Anweisung und geben Sie den Messwert ein. Nur eine andere Person kann den erfassten Schritt prüfen. Geprüfte Schritte bleiben unverändert. Die Schaltfläche zum Abschließen erscheint erst, wenn jeder erforderliche Schritt eine Zahl hat. Der Bericht wird nicht gelöscht.
