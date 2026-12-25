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
- Geld, das an den Kunden zurückgeht, ist eine Erstattung und kein Storno. Sie wird an ihrem eigenen Tag erfasst, und die Zahlung bleibt, wie sie war: Ihre Seite zeigt, was **Erstattet** wurde und was **Noch vorhanden** ist. Die Rechnung ist um diesen Betrag wieder offen. Eine Zahlung mit einer Erstattung lässt sich nicht mehr stornieren, und eine Erstattung wird nie geändert oder gelöscht.
- Eine Erstattung in Fremdwährung nimmt den Kurs des Tages, an dem das Geld zurückging. Gibt es für diesen Tag und davor gar keinen, wird sie abgelehnt, und die Meldung nennt die Währung und den Tag.
- Ist eine Rechnung nach ihrer Fälligkeit noch offen, werden die Manager benachrichtigt, nach dreißig Tagen auch der Inhaber.
- Übersteigt die Rückgabe eines Kunden seine Schuld, steht die Differenz getrennt unter **Was wir Kunden schulden**.
- Eine aus einem Kontoauszug bestätigte Zuordnung erfasst die Zahlung auf der Rechnung auf dieselbe Weise.
- Eine Zahlungsbedingung legt für jede Rate einen Prozentsatz und eine Anzahl von Tagen fest. Im Entwurf zählen die Tage ab dem Erstellungsdatum. Nach der Ausstellung gelten für die Raten und die Skontofrist die Tage ab dem Rechnungsdatum. Der Fälligkeitstag ist der späteste davon. Ein Skonto, etwa 2 Prozent innerhalb von 10 Tagen, steht neben diesem Tag. Jede Rate ist eine ganze Zahl der kleinsten Einheit der Währung, und was nach den früheren übrig bleibt, liegt auf der letzten.
- Eine Rechnung in Euro, deren Firma genau ein Euro-Konto hat, trägt auf dem PDF einen EPC-Code für dieses Konto und den offenen Betrag. Das Konto einer anderen Firma wird nie gedruckt: Eine Firma ohne Euro-Konto oder mit zwei Euro-Konten druckt keinen EPC-Code.
- Eine Zahlung auf eine Rechnung in Fremdwährung braucht den Kurs ihres Tages oder des letzten Tages davor, für den einer eingetragen ist. Gibt es gar keinen, wird die Zahlung abgelehnt, und die Meldung nennt die Währung und den Tag: Der Kurs der Rechnung wird nie an seiner Stelle genommen.
- In Lira nimmt jede Zahlung ihren Anteil an dem, was die Rechnung auf das Kundenkonto gebucht hat. Die Zahlung, die den letzten Cent begleicht, lässt das Konto genau auf null, ohne übrigen Kuruş. Weicht der Kurs des Zahltags von dem der Rechnung ab, wird der Unterschied als Kursgewinn oder Kursverlust gebucht. Was eine Zahlung genommen und gebracht hat, bleibt so, wie es erfasst wurde: Ein später eingetragener Kurs oder eine spätere Zahlung, Rückgabe oder Gutschrift ändert es nicht.
