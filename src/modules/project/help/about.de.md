+++
id = "project.about"
module = "project"
lang = "de"
title = "Projekte, Aufgaben und Stunden"
screens = ["project.projects", "project.project", "project.task", "project.line", "project.timesheet"]
asks = ["wie lege ich ein Projekt für einen Kunden an", "wie erfasse ich meine Stunden auf einer Aufgabe", "wie werden die Stunden eines Projekts abgerechnet", "warum kann ich mein Projekt nicht schließen"]
+++
Führungskräfte und der Inhaber können Projekte anlegen, bearbeiten, schließen und wieder öffnen sowie Stunden abrechnen. Beim Anlegen ist der Kunde optional.

## Ein Projekt anlegen
1. Öffnen Sie im Menü unter **Tagesgeschäft** die **Projekte**.
2. Klicken Sie auf **Neues Projekt**. Geben Sie unter **Name** den Projektnamen ein. **Kunde** und **Termin** sind optional.
3. Auf der Seite des Projekts korrigieren Sie einen Wert seiner Karte, indem Sie ihn anklicken: den Verantwortlichen, den **Stundensatz** und die **Dienstleistung**, als die seine Stunden abgerechnet werden.

## Aufgaben auf der Tafel
1. Klicken Sie auf **Aufgabe hinzufügen**, benennen Sie sie und geben Sie sie jemandem, wenn Sie wissen, wer sie erledigt. Die Person erfährt es über ihre Glocke.
2. Die Tafel zeigt **Offen**, **In Arbeit** und **Erledigt** nebeneinander, auf dem Telefon untereinander.
3. Öffnen Sie die Aufgabe und klicken Sie auf **Status**, um sie in eine andere Spalte zu verschieben. Solange eine vorausgesetzte Aufgabe offen ist, können Sie die Aufgabe nicht als **Erledigt** markieren. Bei einer wiederkehrenden Aufgabe entsteht beim Abschluss die nächste, sofern sie noch in den Zeitraum fällt.

## Stunden erfassen
1. Öffnen Sie **Meine Zeiterfassung** und klicken Sie auf **Stunden erfassen**, oder öffnen Sie die Aufgabe und klicken Sie dort auf **Stunden erfassen**.
2. Geben Sie die **Stunden** in Viertelstunden ein (1,5 sind anderthalb Stunden), den **Tag**, wenn es nicht heute war, und eine Zeile zur Arbeit.
3. Sie können pro Tag bis zu 24 Stunden erfassen. Klicken Sie am Tag der Eingabe auf den Eintrag, um ihn zu korrigieren. Führungskräfte und der Inhaber können ihn auch später korrigieren.

## Gut zu wissen
- Das Projekt zeigt erledigte und überfällige Aufgaben sowie geplante und erfasste Stunden je Person.
- **Stunden abrechnen** setzt das Modul **Verkauf** voraus. Für ein hier angelegtes Projekt müssen Sie Aufträge anlegen können. Füllen Sie **Kunde** und **Stundensatz** aus und wählen Sie unter **Dienstleistung** ein Dienstleistungsprodukt. Klicken Sie auf **Stunden abrechnen**, tragen Sie unter **Bis** den letzten Tag ein und bestätigen Sie. Ohne Datum zählen die Stunden bis einschließlich heute.
- Die offenen Stunden bis zum gewählten Tag kommen zu diesem Satz in einen Auftragsentwurf mit einer Zeile je Aufgabe.
- Entstand das Projekt aus einer Dienstleistungsposition im Auftrag, brauchen Sie zusätzlich Schreibzugriff auf das Modul **Rechnungen**. Jeder offene Zeiteintrag bis zum gewählten Tag kommt zum Auftragspreis in eine eigene Zeile des Rechnungsentwurfs.
- Abgerechnete Stunden sind gesperrt. Sie können die Stunden erneut abrechnen, wenn der Auftrag storniert oder der Rechnungsentwurf mit diesen Stunden gelöscht wird.
- Ein Projekt kann nicht geschlossen werden, solange eine Aufgabe **In Arbeit** ist, und ein geschlossenes Projekt nimmt keine neuen Aufgaben oder Stunden an.
