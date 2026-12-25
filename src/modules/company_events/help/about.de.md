+++
id = "company_events.about"
module = "company_events"
lang = "de"
title = "Veranstaltungen: die Veranstaltungen des Unternehmens, und wer kommt"
screens = ["company_events.list", "company_events.event", "company_events.door", "company_events.types", "company_events.badges", "company_events.badge"]
asks = ["ein Teamtreffen planen", "sagen, dass ich komme", "eine Veranstaltung absagen", "einen Veranstaltungstyp anlegen"]
+++
Eine **Veranstaltung** ist etwas, das das Unternehmen abhält: eine Besprechung, eine Unterweisung, ein gemeinsamer freier Tag. Sie ist für alle, ein Team oder eine Abteilung, und die Leute sagen, ob sie kommen.

## So geht es
1. Öffnen Sie **Veranstaltungen** in der Gruppe **Organisation** und drücken Sie **Neue Veranstaltung**. Geben Sie **Titel**, **Beginn** und **Ende**, **Wo** und **Für** wen an und drücken Sie **Neue Veranstaltung**.
2. Setzen Sie auf dem Bildschirm der Veranstaltung **Ich komme** oder lassen Sie es leer, und drücken Sie **Meine Antwort speichern**. Solange sie offen ist (neu, gebucht oder angekündigt), können Sie Ihre Antwort ändern.
3. Wer sie organisiert hat oder ein Manager drückt **Veranstaltung absagen** und gibt einen **Grund** an: wer kommen wollte, wird benachrichtigt.
4. Die Liste ist ein Board: neu, gebucht, angekündigt, erledigt, abgesagt. Ziehen Sie eine Veranstaltung oder ändern Sie den **Stand** auf der Karte. Wenn sie stattgefunden hat, markieren Sie sie als erledigt.
5. Am Eingang öffnen Sie **Eingang**, lesen den Code auf dem Ticket oder tippen ihn, und drücken **Einchecken**. Der erste Scan checkt die Person ein. Ein zweiter sagt, wann sie schon eingecheckt war. Ein storniertes oder nicht bezahltes Ticket wird abgelehnt.
6. Drücken Sie auf der Veranstaltung, solange sie offen ist, **Sitzung hinzufügen**. Geben Sie einen **Titel**, **Beginn** und **Ende**, einen **Raum**, die **Vortragenden** (ein Name oder mehrere, durch Kommas getrennt), **Lebensläufe** (einen je vortragende Person; eine Zeile, die nur --- ist, trennt zwei), **Fotos** (eine http-Adresse je vortragende Person) und **Stichwörter** an. Wenn das Quiz eines Kurses dazugehört, geben Sie den **Quiz**-Code dieses Kurses an. Ein **Live-Link** ist eine Adresse, die ein Besucher öffnen kann. Solange die Sitzung läuft, sagt die öffentliche Seite, dass sie jetzt live ist, und bettet diese Adresse ein. Von hier wird nichts gesendet. Die öffentliche Seite zeigt dieses Programm, den Lebenslauf und das Foto jeder vortragenden Person und die Stichwörter, und der Quiz-Code verweist auf den Kurs. Nachdem die Sitzung vorbei ist, zeigt die öffentliche Seite die Fragen dieses Kurses, ohne die Antworten, und zählt jede Person einmal.
7. Drücken Sie, solange sie offen ist, **Standtyp hinzufügen** und geben Sie einen Namen, einen **Preis (kleinste Währungseinheit)** und **Wie viele** an. Drücken Sie **Sponsor hinzufügen** und geben Sie einen Namen, eine **Stufe** und, wenn Sie eine haben, eine **Logo**-Adresse an. Die öffentliche Seite zeigt die Sponsoren und die Stände.
8. Unter **Veranstaltungstypen** legen Sie eine Vorlage an: einen Namen, wie viele **Plätze**, Standardtickets, Fragen und Mails. Eine neue Veranstaltung kann diesen Typ wählen und erhält seine Standardtickets, seine Fragen und seine Mails. Jede Mail geht einmal an eine bestätigte Anmeldung: nach der Anmeldung, eine Zahl von Stunden oder Tagen vor der Veranstaltung, oder danach.
9. Drücken Sie, solange die Veranstaltung offen ist, **Frage hinzufügen**. Sie ist Text, eine Auswahl oder mehrere, und wird jeder Anmeldung oder jeder teilnehmenden Person gestellt. Eine Anmeldung speichert die Antworten. **Antworten exportieren** lädt sie herunter.
10. Drücken Sie auf der Veranstaltung **Ausweise**. Jede bestätigte Anmeldung ist ein Ausweis: der Name, das Unternehmen, das Ticket und ein QR des Ticketcodes. **Alle Ausweise drucken** ist eine Seite je Person. Öffnen Sie eine Zeile, schreiben Sie das **Unternehmen**, drücken Sie **Unternehmen schreiben** und dann **Diesen Ausweis drucken**.

## Gut zu wissen
- Eine Veranstaltung für ein Team beantworten seine Mitglieder und seine Leitung; eine für eine Abteilung die Personen, deren Mitarbeiterkarte in ihr ist.
- Jede Veranstaltung steht mit den anderen Terminen des Arbeitsbereichs im Monatskalender.
- Eine Veranstaltung wird nie gelöscht, nur abgesagt.
- Angekündigte Veranstaltungen, die noch nicht zu Ende sind, stehen auf der öffentlichen Seite unter `/events`: Datum, Ort, freie Plätze und ein Link auf die Seite der Veranstaltung.
- Jeder Stand wird einzeln unter `/events/<id>/booths` gebucht. Ein kostenloser ist sofort gebucht. Ein kostenpflichtiger bleibt reserviert, bis die Zahlung durch ist, auf demselben Weg wie ein Ticket. Zwei Buchungen können einen Stand nicht halten.
- Ein Aussteller hat eine Beschreibung, einen Website-Link und einen Stand. Die öffentliche Seite ist `/events/<id>/exhibitors/<sponsor>`, verlinkt von `/events/<id>/exhibitors`.
