# Screen map

A one-page guide for a person or agent opening xlarge for the first time to test the product like a real user. Every name, email address, and company below is invented.

To start at the beginning, read [Your first day in Yerly XL](first-day.md). To check the demo against the same steps, use [The demo checklist](demo-checklist.md).

## 1. Starting locally and signing in as each role

Run all commands from the repository root (requires Rust, Node.js 22.12+, `just`, and `surreal` — `just contributor-check` verifies the tools).

1. **Start the local SurrealDB database** (listens on `ws://127.0.0.1:8001`, writes random credentials to `.env`, keeps data in `~/.xlarge-dev`):

```bash
just db
```

2. **Create the `dev` workspace with sample data** (default kind `general`: 10 modules plus sample partners, products, sales orders, stock moves, and invoices; add `--kind manufacturing`, `--kind retail`, or `--kind software` for another kind):

```bash
scripts/dev-env.sh cargo run --quiet --bin xlarge-server -- \
  admin demo-workspace --tenant dev --owner owner@demo.example
```

3. **Create accounts for the other roles** (`just user invite` prints a one-time sign-in code; `just user code` prints a fresh code for the owner; `just user password --tenant dev --email <email>` sets a password from stdin if you prefer password sign-in):

```bash
just user invite --tenant dev --email manager@demo.example  --name "Deniz Kaya"   --role manager
just user invite --tenant dev --email operator@demo.example --name "Mert Demir"   --role operator
just user invite --tenant dev --email staff@demo.example    --name "Selin Arslan" --role staff
just user code   --tenant dev --email owner@demo.example
```

4. **Start the server and web client** in two terminals (`just dev` serves tenant `dev` on port `3001` with `XLARGE_HELPER=on` and `XLARGE_CONNECTOR=on`; add `XLARGE_SCRIPTS=on` to include the Scripts screen; `just web` serves the SolidJS client on `http://127.0.0.1:1420` proxying `/api` to `3001`):

```bash
XLARGE_CODE_TO_LOG=1 just dev
just web
```

5. **Sign in and switch roles**: open `http://127.0.0.1:1420`. Choose **Sign in with a code** (using the code printed in step 3 or in the `just dev` log) or enter email and password. A new account starts in **Simple** menu mode — click **Advanced** at the bottom of the menu (or **Show all** in the phone drawer) to see all menu groups. To test the next role, open the top-right account menu, click **Sign out**, and sign in again. Stop the database when done with `just db stop`.

## 2. The screen map

The web client serves every screen at `/` and opens screens by dispatching their surface address (`screen:<module>.<screen>`) to `/api/v1/action` from the menu or command palette (`Cmd+K` / `Ctrl+K`).

**Role reach in the `general` demo workspace:** `owner` sees all 91 screens (90 when `XLARGE_SCRIPTS` is off); `manager` sees 79 (78 without Scripts); `operator` sees 65 (`accountant`, a fifth role, shares `operator`'s menu); `staff` sees 64 (read-only lists and own screens; write forms refuse submission). In the table below, `all` = owner, manager, operator, staff; `mgr+` = owner, manager; `op+` = owner, manager, operator; `owner` = owner only.

| Menu path | Address | Roles | What a person does here | Action worth trying | What to see afterwards |
|---|---|---|---|---|---|
| Daily work > Today | `screen:shell.dashboard` | all | See pending approvals, requests, and open activities | Click the Approvals link or metric card | Approvals inbox opens with current count |
| Daily work > Overview | `screen:shell.overview` | mgr+ | Review workspace figures for a chosen period | Pick a period and submit the filter form | Period metrics update without errors |
| Daily work > Dashboards | `screen:shell.boards` | all | Browse shipped dashboards and build custom ones | Click a board row or save a custom board | Board opens with its cards; new board stays after reload |
| Daily work > Calendar | `screen:calendar.month` | all | View dated work across the month | Step to next or previous month and click an entry | Month grid updates and record detail opens |
| Daily work > Assistant | `screen:agents.assistant` | all | Ask the built-in assistant a question | Submit a short question in the form | Reply renders (or clean unconfigured-model notice) |
| Daily work > My conversations with the assistant | `screen:agents.conversations` | all | Review past assistant conversations | Click a conversation row (after asking once) | Conversation detail screen opens |
| Daily work > Approvals | `screen:approvals.waiting` | all | Decide pending approval requests | Open an item via the decide button | Decision screen opens; deciding removes it from waiting |
| Daily work > My report requests | `screen:reports.mine` | all | Ask managers for a custom report | Submit a report request with a title and note | New row appears in the table and survives reload |
| Daily work > Report requests | `screen:reports.requests` | mgr+ | Review and fulfil or refuse team report requests | Open a submitted request row and fulfil or refuse it | Status updates on the request and in the requester's list |
| Daily work > Scheduled reports | `screen:reports.schedules` | mgr+ | Manage recurring emailed reports | Create a schedule, open it, then pause it | Schedule appears in list and status changes to paused |
| Daily work > Short links | `screen:links.list` | all | Create short links and inspect open counts | Create a short link with a target URL (op+) | New short link row appears with zero opens |
| Daily work > Ratings | `screen:rating.report` | all | Inspect anonymous scores recorded on records | Open the report and check columns and totals | Summary table renders cleanly (rows or empty state) |
| Daily work > My activities | `screen:activities.mine` | all | Track overdue, today, and planned to-dos | Add a personal activity and open it | Activity appears under its bucket and updates menu badge |
| Daily work > Activity plans | `screen:activities.plans` | all | Define reusable checklists for records | Create a plan named "Onboarding" (op+) and open it | Plan detail opens and stays in list after reload |
| Daily work > Ask for a module | `screen:install.ask` | all | Request a manager to enable an additional module | Submit a request for an inactive module with a note | Request row appears under open requests |
| Daily work > Module requests | `screen:install.open` | mgr+ | Review staff requests to enable modules | Open a pending request row | Request detail opens with approve/decline controls |
| Commercial > Partners | `screen:partners.list` | all | Search, add, and edit customers and suppliers | Click New, create "Nehir Office Ltd" (op+), open it | Partner row appears in list and detail loads after reload |
| Commercial > Quotes | `screen:sales.quotes` | all | Manage customer sales quotes and pipeline metrics | Click New quote (op+), pick a sample customer, save | Quote detail opens and new quote appears in table |
| Commercial > Map | `screen:partners.map` | all | Inspect geocoded partners and tile server URL | Add lat/lon to a partner on Partners, reopen Map | Located count rises and partner row shows coordinates |
| Commercial > Products | `screen:products.list` | all | Manage product catalog and SKUs | Click New, add SKU `TEST-01` "Desk Lamp" (op+) | Product row appears, opens cleanly, stays after reload |
| Commercial > Sales orders | `screen:sales.orders` | all | Create and track confirmed customer orders | Click New order (op+) or open a seeded sample order | Order detail shows lines and status actions |
| Commercial > Subscriptions | `screen:sales.subscriptions` | all | Manage recurring customer billing plans | Create a monthly subscription (op+) and open it | Subscription row opens with activate/order buttons |
| Commercial > Sales performance | `screen:sales.performance` | all | Compare sales targets against invoiced totals | Set a period target (op+) and submit | Target row appears and invoiced comparison updates |
| Commercial > Sales teams | `screen:sales.teams` | all | Review sales teams, leaders, and members | Open the table and check columns and sorting | Table renders teams or clean empty state |
| Commercial > Price rules | `screen:sales.price_rules` | all | Configure customer/product discount or price rules | Add a price rule for a sample product (op+) | New rule appears in list and persists after reload |
| Commercial > Receive stock | `screen:stock.receive` | all | Record incoming stock into a warehouse | Select a product, quantity `5`, and submit (op+) | Confirmation shows; Stock and On hand reflect `+5` |
| Commercial > On hand | `screen:stock.on_hand` | all | Check live balances, stock levels, and expiring lots | Filter or click an expiring lot row | Balances match moves and lot detail opens |
| Commercial > Stock | `screen:stock.list` | all | Browse stock lots and movement history | Search by SKU and click a lot row | Lot detail opens with movement ledger |
| Commercial > Give stock out | `screen:stock.issue` | all | Issue stock out of a warehouse | Issue `1` unit of a stocked product (op+) | Confirmation shows; On hand decreases by `1` |
| Commercial > Stocktake difference | `screen:stock.adjust_form` | all | Request a stock adjustment for approval | Fill product, quantity difference, reason (op+) | Adjustment request is created and enters approvals |
| Commercial > Stock value | `screen:stock.value` | all | Inspect inventory valuation as of a date | Change the filter date and submit | Valuation rows and total refresh without error |
| Commercial > Places | `screen:stock.places` | all | Manage warehouses and bin locations | Add location "North Shelf" (op+) and open it | Place detail opens and appears in location pickers |
| Commercial > Delivery notes | `screen:stock.deliveries` | all | Track outbound shipments for sales orders | Open a delivery note row (or search the list) | Delivery detail opens with dispatch status and lines |
| Commercial > Stocktakes | `screen:stock.counts` | all | Open and reconcile physical stock counts | Open a new stocktake (op+) and click its row | Count screen opens with lines to enter |
| Commercial > Transfers | `screen:stock.transfers` | all | Move stock between warehouse locations | Create a transfer between two places (op+), open it | Transfer document opens and persists after reload |
| Commercial > Pick lists | `screen:stock.pick_batches` | all | Group outbound deliveries into picking batches | Open a pick list row (or inspect empty state) | Pick screen opens cleanly at both 390 and 1280 px |
| Commercial > Carriers | `screen:stock.carriers` | all | Maintain shipping carriers | Save carrier "Atlas Cargo" (op+) | Carrier appears in the list after reload |
| Commercial > Routes | `screen:stock.routes` | all | Set warehouse fulfillment and supply routes | Save a warehouse flow or supply rule (op+) | Updated route configuration displays in the table |
| Commercial > Procurements | `screen:stock.procurements` | all | Review automatic replenishment needs | Open a procurement row (or check empty state) | Procurement detail loads without error |
| Commercial > Purchase orders | `screen:purchase.orders` | all | Order goods from suppliers | Create an order for a sample supplier (op+), open it | Order detail opens with line form and state actions |
| Commercial > Material requests | `screen:purchase.requests` | all | Raise internal purchase requests | Raise a request for a sample product (op+), open it | Request row appears and opens its detail screen |
| Commercial > Requests for quotation | `screen:purchase.rfqs` | all | Collect and compare supplier quotes | Add an RFQ (op+) and click its row | RFQ detail opens and remains after reload |
| Commercial > Supplier scorecard | `screen:purchase.scorecard` | all | Score supplier delivery and quality | Submit an evaluation for a sample supplier (op+) | Evaluation row appears with calculated score |
| Commercial > Returns to suppliers | `screen:purchase.returns` | all | Record goods returned to a supplier | Submit a supplier return (op+) or review list | Return row appears in table and updates stock |
| Commercial > Supplier prices | `screen:purchase.supplier_prices` | all | Record supplier unit prices per product | Set a supplier price for a sample SKU (op+) | Price row appears and stays after reload |
| Commercial > Purchase analysis | `screen:purchase.analysis` | all | Review spending and purchasing breakdown | Open the report and inspect summary table | Analysis metrics and rows render cleanly |
| Commercial > Blanket orders | `screen:purchase.blankets` | all | Manage standing supplier agreements | Add a blanket order (op+) and open its row | Blanket order detail opens and stays after reload |
| Commercial > Invoices | `screen:invoice.invoices` | all | Create, issue, and pay customer invoices | Create a draft invoice (op+) and open its row | Invoice detail opens with line, issue, and PDF actions |
| Commercial > Receivables | `screen:invoice.receivables` | all | Track unpaid customer invoices and credits | Click an unpaid invoice row | Invoice detail opens with payment recording form |
| Commercial > Receivables aging | `screen:invoice.aging` | all | Inspect overdue balances by age bucket | Check bucket columns at 390 and 1280 px | Aging table renders with readable amounts |
| Commercial > Product margins | `screen:invoice.margins` | all | Compare product revenue against cost | Inspect margin columns and totals | Margin report renders cleanly (no NaN or floats) |
| System > Units | `screen:uom.list` | all | Manage units of measure and conversions | Click New, add unit `BOX` (op+), open it | Unit appears in list and opens detail screen |
| System > Tax rates | `screen:tax.list` | all | Maintain VAT/tax rates | Click New, add a tax rate (mgr+), open it | Rate row appears and edits persist after reload |
| System > Currencies | `screen:currency.list` | all | Enable currencies and manage exchange rates | Open `USD` or `EUR` and add a rate (mgr+) | Rate table updates and persists after reload |
| System > Central Bank rates | `screen:currency.central_bank` | mgr+ | Configure exchange-rate feed and trigger fetch | Save source settings (mgr+) | Settings update cleanly without error |
| System > Country | `screen:country.package` | all | View or choose the workspace country package | Check current package (or choose `tr` as mgr+) | Active country package status displays clearly |
| System > Module notes | `screen:module_notes.list` | owner | Write owner notes shown on module screens | Write a note for `partners`, open it | Note appears in list and on the target module |
| System > Number series | `screen:series.list` | owner | Configure document numbering prefixes/sequences | Open a series row and inspect/update prefix | Updated prefix shows on the series detail |
| System > Words on documents | `screen:branding.words` | all | Customise quote/invoice footers by language | Save footer text for `en` (mgr+) and reopen row | Saved wording persists after reload |
| System > Imports | `screen:imports.jobs` | all | Bulk-import spreadsheets or pasted rows | Open Paste import, preview a valid CSV row (op+) | Import job detail opens with commit/cancel buttons |
| System > Audit log | `screen:audit.log` | mgr+ | Inspect tamper-evident log of workspace changes | Search or page through recent entries | Recent actions from your test run appear with actor |
| System > Invoice identity | `screen:invoice.identity` | all | Set legal name, tax ID, and invoice address | Edit the legal name inline (mgr+) and reload | Updated identity remains saved after reload |
| System > Withholding codes | `screen:invoice.withholding` | all | View configured tax withholding codes | Search or review the withholding table | Code list renders cleanly in both languages |
| System > Fiscal positions | `screen:invoice.fiscal_positions` | all | Map taxes for exempt or foreign partners | Add a fiscal position (mgr+) and open it | Detail opens with tax-mapping form |
| System > Tax policy | `screen:invoice.tax_policy` | all | Set workspace tax calculation rules | Save the tax policy form (mgr+) | Updated policy displays and stays after reload |
| System > Approval tiers | `screen:approvals.tiers` | mgr+ | Define amount thresholds requiring approval | Add a tier (owner), then open its row | Tier appears in table and opens remove option |
| System > Delegations | `screen:approvals.delegations` | all | Lend approval authority for a date range | Lend approval authority to Deniz Kaya (op+) | Active delegation row appears and can be ended |
| System > Own fields | `screen:fields.list` | mgr+ | Add custom fields to module records | Define a text field on `partner` (owner), open it | Field appears in list and on partner forms |
| System > Rule tables | `screen:rules.list` | mgr+ | Build decision tables used by fields and tiers | Add a rule table (owner), open it, add a row | Table detail lets you test inputs via Try form |
| System > Scripts | `screen:scripts.list` | mgr+ | Write workspace scripts (`XLARGE_SCRIPTS=on`) | Create a script (owner) and open its row | Script detail shows approve, run, and version history |
| System > Subscription | `screen:workspace.subscription` | mgr+ | Review plan, billing period, and active lines | Inspect plan summary and active modules | Clean self-hosted or plan status without errors |
| System > Group | `screen:workspace.group` | owner | Link multiple owned workspaces for group figures | Create a group name (or inspect existing group) | Group detail and Group figures button appear |
| System > Modules | `screen:workspace.modules` | mgr+ | Switch modules, kinds, bundles, and menu mode | Open an inactive module row, switch it on (owner) | Module turns on and its screens enter the menu |
| System > Letterhead | `screen:platform.branding` | all | Upload workspace logo for printed reports | Upload a small PNG file (op+) | Returns to Today and logo appears in top-left rail |
| System > People | `screen:identity.people` | op+ | List users, seats, roles, and invitations | Click Invite (mgr+), add `test@demo.example`, open | New user appears in list and detail opens |
| System > Erasing personal data | `screen:erasure.page` | mgr+ | Manage erasure requests and retention periods | Update retention years (owner) | Saved retention period stays after reload |
| System > Webhooks | `screen:webhooks.endpoints` | owner | Register outbound webhook endpoints | Add an HTTPS endpoint URL and open its row | Endpoint detail opens with delivery log and remove |
| System > API keys | `screen:apikeys.keys` | owner | Create and revoke programmatic API keys | Create a key named "CI test", then revoke it | Secret displays once; revoked key marks inactive |
| System > Assistant's model | `screen:agents.model` | owner | Configure the LLM endpoint and consent | Inspect model status and consent controls | Clean status display with no raw error |
| System > Assistant's instructions | `screen:agents.instructions` | owner | Set workspace-wide assistant instructions | Save a short instruction and reload | Saved instruction persists in the form |
| System > Agents outside | `screen:agents.connector` | owner | Toggle external MCP connector (`XLARGE_CONNECTOR=on`) | Toggle `open` or switch level `masked`/`full` | Setting saves inline and stays after reload |
| System > Single sign-on | `screen:identity.single-sign-on` | owner | Configure OIDC single sign-on provider | Review form fields and validation on empty submit | Inline field errors appear in current language |
| System > Directory sign-in | `screen:identity.ldap` | owner | Configure LDAP directory sign-in and groups | Review form fields and validation on empty submit | Inline field errors appear in current language |
| System > Sent mail | `screen:mail.list` | mgr+ | Inspect outgoing mail queue and reply-to address | Save a reply-to address or open a mail row | Reply-to persists; mail detail shows retry/edit |
| System > Mail server | `screen:mail.server` | owner | Configure SMTP relay settings | Review SMTP fields and validation | Form validates cleanly without server error |
| System > Takeout | `screen:workspace.takeouts` | owner | Request and download full workspace backups | Click Request takeout and open the new row | Takeout job appears and opens detail with download |
| Account > What the assistant remembers | `screen:agents.memory` | all | View and edit personal assistant memory items | Add a memory note, reload, then forget it | Note stays across reload and disappears on forget |
| Account > Programs I connected | `screen:agents.connectors` | all | Review external apps authorized for your account | Open the list (needs `XLARGE_CONNECTOR=on`) | Connected apps list or clean empty state renders |
| Account > What I lent the assistant | `screen:agents.lendings` | all | Grant or revoke scoped assistant permissions | Lend a read scope, reload, then take it back | Lending appears in table and clears when revoked |
| Account > My account | `screen:auth.account` | all | Manage sessions, 2FA, passkeys, and view-only mode | Toggle view-only mode on, then back off | View-only banner appears, hides write screens, clears |
| Account > Password | `screen:auth.password` | all | Change your own password | Submit mismatched passwords to check validation | Inline error appears; matching valid passwords save |

**Beyond the `general` demo workspace:** the full community build declares 287 menu entries across 64 modules (47 platform + 231 workspace-role module screens + 9 external customer/subcontractor portal screens). Turn on any of the other 54 modules in **System > Modules** (`screen:workspace.modules`) or create a workspace with `--kind <kind>` to add their screens to the menu.

## 3. How to judge a screen

Every screen passes only when all five checks hold:

1. **Opens without an error:** zero browser console errors, zero uncaught page errors, zero unexpected HTTP `4xx`/`5xx` responses, and the main content area is populated (never blank or stuck loading).
2. **No raw message key:** no dot-separated translation codes (such as `sales.nav.quotes` or `shell.title.dashboard`) and no `undefined`, `null`, or `NaN` values anywhere in headings, columns, badges, tooltips, or notices.
3. **No overflow at 390 and 1280 pixels:** test both mobile (`390x844`, menu drawer) and desktop (`1280x800`, docked rail + panel). Confirm `document.documentElement.scrollWidth <= window.innerWidth`, no clipped buttons, and wide tables scroll inside their own container rather than widening the page.
4. **Works in Turkish and English:** switch language in **Account menu > Settings** (or the corner Settings button on the sign-in screen). Confirm menu entries, page title, form labels, status badges, and validation errors switch cleanly with no leftover words from the other language.
5. **The result stays after a reload:** after creating, editing, or toggling a record, reload the page (`F5` / `Cmd+R`), navigate back to the screen, and confirm the saved change is still there from the database. For an automated read-only sweep across every enabled menu entry at phone and laptop widths, run `just sweep`.
