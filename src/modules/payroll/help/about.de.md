+++
id = "payroll.about"
module = "payroll"
lang = "de"
title = "Lohnabrechnung: Parameter, Lohnkarten, ein Monat und Lohnzettel"
screens = ["payroll.runs", "payroll.run", "payroll.payslip", "payroll.payslips", "payroll.cards", "payroll.card", "payroll.rates", "payroll.rate", "payroll.settings"]
asks = ["die Lohnabrechnung dieses Monats", "die Lohnparameter dieses Jahres laden", "jemandem eine Gehaltserhöhung geben", "meinen Lohnzettel sehen", "warum ist die Einkommensteuer diesen Monat höher"]
+++
Ein **Abrechnungsmonat** ist die Lohnabrechnung eines Monats: eine Zeile für jede Person mit einer **Lohnkarte**, mit den vom Inhaber angenommenen **Parametern** auf den Cent berechnet. **Lassen Sie dies vor einer echten Abrechnung von Ihrer Steuerberatung prüfen.**

## So geht es
1. Öffnen Sie **Lohnparameter** in der Gruppe **System**. **Parameterdatei laden** schreibt die Parameter eines Jahres (Türkei, 2026, und 2027, soweit veröffentlicht), jeder mit der Adresse, an der er gelesen wurde; eine Sekundärquelle ist markiert. Ein noch nicht veröffentlichter Wert steht mit Namen und ohne Schätzung in einer Liste, und ein Monat, der ihn braucht, wird nicht berechnet. Oder schreiben Sie einen mit **Neuer Parameter**. Noch wird nichts berechnet.
2. Der Inhaber liest sie und drückt **Zeitraum annehmen**: die Monate dieser Tage werden ab jetzt damit berechnet.
3. **Lohnkarten**: **Neue Lohnkarte** gibt einer Person ab einem Tag einen Bruttomonatslohn, mit Essen und Fahrt bar und dem Grad einer Behinderung. Eine Erhöhung ist eine neue Karte ab einem späteren Tag. Eine Karte, die innerhalb eines Monats beginnt, teilt ihn: Die Tage davor werden mit dem Lohn der früheren Karte bezahlt, und der Monat zählt weiter 30 Tage Sozialversicherung. Nur wer am ersten Tag des Monats keine Karte hatte, wird wie eine Neueinstellung nur für die eigenen Tage bezahlt. Essen, Fahrt und Behinderung kommen von der Karte, die am letzten Tag des Monats gilt. Eine spätere Karte ändert nie einen abgeschlossenen Monat.
4. **Lohnabrechnung**: **Neuer Monat**, dann **Berechnen**. Öffnen Sie eine Zeile für jede Zahl, und **Ändern** Sie, was neben dem Lohn bezahlt wird, solange es ein Entwurf ist.
5. **Geprüft**, dann **Monat abschließen**: die Lohnzettel sind endgültig, und die Buchhaltung erfährt es einmal.

## Gut zu wissen
- Berichtigt eine neuere Parameterdatei einen Wert, den Sie angenommen haben, zeigt **Lohnparameter** beide. Öffnen Sie den Parameter und wählen Sie **Wert der Datei übernehmen**: Abgeschlossene Monate behalten den alten, die Tage danach warten auf die Annahme durch den Inhaber.
- Ein Parameter ist eine Zeile mit einem ersten und letzten Tag. Ändert er sich im Monat, zählt jeder Tag mit seiner eigenen.
- Die Einkommensteuer wird auf die bisherige Grundlage des Jahres berechnet; die eigene Einkommen- und Stempelsteuer des Mindestlohns ist befreit. Die Befreiung zählt ab dem Monat, in dem die Person diese Arbeit begann (Eintrittstag der Personalkarte, sonst die erste Lohnkarte), und nicht über eine Unterbrechung.
- Hat ein abgeschlossener Monat zu wenig einbehalten, weil er ab Januar zählte, sagt es **Berechnen**: bei wem, welcher Monat und um wie viel. Der abgeschlossene Monat bleibt; berichtigen Sie ihn mit Ihrer Steuerberatung.
- Wer weniger als den Mindestlohn verdient, ist auf den Mindestlohn versichert: Der Arbeitgeber zahlt beide Anteile auf den Unterschied, und der Person wird nur der Anteil auf ihren Verdienst abgezogen.
- Ein Unternehmen rechnet einen Monat einmal ab. **Monat stornieren** vor dem Abschluss gibt den Monat dieses Unternehmens zurück.
- Jede Person sieht ihre eigenen Lohnzettel unter **Meine Lohnzettel**, sobald der Monat abgeschlossen ist.
- Lohnkarten und Lohnzettel werden 10 Jahre behalten, auch wenn die Person ihre Löschung verlangt.
- Wöchentliche Überstunden werden in der Regel im Monat des Sonntags bezahlt. Tragen Sie bei einem Austritt vor der Berechnung das Ende des letzten Vertrags ein, damit die letzte Woche im Austrittsmonat bezahlt wird. Ein Restbetrag folgt mit der nächsten Abrechnung, auch nach einem ausgelassenen Monat.
- Zeigt die Abrechnung Namen und Montagsdaten, prüfen Sie diese Wochen vor dem Abschluss anhand der alten Lohnzettel. Ergänzen Sie offene Beträge als zusätzliche Zahlung.
