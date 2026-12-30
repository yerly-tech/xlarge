+++
id = "accounting.closing"
module = "accounting"
lang = "de"
title = "Belege buchen und einen Monat abschließen"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles"]
asks = ["Monatsabschluss machen", "Rechnung taucht in der Buchhaltung nicht auf", "abgeschlossenen Zeitraum wieder aufmachen"]
+++
Ausgestellte Rechnungen, Zahlungen und Rückgaben werden jede Nacht gebucht. Nach der Prüfung kann der Inhaber den Monat abschließen.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Buchungsprüfung**. Hier stehen, Fehler zuerst, Belege, die nicht oder mit anderem Betrag gebucht sind oder auf einen abgeschlossenen Monat warten.
2. Um nicht auf die Nacht zu warten, klicken Sie auf **Jetzt buchen**.
3. Klicken Sie unter **Buchungsprofile** auf **Konto ändern**. Wählen Sie den **Beleg**, geben Sie die Nummer aus der Spalte **Zeile** ein und wählen Sie das neue **Konto**.
4. Zum Abschließen öffnen Sie **Perioden**, tragen den **Monat** ein (etwa 2026-09) und klicken auf **Monat abschließen**.
5. Um einen abgeschlossenen Monat wieder zu öffnen, geben Sie **Monat** und **Grund** ein und klicken auf **Monat wieder öffnen**.
6. Unter **Sperrausnahme gewähren** wählt der Inhaber das **Ledger** und gibt den abgeschlossenen Monat, die E-Mail-Adresse der Person, den letzten erlaubten Tag und den Grund ein. Die Ausnahme lässt sich weder ändern noch löschen.

## Gut zu wissen
- Nur der Inhaber sieht die Formulare zum Abschließen und Wiederöffnen eines Monats und für Ausnahmen. Der Grund für die Wiederöffnung bleibt erhalten.
- Die Ausnahme gilt bis zum Ende des gewählten Tages in der Zeitzone des Arbeitsbereichs. Für eine normale Buchung braucht die Person eine Ausnahme für VUK und TFRS/IFRS.
- Wurde bereits eine Buchung nach Fristende erfasst, verlängert eine Uhrkorrektur die Ausnahme nicht.
- Erneutes Buchen bucht keinen Beleg doppelt. Eine gebuchte Rechnung, die storniert wird, wird gegengebucht.
- Ändert sich ein gebuchter Beleg nach Monatsabschluss oder wird er rückgängig gemacht (etwa eine stornierte Zahlung), werden Gegenbuchung und neuer Betrag zusammen am Tag des Buchungslaufs gebucht; der abgeschlossene Monat bleibt unverändert. Ist auch der Monat des Laufs abgeschlossen, wird nichts gebucht und der Beleg wartet.
- Eine Erstattung an einen Kunden ist ein eigener Beleg. Sie wird an dem Tag gebucht, an dem das Geld zurückging, mit ihrer eigenen Kursdifferenz; die Buchung der Zahlung bleibt unberührt. Ist der Monat dieses Tages abgeschlossen, wartet die Erstattung.
- Ein noch nie gebuchter Beleg, dessen Datum in einen abgeschlossenen Monat fällt, wird nicht gebucht; er wartet als Befund. Öffnen Sie den Monat wieder oder fragen Sie den Steuerberater.
- Eine Profiländerung gilt für Buchungen ab dann; erfasste Buchungssätze bleiben. Profile ändern Inhaber oder Manager.
- Die Buchhaltung wird zweimal täglich geprüft; bei Fehlern werden Inhaber und Buchhaltung benachrichtigt.
