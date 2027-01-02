+++
id = "purchase.return"
module = "purchase"
lang = "de"
title = "Ware an einen Lieferanten zurücksenden"
screens = ["purchase.returns"]
asks = ["Wie sende ich Ware an einen Lieferanten zurück?", "Ware aus einem Wareneingang zurückgeben", "Wo ist die Rückgaberechnung?", "Wie viel eines Wareneingangs kann zurück?"]
+++
Ware, die mit einem Wareneingang kam, kann an ihren Lieferanten zurückgehen. Der Bildschirm **Rücksendungen an Lieferanten** listet jede Rücksendung, die neueste zuerst, und die Rücksendung schreibt die Rechnung dazu.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Rücksendungen an Lieferanten** und klicken Sie auf **An den Lieferanten zurücksenden**.
2. Wählen Sie unter **Wareneingang** den Wareneingang, dessen Ware zurückgeht. Die Auswahl zeigt Bestellung, Produkt, Menge und Tag des Eingangs, die neueste zuerst.
3. Tragen Sie die **Menge** ein, die zurückgeht, in der Einheit des Wareneingangs. Sie ist nie mehr als von diesem Wareneingang übrig ist.
4. Tragen Sie **Grund** ein, dann **Rechnungsnummer des Lieferanten** und **Rechnungsdatum des Lieferanten** für die Ware.
5. Speichern. Die Rücksendung erhält eine Nummer wie TIA-2026-0001 und steht mit Lieferant, Bestellung, Produkt, Menge, **Abgehende Kosten** (in der Währung des Arbeitsbereichs) und **Zurückgesandt am** in der Liste.
6. Die Rücksendung schreibt eine Entwurfsrechnung der Art **Rücksendung an einen Lieferanten (IADE)**. Suchen Sie unter **Rechnungen** den Namen des Lieferanten und öffnen Sie den Entwurf; **Rechnung des Lieferanten** ist die Rechnung, die die Rücksendung nennt. Klicken Sie auf **Rechnung ausstellen**, dann auf **Ja, fortfahren**. Die ausgestellte Rechnung erhält ihre Nummer und ändert sich nicht mehr.

## Gut zu wissen
- Eine Rücksendung betrifft einen Wareneingang. Ein Wareneingang ist die Ware einer Zeile; Ware aus zwei Wareneingängen geht in zwei Rücksendungen zurück.
- Von einer Wareneingangszeile kann höchstens zurückgehen, was der Wareneingang brachte, abzüglich allem, was schon zurückging. Ein Wareneingang, dessen Ware ganz zurückging, bleibt in der Auswahl stehen, auch wenn nichts mehr übrig ist.
- Die Ware verlässt das Regal, auf das der Wareneingang sie gelegt hat, und ihre Charge, wenn es eine gibt. In der eigenen Währung des Arbeitsbereichs geht sie zur Summe der Rückgaberechnung ohne Umsatzsteuer ab: zum berechneten Preis, wenn die genannte Lieferantenrechnung einen anderen Preis als die Bestellung verlangte. In einer anderen Währung geht sie zu den Kosten ab, mit denen sie kam, nach der Menge anteilig. **Abgehende Kosten** zeigt immer die Kosten, mit denen sie kam. War das Regal beim Abgang der letzten Ware mehr oder weniger wert, geht der Unterschied einmal in die Kosten der verkauften Ware (621).
- Im Hauptbuch senkt die ausgestellte Rückgaberechnung Ihre Schuld beim Lieferanten (320) um ihre Summe und das Bestandskonto (153) um den Betrag, mit dem die Ware das Regal verließ. Lautet die Bestellung auf eine andere Währung und hat sich der Kurs seit dem Wareneingang geändert, steht der Unterschied in derselben Buchung: ein Gewinn auf 646, ein Verlust auf 656.
- Die Rückgaberechnung trägt eine Zeile, so wie die Ware gekauft wurde: den Preis nach dem Rabatt der Zeile, ihren Steuersatz und die zurückgegangene Menge, in der Währung der Bestellung. Ist die Lieferantenrechnung, die sie nennt, hier mit einem anderen Preis oder einer anderen Umsatzsteuer als die Bestellung erfasst, übernimmt die Zeile die der Rechnung: Geht die ganze Ware zurück, bleibt auf ihr nichts zu zahlen. Passt die Umsatzsteuer des Papiers nicht zum Satz der Zeile, zeigt die Zeile den Satz, dem sie entspricht. Sie ist versiegelt: Lieferant, Währung und Zeilen werden nicht von Hand geändert, und ihr Entwurf wird nicht verworfen. Ihre Notiz nennt Nummer und Grund der Rücksendung.
- Eine Rücksendung, die die Rechnung des Lieferanten nennt, senkt das Offene dieser Lieferantenrechnung um die Summe der Rückgaberechnung. Eine, die eine andere Nummer nennt, senkt nichts.
- Eine Rücksendung geschieht ganz oder gar nicht. Wird ein Teil abgelehnt, bleibt die Ware im Regal, keine Rechnung wird geschrieben und keine Rücksendungsnummer verbraucht; beheben Sie, was die Meldung nennt, und senden Sie erneut. Ein solcher Grund ist ein Partner, dessen Karte ihn nicht mehr als Lieferanten führt: Dann gibt es niemanden, an den die Rückgaberechnung geht.
- Mehr, als übrig ist, wird mit **Mehr als vom Wareneingang übrig ist: höchstens … können zurück.** abgelehnt. Eine Menge von null oder weniger wird mit **Eine Menge ist größer als null.** abgelehnt. Grund und Nummer dürfen nicht leer bleiben (**Dieses Feld darf nicht leer bleiben.**), und ein Tag, der kein Datum ist, wird mit **Geben Sie den Tag als Datum an.** abgelehnt.
- Eine Rücksendung gehört zum Unternehmen der Bestellung. Ein anderes Unternehmen listet sie nicht und öffnet sie nicht (**Diese Rücksendung gibt es nicht.**), bekommt den Wareneingang nicht angeboten und kann ihn nicht zurücksenden (**Diesen Wareneingang gibt es nicht.**).
