+++
id = "purchase.invoice"
module = "purchase"
lang = "de"
title = "Eine Lieferantenrechnung erfassen"
screens = ["purchase.order", "purchase.supplier_invoice", "purchase.payment"]
asks = ["Wie erfasse ich eine Lieferantenrechnung?", "Der Rechnungspreis weicht von der Bestellung ab", "Wohin geht die Vorsteuer?", "Dieselbe Rechnung wurde zweimal erfasst", "Wie zahle ich einen Lieferanten?"]
+++
Eine Lieferantenrechnung wird auf der Bestellung erfasst, deren Ware sie abrechnet. Sie rechnet alles ab, was auf die Bestellung eingegangen und noch nicht abgerechnet ist, und meldet den Büchern ihre Umsatzsteuer und eine Preisdifferenz.

## So geht es
1. Öffnen Sie die Bestellung. Sobald Ware dafür eingegangen ist, erscheint **Lieferantenrechnung erfassen**.
2. Geben Sie **Nummer** und **Datum** der Rechnung so ein, wie sie auf dem Papier stehen.
3. Lassen Sie **Ware, ohne Umsatzsteuer** und **Umsatzsteuer** leer, wenn das Papier sagt, was die Bestellung sagte: die eingegangene Ware zu den Preisen der Bestellung und die Steuersätze der Zeilen. Wo es abweicht, tragen Sie die Zahlen des Papiers ein.
4. Speichern. Die Rechnung steht unter **Lieferantenrechnungen** auf der Bestellung, mit dem, was sie über den Wert des Eingangs hinaus verlangt, und mit dem, was noch offen ist.
5. Klicken Sie die Zeile der Rechnung. Solange etwas offen ist, klicken Sie **Zahlung erfassen** und geben **Gezahlt am**, **Betrag**, **Wie es hinausging** (**Bar**, **Überweisung**, **Karte**, **Scheck** oder **Sonstiges**) und eine **Referenz** ein.
6. Speichern. Die Zahlung steht auf der Rechnung. Klicken Sie sie, um sie zu sehen. Ein Manager oder der Inhaber storniert einen Fehler dort mit **Zahlung stornieren** und einem Grund; die Zahlung bleibt.

## Gut zu wissen
- Die Umsatzsteuer wird auf 191 an 320 gebucht, dem Lieferanten geschuldet. Was die Rechnung über den Wert des Eingangs hinaus verlangt, kommt zu den Kosten der Ware (153) und zu ihrem Lagerwert; was sie darunter verlangt, geht von beiden ab. Die Ware, die noch im Regal liegt, trägt die ganze Differenz. Ist keine mehr da oder zieht eine günstigere Rechnung mehr ab, als sie wert ist, geht der Rest in die Kosten der verkauften Ware (621).
- Die Rechnungsnummer eines Lieferanten wird einmal erfasst, wie auch immer sie geschrieben ist; abgerechnete Ware kann nicht erneut abgerechnet werden. Erfassen zwei Personen sie im selben Augenblick, bleibt eine.
- Eine Bestellung in einer anderen Währung wird zum Kurs des Rechnungsdatums umgerechnet.
- Der Wareneingang selbst hat die Ware schon mit ihrem Wert ohne Umsatzsteuer gebucht (153 an 320).
- Eine Rechnung bleibt so, wie sie erfasst wurde. Eine Zahlung ist in der Währung der Rechnung, nie mehr als noch offen, und wird nie geändert oder gelöscht. Bar bucht auf 100, eine Überweisung oder eine Karte auf 102, und ein Scheck an den Lieferanten auf 103. Was noch offen ist, wird beim Anzeigen errechnet.
- Eine Rücksendung, die diese Rechnung nennt, geht zu den eigenen Preisen der Rechnung von ihr ab.
- Eine Zahlungsbedingung auf der Rechnung errechnet die Raten ab dem Tag der Rechnung. Jede ist eine ganze Zahl der kleinsten Einheit der Währung, und der Rest liegt auf der letzten. Erneutes Anwenden ersetzt diesen Plan. Die eigenen Beträge der Rechnung bleiben.
