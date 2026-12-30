+++
id = "equipment.maintenance"
module = "equipment"
lang = "de"
title = "Wartung anfordern und Routinearbeiten planen"
screens = ["equipment.requests", "equipment.request_form", "equipment.move_request", "equipment.plans", "equipment.plan_form", "equipment.faults", "equipment.fault_form"]
asks = ["Gerät defekt, Reparatur melden", "regelmäßige Wartung alle 6 Monate einplanen", "Reparaturauftrag als erledigt schließen"]
+++
Eine Reparatur oder routinemäßige Wartung eines Geräts wird als Wartungsarbeit geführt. Für Routinearbeit gibt es einen Plan, der die Arbeit selbst eröffnet, wenn sie fällig wird.

## So geht es
1. Öffnen Sie im Menü unter **Tagesgeschäft** den Eintrag **Wartungsarbeiten** und klicken Sie auf **Arbeit anfordern**.
2. Wählen Sie das **Gerät** und tragen Sie einen **Titel** ein. Bei Bedarf füllen Sie **Beschreibung**, **Art**, **Priorität** und **Zugewiesen an** aus und klicken auf **Speichern**.
3. Beim Beginnen, Abschließen oder Aufgeben klicken Sie auf **Starten, abschließen oder abbrechen**, wählen **Arbeit** und **Verschieben nach** und klicken auf **Speichern**.
4. Für Routinearbeit öffnen Sie **Wartungspläne** und klicken auf **Plan hinzufügen**.
5. Tragen Sie **Gerät**, **Titel**, **Alle (Tage)** und **Nächste Fälligkeit** ein und klicken Sie auf **Speichern**. Geben Sie den Abstand in Tagen an. Kalendermonate sind nicht wählbar.

## Gut zu wissen
- Eine Arbeit geht von Neu über In Bearbeitung zu Erledigt; abbrechen lässt sie sich, solange sie Neu oder In Bearbeitung ist. Erledigte oder abgebrochene Arbeit wird nicht wieder geöffnet.
- Beginn- und Erledigt-Tag werden nicht eingetippt; der Tag jedes Schritts wird selbst eingetragen.
- Stündlich eröffnet das Produkt für jeden fälligen Plan eine **Routine**-Arbeit, für denselben Fälligkeitstag nie zweimal.
- Ist die Arbeit eines Plans erledigt, zählt die nächste Fälligkeit ab dem Tag der Erledigung. Abgebrochene Arbeit schiebt den Plan nicht weiter.
- Wartungsarbeiten und Pläne werden nie gelöscht.
- Um einen Defekt zu melden, öffnen Sie **Störungen** und klicken auf **Störung melden**.
- Pläne ändern oder anhalten, Teams verwalten, Geräte einer Person zuweisen und verbrauchte Teile erfassen ist hier noch nicht möglich.
