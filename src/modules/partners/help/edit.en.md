+++
id = "partners.edit"
module = "partners"
lang = "en"
title = "Correcting and archiving a partner"
screens = ["partners.partner"]
asks = ["change a customer's address", "delete a supplier we no longer use", "who changed this customer's details"]
+++
When a partner's details change, or you no longer work with them, you use the partner's own screen. It has no separate edit button: each detail is corrected on its own by clicking its value.

## How to do it
1. Find the partner on the **Partners** list; you can type its name or code into the search box.
2. Click the row to open **Partner**, where **Fill from the company registry** appears if the registry is configured and the card is active.
3. Click the value you want to correct (for example **Name**, **Address** or **Tax number**), type the new one and save it.
4. If you no longer work with the partner, click **Archive**. The partner leaves the list but stays on the record.
5. To bring it back, tick **Archived** under the list, press **Search this list**, open the partner and click **Restore**.

## Good to know
- The **Code** cannot be changed; documents name the partner by it.
- The address is also kept in parts: street, number, unit, postcode, country and province, and a GLN. Contacts, invoice and delivery addresses, tags and bank accounts belong to the company.
- A tax number follows its country. With no country, or with Türkiye, it is still ten digits for a company or eleven for a person. Another country's number has to match that country's shape. A check against the EU register reads an answer and does not change the partner.
- A partner is never deleted, only archived. Documents written for it stay as they are.
- If someone else changed the same partner while you were editing it, your change is refused; open the screen again and try once more.
- The history at the bottom of the screen shows who did what to the partner and when, and which fields changed.
- When two partners that are one are joined, the older one is kept and fills what it left empty from the other. Its bank accounts speak: if it already has one, the other's accounts stay on the archived partner and the answer names them, so no account becomes one you pay without you seeing it; add the right one to the kept partner yourself. If it has none, the other's accounts move to it. The join is in the kept partner's history.
- Adding a bank account to a partner, or archiving one, waits for a manager's yes under **Approvals**, because it decides where the company's money goes when it pays that supplier. Nobody approves their own. The owner changes who decides under **Approval tiers** in **System**. An assistant or a script cannot do either alone. Both appear in the partner's history.
- People with the staff role do not see the tax number.
- Only the owner can ask for the partner's personal data to be erased, with **Erase personal data**; somebody else decides the request.
