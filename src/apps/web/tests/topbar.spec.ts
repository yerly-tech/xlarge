import { compactControl, compactRow, control, touch } from "./safir";
import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, openSettings, signIn, unique } from "./session";

// The quiet top bar and Settings (spec 213, 1C): one button for the person,
// whose menu is used from the keyboard; a density switch whose compact rows
// are 32 px and controls 30 px, kept across a reload with no flash, and never
// on a phone; a trail that is the screen's name alone on a phone.

test.setTimeout(120_000);

type Words = (code: string) => string;

async function partnersList(page: Page, text: Words, token: string): Promise<string> {
  // Short, so it is one line in its column however many partners the
  // database already holds.
  const name = `Dense ${unique().slice(-7)}`;
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "partners.create", context: { name, kind: "customer" } },
  });
  expect(answer.ok(), await answer.text()).toBeTruthy();
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("cell", { name }).first()).toBeVisible();
  return name;
}

/** The height of a list row that holds one line, and of the list's controls. */
async function sizes(page: Page, name: string): Promise<{ row: number; button: number; input: number }> {
  const row = await page.getByRole("row", { name: new RegExp(name) }).first().boundingBox();
  const button = await page.locator("main .xl-button").locator("visible=true").first().boundingBox();
  // The list's search box is its field (spec 213, 2A drew it as .xl-list-search).
  const input = await page.locator("main .xl-list-search").locator("visible=true").first().boundingBox();
  return {
    row: Math.round(row?.height ?? 0),
    button: Math.round(button?.height ?? 0),
    input: Math.round(input?.height ?? 0),
  };
}

test("the person's menu holds who they are, Settings and Sign out, and is used from the keyboard", async ({
  page,
}) => {
  await signIn(page);
  const text = await labels(page);
  const account = page.getByRole("button", { name: text("shell.account"), exact: true });
  await account.focus();
  await page.keyboard.press("ArrowDown");
  const menu = page.getByRole("menu", { name: text("shell.account") });
  const settings = menu.getByRole("menuitem", { name: text("shell.settings"), exact: true });
  const out = menu.getByRole("menuitem", { name: text("shell.sign_out"), exact: true });
  await expect(settings).toBeFocused();
  await expect(page.getByText(text("identity.role.owner")).locator("visible=true").first()).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await expect(out).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(settings).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();
  await expect(account).toBeFocused();

  // Enter on Settings opens the panel at the language being read; Escape
  // closes it and hands the focus back.
  await page.keyboard.press("ArrowDown");
  await expect(settings).toBeFocused();
  await page.keyboard.press("Enter");
  const panel = page.getByRole("dialog", { name: text("shell.settings") });
  await expect(panel).toBeVisible();
  await expect(panel.locator('button[data-language="tr"]')).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel).toBeHidden();
  await expect(account).toBeFocused();
});

test("compact draws a list row at 32 px and a control at 30 px, kept after a reload, and a phone stays comfortable", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const token = await signIn(page);
  const text = await labels(page);
  const name = await partnersList(page, text, token);
  const comfortable = await sizes(page, name);
  expect(comfortable.row).toBeGreaterThan(compactRow);
  expect(comfortable.button).toBe(control);
  expect(comfortable.input).toBe(control);

  const panel = await openSettings(page, text("shell.settings"));
  const compact = panel.getByRole("button", { name: text("shell.density.compact"), exact: true });
  await expect(panel.getByRole("button", { name: text("shell.density.comfortable"), exact: true })).toHaveAttribute(
    "aria-current",
    "true",
  );
  await compact.click();
  await expect(compact).toHaveAttribute("aria-current", "true");
  await page.keyboard.press("Escape");
  expect(await sizes(page, name)).toEqual({ row: compactRow, button: compactControl, input: compactControl });

  // Kept, and compact before the client has run: no comfortable flash.
  await page.reload({ waitUntil: "domcontentloaded" });
  expect(await page.evaluate(() => document.documentElement.classList.contains("compact"))).toBe(true);
  // The client's own density.ts sets the class too, once it has run; with the
  // client held back, the page is still compact, from theme.js alone.
  await page.route("**/src/main.tsx*", (route) => route.abort());
  await page.reload({ waitUntil: "domcontentloaded" });
  expect(
    await page.evaluate(() => document.documentElement.classList.contains("compact")),
    "compact before the client runs",
  ).toBe(true);
  await page.unroute("**/src/main.tsx*");
  await page.reload({ waitUntil: "domcontentloaded" });
  await openEntry(page, text("partners.nav.partners"));
  await expect(page.getByRole("cell", { name }).first()).toBeVisible();
  expect(await sizes(page, name)).toEqual({ row: compactRow, button: compactControl, input: compactControl });

  // A phone is drawn comfortable whatever was chosen: a finger's targets do
  // not shrink.
  await page.setViewportSize({ width: 390, height: 844 });
  for (const control of ["header .xl-icon-button", "main .xl-button", "main .xl-list-search input", "main .xl-list-tool"]) {
    const box = await page.locator(control).locator("visible=true").first().boundingBox();
    if (control === "header .xl-icon-button") expect(Math.round(box?.height ?? 0)).toBe(touch);
    expect(box?.height ?? 0, control).toBeGreaterThanOrEqual(touch);
    expect(box?.width ?? 0, control).toBeGreaterThanOrEqual(touch);
  }
});

test.describe("touch with a saved compact preference", () => {
  test.use({ hasTouch: true });

  test("a wide tablet and a narrow RTL form keep touch targets", async ({ page }) => {
    await page.setViewportSize({ width: 1100, height: 800 });
    await page.addInitScript(() => localStorage.setItem("xlarge.density", "compact"));
    await signIn(page);
    await expect(page.locator("html")).toHaveClass(/compact/);
    const text = await labels(page);
    await openEntry(page, text("partners.nav.partners"));
    const create = page.getByRole("button", { name: text("partners.action.create"), exact: true });
    await expect(create).toBeVisible();
    expect((await create.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(touch);
    await create.tap();
    const name = page.getByLabel(text("partners.field.name"));
    await expect(name).toBeVisible();
    await page.evaluate(() => { document.documentElement.dir = "rtl"; });
    await page.setViewportSize({ width: 360, height: 800 });
    for (const target of [name, page.getByRole("button", { name: text("action.save"), exact: true })]) {
      const box = await target.boundingBox();
      expect(box?.height ?? 0).toBeGreaterThanOrEqual(touch);
      expect(box?.width ?? 0).toBeGreaterThanOrEqual(touch);
    }
    expect(await page.locator("main").evaluate((main) => main.scrollWidth - main.clientWidth)).toBeLessThanOrEqual(0);
  });
});

test("on a phone the trail is the screen's name, and a cut crumb has its whole name on hover", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("partners.nav.partners"));
  const trail = page.getByRole("navigation", { name: text("shell.breadcrumb") });
  await expect(trail.getByText(text("shell.group.commercial"), { exact: true })).toBeVisible();
  for (const crumb of await trail.locator("li > a, li > span").all()) {
    const words = (await crumb.textContent())?.trim() ?? "";
    await expect(crumb).toHaveAttribute("title", words);
  }

  await page.setViewportSize({ width: 390, height: 844 });
  await expect(trail.getByText(text("shell.group.commercial"), { exact: true })).toBeHidden();
  await expect(trail.getByText(text("partners.nav.partners"), { exact: true })).toBeVisible();
  const sideways = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(sideways).toBeLessThanOrEqual(0);
});
