+++
id = "payment.about"
module = "payment"
lang = "de"
title = "Eine Zahlung annehmen"
screens = ["payment.settings"]
asks = ["wie schalte ich einen Zahlungsanbieter ein", "wo liegt der iyzico-Schlüssel"]
+++
Ein Arbeitsbereich nimmt eine Zahlung auf ein Angebot, eine Rechnung, einen Warenkorb oder einen öffentlichen Kurs mit dem eigenen Anbieter an. Die Karte wird hier nie eingetippt.

## So geht es
1. Öffnen Sie **Zahlung** unter **Kaufmännisch**.
2. Schalten Sie **Demo** nur ein, solange der Arbeitsbereich in der Probe ist, mit **Demo speichern**.
3. Schalten Sie **Überweisung** mit **Überweisung speichern** ein. Wählen Sie eine **Währung** und die **IBAN** eines Bankkontos Ihrer Firma. Jede Firma nennt ihre eigene IBAN, eine je Währung.
4. Für **iyzico** tippen Sie den **API-Schlüssel** und das **Geheimnis**, dann **iyzico speichern**. Beide später leer lassen behält das hinterlegte Paar.

## Gut zu wissen
- Schlüssel und Geheimnis werden versiegelt. Der Bildschirm, eine Mitnahme und das Protokoll zeigen sie nicht. **Geheimnis hinterlegt** sagt nur, dass eines da ist.
- Ein laufender Arbeitsbereich kann Demo nicht einschalten.
- **Live** schickt iyzico an den Live-Host. Aus verwendet die Sandbox.
- Eine Überweisung zeigt die IBAN der Firma, zu der das Angebot oder die Rechnung gehört, nie die einer anderen Firma. Sie können eine IBAN nur für eine Firma nennen, der Sie angehören.
- Die erste IBAN, die eine Firma für eine Währung nennt, gilt sofort. Ein Wechsel auf ein anderes Konto wartet unter **Freigaben**, bis jemand anderes zustimmt, eine Führungskraft, sofern Ihr Arbeitsbereich keine andere Stufe gesetzt hat.
- Eine Überweisung behält die IBAN, mit der sie vorbereitet wurde. Eine neue IBAN zeigen nur Überweisungen, die nach der Freigabe vorbereitet werden.
- **Gebührenprofil** ist das Buchungsprofil, das die Gebühr des Anbieters tragen wird. Bis dieses Profil ein Konto nennt, bleibt die Gebühr unverbucht.
- Die Erstattung einer Rechnungszahlung wird an dem Tag erfasst, an dem Sie das Geld zurückgeben, zum Kurs dieses Tages; die Zahlung selbst bleibt, wie sie war. Eine Zahlung in einer anderen Währung als ihre Rechnung lässt sich hier nicht erstatten, denn umgerechnet wird nicht. Nach einem Abbruch wird vor der Erstattung zuerst die Zahlung mit dem ursprünglichen Datum erfasst. Wurde die Rechnung storniert oder übersteigt die Zahlung den offenen Betrag, wird die Erstattung nur im Zahlungsvorgang erfasst.
