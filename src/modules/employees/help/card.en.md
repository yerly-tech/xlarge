+++
id = "employees.card"
module = "employees"
lang = "en"
title = "Opening an employee's card"
screens = ["employees.list", "employees.form", "employees.card", "employees.positions", "employees.position_form", "employees.org_chart", "employees.settings"]
asks = ["add a new hire", "set who someone reports to", "add a job title that isn't in the list"]
+++
Everybody who works here has a card; laboratory results, calibrations and maintenance work know the person by it. An Owner or a Manager opens cards.

## How to do it
1. In the menu, under **Organisation**, open **Employees** and press **Add employee**.
2. Type the **Name**; if needed fill in **Work phone**, **Position**, **Department** and **Hired**, and press **Save**.
3. Click the person in the list. On the **Employee** screen, set the **Manager** and other details by clicking the value.
4. For a position that is not in the list, press **Add position** under **Positions**, fill in **Code**, **Name** and **Collar**, and save.

## Good to know
- The card shows work details, skills and résumé entries. **Tags** lets you add tags, but the screens do not yet let you assign them or filter employees by tag.
- Nobody can be their own manager, and a reporting line cannot loop back on itself.
- The change history records that the work phone changed, never the number itself.
- A position code is in capitals, unique and never changed. A new workspace comes with ready positions.
- Cards and positions are never deleted.
- The card shows **Reports to them** and who changed what on it, and when. **Org chart** under **Organisation** draws everybody as a tree.
- Where the owner turned it on in **Staff settings**, **Mark as left** asks a second manager first, and the card is archived only when they say yes.
