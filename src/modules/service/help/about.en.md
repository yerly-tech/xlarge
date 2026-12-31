+++
id = "service.about"
module = "service"
lang = "en"
title = "Service jobs at a customer's site"
screens = ["service.jobs", "service.job", "service.days", "service.today"]
asks = ["how do I plan a service visit", "how does a technician complete a job", "where do the parts of a job come from", "how is a service job invoiced"]
+++
A service job records a visit to a customer, the technician, parts used and hours worked.

## Planning a job
1. The owner or a manager opens **Service jobs** under **Commercial** and clicks **Plan a job**.
2. Fill in **Customer**, **Planned for** and **What is to be done**. You can choose a **Technician** now. After saving, check **Site** and **Parts from** on the job. They start with the customer's address and the first stock shelf of the job's company.
3. The assigned technician gets a notification. While the job is open, the technician can use **Reschedule** to enter a new **Time** on the same day, such as 16:30. A change of day or technician needs the owner or a manager. If the technician changes, both the previous and the new technician are notified. XL skips the person making the change.

## Doing the job
1. The technician opens **My jobs today** under **Daily work**, opens the job and clicks **Start**.
2. Under **Add a part**, enter the product code and quantity. Fill in **Unit price** and the sales VAT code under **VAT rate**, or leave either blank to use its list value. Both values are needed even under warranty. For warranty work, untick **Charged to the customer**.
3. Click **Add labour**. Enter the work done, hours in quarter-hour steps, hourly rate and **VAT rate**.
4. **Complete** with a note of what was done. The parts leave the job's place in stock, a technician's van say, and the job is finished for good.

## Good to know
- If the selected shelf lacks a part, the job cannot be completed. XL puts back any parts already taken from stock in that attempt.
- The books are told what each part cost: a charged one as the cost of what was sold, one under warranty as the business's own expense.
- After completion, the owner and managers see **Make the invoice** only if the **Invoices** module is enabled and there are chargeable lines. Confirm to create one draft for those lines.
- **Technicians' days** shows each technician's open jobs for the coming week.
