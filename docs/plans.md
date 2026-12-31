# Billing and the price list

A workspace on the hosted service pays for each app it uses beyond one free app (spec 146, spec 171). Users are unlimited. A server of one's own has no billing, and nothing here changes it. The thirty-day trial is still spec 145.

## What is free, and what is paid

The core plus one app the workspace picks are free. Each further app has a monthly price. The month's total of ordinary apps stays within the cap. A commercial app (one of the commercial offerings, edition `enterprise` in the catalog) has its own price and sits outside that cap unless the list says otherwise. The two hosted laboratory bundles sit outside the cap and have unlimited users.

| Bundle | Month | Quarter | Year |
| --- | ---: | ---: | ---: |
| Laboratory Standard (`laboratory_standard`) | $199 | $497.50 | $1,791 |
| Laboratory Pro (`laboratory_pro`) | $600 | $1,500 | $5,400 |

Standard includes samples, methods, results, reports, the customer portal, instruments and calibration, e-signature, sales, stock, invoices and projects. Pro adds accreditation and certificates of analysis, the laboratory notebook, quality and quality control, stability, reference standards and audit readiness. Hosted startup moves existing `laboratory_all` subscriptions and their price lines to Pro without changing paid dates or rates.

The trial still names a plan on `workspace_plan` (spec 145): `standart` for 30 days, or `kurumsal` when the kind of business is a laboratory and this build has the commercial apps. That laboratory trial turns on every commercial app this build carries, as well as the apps the visitor chose. Those commercial apps are not on the bill. A café's trial turns none of them on, and naming one is refused. On day 30 the plan becomes `ucretsiz` and one app stays. Those names are how the trial runs. They are not a price. A commercial app this build does not carry is not turned on. `kurumsal` on a community build is standard.

`paid_until` is a day the operator may store. Nothing turns a workspace off when the day passes. That is a later task.

## The price list

Every number is a row in the platform database (`price_list`, `price_line`). A version is `draft`, `published` or `retired`. The company console writes it through the company door:

- `GET /company/v1/prices` — the published version and any draft.
- `POST /company/v1/prices/drafts` — a draft. An agent's key may do this.
- `POST /company/v1/prices/drafts/{version}/publish` — the owner or a Manager. An agent cannot publish.
- `GET` and `POST /company/v1/workspaces/{key}/billing` — the apps, the free app, the period and `paid_until`.
- `GET /company/v1/renewals?days=30` — who renews, from which version to which, and the difference.
- `GET /company/v1/transfers` — waiting bank transfers.
- `POST /company/v1/workspaces/{key}/transfers/{reference}/received` — the owner or a manager marks one received.

`POST /company/v1/workspaces/{key}/plan` answers 410 Gone and names the billing route. A billing write needs an `Idempotency-Key`. The change is in that workspace's audit chain, as `workspace.set_billing`, and in `billing_history`. A list change is in `price_history`.

The source currency is USD. TRY, EUR and USD are fixed amounts on the version, in integer minor units, and are not converted at checkout. The billing country picks the currency: Turkey is TRY, a country in the EU is EUR, and anywhere else is USD. `GET /api/v1/prices` is public and answers the published list in that currency. With nothing published the currency is still chosen and the list is empty. The amounts are exclusive of VAT (spec 145, question 6). The site says so beside each figure.

The quarter is two and a half months of the monthly figure, the year is nine, each rounded up to a whole lira (or dollar, or euro). The public feed follows this rounding. USD laboratory bundles retain cents in quotes and payments. Nothing else changes a price: there is no period percentage and no workspace discount.

A workspace keeps the version it bought until `paid_until`. After that day the published version applies. With no version named, nothing is charged.

On a fresh hosted database (`XLARGE_PLANS=on` and no price list yet) boot publishes version 1, the table in spec 146, proposed by the agent and published by the seed. A list that is already there, draft or published, is left as it is. A server of one's own does not seed one. A development build's browser walk sets `XLARGE_WALK_PRICES` and boot publishes that same opening list without turning plans on, so the site can draw it. A release build ignores the variable. There is no `XLARGE_PRICES` and no price file. `deploy/app` does not run plans.

The month, the cap and the derived periods are one function, so a screen and the door share the rounding.

## Where a workspace's billing is kept

`workspace_billing` is one row per workspace: the apps paid for, the free app, the period, `paid_until`, `price_version`, the billing country and the currency. No row means this server is not billed, which is what a server of one's own shows. The workspace cannot write the list or its own billing. The operator sets billing from the company door. The command line's `entitlement grant` and `entitlement revoke` are refused once a plan row exists. Listing them is not.

An operator-created workspace made while `XLARGE_PLANS=on` starts on `ucretsiz` with the core only. Its kind of business is remembered, and the kind's extra modules are not granted. An eligible sign-up starts a trial (below). A restore grants what a restore grants today, then marks the workspace grandfathered so none of that is turned off.

## What a workspace already uses

The first boot with plans on marks every workspace that has no plan as `ucretsiz` and grandfathered, and copies that row into `workspace_billing`. Every module it already uses stays on. The owner's Modules screen says so. `price_version` is empty, so nothing is charged until the operator names a list. The operator's billing write clears the grandfathering and rewrites the entitlements to the apps, the free app and any bundle. Users are unlimited, so an invitation is not refused for a count of people.

## A server of one's own

Leave `XLARGE_PLANS` unset, or set it to `off`. `XLARGE_FREE_MODULES` is unchanged: unset, every community module is free and the owner switches them; set, only that list is free and the rest is asked for. The two settings are not used together. The server refuses to start if both are set.

With plans on, sign-up does not need a free list. It still needs a domain, the legal pages and `XLARGE_SIGN_UP_TERMS`. Each business gets one trial. A personal email address is welcome. Disposable addresses and domains without MX or an A fallback are refused before a code is sent. A Turkish business supplies a VKN or TCKN with valid check digits. Other businesses supply a tax or VAT number of 4–20 characters. The sign-up row stores the number with the workspace key.

If the number or company email domain has already had a trial, the form explains this before sending a code. The owner can contact the team or continue on `ucretsiz`. Shared mail domains carry neither a trial limit nor the three-workspace company cap. The reservation checks eligibility again in the same transaction that records a trial. Its claim retains a keyed digest of the number and the company domain after deleted sign-ups are swept.

An eligible sign-up starts a trial on plan `standart` for `XLARGE_TRIAL_DAYS` days (30 when unset, empty or 0), or `kurumsal` when the kind of business is a laboratory and this build has the commercial apps. The laboratory's trial turns on every commercial app this build carries, besides those ten. A café cannot start with one. The day it ends is stored with the plan, and the tenant's state is `trial`. The visitor picks at most 10 apps, or a kind whose first 10 arrive ticked. Before the code, the try form shows each ticked app's published month and the month of that set after the cap, from the published list, and names VAT beside the figure. The code request sends the app keys. A price, a currency or a list version sent with it is ignored. The hosted stack sets plans and does not set `XLARGE_SIGN_UP_TERMS`, so sign-up stays closed there until the legal lines are published.

On day 23 and day 28 the owner is mailed once, in the workspace's language, through the ordinary outbox. On the day the trial ends the plan becomes `ucretsiz`, the tenant becomes `active`, and the most-used app (or the one the owner chooses) stays on with what it needs. Every other app is read-only for 90 days — lists and records open, no writes, not from another app either, the takeout works — and is then switched off. What another app reports to it meanwhile, such as an entry for the books, waits and is delivered if the app is opened again in time. Nothing is deleted. During the trial the owner can switch on more apps the plan covers, from the Modules screen.

## Paying (spec 171)

The owner pays a month by card on iyzico's hosted form. The callback's token is not enough: a retrieve of SUCCESS for our conversation id and the exact amount, in whole kuruş, extends `paid_until` by one month, once. The workspace's own audit chain says so once, as `workspace.card_paid` by the machine, with the conversation id and the new `paid_until`, whichever of the callback and the webhook lands first. The entry carries nothing of the card, the token or the keys. It is written beside the actions, not through them, so a workspace closed for writes can still pay. The webhook is checked with `X-IYZ-SIGNATURE-V3`. Keys come from `XLARGE_IYZICO_*` and are never logged. A development build's browser walk sets `XLARGE_WALK_IYZICO` to `fake` and boot serves the in-process fake with stand-in keys; a release build ignores the variable. That walk also sets `XLARGE_TRANSFER_IBAN` and `XLARGE_TRANSFER_HOLDER`. Neither is a setting of the hosted service.

Three months by transfer cost two and a half months; a year costs nine. The ask returns the amount, the IBAN (`XLARGE_TRANSFER_IBAN`), the account holder's name (`XLARGE_TRANSFER_HOLDER`, when it is set), a short reference and that VAT is excluded. After the ask, and for as long as the transfer waits, the subscription screen shows the reference, the IBAN with the account holder's name, the amount and the total with KDV, and tells the owner to write the reference in the description. The IBAN must be a valid one, its shape and modulo-97 check digits; a mistyped setting refuses the ask with `pay.bad_iban`. The request keeps the quoted currency, IBAN and account holder. A change affects only new requests. For older requests without a recorded currency, the screen shows a dash and the console receives a null currency. The request is valid seven days. The operator marking it received in the console is what extends the period, once, in the audit chain.

Before either payment the subscription screen shows, in the same block as the button, what is bought, the period, the total with KDV (the amount asked stays the net), how it is paid, that it does not renew, and that there is no right of withdrawal. Two boxes start unticked and both are required. The server refuses a checkout or a transfer ask without them and stores when and the text version (`2026-11-02`) on the payment. When a mail server is configured, a confirmed payment is mailed to the owner with links to the pre-information form, the distance contract and the cancellation page. No mail server means no mail, and the payment still stands.

Automatic renewal, a card for a quarter or a year, and matching the bank statement are later.

## Not in this task

Turning a workspace off when `paid_until` passes.
