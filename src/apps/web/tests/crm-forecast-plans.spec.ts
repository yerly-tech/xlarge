import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, signIn, unique } from "./session";

// The CRM forecast and the activity plans (spec 196), walked through the
// screens a person uses: a lead with an expected closing day appears in the
// month it closes, a plan is written with a step, and the plan writes that
// step on a lead in one press.

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(
    page.getByRole("button", { name: text("shell.account"), exact: true }),
  ).toBeVisible({ timeout: 15_000 });
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

async function call(
  page: Page,
  token: string,
  action: string,
  context: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  const response = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}`, "x-xl-language": "tr" },
    data: { surfaceId: "", action, context },
  });
  const body = await response.text();
  expect(response.ok(), `${action}: ${body}`).toBeTruthy();
  return JSON.parse(body) as Record<string, unknown>;
}

test("the forecast shows expected revenue by closing month", async ({ page }) => {
  test.setTimeout(120_000);
  const token = await signIn(page);
  const text = await labels(page);
  const stamp = unique();
  const title = `Forecast lead ${stamp}`;
  // The forecast groups by month, salesperson and team, and shows no lead
  // title. A salesperson of this walk's own keeps its row its own, whatever
  // the other walks leave in November.
  const seller = `forecast-${stamp}@example.com`;
  await call(page, token, "identity.invite", { email: seller, name: seller, role: "staff" });
  const created = await call(page, token, "crm.create", {
    title,
    salesperson: seller,
    worth: "100",
    likelihood: 50,
    closesOn: "2026-11-20",
  });
  expect(created.id).toBeTruthy();

  await menu(page, text("crm.nav.forecast"));
  await expect(
    page.getByRole("heading", { level: 1, name: text("crm.title.forecast"), exact: true }),
  ).toBeVisible();
  const main = page.getByRole("main");
  await expect(main.getByText(text("crm.metric.weighted_kurus"), { exact: true })).toBeVisible();
  // turkish-on-purpose: the lira's hundredth, the unit these amounts are written in, is named in Turkish.
  // The screen writes whole kuruş grouped for the language: 100 lira is
  // 10.000 kuruş, and half its likelihood is 5.000.
  const row = main
    .getByRole("row")
    .filter({ has: page.getByRole("cell", { name: seller, exact: true }) });
  await expect(row).toHaveCount(1);
  await expect(row).toContainText("2026-11");
  await expect(row).toContainText("10.000");
  await expect(row).toContainText("5.000");
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(
    true,
  );
});

test("an activity plan is written and applied to a lead in one step", async ({ page }) => {
  test.setTimeout(180_000);
  const token = await signIn(page);
  const text = await labels(page);
  const planName = `Qualification ${unique()}`;
  const summary = `Call and qualify ${unique()}`;
  const lead = `Planned lead ${unique()}`;
  await call(page, token, "crm.create", { title: lead, worth: "10" });

  await menu(page, text("crm.nav.activity_plans"));
  await expect(
    page.getByRole("heading", {
      level: 1,
      name: text("crm.title.activity_plans"),
      exact: true,
    }),
  ).toBeVisible();
  await page.getByRole("button", { name: text("crm.action.add_activity_plan"), exact: true }).click();
  const adding = page.getByRole("dialog");
  await adding.getByLabel(text("crm.field.plan_name"), { exact: true }).fill(planName);
  await adding
    .getByRole("button", { name: text("crm.action.add_activity_plan"), exact: true })
    .click();
  const planRow = page.getByRole("row").filter({ hasText: planName });
  await expect(planRow).toBeVisible();
  await planRow.click();

  await expect(
    page.getByRole("heading", { level: 1, name: new RegExp(planName) }),
  ).toBeVisible();
  await page.getByRole("button", { name: text("crm.action.add_plan_step"), exact: true }).click();
  const step = page.getByRole("dialog");
  await step
    .getByRole("combobox", { name: text("crm.field.kind"), exact: true })
    .selectOption({ label: text("crm.kind.call") });
  await step.getByLabel(text("crm.field.summary"), { exact: true }).fill(summary);
  await step.getByLabel(text("crm.field.days_after"), { exact: true }).fill("0");
  await step.getByRole("button", { name: text("crm.action.add_plan_step"), exact: true }).click();
  await expect(page.getByRole("cell", { name: summary, exact: true })).toBeVisible();

  await page
    .getByRole("button", { name: text("crm.action.apply_activity_plan"), exact: true })
    .click();
  const applying = page.getByRole("dialog");
  await applying
    .getByRole("combobox", { name: text("crm.field.lead"), exact: true })
    .selectOption({ label: lead });
  await applying
    .getByRole("button", { name: text("crm.action.apply_activity_plan"), exact: true })
    .click();

  await menu(page, text("crm.nav.leads"));
  // The leads open as a board (spec 178): the lead is a card on it.
  await page.getByRole("main").getByText(lead, { exact: true }).click();
  // The form that finishes an activity names it too, in a closed list.
  await expect(page.getByText(summary, { exact: true }).locator("visible=true").first()).toBeVisible();
});
