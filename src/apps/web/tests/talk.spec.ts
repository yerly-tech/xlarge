import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, showFullMenu, signIn, unique } from "./session";
import { touch } from "./safir";

// People talk on a record and to each other (spec 077). The owner writes on a
// partner conversation and names an analyst; the analyst is told on the
// bell, opens the partner from the notice and answers there. Then the analyst
// reads and accepts the rule, writes to a colleague in the bubble and takes a
// message back; the colleague is told on the bell, and the notice opens the
// conversation in the bubble. Who may read what, telling once, the rule and
// the years are `platform/tests/talk.rs` and `apps/server/src/talk_walks.rs`.
// Walked at a phone's width and a laptop's.

type Person = { email: string; password: string; name: string };

async function act(page: Page, token: string, action: string, context: Record<string, unknown>) {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
  return answer.json();
}

function reaction(text: (code: string) => string, emoji: string, count: number): string {
  return text("talk.react").replace("{emoji}", emoji).replace("{count}", String(count));
}

async function menu(page: Page, label: string): Promise<void> {
  const entry = page.getByRole("button", { name: label, exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

/** Sign in as somebody other than the developer, through the screen. */
async function signInAs(page: Page, who: Person): Promise<void> {
  const text = await labels(page);
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(who.email);
  await page.getByLabel(text("auth.field.password")).fill(who.password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
  await showFullMenu(page, text);
}

async function joins(page: Page, owner: string, who: Person): Promise<void> {
  await act(page, owner, "identity.invite", { email: who.email, name: who.name, role: "staff" });
  await act(page, owner, "identity.set_password", { email: who.email, password: who.password });
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`two people talk on a partner, and one to one in the bubble (${name})`, async ({ page }) => {
    // Three people sign in and out through the screen, and each password is
    // checked by a deliberately slow hash: more than the default thirty seconds
    // under a full run.
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    const owner = await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    const password = "a long enough password for anyone";
    const analyst = { email: `talker-${stamp}@example.com`, password, name: `Analyst ${stamp}` };
    const colleague = { email: `colleague-${stamp}@example.com`, password, name: `Colleague ${stamp}` };
    await joins(page, owner, analyst);
    await joins(page, owner, colleague);
    const what = "Talk partner " + stamp;
    const partner = await act(page, owner, "partners.create", { name: what, kind: "customer" });

    // The owner, on the partner: the conversation card, empty, then a message
    // naming the analyst.
    await menu(page, text("partners.nav.partners"));
    await page.getByRole("cell", { name: what }).click();
    await expect(page.getByRole("heading", { level: 1, name: partner.name })).toBeVisible();
    await expect(page.getByRole("heading", { name: text("talk.title") })).toBeVisible();
    await expect(page.getByText(text("talk.none"))).toBeVisible();
    const asked = `Is the pH redone? ${stamp}`;
    await page.getByLabel(text("talk.write_here")).fill(asked);
    await page.getByRole("button", { name: text("talk.tell") }).click();
    await page.getByRole("checkbox", { name: analyst.name }).check();
    await page.getByRole("button", { name: text("talk.send"), exact: true }).click();
    await expect(page.getByText(asked)).toBeVisible({ timeout: 15_000 });
    await expect(page.getByLabel(text("talk.write_here"))).toHaveValue("");
    // One emoji under the message. The screen's main holds the conversation;
    // the side menu repeats many of the same words.
    const said = page.getByRole("main").getByRole("listitem").filter({ hasText: asked });
    await said.getByRole("button", { name: reaction(text, "👍", 0), exact: true }).click();
    await expect(
      said.getByRole("button", { name: reaction(text, "👍", 1), exact: true }),
    ).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`talk-record-${name}.png`), fullPage: true });

    // The analyst: told on the bell; the notice opens the partner, where they
    // answer.
    await signInAs(page, analyst);
    const bell = page.getByRole("button", { name: text("shell.notifications"), exact: true });
    await bell.click();
    const notice = page.getByRole("button").filter({ hasText: partner.name });
    await expect(notice.first()).toBeVisible();
    await notice.first().click();
    await expect(page.getByRole("heading", { level: 1, name: partner.name })).toBeVisible();
    await expect(page.getByText(asked)).toBeVisible({ timeout: 15_000 });
    const answered = `Measured this morning ${stamp}`;
    await page.getByLabel(text("talk.write_here")).fill(answered);
    await page.getByRole("button", { name: text("talk.send"), exact: true }).click();
    await expect(page.getByText(answered)).toBeVisible();

    // The owner writes again from elsewhere: it appears here without the
    // analyst reading the screen again (the screen follows its conversation).
    const live = `Thanks ${stamp}`;
    await act(page, owner, "talk.write", {
      kind: "partner",
      id: partner.id,
      screen: "partners.partner",
      label: partner.code,
      text: live,
    });
    await expect(page.getByText(live)).toBeVisible({ timeout: 10_000 });

    // One to one: the rule first, then a colleague, a message, and one taken
    // back.
    await page.getByRole("button", { name: text("helper.open") }).click();
    const bubble = page.getByRole("dialog", { name: text("helper.title") });
    await bubble.getByRole("button", { name: text("helper.tab.messages") }).click();
    await bubble.getByRole("button", { name: text("talk.write_to_person") }).click();
    await expect(bubble.getByText(text("talk.rule.title"))).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`talk-rule-${name}.png`), fullPage: true });
    await bubble.getByRole("button", { name: text("talk.rule.accept") }).click();
    await expect(bubble.getByText(text("talk.choose_person"))).toBeVisible();
    await bubble.getByRole("button").filter({ hasText: colleague.name }).click();
    const wrong = `Wrong partner ${stamp}`;
    const right = `Sending the report tomorrow ${stamp}`;
    for (const words of [wrong, right]) {
      await bubble.getByLabel(text("talk.write_here")).fill(words);
      await bubble.getByRole("button", { name: text("talk.send"), exact: true }).click();
      await expect(bubble.getByText(words)).toBeVisible();
    }
    const line = bubble.getByRole("listitem").filter({ hasText: wrong });
    if (name === "phone") {
      const small = await bubble.locator("button").evaluateAll(
        (buttons, min) =>
          buttons
            .filter((button) => button.getClientRects().length > 0)
            .map((button) => button.getBoundingClientRect())
            .filter((box) => box.width < min || box.height < min)
            .map((box) => `${box.width}x${box.height}`),
        touch,
      );
      expect(small, "small buttons in the chat are finger targets").toEqual([]);
    }
    await line.getByRole("button", { name: text("talk.take_back") }).click();
    await line.getByRole("button", { name: text("talk.take_back") }).click();
    await expect(bubble.getByText(wrong)).toHaveCount(0);
    await expect(bubble.getByText(text("talk.taken_back_line"))).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`talk-chat-${name}.png`), fullPage: true });

    // The colleague: told on the bell, and the notice opens the conversation.
    await signInAs(page, colleague);
    await bell.click();
    const wrote = page.getByRole("button").filter({ hasText: analyst.name });
    await expect(wrote.first()).toBeVisible();
    await wrote.first().click();
    const theirs = page.getByRole("dialog", { name: text("helper.title") });
    await expect(theirs.getByText(right)).toBeVisible();
    await expect(theirs.getByText(wrong)).toHaveCount(0);
  });
}

// The line of an open conversation breaks, and the server cannot give a new
// ticket at the first try, for a reason that is not the database's. What the
// other person wrote meanwhile is told by no stream: the line that comes back
// asks for it.
test("an open conversation shows what was written while its line was down", async ({ page }) => {
  test.setTimeout(90_000);
  const owner = await signIn(page);
  const text = await labels(page);
  await showFullMenu(page, text);
  const stamp = unique();
  const password = "a long enough password for anyone";
  const colleague = { email: `writer-${stamp}@example.com`, password, name: `Writer ${stamp}` };
  await joins(page, owner, colleague);
  const them = (await act(page, "", "auth.sign_in", { email: colleague.email, password })).token as string;
  const mine = await act(page, owner, "talk.mine", {});
  await act(page, owner, "talk.accept_rule", { version: mine.rule.version });
  await act(page, them, "talk.accept_rule", { version: mine.rule.version });
  const { people } = await act(page, owner, "talk.people", {});
  const id = (people as { id: string; name?: string }[]).find((one) => one.name === colleague.name)?.id;
  await act(page, owner, "talk.write_to", { to: id, text: `Good morning ${stamp}` });
  const me = (await act(page, them, "talk.mine", {})).rows[0].other.id as string;

  let cut: () => void = () => {};
  const broken = new Promise<void>((resolve) => (cut = resolve));
  let lines = 0;
  await page.route("**/api/v1/follow**", async (route) => {
    if (!route.request().url().includes("chat")) return route.continue();
    lines += 1;
    if (lines > 1) return route.continue();
    await broken;
    await route.abort();
  });
  let refused = 0;
  await page.route("**/api/v1/action", async (route) => {
    const sent = route.request().postDataJSON() as { action?: unknown } | null;
    if (lines !== 1 || refused > 0 || sent?.action !== "notify.ticket") return route.continue();
    refused += 1;
    await route.fulfill({ status: 503, json: { code: "door.busy" } });
  });

  await page.getByRole("button", { name: text("helper.open") }).click();
  const bubble = page.getByRole("dialog", { name: text("helper.title") });
  await bubble.getByRole("button", { name: text("helper.tab.messages") }).click();
  await bubble.getByRole("button").filter({ hasText: colleague.name }).click();
  await expect(bubble.getByText(`Good morning ${stamp}`)).toBeVisible();
  await expect.poll(() => lines).toBe(1);

  const missed = `Written meanwhile ${stamp}`;
  await act(page, them, "talk.write_to", { to: me, text: missed });
  cut();
  await expect(bubble.getByText(missed)).toBeVisible({ timeout: 30_000 });
  expect([refused, lines]).toEqual([1, 2]);
  await page.unrouteAll({ behavior: "ignoreErrors" });
});
