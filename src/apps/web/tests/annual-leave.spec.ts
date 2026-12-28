import { expect, test, type Page } from "@playwright/test";
import { labels, pickLanguage, press, revealEntry, signIn, unique, valueBeside, workspaceToday } from "./session";

// Spec 205 round 3: the complete HR workflow in every product language, at a
// phone and a laptop width. API calls only seed a separate employee per walk.

test.describe.configure({ mode: "serial" });
test.setTimeout(120_000);

async function words(page: Page, language: string): Promise<(code: string) => string> {
  const response = await page.request.get(`/api/v1/i18n/${language}`);
  const dictionary = (await response.json()) as Record<string, string>;
  return (code) => {
    const text = dictionary[code];
    if (text === undefined) throw new Error(`${language} has no text for ${code}`);
    return text;
  };
}

function tableWithColumn(page: Page, label: string) {
  return page.getByRole("table").filter({
    has: page.getByRole("columnheader", { name: label, exact: true }),
  });
}

async function openAnnualLeave(page: Page, text: (code: string) => string): Promise<void> {
  const entry = page.getByRole("button", { name: text("personnel.nav.annual_leave"), exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, text("personnel.nav.annual_leave"));
  await entry.click();
}

for (const language of ["tr", "en", "de"] as const) {
  for (const [width, height, viewport] of [
    [390, 844, "phone"],
    [1280, 800, "laptop"],
  ] as const) {
    test(`annual leave due, explanation, correction and catch-up (${language}, ${viewport})`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      const token = await signIn(page);
      const turkish = await labels(page);
      if (language !== "tr") await pickLanguage(page, language, turkish("shell.settings"));
      const text = await words(page, language);
      const stamp = unique();
      const email = `leave-${language}-${viewport}-${stamp}@example.com`;
      const name = `Leave ${language} ${viewport} ${stamp}`;
      const call = async (action: string, context: Record<string, unknown>) => {
        const response = await page.request.post("/api/v1/action", {
          headers: { authorization: `Bearer ${token}` },
          data: { surfaceId: "", action, context },
        });
        expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
        return response.json();
      };
      await call("identity.invite", { email, name, role: "operator" });
      const people = await call("identity.list", { limit: 200 });
      const account = (people.rows as { id: string; email: string }[]).find((row) => row.email === email);
      if (!account) throw new Error("the invited employee account was not listed");
      const today = await workspaceToday(page, token);
      const year = Number(today.slice(0, 4));
      const monthDay = today.slice(5);
      // A leap-day anniversary needs a leap-year hire. In the intervening
      // years the anniversary falls on the last day of February.
      const years = monthDay === "02-29" ? 8 : 6;
      const hiredAt = `${year - years}-${monthDay}`;
      const first = `${year - 2}-${monthDay === "02-29" ? "02-28" : monthDay}`;
      const card = await call("employees.create", { name, hiredAt });
      await call("employees.link_user", { id: card.id, version: card.version, user: account.id });
      await call("personnel.update", { id: card.id, version: 0, birthDay: "1990-01-01" });
      const seededDue = await call("personnel.annual_due", {});
      const seededRows = (seededDue.rows as { name: string }[]).filter((row) => row.name === name);
      expect(seededRows).toHaveLength(1);
      expect(seededRows[0]).toMatchObject({ name, state: "due", days: 20 });

      await openAnnualLeave(page, text);
      await expect(page.getByRole("heading", { level: 1, name: text("personnel.title.annual_leave") })).toBeVisible();
      const due = tableWithColumn(page, text("personnel.field.accrual_state"));
      const history = tableWithColumn(page, text("personnel.field.source"));
      const dueRow = due.getByRole("row").filter({ hasText: name });
      await expect(dueRow).toContainText(text("personnel.annual_due_state.due"));
      await expect(dueRow).toContainText("20");

      await press(page.getByRole("button", { name: text("personnel.action.accrue_annual"), exact: true }));
      await expect(dueRow).toHaveCount(0);
      const historyRow = history.getByRole("row").filter({ hasText: name });
      await expect(historyRow).toContainText(text("personnel.accrual_source.manual"));
      await historyRow.getByRole("button", { name, exact: true }).click();

      await expect(page.getByRole("heading", { level: 1, name, exact: true })).toBeVisible();
      await expect(valueBeside(page, text("personnel.field.completed_years"))).toHaveText(String(years));
      await expect(valueBeside(page, text("personnel.field.base_days"))).toHaveText("20");
      await expect(valueBeside(page, text("personnel.field.age_band"))).toHaveText(text("attendance.age_band.19_to_49"));
      await expect(valueBeside(page, text("personnel.field.effective_days"))).toHaveText("20");
      await press(page.getByRole("button", { name: text("personnel.action.correct_annual"), exact: true }));
      const correcting = page.getByRole("dialog");
      await correcting.getByLabel(text("personnel.field.corrected_days"), { exact: true }).fill("21");
      const reason = "Corrected after HR review";
      await correcting.getByLabel(text("attendance.field.reason"), { exact: true }).fill(reason);
      await correcting.getByRole("button", { name: text("personnel.action.correct_annual"), exact: true }).click();
      const correctionResponse = page.waitForResponse(
        (response) => response.request().method() === "POST" && (response.request().postData() ?? "").includes("personnel.correct_annual"),
      );
      await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
      const correctedResponse = await correctionResponse;
      expect(correctedResponse.ok(), await correctedResponse.text()).toBeTruthy();
      await expect(valueBeside(page, text("personnel.field.original_days")).first()).toHaveText("20");
      await expect(valueBeside(page, text("personnel.field.effective_days"))).toHaveText("21");
      await expect(valueBeside(page, text("attendance.field.reason"))).toHaveText(reason);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
      await page.screenshot({ path: test.info().outputPath(`annual-leave-${language}-${viewport}.png`), fullPage: true });

      await openAnnualLeave(page, text);
      await press(page.getByRole("button", { name: text("personnel.action.preview_annual_catch_up"), exact: true }));
      const choosing = page.getByRole("dialog");
      await choosing.getByRole("combobox", { name: text("attendance.field.person"), exact: true }).selectOption({ label: name });
      await choosing.getByLabel(text("personnel.field.first_anniversary"), { exact: true }).fill(first);
      await choosing.getByRole("button", { name: text("personnel.action.preview_annual_catch_up"), exact: true }).click();
      await expect(page.getByRole("heading", { level: 1, name, exact: true })).toBeVisible();
      const preview = tableWithColumn(page, text("personnel.field.accrual_state"));
      await expect(preview.getByRole("row").filter({ hasText: text("personnel.catch_up_state.would_grant") })).toHaveCount(2);
      await expect(preview.getByRole("row").filter({ hasText: text("personnel.catch_up_state.already_granted") })).toHaveCount(1);
      await press(page.getByRole("button", { name: text("personnel.action.catch_up_annual"), exact: true }));
      const catchUpResponse = page.waitForResponse(
        (response) => response.request().method() === "POST" && (response.request().postData() ?? "").includes("personnel.catch_up_annual"),
      );
      await page.getByRole("alertdialog").getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
      const appliedResponse = await catchUpResponse;
      expect(appliedResponse.ok(), await appliedResponse.text()).toBeTruthy();
      await expect(page.getByRole("heading", { level: 1, name: text("personnel.title.annual_leave") })).toBeVisible();
      await expect(tableWithColumn(page, text("personnel.field.source")).getByRole("row").filter({ hasText: name })).toHaveCount(3);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    });
  }
}
