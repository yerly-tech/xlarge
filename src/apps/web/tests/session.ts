import { errors, expect, test, type Locator, type Page } from "@playwright/test";

// The action resolves the reporting period on the workspace
// clock. The runner and the browser may both be on a different day.
export async function workspaceToday(page: Page, token: string): Promise<string> {
  const response = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action: "accounting.profitability", context: { period: "today" } },
  });
  expect(response.ok(), await response.text()).toBeTruthy();
  const { period } = await response.json();
  expect(period.from).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  expect(period.to).toBe(period.from);
  return period.from;
}

/** The day so many days after another one, both `YYYY-MM-DD`. A walk about a
 *  day still to come counts it from today: a day written down is past one
 *  morning, and the walk is red with nothing wrong in the product. */
export function daysAfter(day: string, days: number): string {
  return new Date(Date.parse(`${day}T00:00:00Z`) + days * 86_400_000).toISOString().slice(0, 10);
}

// Signing in, the way a person does it.
//
// Every test starts here because the product starts here: there is no screen in
// this application that a stranger can read. The account is the one an
// in-memory server makes for itself at boot, and the password below is handed
// to that server by the Playwright config, which imports it from here. It is a
// development password for a database that dies with its process; nothing in a
// release build carries it.

export const DEVELOPER_EMAIL = "dev@localhost";
/** Also handed to the server by `playwright.config.ts`, which imports it from
 *  here so that the two cannot drift apart. */
export const DEVELOPER_PASSWORD = "a-development-password-for-tests";
/** The example IBAN the walk's transfer form is given. The same string the
 *  platform's payment tests use. Not an account. */
export const WALK_TRANSFER_IBAN = "TR330006100519786457841326";
/** The name the walk shows beside that example IBAN. Not the account. */
export const WALK_TRANSFER_HOLDER = "Yerly Tech";

/** Open Settings (spec 152, spec 213 1C): on the door from the corner's
 *  button, signed in from the person's menu in the top bar. `settings` is the
 *  word for it in the language the page is in now. */
export async function openSettings(page: Page, settings: string): Promise<Locator> {
  const corner = page.getByRole("button", { name: settings, exact: true });
  const account = page.locator("#xl-account");
  await expect(corner.or(account).first()).toBeVisible({ timeout: 15_000 });
  if (await corner.first().isVisible()) {
    await corner.first().click();
  } else {
    await account.click();
    await page.getByRole("menuitem", { name: settings, exact: true }).click();
  }
  const panel = page.getByRole("dialog", { name: settings });
  await expect(panel).toBeVisible();
  return panel;
}

/** Choose a language from Settings. The corner's button on the door only
 *  swaps the pair; the full list is the panel, one button per language,
 *  named in that language and marked with its code. */
export async function pickLanguage(page: Page, code: string, settings: string): Promise<void> {
  const panel = await openSettings(page, settings);
  await panel.locator(`button[data-language="${code}"]`).click();
  await expect(panel).toBeHidden();
}

/** The codes Settings lists, in its order. */
export async function listedLanguages(panel: Locator): Promise<string[]> {
  return panel
    .locator("button[data-language]")
    .evaluateAll((buttons) => buttons.map((button) => button.getAttribute("data-language") ?? ""));
}

/** Choose an appearance in Settings by its word, and close the panel. */
export async function chooseTheme(page: Page, settings: string, theme: string): Promise<void> {
  const panel = await openSettings(page, settings);
  const button = panel.getByRole("button", { name: theme, exact: true });
  await button.click();
  await expect(button).toHaveAttribute("aria-current", "true");
  await page.keyboard.press("Escape");
  await expect(panel).toBeHidden();
}

/** Sign out from the person's menu in the top bar (spec 213, 1C). */
export async function signOut(page: Page, text: (code: string) => string): Promise<void> {
  await page.locator("#xl-account").click();
  await page.getByRole("menuitem", { name: text("shell.sign_out"), exact: true }).click();
}

/** Who is signed in: the account button shows the person's name and carries
 *  their address on hover, and the menu it opens says the address in words. */
export async function expectSignedInAs(
  page: Page,
  text: (code: string) => string,
  email: string,
): Promise<void> {
  const account = page.getByRole("button", { name: text("shell.account"), exact: true });
  await expect(account).toHaveAttribute("title", email, { timeout: 15_000 });
  await account.click();
  await expect(page.getByText(email, { exact: true })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu", { name: text("shell.account") })).toBeHidden();
}

/** Nothing on the page says who was here: no account button, and their
 *  address neither in words nor on hover. */
export async function expectNobodySignedIn(
  page: Page,
  text: (code: string) => string,
  email: string,
): Promise<void> {
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toHaveCount(0);
  await expect(page.getByText(email)).toHaveCount(0);
  await expect(page.getByTitle(email)).toHaveCount(0);
}

/** Ask the server what a code means, so no test carries a second dictionary. */
export async function labels(page: Page): Promise<(code: string) => string> {
  const response = await page.request.get("/api/v1/i18n/tr");
  const dictionary: Record<string, string> = await response.json();
  return (code) => {
    const text = dictionary[code];
    if (text === undefined) throw new Error(`the dictionary has no text for ${code}`);
    return text;
  };
}

/**
 * Open the application, sign in through the screen the server sent, and wait
 * until the first real screen is showing. Returns the token, for the tests that
 * seed data through the API rather than through a form.
 */
export async function signIn(page: Page): Promise<string> {
  // Keep the full report, including the component path and source location.
  // A soft assertion lets the walk exercise the rest of the screen too.
  page.on("console", (message) => {
    if (message.type() === "warning" || message.type() === "error") {
      expect.soft(message.text()).not.toMatch(
        /^\[(STRICT_READ_UNTRACKED|PENDING_ASYNC_UNTRACKED_READ|UNTRACKED_READ_AFTER_AWAIT|CAUGHT_REACTIVE_READ)\]/,
      );
    }
  });
  await page.goto("/");
  const text = await labels(page);

  const email = page.getByLabel(text("auth.field.email"));
  await expect(email).toBeVisible();
  await email.fill(DEVELOPER_EMAIL);
  await page.getByLabel(text("auth.field.password")).fill(DEVELOPER_PASSWORD);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();

  // Signing in lands on whatever was asked for, which at boot is the screen
  // the server put first in this person's menu. Which one that is belongs to
  // the server, so what is waited for here is the workspace being drawn and
  // the door being gone — no test names the first screen, because no client
  // does either.
  //
  // Fifteen seconds rather than the default five: a password is checked by a
  // hash made to be slow, and with every walk signing in at once on one machine
  // the fifth second was passed twice in a night of runs — by the queue, not by
  // anything this product does wrong.
  await expect(
    page.getByRole("button", { name: text("shell.account"), exact: true }),
  ).toBeVisible({ timeout: 15_000 });
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);

  const token = await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"));
  if (!token) throw new Error("signed in, but the client kept no session");

  // A workspace being born opens on the short menu. The walks that follow
  // click today's groups, so this shared account is put on the full menu
  // before a walk looks. A walk of the short menu uses an account of its own.
  await showFullMenu(page, text);
  return token;
}

/**
 * A stamp for the names a walk makes, that no other walk running at the same
 * moment has. `Date.now()` alone was not: two workers started in the same
 * millisecond once booked in two partners called "Acme 1790171413345",
 * and each walk found both. The worker's own number after it keeps the shape
 * every code box already accepts — digits.
 */
export function unique(): string {
  return `${Date.now()}${test.info().workerIndex}`;
}

/** A second manager who has signed in, so that somebody can decide what this
 *  walk asks for: one person never decides their own request, and an invited
 *  person does not count until they have signed in. */
export async function managerWhoSignedIn(page: Page, token: string, name: string): Promise<void> {
  const email = `${name.toLowerCase()}-${unique()}@example.com`;
  const password = "a long enough password for anyone";
  for (const [bearer, action, context] of [
    [token, "identity.invite", { email, name, role: "manager" }],
    [token, "identity.set_password", { email, password }],
    ["", "auth.sign_in", { email, password }],
  ] as const) {
    const answer = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${bearer}` },
      data: { surfaceId: "", action, context },
    });
    expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
  }
}

/** Skip the short tour when it is on screen (spec 153). */
export async function skipTour(page: Page, text: (code: string) => string): Promise<void> {
  const tour = page.getByRole("dialog", { name: text("shell.tour.title") });
  if (await tour.isVisible()) {
    const saved = page.waitForResponse(
      (response) =>
        response.request().method() === "POST" &&
        (response.request().postData() ?? "").includes("shell.seen_tour"),
    );
    await page.getByRole("button", { name: text("shell.tour.skip"), exact: true }).click();
    await saved;
  }
  await expect(tour).toHaveCount(0);
}

type Words = (code: string) => string;

/** The rail's places, from 1024 px wide (spec 213). Found by the shell's own
 *  ids rather than their words, so a walk in another language finds them. */
function railOf(page: Page): Locator {
  return page.locator("#xl-menu-rail");
}

/** The menu's list that shows: the rail's panel, or the phone's drawer. */
function visibleMenu(page: Page): Locator {
  return page.locator("#xl-menu-panel nav, #xl-menu-drawer nav").locator("visible=true");
}

/** The menu, opening the phone's drawer, or the rail's panel over the page
 *  between 1024 and 1279 px, when that is where it lives. `opened` says
 *  something was opened over the page that the caller may close again. */
async function menuNav(page: Page): Promise<{ nav: Locator; opened: boolean }> {
  const nav = visibleMenu(page);
  const open = page.locator('header button[aria-controls="xl-menu-drawer"]').locator("visible=true");
  const rail = railOf(page).locator("visible=true");
  // With the drawer open both are in the tree. The first one showing is enough.
  await expect(nav.or(open).or(rail).first()).toBeVisible();
  if ((await nav.count()) > 0) return { nav, opened: false };
  if ((await rail.count()) > 0) {
    await rail.getByRole("button").first().click();
    await expect(nav).toBeVisible();
    return { nav, opened: true };
  }
  await open.click();
  await expect(nav).toBeVisible();
  return { nav, opened: true };
}

/** The long menu, when the account is still on the short one (spec 153).
 *  The switch's second button, in whichever language the page is in. */
async function chooseAdvanced(page: Page): Promise<void> {
  const advanced = page.locator('[data-tour="switch"]').locator("visible=true").getByRole("button").nth(1);
  await expect(advanced).toBeVisible();
  if ((await advanced.getAttribute("aria-pressed")) === "true") return;
  const saved = page.waitForResponse(
    (response) =>
      response.request().method() === "POST" &&
      (response.request().postData() ?? "").includes("shell.set_mode"),
  );
  await advanced.click();
  await saved;
}

/**
 * Skip the tour and put this account on the long menu (spec 153).
 *
 * A new account, and a customer following a link, open on the short one,
 * because the workspace was born that way. A walk that then names a screen
 * the short list leaves out asks for the long one here. The phone's drawer,
 * or the panel over the page, is closed again. A walk of the short menu does
 * not call this.
 */
export async function showFullMenu(page: Page, text?: Words): Promise<void> {
  const words = text ?? (await labels(page));
  await skipTour(page, words);
  const { nav, opened } = await menuNav(page);
  await chooseAdvanced(page);
  if (opened) {
    const width = page.viewportSize()?.width ?? 400;
    await page.mouse.click(Math.max(width - 8, 0), 24);
    await expect(nav).toBeHidden();
  }
}

/**
 * Bring a menu entry into view, the way a person finds it (spec 213): the
 * phone's drawer is opened; from 1024 px the rail's places are pressed one
 * after the other until the panel lists it; on the phone's short list, the
 * long one is asked for. The entry is any locator, so a walk that tells two
 * entries apart by their screen can use this too. Given the entry's `name`,
 * a desk types it into the panel's search box first, which finds a screen in
 * any group at once.
 */
export async function revealEntry(page: Page, entry: Locator, name?: string): Promise<void> {
  if (await entry.first().isVisible()) return;
  await menuNav(page);
  if (await entry.first().isVisible()) return;
  const search = page.locator('#xl-menu-panel input[type="search"]').locator("visible=true");
  if (name && (await search.count()) > 0) {
    await search.fill(name);
    if (await entry.first().isVisible()) return;
  }
  const rail = railOf(page);
  if (await rail.isVisible()) {
    const places = rail.getByRole("button");
    const count = await places.count();
    for (let at = 0; at < count; at += 1) {
      const place = places.nth(at);
      if ((await place.getAttribute("aria-pressed")) === "true") continue;
      await place.click();
      await expect(place).toHaveAttribute("aria-pressed", "true");
      if (await entry.first().isVisible()) return;
    }
    return;
  }
  await chooseAdvanced(page);
}

/**
 * Open one menu entry by the words on it.
 *
 * The phone keeps the menu in a drawer, and from 1024 px a screen is in its
 * group's panel beside the rail, found by its name in the panel's search
 * box. A short menu does not list every screen;
 * this asks for the long one and then presses the entry. Choosing an entry
 * closes the drawer, which is what the product does.
 *
 * A walk that is in another language gives its own words, so the person's
 * button and the tour it waits for are the ones on screen.
 */
export async function openEntry(page: Page, label: string, words?: Words): Promise<void> {
  const text = words ?? (await labels(page));
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await skipTour(page, text);
  const entry = page.getByRole("button", { name: label, exact: true });
  await revealEntry(page, entry, label);
  await entry.click();
}

/** One kind as the front door draws it (`workspace::front_offers`). */
export type DoorOffer = {
  key: string;
  button: string;
  lead: string;
  highlights: { icon: string; title: string; sub: string }[];
  apps: { key: string; name: string; icon: string }[];
};

/** The real door's offers, read before any test stands in for the door. */
export async function doorOffers(page: Page): Promise<DoorOffer[]> {
  const response = await page.request.get("/api/v1/demo");
  const body = (await response.json()) as { offers?: DoorOffer[] };
  if (!body.offers?.length) throw new Error("the door sent no offers");
  return body.offers;
}

/** A front door a test can stand in for, with the server's own offers. */
export function frontDoor(offers: DoorOffer[], extra: Record<string, unknown> = {}) {
  return {
    frontDoor: true,
    minutes: [10, 60],
    legal: "https://legal.example",
    sectors: offers.map((offer) => offer.key),
    offers,
    ...extra,
  };
}

/** The value a record's screen shows beside a label: the `dd` after the `dt`
 *  that says exactly that (spec 009). */
export function valueBeside(page: Page, label: string) {
  return page
    .getByRole("term")
    .filter({ hasText: new RegExp(`^${label.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`) })
    .locator("xpath=following-sibling::dd[1]");
}

/** A button where a person can see it (spec 213, 2C): a page header's
 *  buttons after the first fold into one menu under 640 px, which is opened
 *  when the button is in it. The header may be drawn again while a screen is
 *  read, which closes the menu, so it is opened until the button shows (or
 *  the test's time is up). Anywhere else, the button as it is. */
export async function unfold(target: Locator): Promise<Locator> {
  const page = target.page();
  const toggle = page.locator("[data-xl-page-header] .xl-header-more").locator("visible=true").first();
  // A dialog or a confirmation on the screen: the menu's button is under it.
  const covered = page.locator("[role='dialog'], [role='alertdialog']").locator("visible=true");
  // The header is drawn again while a screen is read, and the menu's button may
  // be gone by the next line: then there is no answer, and nobody waits for one.
  const opened = async () =>
    (await toggle.isVisible())
      ? await toggle.getAttribute("aria-expanded", { timeout: 2_000 }).catch(() => null)
      : null;
  while (!(await target.isVisible())) {
    if ((await covered.count()) === 0 && (await opened()) === "false") {
      // The screen may be read again under the press: the header is drawn
      // anew, and the loop looks again.
      await toggle.click({ timeout: 2_000 }).catch(() => undefined);
    }
    await page.waitForTimeout(200);
  }
  // Opened for nothing: the button was elsewhere, and the menu would cover it.
  const inMenu = await target.evaluate((button) => button.closest(".xl-header-rest") !== null);
  if (!inMenu && (await opened()) === "true") {
    await toggle.click();
  }
  return target;
}

/** Press a button the way a person does: on a phone a page header's
 *  buttons after the first are in its menu, opened first (`unfold`). A screen
 *  read again closes the menu, also between the opening and the press: then it
 *  is opened again, until the button was pressed or the test's time is up. */
export async function press(target: Locator): Promise<void> {
  for (;;) {
    const button = await unfold(target);
    try {
      return await button.click({ timeout: 15_000 });
    } catch (error) {
      // Not pressed in that time. Anything else is the walk's own failure.
      if (!(error instanceof errors.TimeoutError)) throw error;
    }
  }
}
