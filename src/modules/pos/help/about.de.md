+++
id = "pos.about"
module = "pos"
lang = "de"
title = "Am Tresen verkaufen"
screens = ["pos.sales", "pos.sale", "pos.tills"]
asks = ["an der Kasse verkaufen", "bar und mit Karte kassieren", "ein Verkauf war falsch, rückgängig machen", "wie viel haben wir heute eingenommen"]
+++
Ein Tresenverkauf geschieht in einem Schritt: Sie fügen hinzu, was der Kunde kauft, nehmen die Zahlung an, und die Ware verlässt das Regal der Kasse, während die Bücher den Erlös, die Umsatzsteuer, das Bargeld und die Karte erfahren.

## So geht es
1. Einmal fügt ein Manager unter **Kaufmännisch**, **Kassen** eine Kasse hinzu: ihren Namen und das Regal, aus dem sie verkauft; es gehört dem Unternehmen, in dem Sie arbeiten.
2. Ist die Kassensitzung geschlossen, klicken Sie unter **Tresenverkäufe** auf **Sitzung öffnen**. Wählen Sie eine aktive Kasse ohne offene Sitzung und geben Sie die **Anfangskasse** ein.
3. Klicken Sie auf **Verkauf beginnen** und wählen Sie eine aktive Kasse mit offener Sitzung. Ein Kunde ist optional. Sie können jeden aufgeführten Partner wählen, auch reine Lieferanten.
4. Tippen oder scannen Sie den Code jedes Produkts, seine Menge, und klicken Sie auf **Hinzufügen**. Der Preis ist der Listenpreis des Produkts.
5. Klicken Sie auf **Zahlung annehmen**, tippen Sie, was **Bar**, mit **Karte** oder beides gezahlt wurde, und bestätigen Sie. Der Verkauf wird nummeriert, das Wechselgeld angezeigt.
6. Vom Verkauf aus **80-mm-Beleg drucken** oder **Auf A4 drucken**. Die Seite trägt die Nummer, die Zeilen, die Umsatzsteuer je Satz und die Zahlungen. Sie ist kein Fiskalbeleg. Der SMS-Versand erfordert Kommunikation.
7. Wo die Rechnungsstellung an ist und der abgeschlossene Verkauf einen geeigneten Kunden nennt und noch keine Rechnung hat, schreibt **Rechnung erstellen** einen e-Archiv-Entwurf mit den Zeilen des Verkaufs, bereits durch den Verkauf bezahlt. Ein Kunde im Ausland oder ein E-Rechnungsnutzer wird abgelehnt: schreiben Sie diese Rechnung im Rechnungsbildschirm. Eine Rechnung je Verkauf.

## Gut zu wissen
- Ein Produkt ohne Listenpreis oder Umsatzsteuersatz kann hier nicht verkauft werden; legen Sie beides zuerst am Produkt fest.
- Zu einem anderen Preis als dem der Liste verkauft nur ein Manager oder der Inhaber.
- Hat das Regal die Menge einer Zeile nicht, wird der Verkauf nicht abgeschlossen und nichts verlässt das Regal.
- Ein abgeschlossener Verkauf wird nie geändert. Vor dem Sitzungsende kann ein Manager oder der Inhaber ihn mit einem Grund rückgängig machen: die Ware geht ins Regal zurück, das Geld aus den Büchern, alles oder nichts. Nimmt das Regal eine Zeile nicht an, bleibt der Verkauf abgeschlossen.
- Prüfen Sie vor dem Abschluss einer älteren Rücknahme den Bestand. Wenn alle Waren bereits wieder eingebucht sind, wählen Sie **Ohne Bestandsänderung abschließen**. Beide Optionen ergänzen die Buchungen und bewahren den ursprünglichen Grund.
- Drei Dinge bleiben nach der Rücknahme bei Ihnen: Die gesammelten Treuepunkte bleiben auf der Karte, eine daraus erstellte Rechnung bleibt bestehen, und eine Zahlung per Link wird nicht zurückgeschickt.

- Eine Kasse ist nur in einer Sitzung offen: das gezählte Anfangsgeld, die Verkäufe, dann das gezählte Schlussgeld. Eine Sitzung je Kasse; der Z-Bericht einer geschlossenen Sitzung ändert sich nie.
- Bar, Karte und Überweisung können sich die Zahlung teilen; sie müssen den Gesamtbetrag ergeben, und das Wechselgeld kommt aus dem Bargeld.
- **Rabatt geben** gilt für eine Position oder den ganzen Beleg. Rabatte über der Kassengrenze (0 % bei neuen Kassen) brauchen eine Freigabe. Sie werden abgelehnt, bis der Inhaber unter **System**, **Freigabestufen** eine Stufe für **Rabatt an der Kasse** anlegt.
- Ein Kassierer mit PIN meldet sich damit an der Kasse an, und der Beleg druckt den Namen. Fünf falsche Versuche sperren die PIN fünfzehn Minuten.
- **Schnelltasten** zeigt Produktcodes und Namen. Tippen oder scannen Sie den Code, um das Produkt hinzuzufügen.
- Der Beleg wird in Ihrer Anzeigesprache gedruckt.
- Ein Thekenkiosk ist die Karte ohne Tisch. Der Gast wählt hier essen oder mitnehmen, zahlt mit dem Zahlungslink oder an der Kasse und erhält eine Bestellnummer. Die Bestellung wartet auf das Personal. Der Bildschirm kehrt nach neunzig Sekunden zum Ruhebild zurück.
- Solange der Zahlungslink eines Verkaufs offen ist oder abgelaufen, aber nicht storniert, ist der Verkauf festgehalten: Keine Zeile kommt hinzu oder fällt weg, kein Rabatt und kein Trinkgeld wird gegeben, und die Rechnung wird nicht geteilt. Der Gast zahlt den Betrag, den der Link zeigt. Bei verbundenem Zahlungsmodul prüft **Zahlung ist da** auch einen abgelaufenen Link. Ist der Link storniert, lässt sich der Verkauf wieder ändern.

- Bei Offlineverkäufen gilt nach Korrektur der Kassenuhr das Datum in der Zeitzone des Arbeitsbereichs. Fehlt die Zeit, liegt sie in der Zukunft, mehr als 30 Tage zurück, außerhalb einer Kassensitzung oder in oder vor einem abgeschlossenen Monat, zeigt der Verkauf, warum der Eingangstag gilt. Die Kassensitzung zeigt nach der Zählung eingegangene Verkäufe gesondert.

- Das Warten auf die Freigabe verschiebt den Verkaufstag nicht. Wird der Monat nach der Nummernvergabe abgeschlossen, behält der Verkauf seine Nummer und wird am Tag der Verarbeitung gebucht. Die Kassensitzung zeigt die korrigierte Kassendifferenz neben der ursprünglichen. Nachträglich erfasste Verkäufe sind im Tagesumsatz bereits enthalten.

- Ein Offlineverkauf wird auch dann gebucht, wenn weniger auf Lager ist als verkauft wurde, denn die Ware ist schon weg. Der Lagerplatz zeigt dann eine Menge unter null. Sie sehen das unter **Bestand** und in der **Buchungsprüfung**. Erfassen Sie die eingegangene Ware, dann stimmt es wieder. Artikel mit Charge oder Seriennummer bleiben in der Warteschlange der Kasse.
