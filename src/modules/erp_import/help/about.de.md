+++
id = "erp_import.about"
module = "erp_import"
lang = "de"
title = "Import aus einem anderen ERP"
screens = ["erp_import.load"]
asks = ["wie lade ich einen Export aus einem anderen ERP"]
+++
Import aus einem anderen ERP ist der Bildschirm der Inhaberin oder des Inhabers für einen Export, der bereits aus einem anderen System geholt wurde: CSV-, .xls- oder .xlsx-Dateien, die eigenen Spalten- und Feldnamen des Systems, eine Zip-Datei der Rechnungs-PDFs und eine aufgezeichnete JSON-RPC-`search_read`-Antwort. Hängen Sie die Partner, die Produkte, den Kontenplan, die Rechnungen, die PDFs und die Eröffnungssalden an. Geben Sie den Eröffnungstag ein. Der Tag steht nicht in der Datei.

## So geht es
1. Öffnen Sie **Import aus einem anderen ERP**.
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
- Der Partner muss Kunde oder zugleich Kunde und Lieferant sein. Die Prüfung gilt auch für Partner, die dieser Import anlegt.
- Die ursprüngliche Rechnungsnummer darf bis zu 40 Zeichen enthalten. Erlaubt sind A–Z, Ziffern, Punkte, Bindestriche und Schrägstriche. Das erste Zeichen muss ein Buchstabe oder eine Ziffer sein. Die Prüfung lehnt Nummern ab, die in der Firma oder der Datei bereits vergeben sind.
- Die Prüfung lehnt teilweise bezahlte Rechnungen mit einem zukünftigen Rechnungsdatum ab. Sie lehnt auch Summen ab, die nach den Steuer- und Rundungseinstellungen des Arbeitsbereichs von der Summe der Positionen abweichen.
- Ein Kontocode, der nicht aus drei Ziffern und Punkten besteht, wird abgelehnt. Er wird nicht umgeschrieben.
- Halten Sie im Tabellenblatt die Spalten für Code, Steuernummer, Barcode und Telefon als Text. Eine Zahl, die das Tabellenblatt als Zahl gespeichert hat, hat ihre führenden Nullen bereits verloren.
