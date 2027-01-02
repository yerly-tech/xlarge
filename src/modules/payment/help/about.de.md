+++
id = "payment.about"
module = "payment"
lang = "de"
title = "Eine Zahlung annehmen"
screens = ["payment.settings", "payment.refunds", "payment.return_payment"]
asks = ["wie schalte ich einen Zahlungsanbieter ein", "wo liegt der iyzico-Schlüssel", "welche Adresse gebe ich iyzico", "warum wartet eine Zahlung auf iyzico", "was braucht PayTR", "welche Adresse gebe ich PayTR", "wie bezahlt mein Kunde mit PayTR", "warum steht bei einer Zahlung, dass auf PayTR gewartet wird"]
+++
Ein Arbeitsbereich nimmt eine Zahlung auf ein Angebot, eine Rechnung, einen Warenkorb oder einen öffentlichen Kurs mit dem eigenen Anbieter an. Die Karte wird hier nie eingetippt. Wählen Sie unter Karten und Terminal die gespeicherte Karte anhand des Namens und der letzten vier Ziffern. Es erscheinen nur eingerichtete Anbieter, beim Guthabenkauf nur solche, die den Paketpreis einziehen können. Am Terminal starten Sie Zahlungen nur in Lira.

## So geht es
1. Öffnen Sie **Zahlung** unter **Kaufmännisch**.
2. Schalten Sie **Demo** nur ein, solange der Arbeitsbereich in der Probe ist, mit **Demo speichern**.
3. Schalten Sie **Überweisung** mit **Überweisung speichern** ein. Wählen Sie eine **Währung** und die **IBAN** eines Bankkontos Ihrer Firma. Jede Firma nennt ihre eigene IBAN, eine je Währung.
4. Aktivieren Sie für **iyzico** das Kästchen **An**. Geben Sie **API-Schlüssel** und **Geheimnis** ein und klicken Sie auf **iyzico speichern**. Lassen Sie beide Felder später leer, um die Werte zu behalten.
5. Kopieren Sie die **Adresse für iyzico** vom selben Bildschirm in den Händlerbereich von iyzico, unter Settings > Merchant Settings > Merchant Notifications. Schreiben Sie dann an entegrasyon@iyzico.com und bitten Sie um signierte Meldungen (X-IYZ-SIGNATURE-V3). Eine Meldung ohne Signatur wird nicht angenommen.
6. Aktivieren Sie für **PayTR** das Kästchen **An**. Übernehmen Sie Händlernummer, Händlerschlüssel und Salt von der Seite Information im PayTR-Händlerbereich. Klicken Sie auf **PayTR speichern**. Lassen Sie Schlüssel und Salt später leer, um sie zu behalten.
7. Kopieren Sie die **Adresse für die Meldung von PayTR** vom selben Bildschirm in das Feld Bildirim URL im PayTR-Händlerbereich. PayTR ruft sie auf, wenn eine Zahlung endet.
8. Bezahlen Sie bei ausgeschaltetem **Live** selbst eine Rechnung. Die Seite sagt, dass es ein Test ist, und es wird kein Geld eingezogen. Wenn PayTR Ihr Geschäft auf live gestellt hat, schalten Sie **Live** ein und speichern.
9. Öffnen Sie eine ausgestellte Rechnung mit Restbetrag oder ein gesendetes Angebot. Klicken Sie auf **PayTR-Zahlungs-Link öffnen** und senden Sie dem Kunden die **Seite für den Zahler**. Wurde für diesen Beleg schon eine Zahlung begonnen, erscheint die Schaltfläche nicht.

## Gut zu wissen
- Schlüssel, Geheimnis und das Salt von PayTR werden versiegelt. Der Bildschirm, eine Mitnahme und das Protokoll zeigen sie nicht. **Geheimnis hinterlegt** sagt nur, dass eines da ist.
- Ein PayTR, das vor der Frage nach Händlernummer und Salt eingerichtet wurde, behält seinen Schlüssel. Der Bildschirm sagt, was davon fehlt.
- Der Kunde gibt die Karte auf der Seite von PayTR ein, nie hier. Bis PayTR bestätigt, lesen Sie beide, dass auf PayTR gewartet wird, auch wenn die Seite von PayTR schon Erfolg gemeldet hat.
- Lehnt PayTR die Karte ab, kann der Kunde es auf derselben Seite erneut versuchen. Zwei Personen mit einem Link kommen auf eine Seite von PayTR, die Rechnung wird also einmal bezahlt. Die Seite nennt die Firma, die das Dokument ausgestellt hat. Ein Angebot, das Sie nicht gesendet haben oder das abgelehnt wurde, kann nicht bezahlt werden.
- Kommt die Meldung von PayTR nicht an, wird PayTR von selbst gefragt, zuerst nach fünf Minuten. Was unklar bleibt, eine Meldung, die nicht zur Zahlung passt, Geld, das PayTR zweimal eingezogen hat, und Geld, dessen Zahlung die Rechnung nicht angenommen hat, steht unter **Zu prüfende Zahlungen**, die neuesten 50.
- Geld, das noch nicht auf seiner Rechnung steht, wird alle paar Minuten erneut versucht. Haben Sie es im Händlerbereich von PayTR zurückgegeben oder anders geregelt, wählen Sie die Bestellnummer und drücken **Als erledigt vermerken**. Die Zahlung verlässt die Liste und kommt später nicht mehr auf die Rechnung. Der Bildschirm behält, wer das wann vermerkt hat.
- Bei einer Rechnungszahlung, die durch die Meldung von PayTR kam, steht als Erfasser **Das System (keine Person)**.
- Eine PayTR-Zahlung im Testmodus zeigt **Test, kein Geld**, und ihre Referenz auf der Rechnung beginnt mit TEST.
- Eine Testzahlung schließt ihre Rechnung wie echtes Geld. Um sie zurückzunehmen, öffnen Sie die Zahlung von der Rechnung aus: Der Inhaber oder ein Manager drückt **Zahlung stornieren** und nennt einen Grund, und die Rechnung ist wieder offen. Ihr Zahlungs-Link bleibt verbraucht; testen Sie also mit einer Rechnung, die Ihr Kunde nicht mit PayTR bezahlen wird.
- Eine PayTR-Zahlung geben Sie im Händlerbereich von PayTR zurück. Tun Sie das, nachdem die Zahlung auf der Rechnung steht, erfahren Sie es hier nicht: Stornieren Sie die Zahlung auf der Rechnung selbst, und haben Sie nur einen Teil erstattet, erfassen Sie den behaltenen Betrag neu als Kartenzahlung. Meldet PayTR die Erstattung vorher, steht die Zahlung unter **Zu prüfende Zahlungen** und kommt nicht von selbst auf die Rechnung.
- Zahlt ein Kunde auf der Seite von iyzico, meldet iyzico das von selbst. Stand, Kurs, Ticket oder Bestellung werden auch dann vergeben, wenn der Kunde die Seite geschlossen hat. Die Meldung ist nur ein Anlass, iyzico zu fragen; es zählt die Antwort von iyzico.
- Kommt keine Meldung, wird iyzico von selbst gefragt, zuerst nach fünf Minuten, dann etwa drei Tage lang immer seltener. **iyzico jetzt fragen** fragt sofort.
- Eine Zahlung, die iyzico noch prüft, ist weder bezahlt noch gescheitert. Sie wird erfasst, sobald iyzico sie freigibt.
- Geld von iyzico, das nicht mehr passt, steht mit dem Grund unter **Zu prüfende Zahlungen**: Der Platz ist vergeben, der Betrag ist ein anderer, oder dasselbe wurde zweimal bezahlt. Geben Sie es im Händlerbereich von iyzico zurück und drücken Sie dann **Als erledigt vermerken**.
- Ein laufender Arbeitsbereich kann Demo nicht einschalten.
- **Live** schickt iyzico an den Live-Host. Aus verwendet die Sandbox.
- Eine Überweisung zeigt die IBAN der Firma, zu der das Angebot oder die Rechnung gehört, nie die einer anderen Firma. Sie können eine IBAN nur für eine Firma nennen, der Sie angehören.
- Die erste IBAN, die eine Firma für eine Währung nennt, gilt sofort. Ein Wechsel auf ein anderes Konto wartet unter **Freigaben**, bis jemand anderes zustimmt, eine Führungskraft, sofern Ihr Arbeitsbereich keine andere Stufe gesetzt hat.
- Eine Überweisung behält die IBAN, mit der sie vorbereitet wurde. Eine neue IBAN zeigen nur Überweisungen, die nach der Freigabe vorbereitet werden.
- **Gebührenprofil** ist das Buchungsprofil, das die Gebühr des Anbieters tragen wird. Bis dieses Profil ein Konto nennt, bleibt die Gebühr unverbucht.
- Die Erstattung einer Rechnungszahlung wird an dem Tag erfasst, an dem Sie das Geld zurückgeben, zum Kurs dieses Tages; die Zahlung selbst bleibt, wie sie war. Eine Zahlung in einer anderen Währung als ihre Rechnung lässt sich hier nicht erstatten, denn umgerechnet wird nicht. Nach einem Abbruch wird vor der Erstattung zuerst die Zahlung mit dem ursprünglichen Datum erfasst. Wurde die Rechnung storniert oder übersteigt die Zahlung den offenen Betrag, wird die Erstattung nur im Zahlungsvorgang erfasst.

Öffnen Sie **Erstattungen**, wählen Sie die Zahlung und prüfen Sie den Restbetrag. Eine vollständige Erstattung, auch in mehreren Teilen, gibt ungenutzte Plätze und Stände frei, sperrt Tickets und Kurszugänge und zieht ungenutztes Guthaben ab. Bei Teilerstattung oder bereits erfolgter Nutzung wählen Sie **Zurücknehmen** oder **Der Kunde behält es**. Einlass, Lernfortschritt und verbrauchtes Guthaben bleiben dokumentiert. Waren- und Kassenrückgaben bleiben getrennt.

Geben Sie für 15 Lira **15** oder **15,00** ein. Öffnen Sie bei Erstattungen des Zahlungsanbieters die Zahlung mit dem Hinweis **Ihre Entscheidung steht aus**. Beim Speichern Ihrer Wahl wird kein weiteres Geld überwiesen. Hat sich die Nutzung geändert, öffnen Sie die Erstattung erneut und prüfen Sie den aktuellen Stand.

Erfassen Sie nur eine Erstattung, die Sie bereits beim Zahlungsanbieter vorgenommen haben. Beim Speichern wird kein Geld überwiesen.
- Auftrag und Prüfliste zeigen die angeforderte, erhaltene und noch offene Anzahlung. Bis zur Bestätigung erhöht eine Rückerstattung den offenen Betrag. Geht Geld nach Abschluss der Zahlungsanforderung ein, prüfen Sie den Auftrag und wählen Sie **Auftrag zuordnen**. Wurde der Auftrag storniert oder bezahlt, prüfen Sie den Eingang vor der Rückerstattung.
- Auch Zahlungen auf die Anzahlungsrechnung zählen für den Auftrag. Deckt der erhaltene Betrag nach einer Änderung die Anzahlung, wird der Auftrag automatisch bestätigt und die Zahlungsanforderung geschlossen. Sobald Sie eine verspätete Zahlung zuordnen, kann der Kunde den Restbetrag zahlen. Zahlungen für stornierte Aufträge bleiben bis zur Erstattung in der Liste.
- Ein stornierter Beleg zählt nicht mehr zur Anzahlung. Der Ersatzbeleg zählt einmal. Wenn Sie vor der Buchung einen Beleg erfasst haben, prüfen Sie beide Beträge in der Prüfliste. Mit **Dieselbe Zahlung** zählt nur der Beleg auf der Rechnung. Wählen Sie **Weitere Zahlung**, wenn Sie beide Beträge erhalten haben. Der Betrag über dem offenen Saldo wird dem Kunden gutgeschrieben.
- Wenn Sie die Auftragswährung ändern, sehen Sie jeden Betrag weiterhin in seiner ursprünglichen Währung. Nur Zahlungen in der Auftragswährung zählen zur Anzahlung.
- Mit „Dieselbe Zahlung“ schließen Sie die Kartenzahlung. Sie zählt nicht zur Anzahlung. Dies lässt sich nicht rückgängig machen.
