# Your first day in Yerly XL

This page is for the person who runs a small company and has just opened
Yerly XL for the first time. It follows one afternoon: sign in, put the
company's details on its documents, add a customer and a product, take stock
in, sell, invoice, collect the money, see what is still owed, and invite a
colleague. Every name and address below is invented.

Your menu may open in **Simple** mode. If a group named here is not on the
screen, click **Advanced** at the bottom of the menu. On a phone, open the
menu and click **Show all**.

## 1. Sign in

Open the address you were given. On the **Sign in** screen, click
**I have a code**. On **Sign in with a code**, type the **E-mail** address you
gave and the one-time **Code** you were sent, then click **Sign in**. If you
have set a password, type **E-mail** and **Password** on the first screen
instead and click **Sign in**.

**What you should see:** **Today** opens with your workspace's name at the
top of the menu and the account button in the top-right corner.

## 2. Put the company's details on its documents

Open **System > Invoice identity**. The screen is titled **The workspace on
its invoices**. Click **Legal name** and type your company's legal name, then
press Enter. Do the same for **Tax number**, **Tax office**, **Address** and
**City**.

**What you should see:** each value stays on the screen after a reload, and
the next invoice prints it as the seller's details.

## 3. Add a customer

Open **Commercial > Partners** and click **Add partner**. On **New partner**,
enter **Name** and choose **Customer**. For the e-Archive invoice
in step 7 enter a valid company **Tax number**. For an individual
without one, enter **First name** and **Family name**. You can save a
partner without these details, but issuing the invoice will fail.
Click **Save**.

**What you should see:** the **Partners** list opens again, with the new
customer in it. Open the row to check the details you typed.

## 4. Add a product

Open **Commercial > Products** and click **Add product**. On **New product**,
fill in **SKU**, **Name** and **Unit** (try KG), choose **Kind: Stocked**, and add a
**Barcode** or a **Customs code** if you have one. Click **Save**.

**What you should see:** the **Products** list opens again with the new
product. Its **Stock** is nought until you receive some.

## 5. Take stock in

Open **Commercial > Receive stock**. Choose the **Product** you just added.
Set **From** to **Suppliers** and **To** to **Warehouse**. Type the
**Batch** if your supplier gave one, **How much** you received, the **Value**
you paid, and a **Reference** such as the supplier's note. Click **Receive**.

**What you should see:** the **Batches** list opens. Open **Commercial > On
hand** and the quantity you received is there.

## 6. Sell

Open **Commercial > Sales orders** and click **New order**. On **New sales
order**, choose the **Customer** and **Currency** and add a **Note** if you
wish. Click **Save**. The order opens as a **Draft**. Under **Lines**, click
**Add a product**, choose the **Product**, set **Quantity**, **Unit price**
and **VAT**, then click **Add a product**. Check the totals and click
**Confirm**.

**What you should see:** the order's state changes to **Confirmed** and its
lines and totals stay after a reload.

## 7. Invoice the sale

Open **Commercial > Invoices** and click **Invoice a sales order**. Choose
the **Sales order** you just confirmed and click **Invoice a sales order**.
The draft invoice opens with the customer, lines and totals copied from the
order. Click **Issue the invoice** and, if the invoice is in another currency,
type the **Central Bank buying rate**. Click **Issue the invoice** again.

**What you should see:** the invoice's state is **Issued**, it has a
**Number**, and **Download as PDF** is on the screen.

## 8. Collect the money

On the issued invoice, click **Record a payment**. Set **Paid on**, enter the full
**Open** amount, set **How** to **Bank transfer** (or **Cash**,
**Card**, **Cheque** or **Other**), add a **Reference**, and click **Record a
payment**.

**What you should see:** **Paid** holds the amount, **Open** is nought, and
**Payment** reads **Paid**. The payment is listed under the invoice.

## 9. See what is owed

Open **Commercial > Receivables**. **Show** is **Still open** unless you change it.

**What you should see:** the fully paid invoice has left this list. A
partial payment leaves the remaining amount here.

## 10. Invite a colleague

Open **System > People** and click **Invite**. On **Invite someone**, type
**E-mail** and **Name**, choose a **Role** such as **Staff**, and click
**Invite**. No password is set here.

**People** shows **Invited**. With mail configured, the invitation tells
them to choose **I have a code** and **Send me a code**. Without mail,
ask the operator for a code from `xlarge-server admin user code --tenant
acme --email "$address"` in the server container.

## Good to know

- A saved record stays after a reload. If it does not, something is wrong.
- **Account menu > Settings** holds the language, the appearance and the density.
