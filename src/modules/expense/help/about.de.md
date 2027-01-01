+++
id = "expense.about"
module = "expense"
lang = "de"
title = "Spesen: Abrechnungen mit Belegen, von einer anderen Person genehmigt und bezahlt"
screens = ["expense.list", "expense.review", "expense.claim", "expense.line", "expense.categories", "expense.category"]
asks = ["mein Taxi und Hotel abrechnen", "warum kann ich meine eigene Abrechnung nicht genehmigen", "lies einen Beleg für mich", "wohin wird eine Ausgabe gebucht"]
+++
Eine Spesenabrechnung ist, was Sie in einem Monat für das Unternehmen aus eigener Tasche bezahlt haben und zurückhaben möchten: jede Ausgabe ein Tag, eine Art, der bezahlte Betrag mit Umsatzsteuer, eine Notiz und der Beleg. Jedes Unternehmen nummeriert seine eigenen, wie MSR-2026-0001, und eine Abrechnung geht vom Entwurf zu „wartet auf Genehmigung", dann zu genehmigt, dann zu bezahlt.

## So geht es
1. Öffnen Sie **Meine Spesen** in der Gruppe **Konto** und drücken Sie **Neue Abrechnung**. Geben Sie **Wofür** und den **Monat** an und drücken Sie **Neue Abrechnung**.
2. Drücken Sie auf dem Bildschirm der Abrechnung **Ausgabe hinzufügen**: **Tag**, **Art**, **Bezahlter Betrag** mit Umsatzsteuer, der Satz der **Umsatzsteuer**, eine **Notiz** und unter **Beleg** das Foto oder PDF. Fügen Sie so viele hinzu, wie es gibt.
3. Hat Ihr Arbeitsbereich einen eigenen Assistenten, laden Sie mit **Beleg lesen** ein Foto hoch. Prüfen Sie die mit **Aus dem Beleg gelesen** markierte Ausgabe. Fehlt das Datum, setzt XL den heutigen Tag ein. Die Umsatzsteuer kann leer bleiben. Beim Bearbeiten entfällt die Markierung.
4. Drücken Sie **Einreichen**. Danach ändern sich ihre Ausgaben nicht mehr, und die Führungskräfte erfahren es.
5. Eine Führungskraft oder der Inhaber öffnet **Spesenabrechnungen** in der Gruppe **Kaufmännisch**, öffnet die Abrechnung und drückt **Genehmigen** oder **Zurückgeben** mit einem **Grund**. Eine zurückgegebene Abrechnung ist wieder ein Entwurf: berichtigen und erneut einreichen.
6. Ist das Geld gezahlt, wählt diese Person **Als bezahlt erfassen** und gibt das Konto an, von dem gezahlt wurde: 100 für die Kasse, 102 für die Bank.

## Gut zu wissen
- Niemand genehmigt die eigene Abrechnung, auch keine Führungskraft und nicht der Inhaber: das tut jemand anderes.
- Genehmigt gehen die Ausgaben jeder Art auf ihr eigenes Konto (770, wenn Inhaber oder Manager in **Spesenarten** nichts anderes festlegen), die Umsatzsteuer auf 191 und was Ihnen geschuldet wird auf 335. Bezahlt wird 335 gegen das Konto ausgeglichen, von dem gezahlt wurde. Die Buchungen erreichen das Journal mit dem nächtlichen Buchungslauf.
- Von hier wird nichts gezahlt: **Als bezahlt erfassen** sagt, dass das Unternehmen per Bank oder bar gezahlt hat.
- Eine Abrechnung wird nie gelöscht, eine bezahlte bleibt, wie sie ist. Die Notiz zu einer Ausgabe gehört Ihnen und geht mit Ihrem Konto, wenn es gelöscht wird.
- Bei einer genehmigten oder bezahlten Abrechnung sehen Inhaber und Manager **An den Kunden weiterberechnen**, bis die Ausgaben einem Auftrag oder einer Rechnung zugeordnet sind. Tragen Sie zuerst je Spesenart unter **Weiterberechnungsprodukt** den Produktcode ein. Es gelten der Nettobetrag und der Umsatzsteuersatz des Produkts. Geben Sie den Kundencode ein. XL fügt die Ausgaben einem bestätigten, noch offenen Auftrag ohne Rechnung hinzu. Geben Sie bei mehreren passenden Aufträgen die Auftragsnummer ein. Ist die Umsatzsteuer falsch, korrigieren Sie sie vor der Rechnungsstellung in der Auftragszeile. Ohne solchen Auftrag entsteht ein Rechnungsentwurf. Eine zweite Weiterberechnung wird abgelehnt.
- Neben dem Genehmigungsdatum steht das Buchungsdatum. Für Aufwand und Vorsteuer gilt das frühere Datum von Monatsende und Genehmigung. Ist der Monat geschlossen, gilt das Genehmigungsdatum.
- Wenn Sie den Entwurf in ein anderes Jahr verschieben, erhält er eine neue Nummer dieses Unternehmens für das gewählte Jahr. Die alte Nummer bleibt reserviert.
