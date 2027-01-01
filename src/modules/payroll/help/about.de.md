+++
id = "payroll.about"
module = "payroll"
lang = "de"
title = "Lohnabrechnung: Parameter, Lohnkarten, ein Monat und Lohnzettel"
screens = ["payroll.runs", "payroll.run", "payroll.payslip", "payroll.payslips", "payroll.cards", "payroll.card", "payroll.rates", "payroll.rate", "payroll.settings"]
asks = ["die Lohnabrechnung dieses Monats", "die Lohnparameter dieses Jahres laden", "jemandem eine Gehaltserhöhung geben", "meinen Lohnzettel sehen", "warum ist die Einkommensteuer diesen Monat höher"]
+++
Inhaber oder Manager rechnen mit den vom Inhaber angenommenen Parametern ab. Wer am Monatsende eine gültige Lohnkarte hat und nicht archiviert ist, wird berücksichtigt. **Lassen Sie dies vor einer echten Abrechnung von Ihrer Steuerberatung prüfen.**

## So geht es
1. Öffnen Sie **Lohnparameter** in der Gruppe **System**. **Parameterdatei laden** schreibt die Parameter eines Jahres (Türkei, 2026, und 2027, soweit veröffentlicht), jeder mit der Adresse, an der er gelesen wurde; eine Sekundärquelle ist markiert. Ein noch nicht veröffentlichter Wert steht mit Namen und ohne Schätzung in einer Liste, und ein Monat, der ihn braucht, wird nicht berechnet. Oder schreiben Sie einen mit **Neuer Parameter**. Noch wird nichts berechnet.
2. Nur der Inhaber kann die **Einstellungen der Lohnabrechnung** ändern und mit **Zeitraum annehmen** die Sätze für diese Tage übernehmen.
3. Öffnen Sie unter **Lohnabrechnung** die **Lohnkarten**. Geben Sie mit **Neue Lohnkarte** den Bruttomonatslohn und den Beginn ein. Legen Sie für eine Erhöhung eine spätere Karte an. Jede Karte zählt für ihre Tage im Monat. Gilt am letzten dieser Tage ein Vertrag, hat der Vertragslohn Vorrang. Ein voller Monat zählt 30 Versicherungstage. Beginnt die erste Karte später, zählen nur die Tage ab diesem Datum. Essensgeld, Fahrtgeld und Grad der Behinderung stammen von der am Monatsende gültigen Karte. Abgeschlossene Monate bleiben unverändert.
4. **Lohnabrechnung**: **Neuer Monat**, dann **Berechnen**. Öffnen Sie eine Zeile für jede Zahl, und **Ändern** Sie, was neben dem Lohn bezahlt wird, solange es ein Entwurf ist.
5. **Geprüft**, dann **Monat abschließen**: die Lohnzettel sind endgültig, und die Buchhaltung erfährt es einmal.

## Gut zu wissen
- Berichtigt eine neuere Parameterdatei einen Wert, den Sie angenommen haben, zeigt **Lohnparameter** beide. Bei einem angenommenen Parameter kann nur der Inhaber **Wert der Datei übernehmen** wählen. Abgeschlossene Monate behalten den alten, die Tage danach warten auf die Annahme durch den Inhaber.
- Jeder Parameter braucht ein Anfangsdatum. Das Enddatum ist freiwillig. Für jeden Tag gilt der jeweilige Tageswert.
- Die Einkommensteuer wird auf die bisherige Grundlage des Jahres berechnet; die eigene Einkommen- und Stempelsteuer des Mindestlohns ist befreit. Die Befreiung zählt ab dem Monat, in dem die Person diese Arbeit begann (Eintrittstag der Personalkarte, sonst die erste Lohnkarte), und nicht über eine Unterbrechung.
- Hat ein abgeschlossener Monat zu wenig einbehalten, weil er ab Januar zählte, sagt es **Berechnen**: bei wem, welcher Monat und um wie viel. Der abgeschlossene Monat bleibt; berichtigen Sie ihn mit Ihrer Steuerberatung.
- Wer weniger als den Mindestlohn verdient, ist auf den Mindestlohn versichert: Der Arbeitgeber zahlt beide Anteile auf den Unterschied, und der Person wird nur der Anteil auf ihren Verdienst abgezogen.
- Ein Unternehmen rechnet einen Monat einmal ab. **Monat stornieren** vor dem Abschluss gibt den Monat dieses Unternehmens zurück.
- Jede Person sieht ihre eigenen Lohnzettel unter **Meine Lohnzettel**, sobald der Monat abgeschlossen ist.
- Lohnkarten und Lohnzettel werden 10 Jahre behalten, auch wenn die Person ihre Löschung verlangt.
- Wöchentliche Überstunden werden in der Regel im Monat des Sonntags bezahlt. Tragen Sie bei einem Austritt vor der Berechnung das Ende des letzten Vertrags ein, damit die letzte Woche im Austrittsmonat bezahlt wird. Ein Restbetrag folgt mit der nächsten Abrechnung, auch nach einem ausgelassenen Monat.
- Zeigt die Abrechnung Namen und Montagsdaten, prüfen Sie diese Wochen vor dem Abschluss anhand der alten Lohnzettel. Ergänzen Sie offene Beträge als zusätzliche Zahlung.
- Beschäftigte bleiben bis einschließlich des Austrittsmonats auf der Abrechnung. Prüfen Sie vor der Freigabe die Namen und Gründe für Ausschlüsse. Fehlen Feiertage für das Jahr, prüfen Sie die Tage für Essens- und Fahrtkostenzuschüsse je Person. Abgerechnet wird bis zum letzten Arbeitstag. Zeiten zwischen Austritt und Wiedereintritt zählen nicht. Eingegebene Essens- und Fahrtage bleiben erhalten. Übersteigen sie die abgerechneten Kalendertage, erscheint ein Hinweis.
