+++
id = "invoice.return"
module = "invoice"
lang = "de"
title = "Eine Rückgabe des Kunden erfassen"
screens = ["invoice.invoice", "invoice.return"]
asks = ["Kunde hat Ware zurückgeschickt", "Retoure zu einer Rechnung buchen", "Rücksendeformular als PDF"]
+++
Schickt ein Kunde einen Teil des Berechneten zurück, erfassen Sie die Rückgabe mit ihrem Beleg auf dieser Rechnung. Eine Rückgabe senkt den offenen Betrag der Rechnung.

## So geht es
1. Öffnen Sie die ausgestellte Kundenrechnung, zu der die Rückgabe gehört, über **Rechnungen** oder **Offene Posten**.
2. Klicken Sie auf **Rückgabe erfassen**.
3. Wählen Sie unter **Beleg** **Rückgaberechnung des Kunden**, **Ausgabenbeleg** oder **Rückgabeformular**. Bei einer Rückgaberechnung tragen Sie deren Nummer unter **Nummer der Rückgaberechnung des Kunden** ein. Geben Sie das **Belegdatum** ein und klicken Sie erneut auf **Rückgabe erfassen**.
4. Klicken Sie auf der Seite der Rückgabe auf **Zurückgegebene Position hinzufügen** und geben Sie die **Nr.** der Position auf der Rechnung und die zurückgekommene **Menge** ein.
5. Einen Ausgabenbeleg oder ein Rückgabeformular holen Sie mit **Als PDF herunterladen**.

## Gut zu wissen
- Von einer Position kann nicht mehr zurückkommen, als berechnet wurde, abzüglich des bereits Zurückgekommenen. Die Seite zeigt je Position **Abgerechnet**, **Zurückgekommen** und **Kann noch zurückkommen**.
- Eine Rückgabe gibt den zurückgegebenen Teil einer Position so zurück, wie er berechnet wurde, einschließlich MwSt. und etwaigem Treuerabatt; eine Position zum Preis von 120.00 mit enthaltener MwSt. gibt also 120.00 zurück.
- Kommt eine Position in Teilen zurück, geben Rückgaben und Preisgutschriften zusammen die MwSt. auf alles bisher Zurückgenommene zurück, einmal gerundet. Zwei gleiche Rückgaben können sich daher um einen Kuruş unterscheiden.
- MwSt. und Einbehalt jeder Rückgabe und jeder Preisgutschrift stimmen für ihren eigenen Nettobetrag, auf einen Kuruş genau, und der Einbehalt ist nie höher als die MwSt. Das gilt auch für den letzten Beleg einer Position. Wird die Steuer auf die Rechnungssumme gerundet, kann eine kleine Differenz bleiben. Sie wird beim Abschluss der Position separat im Journal gebucht.
- Eine Position endet, wenn ihr gesamter Nettobetrag gutgeschrieben oder erstattet wurde oder alle Waren zurückgegeben wurden. Durch eine Anzahlung oder eine ältere Gutschrift kann der Nettobetrag der Rechnung schon vorher null sein. Eine Steuerschuld oder ein Guthaben bleibt bis zum Abschluss der letzten Position bestehen.
- Beim Stornieren einer Rückgabe wird der Betrag für die Waren, die der Kunde wieder hat, erneut offen. Das gilt auch, wenn alle älteren Rückgaben storniert wurden.
- Die Barrundung bleibt bis zum Abschluss der letzten Position bestehen. Dann wird sie auf dem ursprünglichen Konto gesondert ausgebucht. Öffnet ein Storno die Rechnung wieder, gilt die Rundung erneut. Der Rückgabebeleg bleibt unverändert.
- Auch wenn eine Anzahlung den Rechnungsbetrag gedeckt hat, kann nach dem Steuereinbehalt ein Guthaben aus der Rückgabe entstehen. Die Buchhaltung rechnet es zum Rechnungskurs um. Gleicht eine Belastungsanzeige das Guthaben aus, wird die Kursdifferenz auf dem Kundenkonto gebucht.
- Nach einem Storno werden Saldo, MwSt. und Einbehalt anhand der übrigen Rückgaben und Preisgutschriften in ihrer ursprünglichen Reihenfolge neu berechnet. Das gilt auch für Teilrückgaben. Eine mit null erfasste Rückgabe bleibt bei null. Die Differenz erscheint gesondert im Journal, auch wenn der ursprüngliche Monat abgeschlossen ist.
- Rückgaben und Preisgutschriften aus der Zeit vor dieser Regel wurden einzeln gerundet, und Preisgutschriften gaben keinen Einbehalt zurück. Kommt der letzte Teil einer solchen Position zurück, wird der Rest auf dieselbe Weise ausgeglichen, mit dem Hinweis, dass die Buchung eine alte Differenz ausgleicht. Die alten Belege ändern sich nicht.
- Dieselbe Rückgaberechnungsnummer eines Kunden kann nicht zweimal erfasst werden.
- Eine Rückgabe wird nie in der Zukunft datiert.
- Eine Rückgabe wird nie geändert oder gelöscht. Ist sie falsch, storniert der Inhaber oder ein Manager sie mit **Rückgabe stornieren** und einem Grund.
- Übersteigt eine Rückgabe die Schuld des Kunden, steht die Differenz getrennt unter **Was wir Kunden schulden** auf der Seite **Offene Posten**.
- Bei einer Rechnung in Fremdwährung nimmt eine Rückgabe ihren Anteil an dem, was die Rechnung in Lira auf das Kundenkonto gebucht hat. Die Rückgabe, die den letzten Cent begleicht, nimmt den Rest, sodass das Konto genau auf null endet; ein Kuruş Unterschied geht auf die Rücksendungen, und die Umsatzsteuer bleibt ihre eigene Umrechnung.
