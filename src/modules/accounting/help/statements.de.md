+++
id = "accounting.statements"
module = "accounting"
lang = "de"
title = "Summen- und Saldenliste, Bilanz und Kontoauszug"
screens = ["accounting.trial_balance", "accounting.balance_sheet", "accounting.income_statement", "accounting.partner_statement"]
asks = ["GuV anzeigen", "Saldenliste für einen Zeitraum", "alle Buchungen eines Kunden mit Saldo"]
+++
Summen- und Saldenliste, Bilanz, Gewinn- und Verlustrechnung und der Kontoauszug eines Geschäftspartners werden bei jedem Öffnen aus dem Journal berechnet. Nichts davon wird gespeichert, ein neuer Buchungssatz erscheint also sofort.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** die **Summen- und Saldenliste**. Wählen Sie **Von** und **Bis** und klicken Sie auf **Anzeigen**. Jedes in diesem Zeitraum bewegte Konto erscheint mit Soll, Haben und Saldo.
2. Öffnen Sie die **Bilanz**, wählen Sie einen **Stichtag** und klicken Sie auf **Anzeigen**. Aktiva, Verbindlichkeiten und Eigenkapital erscheinen zu diesem Tag, mit dem Ergebnis bis zu diesem Tag.
3. In der **Gewinn- und Verlustrechnung** wählen Sie einen Zeitraum; Ertrag, Aufwand und Nettoergebnis werden aufgelistet.
4. Im **Kontoauszug Geschäftspartner** wählen Sie den **Geschäftspartner** und einen Zeitraum und klicken auf **Anzeigen**. Er beginnt mit dem Anfangssaldo, zeigt den Saldo nach jeder Bewegung und endet mit dem Endsaldo.

## Gut zu wissen
- Die Summen stehen in den letzten Zeilen jeder Tabelle.
- Der Anfangssaldo ergibt sich aus den Bewegungen vor dem ersten gewählten Tag.
- Der Endsaldo gilt für den letzten gewählten Tag im gewählten Ledger. Auf der Seite des Geschäftspartners steht der heutige VUK-Saldo.
- Die Berichte enthalten nur gebuchte Belege. Eine neue Rechnung erscheint hier, sobald sie nachts gebucht ist; früher geht es mit **Jetzt buchen** auf der Seite **Buchungsprüfung**.
- Wählen Sie **Anfangsbestände** für Salden aus der Zeit vor XL, **Abschluss** zum Abschließen der Konten und **Eröffnung** für den Saldenvortrag. Die Bilanz zählt laufende Buchungen und Anfangsbestände. Für Stornierungen gilt die Kennzeichnung der ursprünglichen Buchung. Wählen Sie den ersten Monat des Geschäftsjahres, um das Jahresergebnis vom Ergebnis der Vorjahre nach Ausschüttungen zu trennen. Die Eröffnungsbuchungen im ersten Monat werden zusammen mit dem Stand zum Vorjahresende verglichen. Neben den Buchungsnummern sehen Sie die Abweichungen je Aktiv- und Verbindlichkeitskonto sowie für das gesamte Eigenkapital einschließlich Ergebnis. Die Gewinn- und Verlustrechnung berücksichtigt auch Anfangsbestände mit unterjährig übernommenen Erträgen und Aufwendungen. Unter beiden Berichten können Sie ausgelassene Buchungen über ihre Nummer öffnen. Journal, Hauptbuch und Summen- und Saldenliste zeigen alle Buchungen.
- Die Bilanz speichert den ersten Monat nur bei einer Änderung für das Unternehmen, für das Sie die Bilanz geöffnet haben. Bei mehreren Unternehmen gilt jeweils das eigene Geschäftsjahr.
- Die Gewinn- und Verlustrechnung beginnt am ersten Tag des Geschäftsjahres, in dem das Enddatum liegt. Ändern oder leeren Sie das Enddatum und klicken Sie auf **Anzeigen**, folgt der Beginn. Ein selbst eingegebener Beginn bleibt, bis Sie ihn leeren.
- Bei mehreren Eröffnungsbuchungen im ersten Monat erfolgt der Vergleich erst, wenn die Bilanz die letzte davon enthält. Eine stornierte Eröffnungsbuchung verzögert den Vergleich nicht mehr.
- Buchen Sie die Steuerrückstellung zum Jahresende als laufende Buchung und nicht als Abschlussbuchung.
