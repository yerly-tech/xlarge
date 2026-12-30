import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unfold, unique } from "./session";

// A reviewer reads the list and a deal, at each width, from here.
const TARGET = join(dirname(fileURLToPath(import.meta.url)), "../../../../target");

// The same split the deal screen uses: a decimal, then the browser's own
// currency form in the language the page is reading. A bare "0" is the
// decimal form this screen used to show.
async function shownMoney(page: Page, amount: number): Promise<string> {
  return page.evaluate((amount) => {
    const stored = window.localStorage.getItem("xlarge.language");
    const language = stored && /^[a-z]{2,8}$/.test(stored) ? stored : navigator.language;
    return new Intl.NumberFormat(language, { style: "currency", currency: "TRY" }).format(amount);
  }, amount);
}

// The body is read once: a message that also calls `text()` spends it, and
// `json()` then has nothing left.
async function call(
  page: Page,
  token: string,
  action: string,
  context: Record<string, unknown>,
): Promise<{ rows?: { id: string; title: string }[] }> {
  const response = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}`, "x-xl-language": "tr" },
    data: { surfaceId: "", action, context },
  });
  const body = await response.text();
  expect(response.ok(), `${action}: ${body}`).toBeTruthy();
  return JSON.parse(body) as { rows?: { id: string; title: string }[] };
}

// Leads (spec 091), walked at a phone's width and a laptop's and
// photographed: a lead written from the list, opened, won and made a
// customer on the person's yes; then the pipeline's figures. Stages, losing,
// the bell, erasure and the website's form are `crm/tests/rules.rs` and
// `crm_walks.rs`.

test.describe.configure({ mode: "serial" });

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a lead is written, won and made a customer (${name})`, async ({ page }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width, height });
    mkdirSync(TARGET, { recursive: true });
    const token = await signIn(page);
    const text = await labels(page);
    const title = `Lab equipment ${unique()}`;
    const company = `Delta Labs ${unique()}`;
    const referrer = `Kemal ${unique()}`;

    await menu(page, text("crm.nav.leads"));
    await expect(page.getByRole("heading", { level: 1, name: text("crm.title.leads"), exact: true })).toBeVisible();
    await press(page.getByRole("button", { name: text("crm.action.create"), exact: true }));
    const adding = page.getByRole("dialog");
    await adding.getByLabel(text("crm.field.title"), { exact: true }).fill(title);
    await adding.getByLabel(text("crm.field.company"), { exact: true }).fill(company);
    await adding.getByLabel(text("crm.field.worth"), { exact: true }).fill("25000");
    await adding.getByLabel(text("crm.field.referred_by"), { exact: true }).fill(referrer);
    await adding.getByRole("button", { name: text("crm.action.create"), exact: true }).click();

    // Its own screen, in the first stage. Priority starts at low.
    await expect(page.getByRole("heading", { level: 1, name: new RegExp(title) })).toBeVisible();
    const screen = page.getByRole("main");
    await expect(screen.getByText(text("crm.priority.low"), { exact: true })).toBeVisible();
    await expect(screen.getByText(referrer, { exact: true })).toBeVisible();
    await expect(page.getByText(text("crm.stage.new")).first()).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await press(page.getByRole("button", { name: text("crm.action.win"), exact: true }));
    await press(page.getByRole("button", { name: text("crm.action.make_partner"), exact: true }));
    await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    await expect(await unfold(page.getByRole("button", { name: text("crm.action.quote"), exact: true }))).toBeVisible();
    await expect(page.getByText(company).first()).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`crm-lead-${name}.png`), fullPage: true });

    await menu(page, text("crm.nav.pipeline"));
    await expect(page.getByText(text("crm.metric.weighted"))).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`crm-pipeline-${name}.png`), fullPage: true });

    // The won lead opened a deal in Sales. Turkish words, the day's own form, no overflow.
    await menu(page, text("crm.nav.deals"));
    await expect(page.getByRole("heading", { level: 1, name: text("crm.title.deals"), exact: true })).toBeVisible();
    const dealRow = page.getByRole("row").filter({ hasText: title });
    await expect(dealRow).toBeVisible();
    await expect(dealRow).toContainText(text("crm.pipeline.sales"));
    await expect(dealRow).toContainText(await shownMoney(page, 25000));
    await expect(dealRow).toContainText(/\d{2}[./]\d{2}[./]\d{4}/);
    const dealsText = await page.locator("body").innerText();
    expect(dealsText).not.toContain("crm.pipeline.sales");
    expect(dealsText).not.toContain("crm.stage.new");
    expect(dealsText).not.toMatch(/\d{4}-\d{2}-\d{2}T/);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`crm-deals-${name}.png`), fullPage: true });
    await page.screenshot({ path: join(TARGET, `crm-deals-${width}.png`), fullPage: true });

    const line = `Servis ${unique()}`;
    const stageName = `Ziyaret ${unique()}`;
    // turkish-on-purpose: the deal's title is typed as a Turkish desk would, and the walk finds that row by it
    const otherTitle = `Ziyaret fırsatı ${unique()}`;
    await menu(page, text("crm.nav.pipelines"));
    await expect(page.getByRole("heading", { level: 1, name: text("crm.title.pipelines"), exact: true })).toBeVisible();
    await press(page.getByRole("button", { name: text("crm.action.add_pipeline"), exact: true }));
    const addingLine = page.getByRole("dialog");
    await addingLine.getByLabel(text("crm.field.pipeline"), { exact: true }).fill(line);
    await addingLine.getByRole("button", { name: text("crm.action.add_pipeline"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: line })).toBeVisible();
    // The heading names the column and the row names Sales. The cell's whole
    // name is the row.
    await expect(
      page.getByRole("row").filter({
        has: page.getByRole("cell", { name: text("crm.pipeline.sales"), exact: true }),
      }),
    ).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`crm-pipelines-${name}.png`), fullPage: true });

    await menu(page, text("crm.nav.stages"));
    await press(page.getByRole("button", { name: text("crm.action.add_stage"), exact: true }));
    const addingStage = page.getByRole("dialog");
    await addingStage.getByLabel(text("crm.field.stage"), { exact: true }).fill(stageName);
    await addingStage.getByRole("combobox", { name: text("crm.field.pipeline"), exact: true }).selectOption({ label: line });
    await addingStage.getByRole("button", { name: text("crm.action.add_stage"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: stageName })).toBeVisible();
    await page.getByRole("row").filter({ hasText: stageName }).click();
    await press(page.getByRole("button", { name: text("crm.action.set_stage_robot"), exact: true }));
    const robot = page.getByRole("dialog");
    await robot.getByLabel(text("crm.field.days"), { exact: true }).fill("0");
    await robot.getByRole("combobox", { name: text("crm.field.robot"), exact: true }).selectOption({ label: text("crm.robot.remind") });
    await robot.getByRole("button", { name: text("crm.action.set_stage_robot"), exact: true }).click();
    await expect(page.getByText(text("crm.robot.remind")).first()).toBeVisible();
    expect(await page.locator("body").innerText()).not.toContain("crm.robot.remind");

    await menu(page, text("crm.nav.deals"));
    await press(page.getByRole("button", { name: text("crm.action.open_deal"), exact: true }));
    const opening = page.getByRole("dialog");
    await opening.getByLabel(text("crm.field.title"), { exact: true }).fill(otherTitle);
    await opening.getByRole("combobox", { name: text("crm.field.partner"), exact: true }).selectOption({ label: company });
    await opening.getByRole("combobox", { name: text("crm.field.pipeline"), exact: true }).selectOption({ label: line });
    await opening.getByRole("button", { name: text("crm.action.open_deal"), exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: new RegExp(otherTitle) })).toBeVisible();
    const zero = await shownMoney(page, 0);
    expect(zero).not.toBe("0");
    await expect(page.getByText(zero, { exact: true }).first()).toBeVisible();
    await expect(page.getByText(/\d{2}[./]\d{2}[./]\d{4}/).first()).toBeVisible();
    expect(await page.locator("body").innerText()).not.toMatch(/\d{4}-\d{2}-\d{2}T/);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`crm-deal-${name}.png`), fullPage: true });

    // The to-do is written in the reader's words, then the list is left and
    // the row opened again: the address does not hold the screen, so a reload
    // would not show this deal.
    const listed = await call(page, token, "crm.deals", { limit: 50 });
    const opened = listed.rows?.find((row) => row.title === otherTitle);
    if (!opened) throw new Error(`no deal named ${otherTitle}`);
    await call(page, token, "crm.robot_todo", { deal: opened.id });
    await menu(page, text("crm.nav.deals"));
    await page.getByRole("row").filter({ hasText: otherTitle }).click();
    await expect(page.getByRole("heading", { level: 1, name: new RegExp(otherTitle) })).toBeVisible();
    await expect(page.getByText(text("crm.robot.todo_text"), { exact: true }).locator("visible=true").first()).toBeVisible();
    expect(await page.locator("body").innerText()).not.toContain("crm.robot.todo_text");
    await page.screenshot({ path: join(TARGET, `crm-deal-${width}.png`), fullPage: true });

    await menu(page, text("crm.nav.deals"));
    await page.getByRole("combobox", { name: text("crm.field.pipeline"), exact: true }).selectOption({ label: text("crm.pipeline.sales") });
    await press(page.getByRole("button", { name: text("crm.action.show"), exact: true }));
    await expect(page.getByRole("row").filter({ hasText: title })).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: otherTitle })).toHaveCount(0);
    await page.getByRole("combobox", { name: text("crm.field.pipeline"), exact: true }).selectOption({ label: line });
    await press(page.getByRole("button", { name: text("crm.action.show"), exact: true }));
    await expect(page.getByRole("row").filter({ hasText: otherTitle })).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: title })).toHaveCount(0);

    await menu(page, text("crm.nav.figures"));
    await expect(page.getByRole("heading", { level: 1, name: text("crm.title.figures"), exact: true })).toBeVisible();
    // The outcomes carry a state, so they open as a board (spec 178); this
    // walk reads their rows, one click away.
    await expect(async () => {
      for (const rows of await page.getByRole("button", { name: text("list.rows"), exact: true }).all()) {
        await rows.click();
      }
      await expect(page.getByRole("row").filter({ hasText: text("crm.state.won") })).toBeVisible({ timeout: 1_000 });
    }).toPass({ timeout: 15_000 });
    await expect(page.getByRole("row").filter({ hasText: stageName })).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: text("crm.stage.new") }).first()).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: text("crm.state.won") })).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: text("crm.state.lost") })).toBeVisible();
    expect(await page.locator("body").innerText()).not.toContain("crm.stage.new");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`crm-figures-${name}.png`), fullPage: true });

    // Closing comes after the list and the figures, so a won deal is not
    // missing from the active list those checks just read.
    await menu(page, text("crm.nav.deals"));
    await page.getByRole("row").filter({ hasText: title }).click();
    await expect(page.getByRole("heading", { level: 1, name: new RegExp(title) })).toBeVisible();
    await press(page.getByRole("button", { name: text("crm.action.win"), exact: true }));
    await expect(await unfold(page.getByRole("button", { name: text("crm.action.reopen"), exact: true }))).toBeVisible();
    await expect(page.getByRole("button", { name: text("crm.action.move_deal"), exact: true })).toHaveCount(0);
    await expect(page.getByText(await shownMoney(page, 25000), { exact: true }).first()).toBeVisible();

    await menu(page, text("crm.nav.deals"));
    await page.getByRole("row").filter({ hasText: otherTitle }).click();
    await expect(page.getByText(text("crm.robot.todo_text"), { exact: true }).locator("visible=true").first()).toBeVisible();
    await press(page.getByRole("button", { name: text("crm.action.lose"), exact: true }));
    const losing = page.getByRole("dialog");
    await losing
      .getByRole("combobox", { name: text("crm.field.lost_reason"), exact: true })
      .selectOption({ label: text("crm.reason.price") });
    // turkish-on-purpose: the note a Turkish salesperson types when a lead is lost.
    await losing.getByLabel(text("crm.field.lost_note"), { exact: true }).fill("Pahalı");
    await losing.getByRole("button", { name: text("crm.action.lose"), exact: true }).click();
    await expect(page.getByText(text("crm.reason.price"), { exact: true }).first()).toBeVisible();
    await expect(page.getByText("Pahalı", { exact: true })).toBeVisible();
    await expect(page.getByText(text("crm.robot.todo_text"), { exact: true }).locator("visible=true").first()).toBeVisible();
    await expect(page.getByRole("button", { name: text("crm.action.move_deal"), exact: true })).toHaveCount(0);
    await press(page.getByRole("button", { name: text("crm.action.reopen"), exact: true }));
    await expect(await unfold(page.getByRole("button", { name: text("crm.action.move_deal"), exact: true }))).toBeVisible();
    await expect(page.getByText(stageName).first()).toBeVisible();

    await menu(page, text("crm.nav.deals"));
    await expect(page.getByRole("row").filter({ hasText: title })).toHaveCount(0);
    await expect(page.getByRole("row").filter({ hasText: otherTitle })).toBeVisible();
    await page.getByRole("combobox", { name: text("crm.field.state"), exact: true }).selectOption({
      label: text("crm.state.won"),
    });
    await press(page.getByRole("button", { name: text("crm.action.show"), exact: true }));
    await expect(page.getByRole("row").filter({ hasText: title })).toBeVisible();
    await expect(page.getByRole("row").filter({ hasText: otherTitle })).toHaveCount(0);
  });
}
