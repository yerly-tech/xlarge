import { expect, test } from "@playwright/test";
import { daysAfter, labels, openEntry, signIn, unique, workspaceToday } from "./session";

// A journal entry held for a future day (spec 196). It is numbered only when
// the daily job posts it.

test("a future journal entry is held from the journal screen", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const description = `Hold ${unique()}`;
  expect(token).toBeTruthy();

  await openEntry(page, text("accounting.nav.entries"));
  const screen = page.getByRole("main");
  await expect(
    screen.getByRole("heading", { level: 1, name: text("accounting.title.entries"), exact: true }),
  ).toBeVisible();
  await screen.getByRole("button", { name: text("accounting.action.hold_entry"), exact: true }).click();
  const dialog = page.getByRole("dialog", { name: text("accounting.action.hold_entry"), exact: true });
  await dialog.getByLabel(text("accounting.field.day"), { exact: true }).fill(daysAfter(await workspaceToday(page, token), 30));
  await dialog.getByLabel(text("accounting.field.description"), { exact: true }).fill(description);
  await dialog
    .getByRole("combobox", { name: text("accounting.field.debit_account"), exact: true })
    .selectOption({ label: "100" });
  await dialog
    .getByRole("combobox", { name: text("accounting.field.credit_account"), exact: true })
    .selectOption({ label: "102" });
  await dialog.getByLabel(text("accounting.field.amount"), { exact: true }).fill("15");
  const saved = page.waitForResponse(
    (response) =>
      response.request().method() === "POST" &&
      (response.request().postData() ?? "").includes("accounting.hold_entry"),
  );
  await dialog.getByRole("button", { name: text("accounting.action.hold_entry"), exact: true }).click();
  const response = await saved;
  expect(response.ok(), await response.text()).toBeTruthy();
  await expect(dialog).toBeHidden();
});
