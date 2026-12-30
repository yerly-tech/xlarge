+++
id = "uom.add"
module = "uom"
lang = "de"
title = "Eine Maßeinheit hinzufügen"
screens = ["uom.list", "uom.form", "uom.unit"]
asks = ["Neue Mengeneinheit wie Karton anlegen", "Umrechnung zwischen Gramm und Kilogramm einstellen", "Warum lassen sich Liter nicht in Kilo umrechnen?"]
+++
Maßeinheiten sagen, worin eine Menge gezählt wird: Kilogramm, Liter, Stück. Ein Arbeitsbereich beginnt mit PCS, KG, G, TON, L, ML, M, CM und H. Brauchen Sie eine weitere, etwa eine Kiste oder µS/cm, fügen Sie sie hinzu.

## So geht es
1. Öffnen Sie im Menü unter **System** den Eintrag **Einheiten**.
2. Klicken Sie auf **Einheit hinzufügen**; das Formular **Neue Einheit** öffnet sich.
3. Geben Sie einen **Code** ein (etwa MMOL/L) und füllen Sie **Name** mit höchstens 80 Zeichen aus.
4. Soll die Einheit auf Belegen anders als ihr Code erscheinen, tragen Sie ein **Symbol** ein (etwa °C). Ohne Symbol wird der Code gedruckt.
5. Wählen Sie unter **Misst**, was die Einheit misst: **Masse**, **Volumen**, **Anzahl**, **Konzentration** und so weiter.
6. Tragen Sie unter **In Basiseinheiten** ein, wie viele Basiseinheiten dieser Art eine solche Einheit ist: 1000 für TON, 0.001 für G.
7. Klicken Sie auf **Speichern**.

## Gut zu wissen
- Ein Code wird in Großbuchstaben gespeichert und kommt nur einmal vor; kg und KG sind dieselbe Einheit.
- Eine Einheit mit dem Wert 1 ist eine Basiseinheit. Pro Art ist nur eine erlaubt.
- Der Wert in Basiseinheiten muss größer als null sein.
- Nach dem Speichern ändern sich nur **Name** und **Symbol**; klicken Sie auf der Seite der Einheit auf den Wert. Code, Art und Wert in Basiseinheiten bleiben, weil gespeicherte Mengen danach geschrieben wurden.
- Einheiten verschiedener Arten lassen sich nicht umrechnen: Liter werden nicht zu Kilogramm. Temperatur- und Säureeinheiten lassen sich auch nicht in eine Einheit derselben Art umrechnen.
