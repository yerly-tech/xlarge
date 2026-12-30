import { expect, test, type Page, type Route } from "@playwright/test";
import { labels, openEntry, pickLanguage, signIn, unique } from "./session";

async function intercept(page: Page, name: string, handle: (route: Route) => Promise<void>) {
  await page.route("**/api/v1/action", async (route) => {
    const action = route.request().postDataJSON()?.action;
    if ((action?.name ?? action) === name) await handle(route);
    else await route.fallback();
  });
}

function gate() {
  let release!: () => void;
  const wait = new Promise<void>((resolve) => { release = resolve; });
  return { wait, release };
}

async function messages(page: Page, text: (code: string) => string) {
  await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
  const bubble = page.getByRole("dialog", { name: text("helper.title") });
  await bubble.getByRole("button", { name: text("helper.tab.messages"), exact: true }).click();
  return bubble;
}

test("reopening the bubble shows the sent team message once and an empty reply box", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  const bubble = await messages(page, text);
  await bubble.getByRole("button", { name: text("helper.new_message") }).click();
  const box = bubble.getByRole("textbox", { name: text("helper.message") });
  const send = bubble.getByRole("button", { name: text("helper.send"), exact: true });
  const words = "Please check " + unique();
  const held = gate();
  let writes = 0;
  await intercept(page, "support.write", async (route) => {
    writes++;
    await held.wait;
    await route.fulfill({ json: { id: "sent" } });
  });
  await intercept(page, "support.thread", (route) => route.fulfill({ json: {
    id: "sent", state: "open", messages: [{ side: "person", text: words, at: new Date().toISOString() }],
  } }));
  await box.fill(words);
  await send.click();
  await expect.poll(() => writes).toBe(1);
  await page.keyboard.press("Escape");
  await expect(bubble).toBeHidden();
  const answered = page.waitForResponse((r) => r.request().postData()?.includes("support.write") === true);
  held.release();
  await answered;
  await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
  await expect(bubble.getByText(words, { exact: true })).toHaveCount(1);
  await expect(bubble.getByRole("textbox", { name: text("helper.reply") })).toHaveValue("");
  await expect(send).toBeDisabled();
  expect(writes).toBe(1);
});

test("a comment retried after a lost reply appears once and leaves the box empty", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const name = "Partner " + unique();
  const created = await page.request.post("/api/v1/action", {
    headers: { authorization: "Bearer " + token },
    data: { surfaceId: "", action: "partners.create", context: { name } },
  });
  expect(created.ok()).toBeTruthy();
  await openEntry(page, text("partners.nav.partners"));
  await page.getByPlaceholder(text("list.search")).fill(name);
  await page.getByRole("cell", { name, exact: true }).click();
  const main = page.getByRole("main");
  const box = main.getByLabel(text("talk.write_here"), { exact: true });
  const send = main.getByRole("button", { name: text("talk.send"), exact: true });
  const keys: string[] = [];
  await intercept(page, "talk.write", async (route) => {
    keys.push(route.request().headers()["idempotency-key"] ?? "");
    if (keys.length > 1) return route.continue();
    const landed = await route.fetch();
    expect(landed.ok()).toBeTruthy();
    await route.abort();
  });
  const comment = "Please confirm " + unique();
  await box.fill(comment);
  await send.click();
  await expect(main.getByText(text("shell.failed"))).toBeVisible();
  await expect(box).toHaveValue(comment);
  await send.click();
  await expect(box).toHaveValue("");
  await expect(send).toBeDisabled();
  await expect(main.locator("li").getByText(comment, { exact: true })).toHaveCount(1);
  expect(keys[0]).toBeTruthy();
  expect(keys).toEqual([keys[0], keys[0]]);
});

async function chat(page: Page, text: (code: string) => string) {
  const other = { id: "colleague", name: "Colleague " + unique() };
  const talk = "conversation";
  await intercept(page, "talk.mine", (route) => route.fulfill({ json: {
    rule: { accepted: true }, rows: [{ id: talk, other, lastAt: new Date().toISOString(), last: "Hello" }],
  } }));
  await intercept(page, "talk.one", (route) => route.fulfill({ json: { open: true, rows: [], other } }));
  const bubble = await messages(page, text);
  const colleague = bubble.getByRole("button").filter({ hasText: other.name });
  await colleague.click();
  const box = bubble.getByLabel(text("talk.write_here"), { exact: true });
  await expect(box).toBeVisible();
  return { bubble, box, colleague, talk, other };
}

test("a refused message is still with the colleague after Back", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  const { bubble, box, colleague } = await chat(page, text);
  const held = gate();
  const reached = gate();
  await intercept(page, "talk.write_to", async (route) => {
    reached.release();
    await held.wait;
    await route.fulfill({ status: 400, json: { code: "shell.failed" } });
  });
  await box.fill("Please check");
  await bubble.getByRole("button", { name: text("talk.send"), exact: true }).click();
  await reached.wait;
  await bubble.getByRole("button", { name: text("helper.back"), exact: true }).click();
  await expect(colleague).toBeVisible();
  held.release();
  await expect(page.getByRole("main").getByRole("alert")).toContainText(text("shell.failed"));
  await colleague.click();
  await expect(box).toHaveValue("Please check");
  await expect(bubble.getByRole("alert")).toContainText(text("shell.failed"));
});

test("changing language while a screen opens reads that screen in the new language", async ({ page }) => {
  await signIn(page);
  const text = await labels(page);
  const english = await page.request.get("/api/v1/i18n/en").then((r) => r.json());
  const held = gate();
  const languages: string[] = [];
  await intercept(page, "screen:partners.list", async (route) => {
    languages.push(route.request().headers()["x-xl-language"] ?? "");
    if (languages.length === 1) await held.wait;
    await route.continue();
  });
  await openEntry(page, text("partners.nav.partners"));
  await expect.poll(() => languages).toEqual(["tr"]);
  await pickLanguage(page, "en", text("shell.settings"));
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  held.release();
  await expect.poll(() => languages).toContain("en");
  await expect(page.getByRole("heading", { name: english["partners.title.list"] })).toBeVisible();
});

test("a failed read from the bell leaves the open chat following new messages", async ({ page }) => {
  // The bell and its first notice must both be above the open chat.
  await page.setViewportSize({ width: 1280, height: 1024 });
  await signIn(page);
  const text = await labels(page);
  const changed = gate();
  const streams: string[] = [];
  await page.route("**/api/v1/follow**", async (route) => {
    if (!route.request().url().includes("chat")) return route.fallback();
    streams.push(route.request().url());
    await changed.wait;
    await route.fulfill({
      headers: { "content-type": "text/event-stream" },
      body: "event: changed\ndata: {}\n\n",
    });
  });
  const { bubble, box, talk, other } = await chat(page, text);
  await expect.poll(() => streams.length).toBe(1);
  await box.fill("Unfinished");
  await intercept(page, "notify.list", (route) => route.fulfill({ json: {
    rows: [{ id: "message", code: "helper.message", link: "chat:" + talk }],
  } }));
  let reads = 0;
  await intercept(page, "talk.one", async (route) => {
    if (++reads === 1) return route.fulfill({ status: 400, json: { code: "shell.failed" } });
    const rows = [{ id: "new", text: "Arrived later", at: new Date().toISOString() }];
    await route.fulfill({ json: { other, rows, open: true } });
  });
  await page.getByRole("button", { name: text("shell.notifications"), exact: true }).click();
  await page.getByRole("listitem").getByRole("button", { name: text("helper.message"), exact: true }).click();
  await expect.poll(() => reads).toBe(1);
  changed.release();
  await expect(bubble.getByText("Arrived later")).toBeVisible();
  await expect(box).toHaveValue("Unfinished");
  expect(streams).toHaveLength(1);
});
