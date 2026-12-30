+++
id = "manufacturing.planning"
module = "manufacturing"
lang = "de"
title = "Planung: was zu machen oder zu kaufen ist, bevor es ausgeht"
screens = ["manufacturing.planning"]
asks = ["was sollten wir bestellen", "wie viel vom Kit machen", "einen Sicherheitsbestand setzen", "warum wird dieses Produkt vorgeschlagen"]
+++
Manager und Inhaber können die **Planung** öffnen. Sie schlägt vor, was zu fertigen oder zu kaufen ist, wenn Bestand und Bestellungen zusammen unter dem Meldebestand liegen.

## So geht es
1. Legen Sie beim Produkt unter **Bestand** den **Meldebestand** fest.
2. Öffnen Sie unter **Tagesgeschäft** die **Planung** und klicken Sie auf **Planung einstellen**. Geben Sie **Sicherheitsbestand** und **Losvielfaches** an. Wählen Sie **Gemacht** oder **Gekauft**.
3. Die Planung addiert den Sicherheitsbestand zur Fehlmenge und rundet auf das nächste Losvielfache auf. Liegen Bestand und Bestellungen zusammen unter dem Firmenminimum, schlägt sie mindestens die Menge vor, die bis zum Maximum fehlt. Diese Grenzen lassen sich hier noch nicht einstellen.
4. **In Auftrag oder Anforderung umwandeln**: ein gemachtes Produkt wird ein Fertigungsauftrag im Entwurf nach seiner Stückliste, ein gekauftes eine Materialanforderung. Danach ist es bestellt, und der Vorschlag verschwindet.

## Gut zu wissen
- Bestellt ist bei einem gemachten Produkt, was offene Fertigungsaufträge machen werden, bei einem gekauften, was offene Materialanforderungen und Bestellungen bringen.
- In einem Arbeitsbereich mit mehreren Firmen gilt die Planung für die geöffnete Firma: ihre Regale, Aufträge und Einstellungen. Um eine andere zu planen, öffnen Sie diese Firma.
- Ein Vorschlag wird beim Ansehen berechnet und nie gespeichert; ein Produkt ohne Bedarf fehlt.
- Ein Produkt, das auf seinen Meldebestand fällt, sagt es den Führungskräften einmal, und erst wieder, wenn es darüber gestiegen und erneut gefallen ist.
