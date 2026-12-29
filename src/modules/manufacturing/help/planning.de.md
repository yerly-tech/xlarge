+++
id = "manufacturing.planning"
module = "manufacturing"
lang = "de"
title = "Planung: was zu machen oder zu kaufen ist, bevor es ausgeht"
screens = ["manufacturing.planning"]
asks = ["was sollten wir bestellen", "wie viel vom Kit machen", "einen Sicherheitsbestand setzen", "warum wird dieses Produkt vorgeschlagen"]
+++
Die **Planung** sieht jedes Produkt mit Meldebestand an und sagt, was jetzt zu machen oder zu kaufen ist: die, deren Bestand und Bestellung unter dem Meldebestand liegen.

## So geht es
1. Geben Sie einem Produkt seinen **Meldebestand** auf der Lagerkarte des Produkts.
2. In **Planung** (Gruppe **Tagesgeschäft**) **Planung einstellen** für ein Produkt: der **Sicherheitsbestand** über dem Meldebestand, das **Losvielfache**, auf das ein Vorschlag aufgerundet wird, und ob es **Gemacht** oder **Gekauft** wird (gemacht, wo es eine aktive Stückliste hat, wenn Sie nichts sagen).
3. Die Vorschläge listen jedes Produkt unter seinem Meldebestand mit der Rechnung: Bestand, bestellt, der Meldebestand, der Bedarf (Meldebestand plus Sicherheit, weniger Bestand und Bestellung) und der Vorschlag (der Bedarf aufgerundet auf das Vielfache).
4. **In Auftrag oder Anforderung umwandeln**: ein gemachtes Produkt wird ein Fertigungsauftrag im Entwurf nach seiner Stückliste, ein gekauftes eine Materialanforderung. Danach ist es bestellt, und der Vorschlag verschwindet.

## Gut zu wissen
- Bestellt ist bei einem gemachten Produkt, was offene Fertigungsaufträge machen werden, bei einem gekauften, was offene Materialanforderungen und Bestellungen bringen.
- In einem Arbeitsbereich mit mehreren Firmen gilt die Planung für die geöffnete Firma: ihre Regale, Aufträge und Einstellungen. Um eine andere zu planen, öffnen Sie diese Firma.
- Ein Vorschlag wird beim Ansehen berechnet und nie gespeichert; ein Produkt ohne Bedarf fehlt.
- Ein Produkt, das auf seinen Meldebestand fällt, sagt es den Führungskräften einmal, und erst wieder, wenn es darüber gestiegen und erneut gefallen ist.
