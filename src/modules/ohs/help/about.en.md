+++
id = "ohs.about"
module = "ohs"
lang = "en"
title = "Occupational health and safety: incidents, investigations and risks"
screens = ["ohs.mine", "ohs.incidents", "ohs.incident", "ohs.risks", "ohs.risk", "ohs.readers"]
asks = ["report a near miss", "who can see the injury", "close an incident", "which risks are due for review"]
+++
Anybody who signs in reports an incident — an injury, a near miss or damage — and the business investigates it, writes its causes and puts things right with actions. The risk register keeps the hazards by place or task, scored before and after their controls, and reviewed on a cycle.

## How to do it
1. Open **Report an incident** in the **Daily work** group and press **Report**: what kind, **When**, the **Department** and **Where**, **What happened**, and, if somebody was hurt, **Who was hurt** and **The injury**, with a photo. It is numbered like ISG-2026-0001 and the managers are told.
2. A manager opens it in **Incidents** (the **Quality** group) and presses **Start the investigation**, naming who investigates.
3. During the investigation, the investigator or a manager chooses **Write the causes**. If the **Work orders** module is enabled, they can then use **Add an action** to open a work order for each action. Assigning a person is optional.
4. When every action's work order is closed or cancelled, a manager presses **Close**. **Reopen** brings it back, with a reason.
5. In **Risk register**, a manager or the owner uses **New risk** to rate likelihood and severity from 1 to 5 before and after controls. **Owner** defaults to the person creating the risk and **Review every (months)** to 12. For an active risk, the risk owner or a manager records the review with **Review**. XL adds that interval to the review date to set the next one.

## Good to know
- Who was hurt and how is health data. Only listed readers see it. Only the owner can add or remove people one by one in **Health readers** under **System**. Managers must be listed too. The owner must add themself to see it. Every name added or taken off is kept in the record of changes; the record never holds anybody's injury, only the incident's number.
- While nobody is named, the details can be written and nobody reads them; the incident says so.
- Scores are likelihood times severity. Low is up to 4, medium up to 12 and high above 12. Under **Review**, select **Due within a week** and press **Show**. Overdue risks are included. The risk owner gets one alert per due date when the review is a week or less away.
