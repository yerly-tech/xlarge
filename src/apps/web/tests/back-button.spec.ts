import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, signIn, unique } from "./session";

// The back button goes back a screen (spec 078). Every screen a person opens
// is a step in the browser history: back shows the one before, read again,
// forward the one after, and back from the first screen after signing in
// leaves the app. A phone set to English opens the door in English. And no
// screen of the menu scrolls sideways at a phone width.

async function act(page: Page, token: string, action: string, context: Record<string, unknown>) {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
  return answer.json();
}

async function menu(page: Page, label: string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

/** Every screen the menu offers this person, by name. */
function screensIn(value: unknown, found: Set<string> = new Set()): Set<string> {
  if (typeof value === "string" && /^screen:[a-z_]+\.[a-z_.-]+$/.test(value)) found.add(value);
  else if (Array.isArray(value)) value.forEach((item) => screensIn(item, found));
  else if (value && typeof value === "object") Object.values(value).forEach((item) => screensIn(item, found));
  return found;
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`back and forward go a screen at a time (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await page.goto("about:blank");
    const owner = await signIn(page);
    const text = await labels(page);
    const first = await page.getByRole("heading", { level: 1 }).first().textContent();
    const what = `Back partner ${unique()}`;
    const partner = await act(page, owner, "partners.create", { name: what, kind: "customer" });

    await menu(page, text("partners.nav.partners"));
    const partners = page.getByRole("heading", { name: text("partners.title.list") });
    await expect(partners).toBeVisible();
    await page.getByRole("cell", { name: what }).click();
    const opened = page.getByRole("heading", { level: 1, name: what });
    await expect(opened).toBeVisible();

    // A message arriving reads the screen again and writes no step.
    const steps = await page.evaluate(() => window.history.length);
    await act(page, owner, "talk.write", {
      kind: "partner",
      id: partner.id,
      screen: "partners.partner",
      label: partner.code,
      text: `Arrived ${what}`,
    });
    await expect(page.getByText(`Arrived ${what}`)).toBeVisible({ timeout: 10_000 });
    expect(await page.evaluate(() => window.history.length)).toBe(steps);

    await page.goBack();
    await expect(partners).toBeVisible();
    await page.goBack();
    await expect(page.getByRole("heading", { level: 1 }).first()).toHaveText(first ?? "");
    await page.goForward();
    await expect(partners).toBeVisible();
    await page.goForward();
    await expect(opened).toBeVisible();

    // Back past the first screen after signing in leaves the app.
    await page.goBack();
    await page.goBack();
    await page.goBack();
    await expect(page).toHaveURL("about:blank");
  });
}

test("a browser set to English opens the door in English", async ({ browser }) => {
  const context = await browser.newContext({ locale: "en-US" });
  const page = await context.newPage();
  await page.goto("/");
  const english: Record<string, string> = await (await page.request.get("/api/v1/i18n/en")).json();
  await expect(page.getByLabel(english["auth.field.email"] ?? "")).toBeVisible();
  // Once a language is chosen, it is kept whatever the device says.
  await page.evaluate(() => window.localStorage.setItem("xlarge.language", "tr"));
  await page.reload();
  const turkish: Record<string, string> = await (await page.request.get("/api/v1/i18n/tr")).json();
  await expect(page.getByLabel(turkish["auth.field.email"] ?? "")).toBeVisible();
  await context.close();
});

// Hundreds of screens share the same clock in a single test. Divide the
// full list in a stable order so every screen is still measured once.
const parts = 4;
for (let part = 0; part < parts; part += 1) {
  test(`no screen of the menu scrolls sideways at a phone width (${part + 1}/${parts})`, async ({ page }) => {
    test.setTimeout(240_000);
    await page.setViewportSize({ width: 390, height: 844 });
    const owner = await signIn(page);
    const described = await act(page, owner, "shell.describe", {});
    const screens = [...screensIn(described.menu ?? described)].sort();
    expect(screens.length).toBeGreaterThan(20);
    const wide: string[] = [];
    for (let at = part; at < screens.length; at += parts) {
      const screen = screens[at]!;
      await test.step(screen, async () => {
        // The client reports the open after applying the screen. The
        // response alone can arrive while the previous page is still up.
        const shown = page.waitForRequest((request) => {
          if (!request.url().endsWith("/api/v1/action")) return false;
          const action = request.postDataJSON()?.action;
          return action?.name === "shell.opened" && action.context.screen === screen;
        });
        await page.evaluate((asked) => {
          window.history.pushState({ xlarge: 1, screen: asked, about: {} }, "");
          window.dispatchEvent(new PopStateEvent("popstate", { state: window.history.state }));
        }, screen);
        await shown;
        const over = await page.evaluate(async () => {
          await document.fonts.ready;
          await new Promise(requestAnimationFrame);
          return document.documentElement.scrollWidth - window.innerWidth;
        });
        if (over > 1) wide.push(`${screen} (+${over}px)`);
      });
    }
    expect(wide, `screens that run past 390 px: ${wide.join(", ")}`).toEqual([]);
  });
}
