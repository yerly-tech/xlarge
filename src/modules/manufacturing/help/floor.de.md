+++
id = "manufacturing.floor"
module = "manufacturing"
lang = "de"
title = "Die Fertigung: Läufe, Maschinenzustände, OEE und Ausschuss"
screens = ["manufacturing.floors", "manufacturing.floor", "manufacturing.oee", "manufacturing.pareto", "manufacturing.reasons"]
asks = ["einen Lauf an der Presse starten", "warum stand die Linie", "wie ist unsere OEE diese Woche", "was verwerfen wir am meisten"]
+++
Ein **Lauf** ist die Arbeit eines Auftrags an einem Arbeitsplatz, vom Start bis zum Ende, mit der Zahl guter Stücke und dem Ausschuss nach Grund. Jeder Arbeitsplatz führt ein **Zustandsprotokoll**: läuft, Leerlauf oder Stillstand mit Grund, wie es sich ändert.

## So geht es
1. Öffnen Sie **Fertigung** in der Gruppe **Tagesgeschäft** und einen Arbeitsplatz. Bei aktivierter Ausrüstung wählen Sie Geräte nach Namen aus, die hier noch nicht hinterlegt sind. Ohne Lesezugriff auf das Register geben Sie den Gerätecode ein. Archivierte Geräte sind gekennzeichnet.
2. **Lauf starten** und einen laufenden **Auftrag** mit einem Arbeitsgang an diesem Arbeitsplatz wählen; der Arbeitsplatz läuft ab dann. An einem Arbeitsplatz ist ein Lauf zur Zeit offen.
3. Steht er, **Zustand eintragen**: **Stillstand** mit **Grund** (Störung, Rüsten, kein Material) und wieder **Läuft**, wenn es weitergeht.
4. **Lauf beenden** mit der Zahl **Gut** und dem Ausschuss mit **Ausschussgrund**. Der Auftrag zählt, was seine Läufe gemacht und verworfen haben; beim Abschließen nimmt er diesen Ausschuss, wenn kein anderer eingetragen wird.
5. **OEE** zeigt für einen Zeitraum je Arbeitsplatz die Verfügbarkeit (Laufzeit ÷ geplante Minuten), die Leistung (Gemachtes zu den Minuten je Stück des Auftrags ÷ Laufzeit) und die Qualität (Gut ÷ alles Gemachte) und ihr Produkt.
6. **Stillstand und Ausschuss** listet die Gründe, die die meisten Minuten und Stücke kosten, die größten zuerst, mit dem kumulierten Anteil.

## Gut zu wissen
- Die geplanten Minuten eines Arbeitsplatzes sind seine Minuten am Tag über die Werktage des Zeitraums.
- Das Zustandsprotokoll wird nie geändert oder gelöscht; ein Fehler wird durch einen neuen Eintrag richtiggestellt.
- Jede Firma hat ihre eigenen Gründe. Manager oder Inhaber können unter **System**, **Gründe für Stillstand und Ausschuss** Gründe hinzufügen oder archivieren.
