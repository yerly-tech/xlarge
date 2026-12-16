import { touch } from "./safir";
import { expect, test, type Locator, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// State, detail and feedback (spec 213, 2C): a record's page header folds its
// buttons into one menu on a phone, and the shell's toasts and a refused
// screen are drawn by the one shared toast and the one shared refusal.

async function openPartner(page: Page): Promise<{ text: (code: string) => string; what: string }> {
  const token = await signIn(page);
  const text = await labels(page);
  const what = "A partner " + unique();
  const made = await page.request.post("/api/v1/action", {
    headers: { authorization: "Bearer " + token },
    data: { surfaceId: "", action: "partners.create", context: { name: what, kind: "customer" } },
  });
  expect(made.ok(), await made.text()).toBeTruthy();
  await openEntry(page, text("partners.nav.partners"));
  await page.getByRole("cell", { name: what }).click();
  await expect(page.getByRole("heading", { level: 1, name: what })).toBeVisible({ timeout: 15_000 });
  return { text, what };
}

/** The action a request from the client names: `{ action: { name } }`. */
function nameOf(body: unknown): string | undefined {
  const action = (body as { action?: { name?: unknown } } | null)?.action;
  return typeof action?.name === "string" ? action.name : undefined;
}

/** The yes of an "Are you sure?", when the button asked one before `then`
 *  showed: a button that may not be undone asks first (the shared confirm). */
async function yes(page: Page, text: (code: string) => string, then: Locator): Promise<void> {
  const asking = page.getByRole("alertdialog");
  await expect(asking.or(then).first()).toBeVisible();
  if (await asking.isVisible()) {
    await asking.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
  }
}

/** The buttons a person can see in the page header. */
async function shownButtons(page: Page): Promise<string[]> {
  return page
    .locator("[data-xl-page-header] button")
    .evaluateAll((buttons) =>
      buttons
        .filter((button) => (button as HTMLElement).offsetParent !== null)
        .map((button) => (button.textContent ?? "").trim()),
    );
}

test("a record page on a phone shows one header button and the rest in one menu", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const { text } = await openPartner(page);
  const header = page.locator("[data-xl-page-header]");
  const more = header.getByRole("button", { name: text("shell.more_actions") });

  // A laptop: every button in the row, no menu.
  await expect(header.getByRole("button", { name: text("partners.action.archive") })).toBeVisible();
  await expect(header.getByRole("button", { name: text("erasure.action.ask") })).toBeVisible();
  await expect(more).toBeHidden();
  await page.screenshot({ path: test.info().outputPath("record-desktop-light.png") });
  await page.emulateMedia({ colorScheme: "dark" });
  await expect(page.locator("html")).toHaveClass(/\bdark\b/);
  // The buttons' colour eases; the picture is of where it lands.
  await page.waitForTimeout(300);
  await page.screenshot({ path: test.info().outputPath("record-desktop-dark.png") });
  await page.emulateMedia({ colorScheme: "light" });

  // A phone: the first button and the menu's, each a touch target, and the page
  // does not scroll sideways.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(more).toBeVisible();
  await expect(more).toHaveAttribute("aria-expanded", "false");
  const shown = await shownButtons(page);
  expect(shown).toEqual([text("partners.action.archive"), text("shell.more_actions")]);
  for (const button of [header.getByRole("button", { name: text("partners.action.archive") }), more]) {
    const box = await button.boundingBox();
    expect(box?.height ?? 0).toBeGreaterThanOrEqual(touch);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  await expect(header.getByRole("button", { name: text("erasure.action.ask") })).toBeHidden();

  // The menu opens with the rest; a dialog opened from it is the same one,
  // and Escape closes the dialog, then the menu.
  await more.click();
  await expect(more).toHaveAttribute("aria-expanded", "true");
  const ask = header.getByRole("button", { name: text("erasure.action.ask") });
  await expect(ask).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  await page.screenshot({ path: test.info().outputPath("record-phone-menu.png") });
  await ask.click();
  const dialog = page.getByRole("dialog", { name: text("erasure.action.ask") });
  await expect(dialog).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(ask).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(more).toHaveAttribute("aria-expanded", "false");
  await expect(more).toBeFocused();
  await expect(ask).toBeHidden();
});

test("a toast and a refusal are drawn by the shared parts", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const { text } = await openPartner(page);

  // What an action says it did is a toast in the success tone, read politely.
  await page.route("**/api/v1/action", async (route) => {
    if (nameOf(route.request().postDataJSON()) !== "partners.archive") return route.fallback();
    const response = await route.fetch();
    const body = (await response.json()) as Record<string, unknown>;
    return route.fulfill({ response, json: { ...body, said: { code: "partners.action.archive" } } });
  });
  await page.getByRole("button", { name: text("partners.action.archive") }).click();
  const told = page.locator('[data-xl-toast="success"]');
  await yes(page, text, told);
  await expect(told).toBeVisible();
  await expect(told).toHaveAttribute("role", "status");
  await expect(told).toContainText(text("partners.action.archive"));

  // A refused action is a toast in the danger tone, read at once.
  await page.unroute("**/api/v1/action");
  await page.route("**/api/v1/action", async (route) => {
    if (nameOf(route.request().postDataJSON()) !== "partners.restore") return route.fallback();
    return route.fulfill({ status: 403, json: { code: "action.not_allowed" } });
  });
  await page.getByRole("button", { name: text("partners.action.restore") }).click();
  const refused = page.locator('[data-xl-toast="danger"]');
  await yes(page, text, refused);
  await expect(refused).toBeVisible();
  await expect(refused).toHaveAttribute("role", "alert");
  await expect(refused).toContainText(text("action.not_allowed"));

  // A screen the person may not open is the shared refusal, calm and grey.
  await page.unroute("**/api/v1/action");
  await page.route("**/api/v1/action", async (route) => {
    if (nameOf(route.request().postDataJSON()) !== "screen:identity.people") return route.fallback();
    return route.fulfill({ status: 403, json: { code: "action.not_allowed" } });
  });
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("screen:identity.people");
  await page.keyboard.press("Enter");
  const refusal = page.locator("[data-xl-refusal]");
  await expect(refusal).toBeVisible();
  await expect(refusal).toContainText(text("action.not_allowed"));
  await expect(refusal).toContainText(text("shell.refused_hint"));
  await expect(page.locator("[data-xl-page-header]")).toHaveCount(0);
});
