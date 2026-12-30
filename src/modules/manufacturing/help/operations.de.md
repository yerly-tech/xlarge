+++
id = "manufacturing.operations"
module = "manufacturing"
lang = "de"
title = "Arbeitsgänge, Auslastung und woraus eine Charge gefertigt wurde"
screens = ["manufacturing.order", "manufacturing.load"]
asks = ["wie erfasse ich, wie lange ein Arbeitsgang dauerte", "welcher Arbeitsplatz ist nächste Woche überlastet", "welche Rohstoffcharge ging in diese Charge ein"]
+++
Die Arbeitsgänge eines Auftrags werden einzeln dort erfasst, wo gearbeitet wird; die Auslastung der Arbeitsplätze zeigt die nächsten zwei Wochen; und die Seite einer Charge zeigt, woraus sie gefertigt wurde und worin sie verwendet wurde.

## Arbeitsgänge erfassen
1. Klicken Sie bei einem bestätigten Auftrag auf **Arbeitsgang beginnen** und wählen Sie einen verfügbaren Arbeitsgang nach Nummer und Name. Der erste beginnt den Auftrag.
2. Klicken Sie auf **Arbeitsgang erledigt**, wählen Sie den begonnenen Arbeitsgang und tragen Sie die **Benötigten Minuten** ein. Bei einem laufenden Auftrag können Sie mit **Arbeitsgang überspringen** einen noch nicht begonnenen Arbeitsgang auslassen.
3. Der Auftrag wird nicht abgeschlossen, solange ein Lauf offen oder ein Arbeitsgang begonnen und nicht erledigt ist. Die Kosten nutzen die wirklich benötigten Minuten; ein übersprungener kostet nichts.

## Die Auslastung
- **Auslastung der Arbeitsplätze** zeigt für jeden Arbeitsplatz und jeden Tag der nächsten zwei Wochen die Minuten, die offene Aufträge dort planen, neben seinen Minuten am Tag. Ein überlasteter Tag ist markiert.

## Woraus eine Charge gefertigt wurde
- Auf der Seite einer Charge listet **Gefertigt aus** die Chargen, die ihr Auftrag verwendete, so weit hinab, wie sie hier gefertigt wurden, und **Verwendet in** die Chargen, in die sie einging. Den Code einer Charge zu scannen öffnet diese Seite.
