import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unfold, unique } from "./session";

// Workplace life (spec 129), walked at a phone's width and a laptop's and
// photographed: a menu written and marked "I will eat"; a cleaning task made
// and ticked done; a suggestion sent without a name, taken up and declined
// with its reason; and a survey made and answered once. The cut-off on the
// test clock, a weekly task overdue on day eight, eight answers at once from
// one person and nothing linking an answer to anybody are
// `workplace/tests/rules.rs` and `feedback/tests/rules.rs`.

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

/** A day far ahead, so its menu is new and its marks are open. The two widths
 *  share one workspace and one window of days; each takes its own half, so
 *  one cannot land on the day the other just wrote. */
function aDayAhead(stamp: string, half: number): string {
  const days = (Number(stamp.slice(-7)) % 1500) + half * 1500;
  return new Date(Date.UTC(2090, 0, 1) + days * 86_400_000).toISOString().slice(0, 10);
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a menu marked, a task done, a suggestion declined and a survey answered (${name})`, async ({ page }) => {
    test.setTimeout(150_000);
    await page.setViewportSize({ width, height });
    await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    const fits = async () =>
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);

    // The cafeteria: a menu, then "I will eat".
    const day = aDayAhead(stamp, name === "phone" ? 0 : 1);
    await menu(page, text("workplace.nav.cafeteria"));
    await press(page.getByRole("button", { name: text("workplace.action.create_menu"), exact: true }));
    const writing = page.getByRole("dialog");
    await writing.getByLabel(text("workplace.field.day"), { exact: true }).fill(day);
    // A dropdown's label holds its options' words too, so it is found by a
    // part of its name.
    await writing.getByLabel(text("workplace.field.soup"), { exact: true }).fill(`Soup ${stamp}`);
    await writing.getByLabel(text("workplace.field.main_course"), { exact: true }).fill("Chicken with rice");
    await writing.getByRole("button", { name: text("workplace.action.create_menu"), exact: true }).click();
    await expect(page.getByRole("heading", { name: day })).toBeVisible();
    await press(page.getByRole("button", { name: text("workplace.action.eat"), exact: true }));
    await expect(await unfold(page.getByRole("button", { name: text("workplace.action.skip"), exact: true }))).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`menu-${name}.png`), fullPage: true });

    // Cleaning: an area, a task, done with a note.
    const area = `Kitchen ${stamp}`;
    const task = `Clean the fridge ${stamp}`;
    await menu(page, text("workplace.nav.cleaning"));
    await press(page.getByRole("button", { name: text("workplace.action.create_area"), exact: true }));
    await page.getByRole("dialog").getByLabel(text("workplace.field.area_name"), { exact: true }).fill(area);
    await page
      .getByRole("dialog")
      .getByRole("button", { name: text("workplace.action.create_area"), exact: true })
      .click();
    await expect(page.getByRole("dialog")).toBeHidden();
    // The area picker loads when the screen opens: open it again.
    await menu(page, text("workplace.nav.cafeteria"));
    await expect(page.getByRole("heading", { level: 1, name: text("workplace.title.cafeteria") })).toBeVisible();
    await menu(page, text("workplace.nav.cleaning"));
    await expect(page.getByRole("heading", { level: 1, name: text("workplace.title.cleaning") })).toBeVisible();
    await press(page.getByRole("button", { name: text("workplace.action.create_task"), exact: true }));
    const making = page.getByRole("dialog");
    await making.getByLabel(text("workplace.field.area")).selectOption({ label: area });
    await making.getByLabel(text("workplace.field.title"), { exact: true }).fill(task);
    await making.getByLabel(text("workplace.field.every")).selectOption("daily");
    await making.getByRole("button", { name: text("workplace.action.create_task"), exact: true }).click();
    await expect(page.getByRole("heading", { name: task })).toBeVisible();
    await press(page.getByRole("button", { name: text("workplace.action.done"), exact: true }));
    await page.getByRole("dialog").getByLabel(text("workplace.field.note"), { exact: true }).fill("Shelves too");
    await page.getByRole("dialog").getByRole("button", { name: text("workplace.action.done"), exact: true }).click();
    await expect(page.getByRole("cell", { name: "Shelves too" })).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`cleaning-${name}.png`), fullPage: true });

    // A suggestion without a name, taken up and declined with the reason.
    const words = `A quiet room for calls ${stamp}`;
    await menu(page, text("feedback.nav.suggestions"));
    await press(page.getByRole("button", { name: text("feedback.action.suggest_unnamed"), exact: true }));
    const suggesting = page.getByRole("dialog");
    await expect(suggesting.getByText(text("feedback.text.unnamed"))).toBeVisible();
    await suggesting.getByLabel(text("feedback.field.text"), { exact: true }).fill(words);
    await suggesting.getByRole("button", { name: text("feedback.action.send_unnamed"), exact: true }).click();
    await expect(page.getByRole("dialog")).toBeHidden();
    await page.getByPlaceholder(text("list.search")).fill(stamp);
    await page.getByRole("cell", { name: words, exact: true }).click();
    await press(page.getByRole("button", { name: text("feedback.action.take_up"), exact: true }));
    await page.getByRole("dialog").getByRole("button", { name: text("feedback.action.take_up"), exact: true }).click();
    await press(page.getByRole("button", { name: text("feedback.action.decline"), exact: true }));
    const declining = page.getByRole("dialog");
    await declining.getByLabel(text("feedback.field.reason"), { exact: true }).fill("No room is free");
    await declining.getByRole("button", { name: text("feedback.action.decline"), exact: true }).click();
    const confirm = page.getByRole("alertdialog");
    if (await confirm.isVisible().catch(() => false)) {
      await confirm.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    }
    await expect(page.getByText("No room is free")).toBeVisible();
    await expect(page.getByText(text("feedback.state.declined")).first()).toBeVisible();
    await fits();
    await page.screenshot({ path: test.info().outputPath(`suggestion-${name}.png`), fullPage: true });

    // A survey, answered once.
    const title = `Autumn ${stamp}`;
    await menu(page, text("feedback.nav.surveys"));
    await press(page.getByRole("button", { name: text("feedback.action.create_survey"), exact: true }));
    const asking = page.getByRole("dialog");
    await asking.getByLabel(text("feedback.field.title"), { exact: true }).fill(title);
    await asking
      .getByLabel(text("feedback.field.questions"), { exact: true })
      .fill("scale: How is the canteen?\nchoice: Team lunch on | Monday | Friday\ntext: Anything else?");
    await asking.getByLabel(text("feedback.field.opens_on"), { exact: true }).fill("2026-01-01");
    await asking.getByLabel(text("feedback.field.closes_on"), { exact: true }).fill("2099-12-31");
    await asking.getByRole("button", { name: text("feedback.action.create_survey"), exact: true }).click();
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
    await page.getByLabel("How is the canteen?").selectOption("4");
    await page.getByLabel("Team lunch on").selectOption("Friday");
    await page.getByLabel("Anything else?", { exact: true }).fill("More soup");
    await fits();
    await page.screenshot({ path: test.info().outputPath(`survey-${name}.png`), fullPage: true });
    await press(page.getByRole("button", { name: text("feedback.action.answer"), exact: true }));
    await expect(page.getByText(text("feedback.text.answered"))).toBeVisible();
    await expect(page.getByLabel("How is the canteen?")).toBeHidden();
    await fits();
  });
}
