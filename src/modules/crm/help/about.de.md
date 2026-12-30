+++
id = "crm.about"
module = "crm"
lang = "de"
title = "Leads und die Pipeline"
screens = ["crm.leads", "crm.lead", "crm.pipeline", "crm.stages", "crm.stage", "crm.deals", "crm.deal", "crm.pipelines", "crm.figures"]
asks = ["wie verfolge ich einen möglichen Kunden", "wie bringe ich einen Lead in die nächste Stufe", "was passiert, wenn ein Lead gewonnen ist", "wie ändere ich die Stufen der Pipeline"]
+++
Ein Lead ist ein Verkauf vor dem Angebot: eine Firma oder Person, die kaufen könnte, was sie bringen könnte und wie wahrscheinlich es ist. Leads durchlaufen die Stufen Ihrer Pipeline, bis sie gewonnen oder verloren sind.

## Einen Lead anlegen
1. Öffnen Sie im Menü unter **Kaufmännisch** die **Leads** und klicken Sie auf **Neuer Lead**.
2. Geben Sie einen **Titel** ein. **Firma**, **Ansprechpartner**, **Erwarteter Umsatz**, **Wahrscheinlichkeit %**, **Priorität** und **Empfohlen von** sind optional.
3. Er kommt in die erste Stufe der Pipeline. Öffnen Sie ihn und klicken Sie auf einen Wert seiner Karte, um ihn zu korrigieren.

## Weiterbringen
1. Klicken Sie auf **In eine Stufe verschieben** und wählen Sie die Stufe, in der er jetzt ist.
2. Klicken Sie für einen Anruf, ein Treffen, eine E-Mail, eine Notiz oder eine Aufgabe auf **Aktivität hinzufügen**. Tragen Sie für eine Erinnerung unter **Fällig** ein Datum ein. Ist die Aktivität bei der Prüfung an diesem Tag noch offen, erinnert XL die Person, die beim Anlegen als **Verkäufer** des Leads eingetragen war. Wählen Sie im Lead oder Deal eine offene Aktivität und klicken Sie auf **Erledigt**.
3. Klicken Sie auf **Gewonnen**, wenn er gewonnen ist, oder auf **Verloren** mit einem der Gründe oder eigenen Worten. **Wieder öffnen** stellt ihn in seine Stufe zurück.

## Gewonnen
- Ist bereits ein Kunde zugeordnet, eröffnet **Gewonnen** einen Deal in der Standardpipeline.
- Andernfalls klicken Sie nach dem Gewinn auf **Kunden anlegen**. Als Name dient die Firma, ersatzweise der Ansprechpartner oder der Titel. E-Mail und Telefon werden übernommen. Dann wird der Deal eröffnet.
- Wenn der Arbeitsbereich Angebote erstellen kann, entsteht auch ein Entwurf. Mit dem Modul **Verkauf** verwendet **Angebot erstellen** denselben Entwurf. Die Schaltfläche erscheint nur bei gewonnenen Leads mit Kundenbezug, die nicht in einem anderen Lead aufgegangen sind. Es wird nichts automatisch versandt.
- Die Seite des Kunden zeigt seine Leads.

## Deals
- **Deals** zeigt zunächst aktive Deals. Filtern Sie nach Pipeline oder wählen Sie gewonnene oder verlorene Deals und klicken Sie auf **Zeigen**.
- Nutzen Sie **Deal eröffnen** für einen bestehenden Kunden ohne Lead. Hier können Sie die Pipeline wählen.
- **Gewonnen** schließt den Deal und hält das Datum fest. Für **Verloren** wählen Sie einen Grund. Eine Notiz ist optional. Klicken Sie vor dem Verschieben eines geschlossenen Deals auf **Wieder öffnen**. Er öffnet sich in derselben Stufe.
- Führungskräfte und der Inhaber können unter **Pipelines** auf **Pipeline hinzufügen** klicken. Klicken Sie unter **Pipeline-Stufen** auf **Stufe hinzufügen** und wählen Sie die Pipeline.
- **Deal-Zahlen** zählt die aktiven Deals jeder Stufe und summiert ihre Beträge, und zeigt gewonnene und verlorene getrennt mit ihren eigenen Summen. Beträge stehen in der Währung des Arbeitsbereichs. Die Lead-Zahlen bleiben auf **Pipeline**.
- Führungskräfte und der Inhaber können in einer Stufe **Roboter setzen** wählen. Legen Sie die Wartezeit in Tagen und eine Erinnerung, Aufgabe oder einen Angebotsentwurf fest. Die tägliche Prüfung löst die Aktion einmal aus, solange der aktive Deal in dieser Stufe bleibt. Bei einer späteren Rückkehr ist sie erneut möglich. Kein Angebot wird versandt.

## Gut zu wissen
- **Pipeline** zeigt für jede Stufe, wie viele Leads darin sind, was sie bringen könnten und das nach Wahrscheinlichkeit gewichtet, dann die Gewonnenen und Verlorenen der letzten zwölf Monate und warum Leads verloren gingen.
- Führungskräfte und der Inhaber können unter **Pipeline-Stufen** eine Stufe umbenennen oder archivieren. **Entfernen** erscheint nur, wenn kein Lead oder Deal mehr in der Stufe ist.
