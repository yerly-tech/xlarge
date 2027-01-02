+++
id = "accounting.closing"
module = "accounting"
lang = "de"
title = "Belege buchen und einen Monat abschließen"
screens = ["accounting.periods", "accounting.findings", "accounting.profiles", "accounting.deferrals"]
asks = ["Monatsabschluss machen", "Rechnung taucht in der Buchhaltung nicht auf", "abgeschlossenen Zeitraum wieder aufmachen"]
+++
Ausgestellte Rechnungen, Zahlungen und Rückgaben werden jede Nacht gebucht. Nach der Prüfung kann der Inhaber den Monat abschließen.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Buchungsprüfung**. Hier stehen, Fehler zuerst, Belege, die nicht oder mit anderem Betrag gebucht sind oder auf einen abgeschlossenen Monat warten. Auch Lagerplätze unter null stehen hier: Dort wurde Ware verkauft, bevor sie erfasst war. Ebenso ein Offlineverkauf, der erst nach der Zählung seines Lagerplatzes eintraf: Zählen Sie diesen Platz erneut.
2. Möchten Sie vor dem Nachtlauf buchen, klicken Sie auf **Jetzt buchen** und bestätigen Sie.
3. Unter **Buchungsprofile** sehen Sie, auf welche Konten jeder Beleg gebucht wird. Geht eine Zeile auf ein falsches Konto, klicken Sie auf **Konto ändern**, wählen Sie den **Beleg**, geben Sie die Nummer aus der Spalte **Zeile** ein und wählen Sie das richtige **Konto**. Nach Ihrer Bestätigung gehen künftige Buchungen auf dieses Konto.
4. Zum Abschließen öffnen Sie **Perioden**, tragen den **Monat** ein (etwa 2026-09) und klicken auf **Monat abschließen**. Bestätigen Sie den Abschluss.
5. Um einen abgeschlossenen Monat wieder zu öffnen, geben Sie **Monat** und **Grund** ein und klicken auf **Monat wieder öffnen**. Bestätigen Sie die Wiedereröffnung.
6. Muss eine Person in einen abgeschlossenen Monat buchen, gibt der Inhaber den Monat, die E-Mail-Adresse der Person, das **Ledger**, den letzten erlaubten Tag und den Grund an. Er klickt auf **Sperrausnahme gewähren** und bestätigt. Die Ausnahme lässt sich weder ändern noch löschen.

## Gut zu wissen
- Nur der Inhaber sieht die Formulare zum Abschließen und Wiederöffnen eines Monats und für Ausnahmen. Der Grund für die Wiederöffnung bleibt erhalten.
- Die Ausnahme gilt bis zum Ende des gewählten Tages in der Zeitzone des Arbeitsbereichs. Für eine normale Buchung braucht die Person eine Ausnahme für VUK und TFRS/IFRS. Bei einer Anpassung in nur einem Ledger genügt die Ausnahme für dieses Ledger.
- Wählen Sie den letzten Tag sorgfältig. Dieselbe Person erhält für dasselbe Ledger und denselben Monat keine zweite Ausnahme. Reicht die Zeit nicht, kann der Inhaber den Monat wieder öffnen.
- Erneutes Buchen bucht keinen Beleg doppelt. Eine gebuchte Rechnung, die storniert wird, wird gegengebucht.
- Ändert sich ein gebuchter Beleg nach Monatsabschluss oder wird er rückgängig gemacht (etwa eine stornierte Zahlung), werden Gegenbuchung und neuer Betrag zusammen am Tag des Buchungslaufs gebucht; der abgeschlossene Monat bleibt unverändert. Ist auch der Monat des Laufs abgeschlossen, wird nichts gebucht und der Beleg wartet.
- Eine Erstattung an einen Kunden ist ein eigener Beleg. Sie wird an dem Tag gebucht, an dem das Geld zurückging, mit ihrer eigenen Kursdifferenz; die Buchung der Zahlung bleibt unberührt. Ist der Monat dieses Tages abgeschlossen, wartet die Erstattung.
- Ein noch nie gebuchter Beleg, dessen Datum in einen abgeschlossenen Monat fällt, wird nicht gebucht; er wartet als Befund. Öffnen Sie den Monat wieder oder fragen Sie den Steuerberater.
- Inhaber oder Manager ändern die Profile. Bereits erfasste Buchungen bleiben unverändert.
- Die Buchhaltung wird zweimal täglich geprüft; bei Fehlern werden Inhaber und Buchhaltung benachrichtigt.
- Kann eine Abgrenzung nicht gebucht werden, sehen Sie Beschreibung, Monat und Grund. Die anderen Pläne laufen weiter. Wiederholen Sie den Lauf nach der Korrektur.
- Für Abschreibungen in geschlossenen Monaten erhält jede zuständige Person eine gemeinsame Meldung. Hat das Unternehmen weder einen aktiven Inhaber noch eine aktive Buchhaltungskraft, erhält der Inhaber des Arbeitsbereichs die Meldung.
