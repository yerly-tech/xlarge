+++
id = "invoice.despatch"
module = "invoice"
lang = "de"
title = "Der e-Despatch-Schalter"
screens = ["invoice.identity", "invoice.partner_fiscal"]
asks = ["e-Despatch einschalten", "e-Despatch-Serie", "Partner als e-Despatch-Nutzer markieren"]
+++
Die steuerlichen Angaben halten die Serie, aus der die Dateien einer Lieferung nummeriert werden, und einen Schalter, der ausgeliefert aus ist. Ein Partner kann von Hand als e-Despatch-Nutzer markiert werden. Die eigene Datei des Scheins wird vom Schein heruntergeladen. Die E-Despatch-Datei ist eine eigene UBL-TR-1.2-Datei, aus der Lieferung geschrieben und geprüft. Diese Fassung sendet keine der beiden.

## So geht es
1. Öffnen Sie unter **System** die **Rechnungsangaben**. Die Serie beginnt mit **EIR**. Drei Zeichen, dann das Jahr und neun Ziffern, dieselbe Form wie eine Rechnungsnummer.
2. Der Schalter **e-Despatch ist an** ist aus. Lassen Sie ihn aus, bis dieser Arbeitsbereich senden soll. Ihn einzuschalten sendet keinen Lieferschein. In dieser Fassung gibt es keinen Versand.
3. Auf der Karte eines Partners ist **e-Despatch-Nutzer** aus. Prüfen Sie die Liste der Steuerbehörde, bevor Sie es setzen. Wer es wann geändert hat, steht im Protokoll. Diese Fassung schlägt den Partner nicht nach.

## Gut zu wissen
- Die eigene Datei des Scheins nutzt die Namen dieses Produkts. Die Advice-Datei nutzt die UBL-TR-1.2-Namen, die Spec 184 nennt: Profil TEMELIRSALIYE, Typ SEVK, Fahrer oder Frachtführer und das Kennzeichen. Bevor eine Nummer vergeben wird, fragt sie nach dem, was fehlt: Steuernummer, Bezirk, Stadt und Postleitzahl des Kunden und wer die Ware befördert.
- Der Lieferschein behält seine IRS-Nummer und sein PDF. Die warten nicht auf den Schalter.
- In diesem Repository liegt kein veröffentlichter Upload-Pfad, also wird nichts gesendet und keine Kontör-Zeile geschrieben.
