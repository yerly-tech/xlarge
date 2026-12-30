+++
id = "stats.studies"
module = "stats"
lang = "de"
title = "Messsystemanalyse, Fähigkeit und Versuche"
screens = ["stats.studies", "stats.msa", "stats.capabilities", "stats.capability", "stats.experiments", "stats.experiment"]
asks = ["eine Messsystemanalyse öffnen", "einen Fähigkeitsindex lesen", "die Effekte eines Faktoriells lesen"]
+++
Eine **Messsystemanalyse** misst dieselben Teile, von denselben Prüfern, mehr als einmal. Eine **Fähigkeitsstudie** vergleicht ein Merkmal mit seinen Grenzen. Ein **Versuch** ist ein volles Faktoriell: jede Kombination der Faktoren, gleich oft.

## So geht es
1. Wählen Sie unter **Messsystemanalysen** die Schaltfläche **Studie öffnen**. Geben Sie **Name** und **Merkmal** ein. Schreiben Sie je Zeile Prüfer, Teil, Wiederholung und Wert, etwa A, 1, 1, 0.29. Verwenden Sie für jeden Prüfer und jedes Teil dieselben Wiederholungen.
2. Öffnen Sie die Studie. Für **%GRR** gilt unter 10 als annehmbar, 10 bis 30 als bedingt annehmbar und über 30 als nicht annehmbar. **Unterschiedbare Kategorien** ist eine eigene Anzahl.
3. Klicken Sie unter **Prozessfähigkeit** auf **Fähigkeitsstudie öffnen**. Geben Sie Name, Merkmal, mindestens eine Grenze und je Zeile einen Messwert ein. Öffnen Sie die Studie für Cpk, Ppk und das Histogramm. Cp und Pp brauchen beide Grenzen.
4. Klicken Sie unter **Faktorielle Versuche** auf **Versuch öffnen**. Geben Sie einen Namen und die Faktoren ein, etwa A, B, C. Schreiben Sie je Zeile die Antwort und dann jede Faktorstufe (-1 oder 1), durch Kommas getrennt. Öffnen Sie den Versuch für Mittelwert und Effekte.

## Gut zu wissen
- Die Zahlen werden berechnet, wenn Sie die Studie öffnen. Sie werden nicht gespeichert.
- Die Läufe eines Versuchs werden einmal geordnet, beim Öffnen, und diese Ordnung bleibt.
- Ein Faktoriell hier ist ein volles 2^k, von zwei Faktoren bis sechs. Eine fehlende Kombination wird abgelehnt.
