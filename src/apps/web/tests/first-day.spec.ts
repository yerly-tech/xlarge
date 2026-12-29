import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

test("a new colleague gets one code, a role and a searchable permission list", async ({ page, browser }) => {
  await signIn(page);
  const text = await labels(page);
  const email = `day-${unique()}@example.com`;
  await openEntry(page, text("identity.nav.people"));
  await page.getByRole("button", { name: text("identity.action.invite"), exact: true }).click();
  await page.getByLabel(text("identity.field.email"), { exact: true }).fill(email);
  await page.locator("form").getByRole("button", { name: text("identity.action.invite") }).click();
  const handover = page.locator("form output");
  await expect(handover).toHaveText(/#sign-in-with-code \d{6}$/);
  const [address, code] = (await handover.innerText()).split(" ");
  await expect(page.getByText(text("identity.invite_once").replace("{minutes}", "10"))).toBeVisible();
  let copied = "";
  await page.exposeFunction("copyForWalk", (value: string) => { copied = value; });
  await page.evaluate(() => Object.defineProperty(navigator, "clipboard", {
    value: { writeText: Reflect.get(window, "copyForWalk") },
  }));
  await page.getByRole("button", { name: text("identity.copy_invite") }).click();
  await expect(page.getByRole("button", { name: text("identity.copied") })).toBeVisible();
  expect(copied === address + "\n" + code).toBe(true);
  const colleague = await browser.newPage();
  await colleague.goto(address!);
  await expect(colleague.getByLabel(text("auth.field.code"), { exact: true })).toBeVisible();
  await colleague.close();
  expect(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]))).not.toContain(code);
  await openEntry(page, text("identity.nav.people"));
  await expect(handover).toHaveCount(0);
  await page.getByRole("button", { name: email, exact: true }).click();
  await expect(page.getByText(text("identity.text.needs_fresh_code"))).toHaveCount(0);
  await page.getByRole("button", { name: text("identity.action.renew_invitation") }).click();
  await expect(handover).toHaveText(/#sign-in-with-code \d{6}$/);
  const fresh = (await handover.innerText()).split(" ")[1]!;
  expect(fresh !== code).toBe(true);
  expect(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]))).not.toContain(fresh);
  await page.getByRole("button", { name: text("identity.action.set_role") }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(text("identity.field.role")).selectOption("operator");
  await dialog.getByRole("button", { name: text("identity.action.set_role") }).click();
  await dialog.getByRole("button", { name: text("action.yes_go_ahead") }).click();
  await expect(dialog).toHaveCount(0);
  // The code above was for another role: the screen says to make a new one.
  await expect(page.getByText(text("identity.text.needs_fresh_code"), { exact: true })).toBeVisible();
  await page.getByRole("button", { name: text("identity.action.add"), exact: true }).click();
  await dialog.getByRole("searchbox").fill(text("employees.module_name"));
  const list = dialog.getByRole("combobox");
  await expect(list.locator('option[value="employees.link"]')).toContainText(text("identity.permission.link"));
  await expect(list.locator('option[value="identity.admin"]')).toHaveCount(0);
});

test("a person with no signing rights is refused before any password", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("esign.nav.signatures"));
  await expect(page.getByText(text("esign.not_allowed"), { exact: true })).toBeVisible();
  await expect(page.getByLabel(text("esign.field.password"))).toHaveCount(0);
});

test("a calibration interval with two readings asks the person to choose", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const code = `CAL-${unique()}`;
  const headers = { authorization: `Bearer ${token}` };
  const made = await page.request.post("/api/v1/action", {
    headers, data: { surfaceId: "", action: "equipment.create", context: { code, name: "Balance" } },
  });
  expect(made.ok(), await made.text()).toBeTruthy();
  await openEntry(page, text("calibration.nav.calibrations"));
  await page.getByRole("button", { name: text("calibration.action.enrol"), exact: true }).click();
  const equipment = page.getByLabel(text("calibration.field.equipment"), { exact: true });
  const save = page.getByRole("button", { name: text("action.save"), exact: true });
  await equipment.selectOption(code);
  const days = page.getByLabel(text("calibration.field.interval_days"));
  await days.fill("1.200");
  await save.click();
  await expect(days).toBeFocused();
  await expect(days).toHaveAccessibleDescription(
    text("field.ambiguous_number").replace("{decimal}", "1,20").replace("{grouped}", "1200"),
  );
  await days.fill("1200");
  await save.click();
  await expect(page.getByRole("button", { name: text("calibration.action.record"), exact: true })).toBeVisible();
});
