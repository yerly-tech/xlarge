+++
id = "quality.checks"
module = "quality"
lang = "en"
title = "Check points and checklists"
screens = ["quality.points", "quality.point", "quality.templates", "quality.template", "quality.run"]
asks = ["log a temperature check at goods in", "set up a daily checklist", "tick off items on a checklist"]
+++
A check point is a measurement with limits. A checklist has items you can tick in any order.

## How to do it
1. Under **Quality**, open **Check points** and press **New check point**. Enter the name and at least one limit, **Minimum** or **Maximum**. **Unit** is optional.
2. On the point's screen, press **Record a check** and fill in the **Value** and, if needed, **Checked on** and **Note**.
3. Under **Checklists**, press **New checklist**, add items on its screen with **Add an item**, and mark the **Required** ones.
4. To run the checklist, press **Start a run**. For each item press **Tick an item** and fill in its **No.** and, if needed, a **Note**.
5. When every required item is ticked, press **Complete the run**.

## Good to know
- The product decides whether a check passes; a value exactly on a limit passes.
- A failed check opens a nonconformity by itself.
- A check is never changed or deleted. If a point's limits change later, earlier checks keep the limits they were judged by.
- A run takes the items as they were when it started; an item added later is not in it.
- A point or checklist no longer marked **In use** takes no new check or run.
