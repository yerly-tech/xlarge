+++
id = "subcontracting.about"
module = "subcontracting"
lang = "de"
title = "Lohnfertigung: vergebene Arbeit und die Ware zurück"
screens = ["subcontracting.list", "subcontracting.order", "subcontracting.subcontractors"]
asks = ["die Teile zum Lackierer schicken", "was kosten die lackierten Teile", "einen Lohnfertiger erfassen"]
+++
Ein **Lohnfertiger** ist ein Lieferant, der für das Unternehmen Ware aus dessen eigenen Komponenten macht: ein Lackierer, ein Galvaniseur, eine Näherei.

## So geht es
1. Öffnen Sie **Lohnfertiger** in der Gruppe **Kaufmännisch** und **Lohnfertiger erfassen**: einen Lieferanten und was er macht. Er erhält einen eigenen Lagerort, an dem das ihm Gesandte liegt, weiter im Eigentum des Unternehmens.
2. Öffnen Sie **Lohnaufträge** in der Gruppe **Tagesgeschäft** und drücken Sie **Neuer Auftrag**: der **Lohnfertiger**, die **Stückliste**, nach der die Ware gemacht wird, die Menge und die **Gebühr je Stück**.
3. **Komponenten senden**: was die Stückliste für diese Menge braucht, geht vom Lagerplatz an den Ort des Lohnfertigers.
4. Kommt die Ware zurück, **Ware empfangen**: die Komponenten verlassen den Ort des Lohnfertigers, und die Ware kommt auf den Lagerplatz, wert die Kosten der Komponenten plus die Gebühr.

## Gut zu wissen
- Das Senden schreibt eine Bestellung für die Dienstleistung Lohnfertigung. Die Stückkosten der Ware sind die Komponenten plus diese Gebühr. Die Umsatzsteuer steht auf der Rechnung des Lieferanten. Ein Steuerabzug auf dieser Rechnung wird noch nicht gebucht.
- Die Gebühr wird in den Büchern dem Lohnfertiger geschuldet: auf den Wert der Ware (153) gegen die Verbindlichkeiten aus Lieferungen (320).
- Ein Auftrag wird einmal empfangen; ein Entwurf kann storniert werden, ein gesendeter wird empfangen.
- Bei mehreren Unternehmen hat jedes seinen eigenen Ort beim Lohnfertiger; er entsteht beim ersten Senden. Eröffnen Sie vor dem ersten Auftrag ein Lager für das Unternehmen.
- Eine Komponente mit Chargen wird aus der Charge gesendet, die zuerst abläuft und genug hat.
