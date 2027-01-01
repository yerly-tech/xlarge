import { expect, test, type Page } from "@playwright/test";
import { daysAfter, labels, openEntry, signIn, unique, workspaceToday } from "./session";

// A delegation and one added permission, on the person's screen (spec 149).
// What they do is proved by the server's walks (`people_walks.rs`). This
// walks the screen at a phone's width and a laptop's.

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  await openEntry(page, label);
}

async function yes(page: Page): Promise<void> {
  const text = await labels(page);
  await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a delegation and an added permission on the person's screen (${name})`, async ({ page }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width, height });
    const owner = await signIn(page);
    const text = await labels(page);
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    // Days still to come, counted from today.
    const today = await workspaceToday(page, owner);
    const lastDay = daysAfter(today, 30);
    const lastAfternoon = daysAfter(today, 45);
    const email = `manager-${unique()}@example.com`;
    const password = "a long enough password for anyone";
    const personName = `Manager ${unique()}`;
    const act = async (action: string, context: Record<string, unknown>) => {
      const answer = await page.request.post("/api/v1/action", {
        headers: { authorization: `Bearer ${owner}` },
        data: { surfaceId: "", action, context },
      });
      expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
      return answer.json();
    };
    await act("identity.invite", { email, name: personName, role: "manager" });
    await act("identity.set_password", { email, password });

    await menu(page, text("identity.nav.people"));
    await page.getByPlaceholder(text("list.search")).fill(email);
    await page.getByRole("cell", { name: email, exact: true }).click();
    await expect(page.getByRole("heading", { name: personName })).toBeVisible();
    await expect(page.getByRole("heading", { name: text("identity.action.delegate") })).toBeVisible();
    await expect(page.getByRole("button", { name: text("identity.choice.until_date"), exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: text("identity.choice.until_time"), exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: text("identity.choice.no_end"), exact: true })).toBeVisible();
    await expect(page.getByRole("heading", { name: text("identity.title.added") })).toBeVisible();
    await expect(page.getByRole("button", { name: text("identity.action.add"), exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: text("identity.action.recall"), exact: true })).toHaveCount(0);
    await fits();

    await page.getByRole("button", { name: text("identity.choice.until_date"), exact: true }).click();
    const dated = page.getByRole("dialog");
    await dated.getByLabel(text("identity.choice.until_date")).fill(lastDay);
    await dated.getByRole("button", { name: text("identity.action.delegate"), exact: true }).click();
    await yes(page);
    const untilDate = text("identity.text.delegation_until_date").replace("{date}", lastDay);
    await expect(page.getByText(untilDate)).toBeVisible();
    await expect(page.getByRole("button", { name: text("identity.action.recall"), exact: true })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`delegation-date-${name}.png`), fullPage: true });

    await menu(page, text("identity.nav.people"));
    await page.getByPlaceholder(text("list.search")).fill(email);
    await expect(page.getByRole("cell", { name: untilDate, exact: true })).toBeVisible();
    await fits();

    await page.getByRole("cell", { name: email, exact: true }).click();
    await page.getByRole("button", { name: text("identity.action.recall"), exact: true }).click();
    await yes(page);
    await expect(page.getByText(untilDate)).toHaveCount(0);
    await expect(page.getByRole("button", { name: text("identity.action.recall"), exact: true })).toHaveCount(0);

    await page.getByRole("button", { name: text("identity.choice.no_end"), exact: true }).click();
    await yes(page);
    await expect(page.getByText(text("identity.text.delegation_no_end"))).toBeVisible();

    await page.getByRole("button", { name: text("identity.action.recall"), exact: true }).click();
    await yes(page);
    await expect(page.getByText(text("identity.text.delegation_no_end"))).toHaveCount(0);

    await page.getByRole("button", { name: text("identity.choice.until_time"), exact: true }).click();
    const timed = page.getByRole("dialog");
    await timed.getByLabel(text("identity.choice.until_time")).fill(`${lastAfternoon}T15:30`);
    await timed.getByRole("button", { name: text("identity.action.delegate"), exact: true }).click();
    await yes(page);
    await expect(page.getByText(`${lastAfternoon} 15:30`, { exact: false })).toBeVisible();
    await fits();

    await page.getByRole("button", { name: text("identity.action.add"), exact: true }).click();
    const adding = page.getByRole("dialog");
    await adding.getByRole("searchbox").fill(text("employees.module_name"));
    const permission = adding.getByLabel(text("identity.field.permission"));
    await expect(permission.locator('option[value="employees.link"]')).toContainText(text("identity.permission.link"));
    await permission.selectOption("employees.link");
    await adding.getByRole("button", { name: text("identity.action.add"), exact: true }).click();
    await yes(page);
    await expect(page.getByRole("cell", { name: "employees.link", exact: true })).toBeVisible();

    await page.getByRole("button", { name: text("identity.action.remove"), exact: true }).click();
    const removing = page.getByRole("dialog");
    await removing.getByLabel(text("identity.field.permission")).selectOption("employees.link");
    await removing.getByRole("button", { name: text("identity.action.remove"), exact: true }).click();
    await yes(page);
    await expect(page.getByRole("cell", { name: "employees.link", exact: true })).toHaveCount(0);
    await fits();
    await page.screenshot({ path: test.info().outputPath(`delegation-${name}.png`), fullPage: true });

    await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
    await page.goto("/");
    await page.getByLabel(text("auth.field.email")).fill(email);
    await page.getByLabel(text("auth.field.password")).fill(password);
    await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
      timeout: 15_000,
    });
    await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
    await menu(page, text("identity.nav.people"));
    await page.getByPlaceholder(text("list.search")).fill(email);
    await page.getByRole("cell", { name: email, exact: true }).click();
    await expect(page.getByRole("heading", { name: personName })).toBeVisible();
    await expect(page.getByRole("button", { name: text("identity.choice.no_end"), exact: true })).toHaveCount(0);
    await expect(page.getByRole("button", { name: text("identity.action.add"), exact: true })).toHaveCount(0);
    await expect(page.getByRole("button", { name: text("identity.action.recall"), exact: true })).toHaveCount(0);
    await expect(page.getByText(`${lastAfternoon} 15:30`, { exact: false })).toBeVisible();
    await fits();
  });
}
