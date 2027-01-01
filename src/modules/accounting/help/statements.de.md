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
- Wählen Sie **Abschluss** beim Abschluss der Konten und **Eröffnung** für den Saldenvortrag oder die ersten Anfangsbestände. Lassen Sie laufende Buchungen unmarkiert. Die Bilanz berücksichtigt jede Eröffnung. Der Abschluss zählt ab dem Saldenvortrag für dasselbe Unternehmen im selben Buch. Sie zeigt das Jahresergebnis getrennt von den Vorjahren. Die Gewinn- und Verlustrechnung lässt beide Arten aus. Unter beiden Berichten sehen Sie die Anzahl der ausgelassenen Buchungen und können sie über ihre Nummer öffnen. Hauptbuch und Summen- und Saldenliste enthalten alle Buchungen.
