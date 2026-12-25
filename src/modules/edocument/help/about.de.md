+++
id = "edocument.about"
module = "edocument"
lang = "de"
title = "Wofür E-Dokumente da sind"
screens = ["edocument.drafts"]
asks = ["was ist ein e-dokument", "wo ist das rechnungs-pdf"]
+++
E-Dokumente prüft die E-Rechnungsdatei, die das Produkt bereits schreibt, hält eine eingehende Datei als Entwurf und zeigt das Rechnungs-PDF und das Lieferschein-PDF. Für eine Lieferung schreibt und prüft es die UBL-TR-1.2-Despatch-Datei, mit Fahrer oder Frachtführer und Kennzeichen, und sagt in Worten, was einer Datei fehlt, bevor die Steuerbehörde sie ablehnt. Der Versand bleibt bei der bezahlten Verbindung: diese Fassung sendet nicht.

Die Entwurfsliste zeigt den Nettobetrag in der Rechnungswährung. Neue UBL-TR-Entwürfe speichern japanische Yen (JPY) ohne Nachkommastellen, türkische Lira (TRY) mit zwei und kuwaitische Dinar (KWD) mit drei Nachkommastellen. Die Bestätigung übernimmt diese Beträge. Ältere Entwürfe und Peppol-Dateien behalten ihre Hundertstel.
