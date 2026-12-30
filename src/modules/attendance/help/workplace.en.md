+++
id = "attendance.workplace"
module = "attendance"
lang = "en"
title = "Attendance: leave types, the shared device and who is where"
screens = ["attendance.leave_types", "attendance.kiosk", "attendance.presence"]
asks = ["add a leave type", "grant leave with its document", "set up the kiosk badge or PIN", "who is in today"]
+++
**Leave types and allocations**, **Kiosk check-in** and **Who is where today** set attendance up for everybody: what leave a person is granted and why, the shared device people clock in at, and where each person works and who is in now.

## How to do it
1. Under **Account**, open **Leave types** and click **New leave type**. Use a new **Key** (a–z, digits and underscores). Reusing a key changes that type. Enter its name under **Type**. Set **Paid**, **Needs a document**, **Approvals** (one or two), **Least days per request**, **Days a year** and **Order**, then save.
2. In **Leave types and allocations**, **Grant leave** records what one person is granted of one type in one **Year**: the **Person**, the **Kind**, the **Year**, the **Days** or **Hours**, the **Document** that says why (a birth certificate, a marriage paper, a doctor's report) and a **Note**. Saving the same person, kind and year again replaces that grant.
3. To let somebody use the shared device, a manager opens **Kiosk** in the **Daily work** group and presses **Badge and PIN**: choose the **Person**, then a **Badge** barcode, a **PIN**, or both, and save.
4. At the device, open **Kiosk check-in** and press **Check in or out**. Scan or type the **Badge**, or choose the **Person** and type their **PIN**, and fill the **Place** if you want it on the line. With the person out it is a check-in; otherwise it is a check-out. Today's arrivals and departures are listed below with **Person**, **What**, **When** and **Place**, newest first.
5. Managers and the owner open **Who is where** under **Organisation**. Use **Weekly place** for a weekday (**1** is Monday) and **Where they work** for an exception on a specific day.

## Good to know
- Annual, sick, marriage, bereavement, maternity, paternity, breastfeeding, unpaid and compensatory leave are already set up. Annual leave starts with two approvals. You cannot delete a type or change its key. You cannot switch a type off on this screen.
- **Least days per request** and **Days a year** must each be between 0 and 366.
- Anyone who may open attendance can open **Leave types** and the **Kiosk**; adding a type, granting leave, setting a badge or PIN and the **Who is where today** board are for a manager and the owner.
- A badge with no PIN is enough; a badge that has a PIN needs it. An unknown badge, a person with no active badge or a wrong PIN writes nothing and is refused with **That badge or PIN is not one this workspace knows.**; a setting with neither a badge nor a PIN for a person who has none yet is refused with **Give a badge, a PIN, or both.**, and a PIN that is not four to twelve digits with **A PIN is four to twelve digits.**
- A day's **Where they work** overrides the **Weekly place**: **Office**, **Home**, **Elsewhere** or **Off**. **Off** says the person is not expected that day, and a weekly place cannot be **Off**. Another place is refused with **Choose the office, home, elsewhere, or off.**, and a weekday outside 1 to 7 with **Give a weekday from 1 (Monday) to 7 (Sunday).**
- The board counts a person as **In now** while their **Now** is **In** or **On a break**, and as **Absent without notice** only on a working day when they were expected, have no line today, have no line left open yesterday and have no approved leave today. **On leave** is approved leave that covers today.
- A grant is replaced when the same person, kind and year is saved again; its **Document** stays unless a new one is chosen. A year outside 2000 to 2100 is refused with **Give a year such as 2026.**, and a document that is not a file this workspace keeps with **There is no such file.**
- An open night shift carries over from yesterday. **Now** shows **In** or **On a break**. A break longer than eleven hours ends the shift.
