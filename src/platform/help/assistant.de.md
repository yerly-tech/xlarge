+++
id = "agents.assistant"
module = "agents"
lang = "de"
title = "Den Assistenten etwas erledigen lassen"
screens = ["agents.assistant", "agents.lendings"]
asks = ["kann die KI Aufgaben für mich erledigen", "wie gebe ich dem KI-Helfer Rechte", "KI-Zugriff wieder entziehen"]
+++
Der **Assistent** erledigt eine Arbeit nach Ihren Worten, etwa "Erstelle ein Angebot für zwei Probenahmen bei Acme Chemie". Er arbeitet nur mit der Befugnis, die Sie ihm leihen, und erscheint, sobald der Inhaber des Arbeitsbereichs ein Modell eingerichtet hat.

## So geht es
1. Öffnen Sie zuerst **Was ich dem Assistenten geliehen habe** in der Gruppe **Konto**, wählen Sie unter **Was der Assistent darf** einen Satz und drücken Sie **Leihen**.
2. Öffnen Sie **Assistent** in der Gruppe **Tagesgeschäft**, schreiben Sie Ihr Anliegen in **Was soll er tun?** und drücken Sie **Fragen**.
3. Jeder Schritt wird aufgelistet; zu einem angelegten Datensatz kommen Sie mit **Öffnen**.
4. Wenn ein Schritt auf Sie wartet, drücken Sie **Ausführen**, um ihn zu prüfen. In der Sprechblase öffnet sich die Karte direkt. Prüfen Sie die Felder, etwa die Angebotsnummer und den Preis einer neuen Position. Mit **Ja, fortfahren** führen Sie den Schritt in Ihrem Namen aus. Mit **Abbrechen** senden Sie nichts. Die Karte zeigt, was gespeichert wird. Ändert sich vorher etwas darauf, etwa ein Preis, wird nichts gespeichert: Die Karte zeigt den neuen Wert, und Sie bestätigen erneut. **Wird entfernt** kennzeichnet ein Feld, das der Schritt leert. Kann Ihnen ein Teil des Schritts nicht angezeigt werden, lässt er sich auf der Karte nicht ausführen.
5. Jede Änderung wartet auf Sie. Nach erfolgreicher Ausführung bereitet der Assistent mit dem Ergebnis den nächsten Schritt vor. Bestätigen Sie jeden Schritt einzeln. Abbrechen oder Schließen der Sprechblase beendet die Anfrage. Ausgeführte Änderungen bleiben bestehen. Prüfen Sie nach einem Verbindungsabbruch den Datensatz vor einer neuen Anfrage.
6. Bei mehreren Unternehmen steht das Unternehmen auf der Karte. Nach einem Wechsel bleibt der Schritt offen. Wechseln Sie zurück, um ihn auszuführen. Ist eine ältere Karte abgelaufen, fragen Sie erneut.
7. Manche Aktionen warten zusätzlich auf die Freigabe einer zweiten Person. Welche das sind, legt der Inhaber unter **Freigabestufen** fest. Ihre Bestätigung ändert dann noch nichts, sondern sendet eine einzige Anfrage an die Person, die entscheidet. Mit **Genehmigung prüfen** sehen Sie die Entscheidung. Der Assistent fährt erst fort, wenn alle Änderungen dieser Gruppe erfolgreich waren. Bei einer Ablehnung hält er an.

## Gut zu wissen
- Der Assistent kann nichts, was Sie nicht könnten; er tut nur, was der geliehene Satz nennt, und nur eine bestimmte Zahl von Aufrufen pro Stunde.
- **Zurücknehmen** beendet eine Leihe jederzeit, und der Assistent hört sofort auf.
- Das Prüfprotokoll führt jede bestätigte Änderung unter Ihrem Namen.
- Eine Automatisierungsregel, die der Assistent schreibt, wartet auf Ihre Freigabe, bevor sie gespeichert wird.
- Der Assistent kann keinen geplanten Auftrag, der bucht, zahlt oder etwas versendet, sofort laufen lassen; das tut ein Mensch.
