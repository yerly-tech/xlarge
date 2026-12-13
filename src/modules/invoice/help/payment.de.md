+++
id = "invoice.payment"
module = "invoice"
lang = "de"
title = "Eine Zahlung erfassen"
screens = ["invoice.receivables", "invoice.invoice", "invoice.payment", "invoice.aging"]
asks = ["Kunde hat bezahlt, wo trage ich das ein", "wer zahlt zu spät", "Teilzahlung verbuchen"]
+++
Zahlt ein Kunde, erfassen Sie die Zahlung auf der Rechnung, für die sie bestimmt ist. Dann zeigt jede Rechnung, wie viel noch offen ist, und Sie sehen, wer im Verzug ist.

## So geht es
1. Öffnen Sie im Menü unter **Kaufmännisch** den Eintrag **Offene Posten**. Die Liste zeigt die offenen Rechnungen mit Fälligkeit und Tagen im Verzug.
2. Klicken Sie auf die Zeile der Rechnung.
3. Klicken Sie auf **Zahlung erfassen** und geben Sie **Bezahlt am**, **Betrag**, **Zahlungsart** (**Überweisung**, **Bar**, **Karte**, **Scheck** oder **Andere**) und **Verwendungszweck** ein.
4. Klicken Sie erneut auf **Zahlung erfassen**. Die **Zahlung** der Rechnung wird **Teilweise bezahlt** oder **Bezahlt**.
5. Wie viel bei welchem Kunden wie lange offen ist, zeigt **Altersstruktur der Forderungen**.

## Gut zu wissen
- Eine Zahlung ist in der Währung der Rechnung, nie höher als der offene Betrag und nie in der Zukunft datiert.
- Eine Zahlung wird nie geändert oder gelöscht. War sie ein Fehler, storniert der Inhaber oder ein Manager sie auf ihrer Seite mit **Zahlung stornieren** und einem Grund; der Eintrag bleibt.
- Ist eine Rechnung nach ihrer Fälligkeit noch offen, werden die Manager benachrichtigt, nach dreißig Tagen auch der Inhaber.
- Übersteigt die Rückgabe eines Kunden seine Schuld, steht die Differenz getrennt unter **Was wir Kunden schulden**.
- Eine aus einem Kontoauszug bestätigte Zuordnung erfasst die Zahlung auf der Rechnung auf dieselbe Weise.
- Eine Zahlungsbedingung nennt die Raten: einen Prozentsatz und wie viele Tage nach dem Tag, an dem die Rechnung ausgestellt wird. Der Fälligkeitstag ist der späteste davon. Ein Entwurf zählt ab dem Tag, an dem er geschrieben wurde; beim Ausstellen werden die Tage ab dem Ausstellungstag neu gezählt. Ein Skonto, etwa 2 Prozent innerhalb von 10 Tagen, steht neben diesem Tag. Jede Rate ist eine ganze Zahl der kleinsten Einheit der Währung, und was nach den früheren übrig bleibt, liegt auf der letzten.
- Eine Rechnung in Euro, deren Firma genau ein Euro-Konto hat, trägt auf dem PDF einen EPC-Code für dieses Konto und den offenen Betrag. Das Konto einer anderen Firma wird nie gedruckt: Eine Firma ohne Euro-Konto oder mit zwei Euro-Konten druckt keinen EPC-Code.
