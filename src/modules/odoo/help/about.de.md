+++
id = "odoo.about"
module = "odoo"
lang = "de"
title = "Import aus Odoo"
screens = ["odoo.load"]
asks = ["wie lade ich einen Odoo-Export"]
+++
Import aus Odoo ist der Bildschirm der Inhaberin oder des Inhabers für einen Community-Export, der bereits aus Odoo 17 oder 18 geholt wurde. Hängen Sie die Partner, die Produkte, den Kontenplan, die Rechnungen, eine Zip-Datei der Rechnungs-PDFs und die Eröffnungssalden an. Geben Sie den Eröffnungstag ein. Der Tag steht nicht in der Datei.

## So geht es
1. Öffnen Sie **Import aus Odoo**.
2. Hängen Sie jeden Export an. Eine Tabelle ist CSV, .xls oder .xlsx. Die Rechnungs-PDFs sind eine Zip-Datei.
3. Geben Sie den **Eröffnungstag** ein.
4. Drücken Sie **Prüfen**. Es listet, was angelegt, gelassen, abgelehnt oder übersprungen würde, und schreibt nichts davon.
5. Drücken Sie **Laden**. Es schreibt nur, was diese Prüfung derselben Dateien angenommen hat.

## Gut zu wissen
- Nur die Inhaberin oder der Inhaber kann prüfen oder laden, und nicht während eine Vertretung in der Hand ist.
- Eine zweite Ladung derselben Dateien lässt diese Zeilen und bucht die Eröffnung nicht erneut.
- Eine geänderte Datei oder ein anderer Eröffnungstag braucht eine neue Prüfung, bevor geladen werden kann.
- Eine Prüfung wird in der Firma geladen, in der sie gemacht wurde. Nach dem Wechsel in eine andere Firma prüfen Sie die Dateien dort neu.
- Eine Gutschrift wird abgelehnt und aufgeführt. Eine Lieferantenrechnung wird übersprungen. Sie wird nicht als Einkaufsrechnung geladen.
- Eine Rechnung behält ihre Nummer. Sie hat höchstens 40 Zeichen: Großbuchstaben A bis Z, Ziffern, Punkte, Bindestriche und Schrägstriche, und beginnt mit einem Buchstaben oder einer Ziffer. Die Prüfung lehnt jede andere Nummer ab, ebenso eine, die eine andere Rechnung der Datei oder der Firma bereits trägt.
- Der Partner einer Rechnung muss Kunde oder beides sein. Die Prüfung lehnt einen reinen Lieferanten ab, auch wenn diese Ladung ihn anlegen würde.
- Ein Kontocode, der nicht aus drei Ziffern und Punkten besteht, wird abgelehnt. Er wird nicht umgeschrieben.
- Halten Sie im Tabellenblatt die Spalten für Code, Steuernummer, Barcode und Telefon als Text. Eine Zahl, die das Tabellenblatt als Zahl gespeichert hat, hat ihre führenden Nullen bereits verloren.
