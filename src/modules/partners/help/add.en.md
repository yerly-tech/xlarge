+++
id = "partners.add"
module = "partners"
lang = "en"
title = "Adding a partner"
screens = ["partners.list", "partners.form"]
asks = ["how do I add a new customer", "register a supplier company", "import customers from Excel"]
+++
Partners are the workspace's customers and suppliers. Quotes, orders, invoices and samples all point at a partner, so a partner is usually the first thing you record. To add one you need the owner, manager, operator or accountant role; staff can only look.

## How to do it
1. In the menu, under **Commercial**, open **Partners**.
2. Click **Add partner**; the **New partner** form opens.
3. Fill in **Name**. It is required.
4. Choose the **Type**: **Customer**, **Supplier** or **Customer and supplier**.
5. If you already give your customers numbers of your own, type the number into **Code**. Left empty, the next number (such as C-000001) is given.
6. If you wish, fill in **Tax number**, **E-mail**, **Telephone**, **Address**, **District** and **City**. For a person who receives e-invoices, fill in **First name** and **Family name** too.
7. Click **Save**. You are back on the list of partners, with the new one at the top.

## Good to know
- A code is used once in a workspace; a code another partner already has is refused.
- A tax number has ten digits for a company and eleven for a person, with its check digits right. Two partners cannot share one.
- An e-mail address that is not shaped like one is not saved.
- A partner that is only a supplier cannot be given a quote or an invoice, and one that is only a customer cannot be given a purchase order.
- Many partners at once can be loaded from a spreadsheet on the **Imports** screen, under **System**.
