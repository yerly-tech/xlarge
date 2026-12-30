+++
id = "uom.add"
module = "uom"
lang = "en"
title = "Adding a unit of measure"
screens = ["uom.list", "uom.form", "uom.unit"]
asks = ["add a new unit like carton or pack", "how does the system convert grams to kilograms", "why can't litres be converted to kilos"]
+++
Units of measure say what a quantity is counted in: kilograms, litres, pieces. A workspace starts with PCS, KG, G, TON, L, ML, M, CM and H. When you need another one, such as a box or µS/cm, you add it.

## How to do it
1. In the menu, under **System**, open **Units**.
2. Click **Add unit**; the **New unit** form opens.
3. Type a **Code** (such as MMOL/L) and give it a **Name** of at most 80 characters.
4. If documents should print it differently from its code, enter a **Symbol** (such as °C). A unit with no symbol prints its code.
5. From the **Measures** list, choose what the unit measures: **Mass**, **Volume**, **Count**, **Concentration** and so on.
6. In **In base units**, type how many of that kind's base unit one of these is: 1000 for TON, 0.001 for G.
7. Click **Save**.

## Good to know
- A code is kept in capitals and used once; kg and KG are the same unit.
- A unit worth 1 is a base unit. Each kind can have only one.
- The number in base units must be more than nought.
- Once saved, only the **Name** and the **Symbol** change; click the value on the unit's screen. The code, the kind and the number in base units stay, because stored quantities were written against them.
- Units of different kinds never convert: litres do not become kilograms. Temperature and acidity units never convert, even to another unit of the same kind.
