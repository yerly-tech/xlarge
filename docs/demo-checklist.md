# The demo checklist

Use this page to check the public demo at <https://xl.yerly.app> and the first
day it offers. The steps are the same as in [Your first day in
Yerly XL](first-day.md). Every name is invented.

Open a screen from the menu path, or dispatch its address
(**screen:<module>.<screen>**) from the command palette (**Cmd+K** / **Ctrl+K**).
Run every row at 1280 by 800 and at 390 by 844, once in English and once in
Turkish. A row passes only when all the screen checks below hold.

## Screen checks, every row

- No browser console error, no uncaught page error, no unexpected 4xx or 5xx.
- The main content is populated: never blank, never stuck loading.
- No dot-separated translation key, and no undefined, null or NaN, in a
  heading, column, badge, tooltip or notice.
- No page wider than the window at 390 or 1280 pixels; a wide table scrolls
  inside its own box.
- The words switch cleanly between Turkish and English; no word of the other
  language is left behind.
- A saved change is still there after a reload (F5 or Cmd+R).

## The table

| Step | Address | What must be on the screen | What would be a fault |
|---|---|---|---|
| Open the demo with no account | <https://xl.yerly.app> | The heading **One platform for your business**, **Choose your business**, **What is in it today**, the note **No account, no form. 10 minutes to look around; give an e-mail address and it stays open for 60.**, then choose **Any business** and press **Open my business**. After the press: a workspace at its own address, already signed in, with **Your demo: 10 min left**, **Look as** and **End the demo**. | A sign-in form or an account is asked for before the demo; the note names other lifetimes; the button opens an empty page or an error. |
| Sign in | **screen:auth.sign-in** then **screen:auth.sign-in-with-code** | **Sign in** with **E-mail**, **Password**, **Sign in**, **I have a code** and **I forgot my password**. **I have a code** opens **Sign in with a code** with **E-mail**, **Code**, **Sign in**, **Send me a code** and **Sign in with a password**. After signing in: **Today**, the menu, and the account button. | The code screen has no **E-mail** or **Code**; a valid code is refused; **Today** does not open. |
| Put the company's details on its documents | **screen:invoice.identity** | Menu **System > Invoice identity**; title **The workspace on its invoices**; rows **Legal name**, **Tax number**, **Tax office**, **Address**, **City**. Click a value, type, press Enter. After a reload the value is still there. | A row is not clickable; Enter saves nothing; the value is blank after a reload. |
| Add a customer | **screen:partners.list** then **screen:partners.form** | **Partners** with **Add partner**; **New partner** with **Name**, **Type** (**Customer**), **Code**, **Tax number**, **E-mail**, **Telephone**, **Address**, **City**, **Save**. After **Save**: the list with the new row; opening it shows what was typed. | **Add partner** opens nothing; **Save** refuses a plain name; the row is missing after a reload. |
| Add a product | **screen:products.list** then **screen:products.form** | **Products** with **Add product**; **New product** with **SKU**, **Name**, **Unit**, **Barcode**, **Customs code**, **Kind** (**Stocked**), **Save**. The **Unit** picker offers units. After **Save**: the list with the new row and **Stock** at nought. | The **Unit** picker is empty; **Save** does nothing; the product is gone after a reload. |
| Take stock in | **screen:stock.receive** | **Receive stock** with **Product**, **Variant**, **Batch**, **From** (**Suppliers**), **To** (**Warehouse**), **How much**, **Value**, **Reference**, **Receive**. After **Receive**: **Batches**, and **On hand** shows the quantity received. | **From** or **To** has no choice; **Receive** refuses a positive quantity; **On hand** does not move. |
| Sell | **screen:sales.orders** then **screen:sales.order_form**, **screen:sales.order** | **Sales orders** with **New order**; **New sales order** with **Customer**, **Currency**, **Note**, **Save**; the order in **Draft**; **Lines**; **Add a product** with **Product**, **Quantity**, **Discount (%)**, **Unit price**, **VAT**, **Add a product**; then **Confirm**. After **Confirm**: state **Confirmed**, with the lines and totals. | **Save** leaves the form open; the product is not in the picker; **Confirm** leaves the order in **Draft**; a total is NaN. |
| Invoice the sale | **screen:invoice.invoices** then **screen:invoice.invoice** | **Invoices** with **Invoice a sales order**; **Sales order**; **Invoice a sales order**; the draft invoice with the customer, lines and totals; **Issue the invoice**; **Issue the invoice** again. After issue: state **Issued**, a **Number**, and **Download as PDF**. | The confirmed order is not in the picker; **Issue the invoice** does nothing; the **Number** is blank; the PDF button is absent. |
| Collect the money | **screen:invoice.invoice** | On the **Issued** invoice, **Record a payment** with **Paid on**, **Amount**, **How** (**Bank transfer**), **Reference**, **Record a payment**. After it: **Paid**, **Open** at nought, and **Payment** reads **Paid**. | **Open** does not fall; **Payment** stays **Open**; more than **Open** is accepted. |
| See what is owed | **screen:invoice.receivables** | **Receivables** with **Show: Still open** and the columns **Number**, **Customer**, **Due**, **Days overdue**, **Total**, **Withheld**, **Open**, **Currency**, **Payment**. The unpaid invoice is listed with its **Open** amount. | The invoice is missing; **Open** differs from the invoice; a fully paid invoice is still listed. |
| Invite a colleague | **screen:identity.people** then **screen:identity.invite** | **People** with **Invite**; **Invite someone** with **E-mail**, **Name**, **Role** (**Staff**), **Invite**. With mail configured, **Invite** returns to the list. Without mail, copy the one-time code and sign-in address for the new person. The code expires in ten minutes. Open the invited person and choose **Show a fresh code**. After their first sign-in, this option disappears. | The person is **Active** before signing in; the role is not saved; the same address is invited twice. |
| The phone width | Any row above | At 390 by 844, **Menu** opens the drawer, the page does not scroll sideways, a wide table scrolls inside its own box, and every button is whole. | The page is wider than 390; a column or button is cut off; the open drawer covers the screen with no way to close it. |
| Turkish and English | Any row above | **Account menu > Settings > Language** lists the languages; choosing Turkish rereads the screen in Turkish, and choosing English again. Menu, title, labels, buttons, badges and refusals all follow. | An English word remains in Turkish, or a Turkish word in English; a raw key or a broken label appears. |
| Come back later | <https://xl.yerly.app> and the sandbox | A reload in the same tab keeps the same workspace: **Your demo: N min left** is lower and the records are still there. After the clock runs out: **Your demo has closed** and **Open a new demo**. Opening the front page again opens a new demo with none of the old records. | Records vanish on a reload; the timer goes up; the closed demo shows a raw error; old records appear in a new demo. |
