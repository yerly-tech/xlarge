+++
id = "project.about"
module = "project"
lang = "en"
title = "Projects, tasks and hours"
screens = ["project.projects", "project.project", "project.task", "project.line", "project.timesheet"]
asks = ["how do I start a project for a customer", "how do I log my hours on a task", "how are a project's hours billed", "why can't I close my project"]
+++
Managers and the owner can create, edit, close and reopen projects and bill hours. You can start without a customer.

## Starting a project
1. In the menu, under **Daily work**, open **Projects**.
2. Click **New project**, give it a **Name**, and choose its **Customer** and **Deadline** if it has them.
3. On the project's screen, click a value on its card to correct it: its manager, its **Hourly rate** and the **Service** its hours are billed as.

## Tasks on the board
1. Click **Add task**, name it, and give it to somebody if you know who will do it. They are told on their bell.
2. The board shows **To do**, **Doing** and **Done** side by side; on a phone they are one under another.
3. Open a task and click **State** to move it to another column. You cannot mark it **Done** while a task it depends on is open. Completing a repeating task creates the next one if it is still due within the schedule.

## Logging hours
1. Open **My timesheet** and click **Log hours**, or open the task and click **Log hours** there.
2. Type the **Hours**, in quarters of an hour (1.5 is an hour and a half), the **Day** if it was not today, and a line of what was done.
3. You can log up to 24 hours a day. Click an entry to correct it on the day you entered it. Managers and the owner can also correct it later.

## Good to know
- The project shows completed and overdue tasks and compares planned and logged hours per person.
- **Bill hours** requires **Sales**. For a project you created here, you must be able to create sales orders. Set the **Customer** and **Hourly rate** and choose a service product under **Service**. Click **Bill hours**, enter the last day under **Up to** and confirm. A blank date includes hours through today.
- This creates a draft sales order at that rate for unbilled hours up to the chosen day, one line per task.
- If a sales order service line created the project, you also need write access to **Invoices**. Each unbilled entry through the chosen day goes on a separate draft invoice line at the price on the order.
- Billed hours are locked. If the order is cancelled or the draft invoice containing those hours is deleted, you can bill them again.
- A project cannot be closed while a task is in **Doing**, and a closed project takes no new tasks or hours.
