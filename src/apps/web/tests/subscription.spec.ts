import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn } from "./session";

// The hosted subscription screen (spec 171): a month by card, a quarter and
// a year by transfer. Walked at a phone's width and a laptop's.

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`the owner opens the subscription screen (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await signIn(page);
    const text = await labels(page);
    await openEntry(page, text("workspace.nav.subscription"));
    await expect(
      page.getByRole("heading", { name: text("workspace.title.subscription") }).first(),
    ).toBeVisible();
    const pay = text("pay.action.confirm_card");
    const transfer = text("pay.action.confirm_transfer");
    const pre = text("pay.field.pre_information");
    const contract = text("pay.field.distance_contract");
    const withdrawal = text("pay.field.no_withdrawal");
    await expect(page.getByText("Cayma hakkı yoktur: hizmet ödeme anında başlar").first()).toBeVisible();
    await expect(page.getByText("Kendiliğinden yenilenmez").first()).toBeVisible();
    await expect(page.getByText("35988.00 TRY").first()).toBeVisible();
    await expect(page.getByText(text("workspace.bundle.laboratory_pro")).first()).toBeVisible();
    await expect(page.getByRole("link", { name: text("pay.link.pre_information") }).first()).toHaveAttribute(
      "href",
      "https://yerly.tech/yasal/on-bilgilendirme/",
    );
    await expect(page.getByRole("link", { name: text("pay.link.contract") }).first()).toHaveAttribute(
      "href",
      "https://yerly.tech/yasal/mesafeli-satis/",
    );
    const boxes = page.getByRole("checkbox", { name: pre });
    await expect(boxes).toHaveCount(3);
    for (const box of await boxes.all()) await expect(box).not.toBeChecked();
    const contracts = page.getByRole("checkbox", { name: contract });
    await expect(contracts).toHaveCount(3);
    for (const box of await contracts.all()) await expect(box).not.toBeChecked();
    const withdrawals = page.getByRole("checkbox", { name: withdrawal });
    await expect(withdrawals).toHaveCount(3);
    for (const box of await withdrawals.all()) await expect(box).not.toBeChecked();
    const payButton = page.getByRole("button", { name: pay });
    const transferButtons = page.getByRole("button", { name: transfer });
    await expect(payButton).toBeDisabled();
    await expect(transferButtons).toHaveCount(2);
    for (const button of await transferButtons.all()) await expect(button).toBeDisabled();
    const card = page.locator("form").filter({ has: page.getByRole("button", { name: pay }) });
    await card.getByRole("checkbox", { name: pre }).check();
    await expect(payButton).toBeDisabled();
    await card.getByRole("checkbox", { name: contract }).check();
    await expect(payButton).toBeDisabled();
    await card.getByRole("checkbox", { name: withdrawal }).check();
    await expect(payButton).toBeEnabled();
    for (const button of await transferButtons.all()) await expect(button).toBeDisabled();
    await card.getByRole("checkbox", { name: pre }).uncheck();
    await expect(payButton).toBeDisabled();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(
      true,
    );
    await page.screenshot({ path: test.info().outputPath(`subscription-${name}.png`), fullPage: true });
  });
}