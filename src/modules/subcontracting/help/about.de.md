+++
id = "subcontracting.about"
module = "subcontracting"
lang = "de"
title = "Lohnfertigung: vergebene Arbeit und die Ware zurück"
screens = ["subcontracting.list", "subcontracting.order", "subcontracting.subcontractors"]
asks = ["die Teile zum Lackierer schicken", "was kosten die lackierten Teile", "einen Lohnfertiger erfassen"]
+++
Ein Lohnfertiger ist ein Lieferant, der für das Unternehmen Ware aus dessen eigenen Komponenten macht: ein Lackierer, ein Galvaniseur, eine Näherei.

## So geht es
1. Der Inhaber oder ein Manager öffnet unter **Kaufmännisch** die **Lohnfertiger** und wählt **Lohnfertiger erfassen**. Wählen Sie den Lieferanten und geben Sie sein Fachgebiet an. Die versandten Teile bleiben Eigentum Ihres Unternehmens.
2. Öffnen Sie **Lohnaufträge** in der Gruppe **Tagesgeschäft** und drücken Sie **Neuer Auftrag**: der **Lohnfertiger**, die **Stückliste**, nach der die Ware gemacht wird, die Menge und die **Gebühr je Stück**. Wählen Sie unter **Unser Lagerplatz** einen Lagerplatz. Bleibt das Feld leer, gilt der Standardlagerplatz der Firma.
3. **Komponenten senden**: was die Stückliste für diese Menge braucht, geht vom Lagerplatz an den Ort des Lohnfertigers.
4. Kommt die Ware zurück, **Ware empfangen**: die Komponenten verlassen den Ort des Lohnfertigers, und die Ware kommt zum Wert der Komponenten plus Gebühr auf den Lagerplatz.

## Gut zu wissen
- Das Senden schreibt eine Bestellung für die Dienstleistung Lohnfertigung. Die Stückkosten der Ware sind die Komponenten plus diese Gebühr. Die Umsatzsteuer steht auf der Rechnung des Lieferanten. Ein Steuerabzug auf dieser Rechnung wird noch nicht gebucht.
- Die Gebühr wird in den Büchern dem Lohnfertiger geschuldet: auf den Wert der Ware (153) gegen die Verbindlichkeiten aus Lieferungen (320).
- Ein Auftrag wird einmal empfangen; ein Entwurf kann storniert werden, ein gesendeter wird empfangen.
- **Neuer Auftrag** erscheint nur, wenn die Firma einen Lagerplatz hat. Öffnen Sie dazu unter **Kaufmännisch** die **Lagerorte**, klicken Sie auf **Lagerort hinzufügen** und wählen Sie **Lagerplatz**. Eine weitere Firma braucht zuerst ein Lager. Ein Lager lässt sich am Bildschirm nicht anlegen. Jede Firma hat beim Lohnfertiger einen eigenen Lagerort.
- Eine Komponente mit Chargen wird aus der Charge gesendet, die zuerst abläuft und genug hat.
