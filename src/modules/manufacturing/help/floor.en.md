+++
id = "manufacturing.floor"
module = "manufacturing"
lang = "en"
title = "The shop floor: runs, machine states, OEE and scrap"
screens = ["manufacturing.floors", "manufacturing.floor", "manufacturing.oee", "manufacturing.pareto", "manufacturing.reasons"]
asks = ["start a run on the press", "why did the line stop", "what is our OEE this week", "what do we scrap most"]
+++
A **run** is an order's work on a work centre, from the moment it starts to the moment it stops, with how many good units it made and what it scrapped, by reason. Each work centre keeps a **state log**: running, idle, or down with a reason, as it changes.

## How to do it
1. Open **Shop floor** in the **Daily work** group and open a work centre. With Equipment enabled, choose equipment by name from items not yet kept here. If you cannot read the register, enter the equipment code. Archived items are marked.
2. **Start a run** and choose an **Order** in progress that uses this centre. The centre is running from then. A centre has one run open at a time.
3. If it stops, **Write the state**: **Down** with its **Reason** (a breakdown, a set-up, no material), and **Running** again when it goes on.
4. **Stop the run** with the **Good** count, and what was scrapped with **Why scrapped**. The order counts what its runs made and scrapped; completing it takes that scrap unless another is typed.
5. **OEE** shows, for a period, each work centre's availability (running ÷ planned minutes), performance (what was made at the order's minutes a unit ÷ running minutes) and quality (good ÷ all made), and their product.
6. **Down time and scrap** lists the reasons that cost the most minutes and the most units, largest first, with the running share.

## Good to know
- A centre's planned minutes are its minutes a day over the period's weekdays.
- The state log is never changed or deleted; a mistake is put right by writing the state again.
- Each company has its own reasons. A manager or the owner can add or archive reasons under **System**, **Down time and scrap reasons**.
