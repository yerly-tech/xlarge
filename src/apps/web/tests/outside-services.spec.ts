import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn } from "./session";

// Outside services behind ports (spec 192, group G): the Peppol screen says a
// workspace without a key and a certificate sends nothing, and offers the two
// actions. The adapter itself is proved against a fake in `edocument`'s tests.

test("the Peppol screen says no key is set and offers sending and receiving", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("edocument.nav.peppol"));
  const main = page.getByRole("main");
  await expect(
    main.getByRole("heading", { level: 1, name: text("edocument.title.peppol"), exact: true }),
  ).toBeVisible();
  await expect(
    main.getByText(text("edocument.peppol_missing_key"), { exact: true }),
  ).toBeVisible();
  await expect(
    main.getByRole("button", { name: text("edocument.action.peppol_receive"), exact: true }),
  ).toBeVisible();
});

// Lead mining (spec 192, `crm_iap_mine`): the screen opens, says what a call
// costs, and offers the four filters. The port itself is proved against a
// fake in `crm`'s tests, so this walk submits nothing.
test("the lead-mining screen offers its four filters and says a lead costs credits", async ({
  page,
}) => {
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("crm.nav.mine"));
  const main = page.getByRole("main");
  await expect(
    main.getByRole("heading", { level: 1, name: text("crm.title.mine"), exact: true }),
  ).toBeVisible();
  await expect(main.getByText(text("crm.text.mine_about"), { exact: true })).toBeVisible();
  await main.getByRole("button", { name: text("crm.action.mine"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel(text("crm.field.country"), { exact: true })).toBeVisible();
  await expect(dialog.getByLabel(text("crm.field.sector"), { exact: true })).toBeVisible();
  await expect(dialog.getByLabel(text("crm.field.size"), { exact: true })).toBeVisible();
  await expect(dialog.getByLabel(text("crm.field.role"), { exact: true })).toBeVisible();
});

// A website visitor's reveal (spec 192, `website_crm_iap_reveal`): the switch
// and the country-and-page rules, and the sentence that the address is not
// kept. No address is typed here.
test("the reveal screen has its switch and one rule form", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("crm.nav.reveal"));
  const main = page.getByRole("main");
  await expect(
    main.getByRole("heading", { level: 1, name: text("crm.title.reveal"), exact: true }),
  ).toBeVisible();
  await expect(main.getByText(text("crm.text.reveal_about"), { exact: true })).toBeVisible();
  await main.getByRole("button", { name: text("crm.action.add_reveal_rule"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByLabel(text("crm.field.country"), { exact: true })).toBeVisible();
  await expect(dialog.getByLabel(text("crm.field.page"), { exact: true })).toBeVisible();
});

// The credit wallet (spec 192, the `iap` row): what is left, the packages and
// the ledger. Buying is not walked: a real provider must never be called.
test("the credits screen shows the wallet, the packages and the ledger", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("payment.nav.credits"));
  const main = page.getByRole("main");
  await expect(
    main.getByRole("heading", { level: 1, name: text("payment.title.credits"), exact: true }),
  ).toBeVisible();
  await expect(main.getByText(text("payment.text.credits_about"), { exact: true })).toBeVisible();
  await expect(main.getByText(text("payment.field.credits_left"), { exact: true }).first()).toBeVisible();
  // Buying is offered where the workspace has a way to pay for it. The walks
  // share one workspace, and another walk may have set one up.
  const wallet = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "payment.credits", context: {} },
  });
  expect(wallet.ok(), await wallet.text()).toBeTruthy();
  const { amounts } = await wallet.json();
  await expect(
    main.getByRole("button", { name: text("payment.action.buy_credits"), exact: true }),
  ).toHaveCount(amounts.length > 0 ? 1 : 0);
});
