+++
id = "accounting.closing"
module = "accounting"
lang = "de"
title = "Belege buchen und einen Monat abschließen"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles"]
asks = ["Monatsabschluss machen", "Rechnung taucht in der Buchhaltung nicht auf", "abgeschlossenen Zeitraum wieder aufmachen"]
+++
Ausgestellte Rechnungen, Zahlungen und Rückgaben werden jede Nacht gebucht. Ist ein Monat vorbei, wird die Buchhaltung geprüft und der Monat abgeschlossen; danach wird nichts mehr hineingebucht.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Buchungsprüfung**. Hier stehen, Fehler zuerst, Belege, die nicht oder mit anderem Betrag gebucht sind oder auf einen abgeschlossenen Monat warten.
2. Um nicht auf die Nacht zu warten, klicken Sie auf **Jetzt buchen**.
3. Unter **Buchungsprofile** sehen Sie, welche Konten jede Belegart bewegt. Um eine Zeile auf ein anderes Konto zu legen, klicken Sie auf **Konto ändern** und wählen **Beleg**, **Zeile** und **Konto**.
4. Zum Abschließen öffnen Sie **Perioden**, tragen den **Monat** ein (etwa 2026-09) und klicken auf **Monat abschließen**.
5. Um einen abgeschlossenen Monat wieder zu öffnen, geben Sie **Monat** und **Grund** ein und klicken auf **Monat wieder öffnen**.
6. Für eine enge Ausnahme wählt der Inhaber unter **Sperrausnahme gewähren** das **Ledger**, die Person, den abgeschlossenen Monat, den letzten erlaubten Tag und den Grund. Die Erteilung bleibt erhalten und kann nicht geändert oder gelöscht werden.

## Gut zu wissen
- Nur der Inhaber schließt einen Monat ab und öffnet ihn wieder; der Grund bleibt erhalten.
- Eine Sperrausnahme öffnet nur das genannte Ledger für diese Person. Sie gilt bis Mitternacht am Ende des gewählten Tages in der Zeitzone des Arbeitsbereichs. Eine Anpassung in einem Ledger braucht nur dessen Erteilung; ein gewöhnliches Basispaar braucht in einem abgeschlossenen Monat eine Erteilung für VUK und TFRS/IFRS.
- Ging die Serveruhr vor und erhielt eine Buchung dadurch einen Zeitstempel nach Ablauf der Sperrausnahme, wird die Ausnahme durch das Zurückstellen der Uhr nicht wieder gültig. Der Inhaber kann den Monat wieder öffnen oder, falls für diese Person, dieses Ledger und diesen Monat noch keine Sperrausnahme gewährt wurde, eine gewähren, die nach diesem Zeitstempel endet.
- Erneutes Buchen bucht keinen Beleg doppelt. Eine gebuchte Rechnung, die storniert wird, wird gegengebucht.
- Ändert sich ein gebuchter Beleg nach Monatsabschluss oder wird er rückgängig gemacht (etwa eine stornierte Zahlung), werden Gegenbuchung und neuer Betrag zusammen am Tag des Buchungslaufs gebucht; der abgeschlossene Monat bleibt unverändert. Ist auch der Monat des Laufs abgeschlossen, wird nichts gebucht und der Beleg wartet.
- Eine Erstattung an einen Kunden ist ein eigener Beleg. Sie wird an dem Tag gebucht, an dem das Geld zurückging, mit ihrer eigenen Kursdifferenz; die Buchung der Zahlung bleibt unberührt. Ist der Monat dieses Tages abgeschlossen, wartet die Erstattung.
- Ein noch nie gebuchter Beleg, dessen Datum in einen abgeschlossenen Monat fällt, wird nicht gebucht; er wartet als Befund. Öffnen Sie den Monat wieder oder fragen Sie den Steuerberater.
- Eine Profiländerung gilt für Buchungen ab dann; erfasste Buchungssätze bleiben. Profile ändern Inhaber oder Manager.
- Die Buchhaltung wird zweimal täglich geprüft; bei Fehlern werden Inhaber und Buchhaltung benachrichtigt.
