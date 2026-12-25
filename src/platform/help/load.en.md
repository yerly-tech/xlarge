+++
id = "imports.load"
module = "imports"
lang = "en"
title = "Loading from a spreadsheet"
screens = ["imports.jobs", "imports.new", "imports.paste", "imports.job", "imports.rejected"]
asks = ["import customers from Excel", "bulk upload products from a CSV", "why were some rows rejected on upload"]
+++
Instead of typing customers or products one by one, you can load them from a CSV file, an Excel workbook (`.xlsx`) or rows you paste. Every row passes the checks it would pass if you had typed it.

## How to do it
1. Open **Imports** in the **System** group and press **Load a spreadsheet**; or, if you copied rows, use **Paste rows**.
2. Choose under **What the file holds** what you are loading, and add the file.
3. Press **Check the file**: every row is tried, and the refused ones are listed with the reason.
4. If it looks right, press **Load the rows**; to stop, **Give this up**.

## Good to know
- You can load only what you may make by hand.
- **This load** shows the rows loaded, waiting and refused, and why each was refused.
- Correct the refused rows and load them again; rows already loaded are not written twice.
- A bank statement can be loaded once per company. If you belong to several companies, your load counts for all of them. A file of shared records such as customers loads once per workspace.
- Only people who belong to every company a load writes to can see and continue it. Anyone allowed to load shared records can see those loads. To continue one, you also need access to the source file. Without access, you’ll see a message that the file is gone.
- Tick **Hand back the rows that do not go in, as a file** and choose its language: when the load is over, **Download the rows that did not go in** gives them back with each one's reason, to correct and load again. The file goes after the load, like your own. Only people in the source file’s company can download refused rows, even for shared records.
