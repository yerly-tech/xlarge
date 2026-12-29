import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, signIn, unique } from "./session";

// Closing the session keeps the Z report: opening, expected, counted, the difference.

test.describe.configure({ mode: "serial" });

async function caller(page: Page, token: string) {
  return async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };
}

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

function figure(page: Page, label: string) {
  return page.locator("dt", { hasText: label }).locator("xpath=following-sibling::dd[1]");
}

test("a cashier closes the session and reads the Z report", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const call = await caller(page, token);
  const till = `Till ${unique()}`;
  await call("pos.add_till", { name: till, shelf: "STOCK", discountLimit: "100" });

  await menu(page, text("pos.nav.sales"));
  await page.getByRole("button", { name: text("pos.action.open_session"), exact: true }).click();
  const opening = page.getByRole("dialog");
  await opening.getByRole("combobox", { name: text("pos.field.till") }).selectOption({ label: till });
  const initial = opening.getByLabel(text("pos.field.opening_cash"), { exact: true });
  await initial.fill("1,500");
  await opening.getByRole("button", { name: text("pos.action.open_session"), exact: true }).click();
  await expect(initial).toHaveAccessibleDescription(/1,50.*1500/);
  await initial.fill("100");
  await opening.getByRole("button", { name: text("pos.action.open_session"), exact: true }).click();
  await expect(page.getByRole("heading").getByText(text("pos.state.open"))).toBeVisible();

  await page.getByRole("button", { name: text("pos.action.close_session"), exact: true }).click();
  const closing = page.getByRole("dialog");
  const counted = closing.getByLabel(text("pos.field.counted_cash"), { exact: true });
  await counted.fill("1,500");
  await closing.getByRole("button", { name: text("pos.action.close_session"), exact: true }).click();
  await expect(counted).toHaveAccessibleDescription(/1,50.*1500/);
  await counted.fill("100");
  await closing.getByRole("button", { name: text("pos.action.close_session"), exact: true }).click();
  await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();

  await expect(page.getByRole("heading").getByText(text("pos.state.closed"))).toBeVisible();
  await expect(figure(page, text("pos.field.opening_cash"))).toContainText("100");
  await expect(figure(page, text("pos.field.expected_cash"))).toContainText("100");
  await expect(figure(page, text("pos.field.counted_cash"))).toContainText("100");
  await expect(figure(page, text("pos.field.difference"))).toHaveText(/^0(,00)?$/);
  await expect(figure(page, text("pos.field.receipts"))).toHaveText("0");
  await expect(figure(page, text("pos.field.gross"))).toHaveText(/^0(,00)?$/);
});
