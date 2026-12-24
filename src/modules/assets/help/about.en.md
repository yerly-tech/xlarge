+++
id = "assets.about"
module = "assets"
lang = "en"
title = "Fixed assets: the register, custody and depreciation"
screens = ["assets.list", "assets.asset", "assets.categories", "assets.category"]
asks = ["add a laptop as an asset", "who has the projector", "how much is this machine worth now", "post this month's depreciation"]
+++
A **fixed asset** is something the business owns and uses for years: a machine, a vehicle, furniture, a computer. Each has a code, a category, the day it was acquired, what it cost, what it will be worth at the end (its salvage value) and its useful life in months.

## How to do it
1. Open **Fixed assets** in the **Commercial** group and press **New asset**. Give its **Code**, **Name**, **Category**, **Acquired on**, **Cost**, **Salvage value** and **Useful life (months)**, and press **New asset**.
2. On the asset's screen, **Hand over** gives it to a member of staff from a day; whoever held it gives it back that day. **Take back** ends the custody. **Who held it** lists everybody, from when until when.
3. **Send for repair** and **Back in use** mark it in repair and back. **Retire** takes it out of use on a day.
4. **Depreciation plan** shows it month by month: what each month takes off, what has been taken so far and what it is worth then, and which months are in the books.

## Good to know
- The plan is straight-line: what it cost less its salvage value, divided by its life, rounded to the smallest unit of the workspace's currency, from the month after it was acquired; the last month takes what is left, so the months add up exactly.
- Every night the month just ended is told to the books, once per asset and month: its category's expense account (770 unless the owner says otherwise) against its accumulated depreciation (257). A manager can post a month by name with **Post a month's depreciation** in **Asset categories**.
- Retired, an asset is depreciated no more from the month it was retired in. Once a month of it is in the books, its cost, salvage value, life, day and category no longer change; its name and note still do.
- A code is one of a code however it is written: DB-001 and db-001 are the same asset.
