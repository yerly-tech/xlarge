import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, press, revealEntry, showFullMenu, signIn, unfold, unique } from "./session";

// Who may open what, and where I am signed in (spec 037). The owner opens a
// person's screen, reads which modules they may open and why, and closes one
// to them from its row; the person's menu no longer has it. The person sees
// where they are signed in on My account. A leader writes a notice to them,
// and it reaches their notices. Walked at a phone's width and a laptop's, and
// photographed.

async function menu(page: Page, label: string): Promise<void> {
  await openEntry(page, label);
}

/** The notifications page, from the bell. */
async function notices(page: Page): Promise<void> {
  const text = await labels(page);
  await page.getByRole("button", { name: text("shell.notifications"), exact: true }).click();
  await page.getByRole("button", { name: text("shell.all_notifications") }).click();
  await expect(page.getByRole("heading", { level: 1, name: text("notify.title.page") })).toBeVisible();
}

async function yes(page: Page): Promise<void> {
  const text = await labels(page);
  await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a module closed to one person leaves their menu, and they see where they are signed in (${name})`, { tag: "@path" }, async ({
    page,
  }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    const owner = await signIn(page);
    const text = await labels(page);
    const act = async (token: string, action: string, context: Record<string, unknown>) => {
      const answer = await page.request.post("/api/v1/action", {
        headers: { authorization: `Bearer ${token}` },
        data: { surfaceId: "", action, context },
      });
      expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
      return answer.json();
    };

    // An operator of the company, with a password of their own.
    const email = `narrow-${unique()}@example.com`;
    const password = "a long enough password for anyone";
    await act(owner, "identity.invite", { email, name: `Temporary ${unique()}`, role: "operator" });
    await act(owner, "identity.set_password", { email, password });

    // The owner reads what they may open, and closes the partners to them.
    await menu(page, text("identity.nav.people"));
    // Wait for the screen itself, not just for a box with the search's words:
    // every list's box says the same thing, so under load the fill below
    // reached the box of the screen the person had just left (Candidates) while
    // People was still on its way. That box then went with its screen, and
    // the one drawn for People was empty. A person types into the list they
    // are looking at.
    await expect(page.getByRole("heading", { level: 1, name: text("identity.title.people") })).toBeVisible();
    // The list is asked again once typing pauses. The cell is this search's
    // own answer: the first page holds at most two hundred people, in email
    // order, and a search that has not answered — or could not — leaves that
    // page where it was. A failure here is the response, not a missing cell.
    const found = page.waitForResponse((response) => {
      const data = response.request().postData() ?? "";
      return (
        response.url().includes("/api/v1/action") &&
        data.includes("identity.list") &&
        data.includes(`"query":${JSON.stringify(email)}`)
      );
    });
    await page.getByPlaceholder(text("list.search")).fill(email);
    const answer = await found;
    expect(answer.ok(), await answer.text()).toBeTruthy();
    await page.getByRole("cell", { name: email, exact: true }).click();
    await expect(page.getByText(text("identity.title.access")).first()).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`access-${name}.png`), fullPage: true });
    // Partners sorts after the other modules. Bring that row to
    // the middle of the page before pressing it: the corner bubble covers the
    // bottom edge, and a longer list leaves the row there.
    const partners = page.getByRole("cell", { name: text("partners.nav.partners"), exact: true });
    await partners.evaluate((element) => element.scrollIntoView({ block: "center", inline: "nearest" }));
    await partners.click();
    await press(page.getByRole("button", { name: text("identity.action.close_module"), exact: true }));
    await yes(page);
    await expect(page.getByText(text("identity.access.narrowed_away"))).toBeVisible();
    await expect(await unfold(page.getByRole("button", { name: text("identity.action.open_module"), exact: true }))).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`module-access-${name}.png`) });

    // A notice to them from the notifications page.
    await notices(page);
    await press(page.getByRole("button", { name: text("notify.title.broadcast"), exact: true }));
    await page.getByLabel(text("notify.field.to")).fill(email);
    await page.getByLabel(text("notify.field.title")).fill("Fire drill");
    await page.getByLabel(text("notify.field.text")).fill("Everybody out at three.");
    await press(page.getByRole("button", { name: text("notify.action.broadcast"), exact: true }));
    // The page shows what was already stored when it opened. Leaving before
    // the send finishes opens the other person's page with nothing on it.
    const sent = page.waitForResponse(
      (response) =>
        response.ok() && (response.request().postData()?.includes('"notify.broadcast"') ?? false),
    );
    await yes(page);
    expect(((await (await sent).json()) as { told?: number }).told).toBe(1);

    // The person signs in: no partners in their menu, the notice waiting,
    // and this device among the places they are signed in.
    await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
    await page.goto("/");
    await page.getByLabel(text("auth.field.email")).fill(email);
    await page.getByLabel(text("auth.field.password")).fill(password);
    await press(page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }));
    await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
      timeout: 15_000,
    });
    await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
    await showFullMenu(page, text);
    // A phone keeps the menu in a drawer; at a desk Account is in its own
    // group's panel beside the rail (spec 213). Account is not on the short
    // list: it shows once the long menu is drawn.
    const account = page.getByRole("button", { name: text("auth.nav.account"), exact: true });
    await revealEntry(page, account);
    await expect(account).toBeVisible();
    await expect(page.getByRole("button", { name: text("partners.nav.partners"), exact: true })).toHaveCount(0);
    // The drawer's long list holds every screen of the menu, drawn or not.
    await expect(page.locator('#xl-menu-drawer button[data-tour="partners.list"]')).toHaveCount(0);
    await expect(page.locator('#xl-menu-drawer button[data-tour="auth.account"]')).not.toHaveCount(0);
    await account.click();
    await expect(page.getByText(text("auth.title.sessions"))).toBeVisible();
    await expect(page.getByRole("cell", { name: text("auth.browser.chrome"), exact: true }).first()).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`my-sessions-${name}.png`), fullPage: true });
    await notices(page);
    await expect(page.getByText("Everybody out at three.", { exact: false })).toBeVisible();
  });
}

// Ending a session from its own screen goes back to where it was opened from
// (spec 080): the account screen here, a product's own list of sessions where
// it has one, and never a screen the product may not serve.
test("a session ended from its screen goes back to the list it was opened from", async ({ page }) => {
  test.setTimeout(90_000);
  const owner = await signIn(page);
  const text = await labels(page);
  const email = `elsewhere-${unique()}@example.com`;
  const password = `a password for ${unique()}`;
  for (const [action, context] of [
    ["identity.invite", { email, name: `Elsewhere ${unique()}`, role: "operator" }],
    ["identity.set_password", { email, password }],
  ] as const) {
    const answer = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${owner}` },
      data: { surfaceId: "", action, context },
    });
    expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
  }
  // Signed in somewhere else as well.
  const there = await page.request.post("/api/v1/action", {
    data: { surfaceId: "", action: "auth.sign_in", context: { email, password } },
  });
  expect(there.ok(), await there.text()).toBeTruthy();

  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(password);
  await press(page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }));
  await menu(page, text("auth.nav.account"));
  // Two rows: this device, ticked, and the other one.
  const rows = page.getByRole("row").filter({ has: page.getByRole("cell") });
  await expect(rows).toHaveCount(2);
  await rows.filter({ hasNot: page.getByRole("cell", { name: "✓", exact: true }) }).first().click();
  await press(page.getByRole("button", { name: text("auth.action.end_session"), exact: true }));
  await yes(page);
  await expect(page.getByRole("heading", { level: 1, name: text("auth.title.account") })).toBeVisible();
  await expect(rows).toHaveCount(1);
});
