+++
id = "invoice.issue"
module = "invoice"
lang = "de"
title = "Eine Rechnung ausstellen"
screens = ["invoice.invoices", "invoice.invoice", "invoice.identity"]
asks = ["wie schreibe ich eine Rechnung", "aus einem Auftrag eine Rechnung machen", "falsche Rechnung zurücknehmen"]
+++
Eine Rechnung sagt dem Kunden, was Sie ihm berechnen. Sie beginnt als Entwurf; ausgestellt erhält sie ihre Nummer und ändert sich nicht mehr.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Rechnungen**.
2. Für einen Auftrag klicken Sie auf **Auftrag abrechnen** und wählen den **Kundenauftrag**; Positionen, Währung und Notiz kommen mit. Für eine Rechnung von Hand klicken Sie auf **Neue Rechnung** und geben **Kunde** und **Zahlungsziel (Tage)** ein.
3. Geben Sie im Entwurf mit **Position hinzufügen** **Produkt**, **Menge**, **Einzelpreis** und **MwSt.** ein.
4. Ist die Rechnung in einer anderen Währung, tragen Sie den Tageskurs unter **Ankaufskurs der Zentralbank** ein.
5. Klicken Sie auf **Rechnung ausstellen** und dann auf **Ja, fortfahren**. Die Rechnung erhält eine Nummer wie EAR2026000000001.
6. Holen Sie die ausgestellte Rechnung mit **Als PDF herunterladen** oder **UBL-TR-Datei herunterladen**.

## Gut zu wissen
- Mit **Steuerkennzeichen umschreiben** können Sie das Erklärungskennzeichen auf Rechnungen ersetzen, die ab einem gewählten Tag ausgestellt wurden, und das Protokoll hält fest, welche Positionen sich geändert haben.
- Die Art wird von selbst gewählt: **e-Fatura** für einen Kunden, der als E-Rechnungs-Empfänger markiert ist (Basis, Handel oder öffentlicher Sektor, am Partner), **Export** für Ware an einen Kunden im Ausland, **e-Arşiv** für alle anderen. Das stellen Sie auf der Seite des Partners mit **Empfängt E-Rechnungen**, **e-Fatura-Profil** und **Land** ein. Ein Entwurf mit **Ausfuhrregistriert** ist vom Typ IHRACKAYITLI.
- In einer Position muss **Menge** mal **Einzelpreis**, vor jedem Rabatt, unter 1.000.000.000.000.000 (1 Billiarde) bleiben. Eine größere Position wird nicht hinzugefügt: Verringern Sie die Menge oder den Preis, oder teilen Sie sie auf mehrere Positionen auf.
- Eine e-Fatura braucht Steuernummer, **Stadt** und **Bezirk** beider Firmen, bei einer Person auch **Vorname** und **Nachname**. Fehlt etwas, sagt das Ausstellen, bei wem und was, und vergibt keine Nummer. Ein Entwurf wird gespeichert, was ihm auch fehlt.
- Eine e-Arşiv-Rechnung braucht Ihren eigenen Firmennamen und Ihre Steuernummer unter **Rechnungsangaben** und vom Kunden eines von beiden: die Steuer- oder Identitätsnummer, oder **Vorname** und **Nachname**. Mit den beiden Namen und ohne Nummer trägt die Datei 11111111111, die Nummer für einen Käufer, der keine angegeben hat.
- Bevor eine Nummer vergeben wird, wird die entstehende Datei an den Regeln der Steuerbehörde geprüft, gleich welcher Art sie ist, ebenso eine Gutschrift oder Lastschrift. Woran sie scheitern würde, wird in Worten gesagt, mit der Position oder der Partei; beheben Sie es und stellen Sie erneut aus.
- Eine Position ohne MwSt. muss sagen, warum. Geben Sie dem Partner eine **Steuerzuordnung** mit einem Code unter **Befreiung**: Der Code steht dann auf jeder Position dieses Partners ohne MwSt.
- Auch ein Gratismuster oder eine voll rabattierte Position hat keine MwSt., gleich bei welchem Satz. Ist sonst nichts zu diesem Satz berechnet, braucht sie ebenfalls einen Code: meist 351, keine Befreiung.
- Der Code 555 geht nur auf einer Rechnung, auf der jede Position MwSt. hat: nicht neben einer Position ohne MwSt. und nicht an eine Behörde. Mit Barrundung steht die Differenz in den Summen und nicht auf einer Position. **Ausfuhrregistriert** trägt keinen Einbehalt, und der Code 702 lässt sich noch nicht senden, weil eine Position kein Feld für den verlangten Bewilligungszeilencode des Käufers hat. Auch die Codes 801 bis 812, für einen Verkauf mit besonderer Bemessungsgrundlage, lassen sich hier noch nicht ausstellen.
- Wählen Sie im Exportentwurf **Lieferbedingung** und **Transportweg** und klicken Sie auf **Lieferangaben speichern**: Die Exportdatei braucht beides, die Zolltarifnummer des Produkts, die **Stadt** des Kunden und Ihr eigenes **Finanzamt**. Fehlt etwas, fragt das Ausstellen danach und vergibt keine Nummer. Mit Barrundung steht die Differenz in den Summen des Exports und nicht auf einer Position, denn eine Position bräuchte eine Zolltarifnummer.
- Eine Dienstleistung ins Ausland ist kein Export: Sind alle Produkte der Positionen Dienstleistungen, ist die Rechnung eine e-Arşiv-Rechnung mit Befreiungscode 302 und wird nicht nach Lieferbedingungen gefragt. Ein Kunde in einer Freizone, der E-Rechnungen empfängt, erhält eine e-Fatura.
- Steht **Automatische Buchung** auf **Am gewählten Tag** und ist beim Partner **Künftige Entwürfe an ihrem Tag buchen** an, wird ein Entwurf von selbst ausgestellt. Beim Speichern beider Angaben wird gesagt, was dem Partner für eine e-Fatura fehlt. Ein Entwurf, der an seinem Tag abgelehnt wird, bleibt Entwurf, nennt oben den Grund und meldet es den Managern; die übrigen Entwürfe und die Lieferantenrechnungen laufen weiter, und er wird am nächsten Tag erneut versucht.
- Bevor ein Kunde die Anzahlung eines Auftrags zahlt, wird nach allem gefragt, was ihre Rechnung braucht; für eine Rechnung, die nicht ausgestellt werden kann, wird niemand belastet. Wird die Rechnung trotzdem abgelehnt, bleibt das Geld verbucht: Beheben Sie, was die Meldung nennt, und bestätigen Sie den Auftrag erneut. Eine Anzahlung ohne MwSt. nimmt ihren Befreiungscode aus der **Steuerzuordnung** des Kunden.
- Eine Rechnung an einen Kunden im Ausland trägt keine MwSt. Die Export-Steuerzuordnung setzt den Nullsatz und füllt den Befreiungscode 301, bei einer Dienstleistung 302; ein Partner oder ein Land kann eine andere Zuordnung nennen.
- Eine Rechnung an eine andere Gesellschaft des Arbeitsbereichs schreibt deren Eingangsrechnung in dem Moment, in dem sie ihre Nummer erhält: mit denselben Positionen, demselben Netto, derselben MwSt., Rundung und Summe, denselben Einbehalten, Daten und derselben Währung; nichts wird neu berechnet. Eine nicht ausgestellte Rechnung hinterlässt dort keine, und das Stornieren storniert auch die dortige, solange sie Entwurf ist. Was die andere Gesellschaft schon gebucht hat, wird nie geändert: Gilt es einem anderen Kunden oder hat es andere Beträge, wird die Rechnung nicht ausgestellt, und die Meldung nennt diese Gesellschaft.
- Eine ausgestellte Rechnung wird nie geändert oder gelöscht. Eine falsche wird mit **Rechnung stornieren** storniert und behält ihre Nummer; Zahlungen oder Rückgaben darauf müssen vorher storniert sein. Eine vollständig erstattete Zahlung steht dem nicht im Weg.
- Eine ausgestellte Rechnung behält den Netto-Betrag, die MwSt. und die Quellensteuer jeder Position so, wie sie beim Ausstellen angezeigt wurden; ob Preise die MwSt. enthalten, die Rundung oder ein Produkt später ändern daran nichts, auch nicht an der erklärten MwSt. Ein Entwurf folgt den heutigen Einstellungen.
- Ein Entwurf lässt sich mit **Entwurf verwerfen** verwerfen; sein Auftrag kann dann erneut abgerechnet werden.
- Die Firmenangaben auf den Rechnungen pflegen Inhaber oder Manager unter **System** bei **Rechnungsangaben**.
- Das Bankkonto, auf das die Peppol-, XRechnung-, CII- und Factur-X-Dateien den Kunden zahlen lassen, ist das eigene Konto der Firma: ihr eines nicht archiviertes Konto in der Währung der Rechnung unter **Bankkonten**, das Inhaber oder Manager mit **Bankkonto hinzufügen** anlegen. Es wird beim Ausstellen auf die Rechnung kopiert und bleibt so, wie es gedruckt wurde, was sich später auch ändert. Ein bei einem Partner erfasstes Konto ist nie das des Verkäufers. Bei zwei solchen Konten in dieser Währung oder keinem nennen die Dateien kein Konto.
