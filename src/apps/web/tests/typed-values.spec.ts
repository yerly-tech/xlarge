import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, pickLanguage, signIn, unique } from "./session";

// What a person types is theirs until they leave the box: nothing that arrives
// meanwhile — a refusal, a colleague's change, another language — moves the
// cursor, rewrites the number or saves something they did not type.

type Call = (action: string, context: Record<string, unknown>) => Promise<any>;

function caller(page: Page, token: string): Call {
  return async (action, context) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: "Bearer " + token },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), action + " " + (await response.text())).toBeTruthy();
    return response.json();
  };
}

/** A new lead, open on the screen, with its boxes. */
async function lead(page: Page, more: Record<string, unknown> = {}) {
  const token = await signIn(page);
  const text = await labels(page);
  const call = caller(page, token);
  const title = "Lead " + unique();
  const id = String((await call("crm.create", { title, ...more })).id);
  await openEntry(page, text("crm.nav.leads"));
  await page.getByRole("main").getByText(title, { exact: true }).click();
  await expect(page.getByRole("heading", { name: title }).first()).toBeVisible();
  const edit = (field: string) =>
    page.getByTitle(text("detail.correct").replace("{field}", text("crm.field." + field)), { exact: true }).click();
  const box = (field: string) => page.getByLabel(text("crm.field." + field), { exact: true });
  const stored = async (field: string) => String((await call("crm.lead", { id }))[field]);
  return { text, call, id, edit, box, stored, worth: () => stored("worth") };
}

/** Hold the next request of this name until it is released. */
async function hold(page: Page, name: string) {
  let release!: () => void;
  const waiting = new Promise<void>((resolve) => { release = resolve; });
  let caught!: () => void;
  const reached = new Promise<void>((resolve) => { caught = resolve; });
  let held = false;
  await page.route("**/api/v1/action", async (route) => {
    const action = route.request().postDataJSON()?.action;
    if (!held && (action?.name ?? action) === name) { held = true; caught(); await waiting; }
    await route.fallback();
  });
  return { release, reached };
}

/** The company corrected and the page not yet read again, the income box open
 *  on 100, and a colleague's 900 saved behind it. */
async function changedBehind(page: Page, typed?: string) {
  const at = await lead(page, { company: "Old company", worth: "100" });
  const reread = await hold(page, "screen:crm.lead");
  await at.edit("company");
  await at.box("company").fill("New company");
  await at.box("company").press("Enter");
  await reread.reached;
  await at.edit("worth");
  await expect(at.box("worth")).toHaveValue("100");
  if (typed) await at.box("worth").fill(typed);
  const now = await at.call("crm.lead", { id: at.id });
  await at.call("crm.update", { id: at.id, version: now.version, worth: "900" });
  reread.release();
  await expect(page.getByText("New company").first()).toBeVisible();
  await page.waitForTimeout(1000);
  return at;
}

test("a colleague's change is not undone by a box nobody typed in", async ({ page }) => {
  const { worth, box } = await changedBehind(page);
  await page.mouse.click(5, 5);
  await expect(box("worth")).toHaveCount(0);
  await page.waitForTimeout(1000);
  expect(await worth()).toMatch(/^900/);
});

test("something typed over a colleague's change is told, and stays in the box", async ({ page }) => {
  const { worth, box, text } = await changedBehind(page, "150");
  await box("worth").press("Enter");
  await expect(page.getByRole("alert")).toContainText(text("crm.stale"));
  await expect(box("worth")).toHaveValue("150");
  expect(await worth()).toMatch(/^900/);
});

test("one's own last correction is no conflict for the next box", async ({ page }) => {
  const { box, edit, worth } = await lead(page, { company: "Old company", worth: "100" });
  const reread = await hold(page, "screen:crm.lead");
  await edit("company");
  await box("company").fill("New company");
  await box("company").press("Enter");
  await reread.reached;
  await edit("worth");
  await box("worth").fill("150");
  reread.release();
  await expect(page.getByText("New company").first()).toBeVisible();
  await expect(box("worth")).toHaveValue("150");
  await page.waitForTimeout(500);
  await box("worth").press("Enter");
  await expect(box("worth")).toHaveCount(0);
  expect(await worth()).toMatch(/^150/);
});

test("a refusal of the last box does not cut the number being typed in the next", async ({ page }) => {
  const { edit, box, worth } = await lead(page, { worth: "100", likelihood: 40 });
  const refusal = await hold(page, "crm.update");
  await edit("likelihood");
  await box("likelihood").fill("140");
  await edit("worth");
  await refusal.reached;
  await box("worth").fill("");
  await page.keyboard.type("25");
  refusal.release();
  await expect(page.getByRole("alert").first()).toBeVisible();
  await page.waitForTimeout(400);
  await page.keyboard.type("000");
  await page.waitForTimeout(1500);
  const seen = {
    stored: await worth(),
    worth: (await box("worth").count()) ? await box("worth").inputValue() : "closed",
    likelihood: (await box("likelihood").count()) ? await box("likelihood").inputValue() : "closed",
  };
  expect(seen).toEqual({ stored: expect.stringMatching(/^100/), worth: "25000", likelihood: "140" });
});

test("a stored number nobody touched can be looked at and left", async ({ page }) => {
  const { edit, box, worth } = await lead(page, { worth: "1.125" });
  await edit("worth");
  await expect(box("worth")).toBeVisible();
  await page.mouse.click(5, 5);
  await expect(box("worth")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(Number(await worth())).toBe(1.125);
});

for (const typed of ["1.234", "+1.234", "01.234"]) {
  test("a Turkish " + JSON.stringify(typed) + " is asked about", async ({ page }) => {
    const { edit, box, worth } = await lead(page, { worth: "7" });
    await edit("worth");
    await box("worth").fill(typed);
    await box("worth").press("Enter");
    await expect(page.getByRole("alert")).toContainText("1,2340");
    await expect(page.getByRole("alert")).toContainText("1234");
    expect(Number(await worth())).toBe(7);
  });
}

/** Settings, chosen by keyboard or from behind a dialog: the words of the
 *  page change, and the screen is read again. */
async function switchLanguage(page: Page, settings: string, to: string): Promise<void> {
  const asked = page.waitForRequest((request) => {
    const name = request.method() === "POST" && request.url().endsWith("/api/v1/action") ? request.postDataJSON()?.action?.name : "";
    return String(name ?? "").startsWith("screen:");
  });
  await page.evaluate(() => (document.querySelector("#xl-account") as HTMLElement).click());
  await page.getByRole("menuitem", { name: settings, exact: true }).dispatchEvent("click");
  await page.locator('[data-language="' + to + '"]').dispatchEvent("click");
  await expect(page.locator("html")).toHaveAttribute("lang", to);
  await asked;
  await page.waitForTimeout(1000);
}

/** The same, and the next reading of the screen does not come. */
async function switchWithoutReading(page: Page, settings: string, to: string): Promise<void> {
  await page.route("**/api/v1/action", async (route) => {
    const name = String(route.request().postDataJSON()?.action?.name ?? "");
    if (name.startsWith("screen:")) return route.abort();
    return route.fallback();
  });
  await switchLanguage(page, settings, to);
}

async function inGerman(page: Page) {
  const token = await signIn(page);
  const text = await labels(page);
  await page.locator("#xl-account").click();
  await page.getByRole("menuitem", { name: text("shell.settings"), exact: true }).click();
  await page.locator('[data-language="de"]').click();
  await expect(page.locator("html")).toHaveAttribute("lang", "de");
  const german: Record<string, string> = await (await page.request.get("/api/v1/i18n/de")).json();
  const english: Record<string, string> = await (await page.request.get("/api/v1/i18n/en")).json();
  return { german, english, call: caller(page, token) };
}

test("a German number is not sent as an English one after the language changes", async ({ page }) => {
  const { german, english, call } = await inGerman(page);
  await openEntry(page, german["crm.nav.leads"]!, (code) => german[code]!);
  await page.getByRole("button", { name: german["crm.action.create"]!, exact: true }).first().click();
  const title = "Sprache " + unique();
  await page.getByLabel(german["crm.field.title"]!, { exact: true }).fill(title);
  await page.getByLabel(german["crm.field.worth"]!, { exact: true }).fill("1,23");
  await switchWithoutReading(page, german["shell.settings"]!, "en");
  const worth = page.getByLabel(english["crm.field.worth"]!, { exact: true });
  const save = page.locator("form").getByRole("button", { name: english["crm.action.create"]!, exact: true });
  const rows = async () => (await call("crm.leads", { query: title })).rows as { worth: string }[];
  // Typed on in the other language, it could be either, and is asked about.
  // Not the End key, which moves no caret in Safari on a Mac.
  await worth.evaluate((input: HTMLInputElement) => {
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
  });
  await page.keyboard.type("4");
  await save.click();
  await expect(page.locator("form").getByRole("alert")).toContainText("1.2340");
  await expect(page.locator("form").getByRole("alert")).toContainText("1234");
  expect(await rows()).toHaveLength(0);
  // Even in English alone this amount could mean thousands.
  await worth.fill("");
  await worth.fill("1.234");
  await save.click();
  await expect(worth).toHaveAccessibleDescription(/1\.2340.*1234/);
  expect(await rows()).toHaveLength(0);
  await worth.fill("1.2340");
  await save.click();
  await expect.poll(async () => (await rows()).map((row) => Number(row.worth))).toEqual([1.234]);
});

test("a German number typed before the language changed keeps its value", async ({ page }) => {
  const { german, english, call } = await inGerman(page);
  await openEntry(page, german["crm.nav.leads"]!, (code) => german[code]!);
  await page.getByRole("button", { name: german["crm.action.create"]!, exact: true }).first().click();
  const title = "Sprache " + unique();
  await page.getByLabel(german["crm.field.title"]!, { exact: true }).fill(title);
  await page.getByLabel(german["crm.field.worth"]!, { exact: true }).fill("1.234,5");
  await switchWithoutReading(page, german["shell.settings"]!, "en");
  await page.locator("form").getByRole("button", { name: english["crm.action.create"]!, exact: true }).click();
  await expect
    .poll(async () => ((await call("crm.leads", { query: title })).rows as { worth: string }[]).map((row) => Number(row.worth)))
    .toEqual([1234.5]);
});

test("a form typed over an older record says so instead of saving over it", async ({ page }) => {
  const { text, call, id, edit, box, stored } = await lead(page, { company: "Old company", worth: "100" });
  const reread = await hold(page, "screen:crm.lead");
  await edit("company");
  await box("company").fill("New company");
  await box("company").press("Enter");
  await reread.reached;
  await page.getByRole("button", { name: text("crm.action.lose"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(text("crm.field.lost_note"), { exact: true }).fill("too dear");
  const now = await call("crm.lead", { id });
  await call("crm.update", { id, version: now.version, worth: "900" });
  reread.release();
  await expect(page.getByText("New company").first()).toBeAttached();
  await dialog.getByRole("button", { name: text("crm.action.lose"), exact: true }).click();
  await expect(page.getByText(text("crm.stale"))).toBeVisible();
  await expect(dialog.getByLabel(text("crm.field.lost_note"), { exact: true })).toHaveValue("too dear");
  expect(await stored("active")).toBe("true");
});

test("a grid cell typed in German keeps its value in English", async ({ page }) => {
  const { german, english, call } = await inGerman(page);
  const stamp = unique();
  const name = "Cloth " + stamp;
  const product = await call("products.create", { sku: ("C" + stamp).slice(0, 24), name, unit: "KG" });
  const width = await call("products.add_attribute", { name: ("Wi" + stamp).slice(0, 40), values: ["M", "L"] });
  const colour = await call("products.add_attribute", { name: ("Co" + stamp).slice(0, 40), values: ["Red", "Blue"] });
  await call("products.set_attributes", { id: product.id, version: product.version, attributes: [width.id, colour.id] });
  await call("sales.set_price", { id: "product:" + product.id, price: "100", vat: "KDV20" });
  const customer = "Customer " + stamp;
  const partner = await call("partners.create", { name: customer });
  await call("sales.create_order", { partner: partner.id });
  await openEntry(page, german["sales.nav.orders"]!, (code) => german[code]!);
  await page.getByRole("main").getByText(customer, { exact: true }).first().click();
  await page.getByRole("button", { name: german["sales.action.matrix"]!, exact: true }).click();
  const box = page.getByRole("dialog");
  const picked = box.getByRole("combobox", { name: german["sales.field.product"]! });
  const search = box.getByRole("searchbox", { name: german["picker.search"]! }).first();
  if (await search.isVisible()) await search.fill(name);
  await picked.selectOption({ label: name });
  await box.getByRole("textbox", { name: "M Red" }).fill("1.234,5");
  await box.getByRole("textbox", { name: "M Blue" }).fill("2,750");
  await switchWithoutReading(page, german["shell.settings"]!, "en");
  const sent = page.waitForRequest((request) => {
    const action = request.method() === "POST" && request.url().endsWith("/api/v1/action") ? request.postDataJSON()?.action : undefined;
    return (action?.name ?? action) === "sales.apply_matrix";
  });
  await box.getByRole("button", { name: english["sales.action.matrix"]!, exact: true }).click();
  const body = JSON.stringify((await sent).postDataJSON());
  expect(body).toContain('"1234.5"');
  expect(body).toContain('"2.750"');
  await expect(box).toBeHidden();
});

/** The value a detail row shows, as the button that corrects it. */
const shown = (page: Page, text: (code: string) => string, field: string) =>
  page.getByTitle(text("detail.correct").replace("{field}", text("crm.field." + field)), { exact: true });

for (const next of ["100", "25000"]) {
  test("a box typed on in while it is saved goes on from what was saved: " + next, async ({ page }) => {
    const { edit, box, worth } = await lead(page, { worth: "100" });
    await edit("worth");
    const saving = await hold(page, "crm.update");
    await box("worth").fill("25");
    await box("worth").press("Enter");
    await saving.reached;
    await box("worth").fill(next);
    saving.release();
    await expect.poll(worth).toMatch(/^25$/);
    await page.waitForTimeout(1000);
    await expect(box("worth")).toHaveValue(next);
    await box("worth").press("Enter");
    await expect(box("worth")).toHaveCount(0);
    await expect(page.getByRole("alert")).toHaveCount(0);
    expect(Number(await worth())).toBe(Number(next));
  });
}

test("a page that was not read again after a save does not hide the next change", async ({ page }) => {
  const { edit, box, worth } = await lead(page, { worth: "100" });
  await edit("worth");
  const saving = await hold(page, "crm.update");
  await box("worth").fill("25");
  await box("worth").press("Enter");
  await saving.reached;
  await box("worth").fill("100");
  await page.route("**/api/v1/action", async (route) => {
    const name = String(route.request().postDataJSON()?.action?.name ?? "");
    return name === "screen:crm.lead" ? route.abort() : route.fallback();
  });
  saving.release();
  await expect.poll(worth).toMatch(/^25$/);
  await page.waitForTimeout(1000);
  await box("worth").press("Enter");
  await expect.poll(worth).toMatch(/^100$/);
});

test("a box left while its last save is on its way is saved too", async ({ page }) => {
  const { edit, box, worth } = await lead(page, { worth: "100" });
  await edit("worth");
  const saving = await hold(page, "crm.update");
  await box("worth").fill("25");
  await box("worth").press("Enter");
  await saving.reached;
  await box("worth").fill("300");
  await page.mouse.click(5, 5);
  saving.release();
  await expect(box("worth")).toHaveCount(0);
  await expect.poll(worth).toMatch(/^300$/);
});

test("a colleague's change after one's own save is still told", async ({ page }) => {
  const { call, id, edit, box, worth, text } = await lead(page, { worth: "100" });
  await edit("worth");
  const saving = await hold(page, "crm.update");
  const reread = await hold(page, "screen:crm.lead");
  await box("worth").fill("25");
  await box("worth").press("Enter");
  await saving.reached;
  await box("worth").fill("300");
  saving.release();
  await reread.reached;
  const now = await call("crm.lead", { id });
  await call("crm.update", { id, version: now.version, worth: "900" });
  reread.release();
  await page.waitForTimeout(1000);
  await box("worth").press("Enter");
  await expect(page.getByRole("alert")).toContainText(text("crm.stale"));
  await expect(box("worth")).toHaveValue("300");
  expect(await worth()).toMatch(/^900/);
});

test("the keyboard is back on the value after Enter and after Escape", async ({ page }) => {
  const { edit, box, text, worth } = await lead(page, { worth: "100" });
  await edit("worth");
  await box("worth").fill("25");
  await box("worth").press("Enter");
  await expect(box("worth")).toHaveCount(0);
  await expect(shown(page, text, "worth")).toBeFocused();
  // The next Enter opens it again, and Escape gives the keyboard back.
  await page.keyboard.press("Enter");
  await box("worth").fill("7");
  await box("worth").press("Escape");
  await expect(box("worth")).toHaveCount(0);
  await expect(shown(page, text, "worth")).toBeFocused();
  // Nothing typed, and Enter.
  await page.keyboard.press("Enter");
  await box("worth").press("Enter");
  await expect(shown(page, text, "worth")).toBeFocused();
  // Left for another box, the keyboard is where the person went.
  await page.keyboard.press("Enter");
  await box("worth").fill("26");
  await edit("likelihood");
  await expect(box("worth")).toHaveCount(0);
  await expect(box("likelihood")).toBeFocused();
  expect(await worth()).toMatch(/^26$/);
});

/** The new lead's form, filled, on the leads' screen. */
async function newLead(page: Page, worth: string) {
  const token = await signIn(page);
  const text = await labels(page);
  const call = caller(page, token);
  await openEntry(page, text("crm.nav.leads"));
  await page.getByRole("button", { name: text("crm.action.create"), exact: true }).first().click();
  const title = "Lead " + unique();
  const form = page.locator("form").filter({ has: page.getByLabel(text("crm.field.worth"), { exact: true }) });
  const box = (field: string) => form.getByLabel(text("crm.field." + field), { exact: true });
  await box("title").fill(title);
  await box("worth").fill(worth);
  const worths = async () =>
    ((await call("crm.leads", { query: title })).rows as { worth: string }[]).map((row) => Number(row.worth));
  return { text, title, form, box, worths };
}

test("a form holds still while it is sent, and a second Enter sends nothing", async ({ page }) => {
  const { text, form, box, worths } = await newLead(page, "25");
  let sends = 0;
  page.on("request", (request) => {
    if ((request.postData() ?? "").includes('"crm.create"')) sends += 1;
  });
  const sending = await hold(page, "crm.create");
  await box("worth").press("Enter");
  await sending.reached;
  await expect(box("worth")).toBeDisabled();
  await expect(box("title")).toBeDisabled();
  await expect(form.locator("[aria-live=polite]")).toHaveText(text("file.on_its_way"));
  await page.keyboard.type("000");
  await page.keyboard.press("Enter");
  await expect(box("worth")).toHaveValue("25");
  await expect(form.locator("fieldset").first()).toHaveCSS("opacity", "0.5");
  sending.release();
  await expect(form).toHaveCount(0);
  await expect.poll(worths).toEqual([25]);
  expect(sends).toBe(1);
});

test("a refused form gives everything back as it was", async ({ page }) => {
  const { title, form, box, worths } = await newLead(page, "-25");
  const sending = await hold(page, "crm.create");
  await box("title").press("Enter");
  await sending.reached;
  await expect(box("worth")).toBeDisabled();
  sending.release();
  await expect(page.getByRole("alert").first()).toBeVisible();
  await expect(box("worth")).toBeEnabled();
  await expect(box("title")).toHaveValue(title);
  await expect(box("worth")).toHaveValue("-25");
  // The keyboard is in the form again, on the box refused or where it was.
  await expect(form.locator("input:focus")).toHaveCount(1);
  await expect(form.locator("[aria-live=polite]")).toHaveText("");
  await box("worth").fill("25");
  await box("worth").press("Enter");
  await expect(form).toHaveCount(0);
  await expect.poll(worths).toEqual([25]);
});

test("a form whose answer never comes gives the cursor back", async ({ page }) => {
  const { title, box } = await newLead(page, "25");
  await page.route("**/api/v1/action", async (route) => {
    const action = route.request().postDataJSON()?.action;
    return (action?.name ?? action) === "crm.create" ? route.abort() : route.fallback();
  });
  await box("worth").press("Enter");
  await expect(page.getByRole("alert").first()).toBeVisible();
  await expect(box("worth")).toBeFocused();
  await expect(box("worth")).toHaveValue("25");
  await expect(box("title")).toHaveValue(title);
});

test("a form in steps holds still while it is sent, and comes back whole when it is refused", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const sku = "HOLD-" + unique();
  await caller(page, token)("products.create", { sku, name: "A drum", unit: "KG" });
  for (const [code, kind] of [["STOCK", "internal"], ["COUNT", "inventory"]]) {
    // Already there from another walk: the places are the workspace's.
    await page.request.post("/api/v1/action", {
      headers: { authorization: "Bearer " + token },
      data: { surfaceId: "", action: "stock.add_location", context: { code, name: code, kind } },
    });
  }
  await openEntry(page, text("stock.nav.adjust"));
  const box = (field: string) => page.getByLabel(text("stock.field." + field), { exact: true });
  await box("product").selectOption({ value: sku });
  // By their codes: a place's label also says which warehouse it is in.
  await box("from").selectOption({ value: "COUNT" });
  await box("to").selectOption({ value: "COUNT" });
  await box("qty").fill("2");
  const next = page.getByRole("button", { name: text("action.next"), exact: true });
  const finish = page.getByRole("button", { name: text("stock.action.ask_to_adjust"), exact: true });
  await next.click();
  const sending = await hold(page, "stock.ask_to_adjust");
  await finish.click();
  await sending.reached;
  await expect(finish).toBeDisabled();
  await expect(page.getByRole("button", { name: text("action.back"), exact: true })).toBeDisabled();
  sending.release();
  // Back on the step that holds the refused box, with everything in it.
  await expect(box("to")).toHaveAttribute("aria-invalid", "true");
  await expect(box("to")).toBeEnabled();
  await expect(box("to")).toBeFocused();
  await expect(box("product")).toHaveValue(sku);
  await expect(box("qty")).toHaveValue("2");
  await box("to").selectOption({ value: "STOCK" });
  await next.click();
  const again = page.waitForRequest((request) => (request.postData() ?? "").includes('"stock.ask_to_adjust"'));
  await finish.click();
  expect((await again).postDataJSON().action.context).toMatchObject({ sku, from: "COUNT", to: "STOCK", qty: "2" });
});

test("a German draft outlives a change of language, and is read as German", async ({ page }) => {
  const { german, english, call } = await inGerman(page);
  await openEntry(page, german["crm.nav.leads"]!, (code) => german[code]!);
  await page.getByRole("button", { name: german["crm.action.create"]!, exact: true }).first().click();
  const title = "Sprache " + unique();
  await page.getByLabel(german["crm.field.title"]!, { exact: true }).fill(title);
  await page.getByLabel(german["crm.field.worth"]!, { exact: true }).fill("1.234,5");
  await switchLanguage(page, german["shell.settings"]!, "en");
  await expect(page.getByLabel(english["crm.field.title"]!, { exact: true })).toHaveValue(title);
  await expect(page.getByLabel(english["crm.field.worth"]!, { exact: true })).toHaveValue("1.234,5");
  await page.locator("form").getByRole("button", { name: english["crm.action.create"]!, exact: true }).click();
  await expect
    .poll(async () => ((await call("crm.leads", { query: title })).rows as { worth: string }[]).map((row) => Number(row.worth)))
    .toEqual([1234.5]);
});

test("a value being corrected outlives a change of language", async ({ page }) => {
  const { text, edit, box, worth } = await lead(page, { worth: "100" });
  const english: Record<string, string> = await (await page.request.get("/api/v1/i18n/en")).json();
  await edit("worth");
  // Asked about, so it is still open when the menu takes the keyboard.
  await box("worth").fill("1.234");
  await box("worth").press("Enter");
  await expect(page.getByRole("alert")).toBeVisible();
  await switchLanguage(page, text("shell.settings"), "en");
  const now = page.getByLabel(english["crm.field.worth"]!, { exact: true });
  await expect(now).toHaveValue("1.234");
  await expect(page.getByRole("alert")).toContainText("Did you mean");
  expect(Number(await worth())).toBe(100);
  await now.fill("");
  await now.fill("1.2340");
  await now.press("Enter");
  await expect(now).toHaveCount(0);
  expect(Number(await worth())).toBe(1.234);
});

test("the offline till keeps a refusal at its box, and queues no sale without what is typed", async ({ page, context }) => {
  await signIn(page);
  const text = await labels(page);
  await openEntry(page, text("pos.nav.sales"));
  await expect(page.getByRole("heading", { level: 1, name: text("pos.title.sales"), exact: true })).toBeVisible();
  await context.setOffline(true);
  const till = page.locator(".offline-queue");
  const box = (field: string) => till.getByLabel(text("pos.field." + field), { exact: true });
  const add = till.getByRole("button", { name: text("pos.action.add_line"), exact: true });
  const queue = till.getByRole("button", { name: text("pos.action.queue_sale"), exact: true });
  await box("till").fill("till-" + unique());
  await box("product").fill("PAPER");
  await add.click();
  await expect(till.getByRole("listitem")).toHaveCount(1);
  await box("product").fill("INK");
  await box("qty").fill("1.500");
  await add.click();
  const asked = till.getByRole("alert").filter({ hasText: "1,50" });
  await expect(asked).toBeVisible();
  // Another box changes, and the refusal stays where it is.
  await box("cash").fill("100");
  await expect(asked).toBeVisible();
  await expect(box("qty")).toHaveAttribute("aria-invalid", "true");
  await expect(box("cash")).not.toHaveAttribute("aria-invalid", "true");
  await queue.click();
  const notAdded = till.getByRole("alert").filter({ hasText: text("shell.write_till_not_added") });
  await expect(notAdded).toBeVisible();
  await expect(asked).toBeVisible();
  await expect(till.locator("[data-pos-waiting]")).toHaveCount(0);
  await expect(box("cash")).toHaveValue("100");
  // Its own box changes, and it goes.
  await box("qty").fill("2,750");
  await expect(till.getByRole("alert")).toHaveCount(0);
  // A quantity alone is something typed too.
  await box("product").fill("");
  await queue.click();
  await expect(notAdded).toBeVisible();
  await box("product").fill("INK");
  await add.click();
  await expect(till.getByRole("listitem")).toHaveCount(2);
  await box("cash").fill("1,234.5");
  await queue.click();
  await expect(box("cash")).toHaveAccessibleDescription(text("field.invalid_number"));
  await box("cash").fill("1,500");
  await queue.click();
  await expect(box("cash")).toHaveAccessibleDescription(/1,50.*1500/);
  await box("cash").fill("100");
  await queue.click();
  await expect(till.locator("[data-pos-waiting]")).toHaveAttribute("data-pos-waiting", "1");
  const flushed = page.waitForRequest((request) => (request.postData() ?? "").includes("pos.flush_offline"));
  await context.setOffline(false);
  const sales = (await flushed).postDataJSON().action.context.sales as { lines: unknown[]; cash: string }[];
  expect(sales).toHaveLength(1);
  expect(sales[0]!.lines).toEqual([{ product: "PAPER", qty: "1" }, { product: "INK", qty: "2.750" }]);
  expect(sales[0]!.cash).toBe("100");
});

/** Every request of this name from now on, by one value of what it carries. */
function sentAs(page: Page, name: string, field: string): unknown[] {
  const seen: unknown[] = [];
  page.on("request", (request) => {
    const action = request.method() === "POST" && request.url().endsWith("/api/v1/action") ? request.postDataJSON()?.action : undefined;
    if ((action?.name ?? action) === name) seen.push(action.context?.[field]);
  });
  return seen;
}

for (const [when, name] of [["the save", "crm.update"], ["the reading after it", "screen:crm.lead"]] as const) {
  test("a second Enter during " + when + " saves nothing typed after it", async ({ page }) => {
    const { edit, box, worth } = await lead(page, { worth: "100" });
    const sent = sentAs(page, "crm.update", "worth");
    await edit("worth");
    const saving = await hold(page, name);
    await box("worth").fill("25");
    await box("worth").press("Enter");
    await saving.reached;
    await box("worth").press("Enter");
    // Left and come back to, which asks for the same.
    await box("worth").press("Tab");
    await box("worth").focus();
    await box("worth").press("End");
    await page.keyboard.type("0");
    saving.release();
    await expect.poll(worth).toMatch(/^25$/);
    await page.waitForTimeout(1000);
    await expect(box("worth")).toHaveValue("250");
    expect(sent).toEqual(["25"]);
    await box("worth").press("Enter");
    await expect(box("worth")).toHaveCount(0);
    expect(await worth()).toMatch(/^250$/);
  });
}

test("Enter during a save saves what stood there then", async ({ page }) => {
  const { edit, box, worth } = await lead(page, { worth: "100" });
  const sent = sentAs(page, "crm.update", "worth");
  await edit("worth");
  const saving = await hold(page, "crm.update");
  await box("worth").fill("25");
  await box("worth").press("Enter");
  await saving.reached;
  await box("worth").fill("300");
  await box("worth").press("Enter");
  await box("worth").press("End");
  await page.keyboard.type("0");
  saving.release();
  await expect.poll(worth).toMatch(/^300$/);
  await page.waitForTimeout(1000);
  await expect(box("worth")).toHaveValue("3000");
  expect(sent).toEqual(["25", "300"]);
});

test("a box opened again while its last save is on its way is a box of its own", async ({ page }) => {
  const { edit, box, worth } = await lead(page, { worth: "100" });
  await edit("worth");
  const saving = await hold(page, "crm.update");
  await box("worth").fill("25");
  await box("worth").press("Enter");
  await saving.reached;
  await box("worth").press("Escape");
  await edit("worth");
  await box("worth").fill("70");
  saving.release();
  await expect.poll(worth).toMatch(/^25$/);
  await page.waitForTimeout(1000);
  await expect(box("worth")).toHaveValue("70");
  // The change in between was one's own, and is no conflict.
  await box("worth").press("Enter");
  await expect(box("worth")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(await worth()).toMatch(/^70$/);
});

test("a save that never arrived is sent again by the same Enter", async ({ page }) => {
  const { edit, box, worth } = await lead(page, { worth: "100" });
  let lost = 0;
  await page.route("**/api/v1/action", async (route) => {
    const action = route.request().postDataJSON()?.action;
    if ((action?.name ?? action) !== "crm.update" || lost > 0) return route.fallback();
    lost += 1;
    return route.abort();
  });
  await edit("worth");
  await box("worth").fill("25");
  await box("worth").press("Enter");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(box("worth")).toHaveValue("25");
  expect(await worth()).toMatch(/^100/);
  await box("worth").press("Enter");
  await expect(box("worth")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(await worth()).toMatch(/^25$/);
});

test("a late answer leaves the form opened since as it is", async ({ page }) => {
  const { text, form, box, worths } = await newLead(page, "25");
  const open = page.getByRole("button", { name: text("crm.action.create"), exact: true }).first();
  const sending = await hold(page, "crm.create");
  await box("worth").press("Enter");
  await sending.reached;
  await page.keyboard.press("Escape");
  await expect(form).toHaveCount(0);
  await open.click();
  await box("worth").fill("25000");
  sending.release();
  await expect.poll(worths).toEqual([25]);
  await page.waitForTimeout(1000);
  await expect(box("worth")).toHaveValue("25000");
  await expect(box("worth")).toBeFocused();
  await box("worth").press("Enter");
  await expect(form).toHaveCount(0);
  await expect.poll(async () => (await worths()).sort((one, other) => one - other)).toEqual([25, 25000]);
});

test("a form left while it is sent is empty once it is saved, and whole when it is refused", async ({ page }) => {
  const { text, title, form, box, worths } = await newLead(page, "-25");
  const open = page.getByRole("button", { name: text("crm.action.create"), exact: true }).first();
  const refusing = await hold(page, "crm.create");
  await box("worth").press("Enter");
  await refusing.reached;
  await page.keyboard.press("Escape");
  await open.click();
  await box("worth").fill("25");
  refusing.release();
  // Said of the draft that was sent, and not at the box of this one.
  await expect(page.getByRole("alert").first()).toBeVisible();
  await expect(box("worth")).not.toHaveAttribute("aria-invalid", "true");
  await expect(box("title")).toHaveValue(title);
  const saving = await hold(page, "crm.create");
  await box("worth").press("Enter");
  await saving.reached;
  await page.keyboard.press("Escape");
  saving.release();
  await expect.poll(worths).toEqual([25]);
  await expect(page.getByRole("main").getByText(title, { exact: true })).toBeVisible();
  await open.click();
  await expect(box("title")).toHaveValue("");
  await expect(box("worth")).toHaveValue("");
});

test("an offer left while it is saved takes no price into the next supplier's", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const call = caller(page, token);
  const [first, second, supplier] = [`A-${unique()}`, `B-${unique()}`, "Supplier " + unique()];
  for (const sku of [first, second]) await call("products.create", { sku, name: sku, unit: "KG" });
  await call("partners.create", { name: supplier, kind: "supplier" });
  let rfq = await call("purchase.add_rfq", { product: first, qty: "2" });
  rfq = await call("purchase.add_rfq_line", { id: rfq.id, version: rfq.version, product: second, qty: "1" });
  await call("purchase.open_rfq", { id: rfq.id, version: rfq.version });
  await openEntry(page, text("purchase.nav.rfqs"));
  await page.getByRole("main").getByText(rfq.code, { exact: true }).click();
  const open = page.getByRole("button", { name: text("purchase.action.add_quote"), exact: true }).first();
  await open.click();
  const dialog = page.getByRole("dialog");
  const price = dialog.getByLabel(text("purchase.field.unit_price"), { exact: true });
  const further = dialog.getByLabel(second, { exact: true });
  const from = dialog.getByLabel(text("purchase.field.supplier"), { exact: true });
  await from.selectOption({ label: supplier });
  await price.fill("8");
  await further.fill("-1");
  await further.press("Enter");
  await expect(further).toHaveAttribute("aria-invalid", "true");
  await further.fill("3,25");
  const saving = await hold(page, "purchase.add_quote");
  await further.press("Enter");
  await saving.reached;
  await page.keyboard.press("Escape");
  saving.release();
  await expect.poll(async () => (await call("purchase.rfq", { id: rfq.id })).quotes.length).toBe(1);
  await expect(page.getByRole("main").getByRole("cell", { name: supplier, exact: true }).first()).toBeVisible();
  await page.waitForTimeout(500);
  await open.click();
  await expect(price).toHaveValue("");
  await expect(further).toHaveValue("");
});

/** An open request for quotation with this many further products, its offer
 *  form filled in: 8 for its own product, then `prices` for the others. */
async function offer(page: Page, prices: string[]) {
  const token = await signIn(page);
  const text = await labels(page);
  const call = caller(page, token);
  const supplier = "Supplier " + unique();
  await call("partners.create", { name: supplier, kind: "supplier" });
  const request = async () => {
    const skus = [];
    for (let at = 0; at <= prices.length; at += 1) {
      const sku = `P${at}-${unique()}`;
      await call("products.create", { sku, name: sku, unit: "KG" });
      skus.push(sku);
    }
    let rfq = await call("purchase.add_rfq", { product: skus[0], qty: "2" });
    for (const product of skus.slice(1)) {
      rfq = await call("purchase.add_rfq_line", { id: rfq.id, version: rfq.version, product, qty: "1" });
    }
    await call("purchase.open_rfq", { id: rfq.id, version: rfq.version });
    return { id: String(rfq.id), code: String(rfq.code), further: skus.slice(1) };
  };
  const dialog = page.getByRole("dialog");
  const price = dialog.getByLabel(text("purchase.field.unit_price"), { exact: true });
  const box = (name: string) => dialog.getByLabel(name, { exact: true });
  const open = () => page.getByRole("button", { name: text("purchase.action.add_quote"), exact: true }).first().click();
  const visit = async (code: string) => {
    await openEntry(page, text("purchase.nav.rfqs"));
    await page.getByRole("main").getByText(code, { exact: true }).click();
    await expect(page.getByRole("heading", { name: code }).first()).toBeVisible();
  };
  const rfq = await request();
  const other = await request();
  await visit(rfq.code);
  await open();
  await box(text("purchase.field.supplier")).selectOption({ label: supplier });
  await price.fill("8");
  for (const [at, value] of prices.entries()) await box(rfq.further[at]!).fill(value);
  const quotes = async (id: string) => (await call("purchase.rfq", { id })).quotes.length;
  return { rfq, other, price, box, open, visit, quotes };
}

test("an offer refused after its form was left keeps every price", async ({ page }) => {
  const { rfq, price, box, open, quotes } = await offer(page, ["-1"]);
  const refusing = await hold(page, "purchase.add_quote");
  await price.press("Enter");
  await refusing.reached;
  await page.keyboard.press("Escape");
  await expect(price).toHaveCount(0);
  refusing.release();
  await expect(page.getByRole("alert").first()).toBeVisible();
  await open();
  await expect(price).toHaveValue("8");
  await expect(box(rfq.further[0]!)).toHaveValue("-1");
  await expect(box(rfq.further[0]!)).not.toHaveAttribute("aria-invalid", "true");
  expect(await quotes(rfq.id)).toBe(0);
});

test("a price typed while the offer before it is saved stays, here and on another request", async ({ page }) => {
  const { rfq, other, price, box, open, visit, quotes } = await offer(page, ["3"]);
  const saving = await hold(page, "purchase.add_quote");
  await price.press("Enter");
  await saving.reached;
  await page.keyboard.press("Escape");
  await open();
  await box(rfq.further[0]!).fill("9");
  saving.release();
  await expect.poll(() => quotes(rfq.id)).toBe(1);
  await page.waitForTimeout(1000);
  await expect(box(rfq.further[0]!)).toHaveValue("9");
  const again = await hold(page, "purchase.add_quote");
  await price.press("Enter");
  await again.reached;
  await page.keyboard.press("Escape");
  await visit(other.code);
  await open();
  await expect(price).toHaveValue("");
  await expect(box(other.further[0]!)).toHaveValue("");
  await box(other.further[0]!).fill("9");
  again.release();
  await expect.poll(() => quotes(rfq.id)).toBe(2);
  await page.waitForTimeout(1000);
  await expect(box(other.further[0]!)).toHaveValue("9");
  expect(await quotes(other.id)).toBe(0);
});

test("a price below nought is said at its own product's box", async ({ page }) => {
  const { rfq, price, box } = await offer(page, ["1", "-2", "3"]);
  await price.press("Enter");
  await expect(box(rfq.further[1]!)).toHaveAttribute("aria-invalid", "true");
  await expect(price).not.toHaveAttribute("aria-invalid", "true");
  await expect(box(rfq.further[0]!)).not.toHaveAttribute("aria-invalid", "true");
  await expect(box(rfq.further[2]!)).not.toHaveAttribute("aria-invalid", "true");
});

test("a dialog's late answer leaves the box opened since", async ({ page }) => {
  const { text, edit, box, worth } = await lead(page, { worth: "100" });
  await page.getByRole("button", { name: text("crm.action.tag"), exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox").first().fill("tag " + unique());
  const sending = await hold(page, "crm.tag");
  await dialog.getByRole("textbox").first().press("Enter");
  await sending.reached;
  await page.keyboard.press("Escape");
  await edit("worth");
  await box("worth").fill("300");
  const answered = page.waitForResponse((response) => (response.request().postData() ?? "").includes('"crm.tag"'));
  sending.release();
  await answered;
  await page.waitForTimeout(1500);
  await expect(box("worth")).toHaveValue("300");
  await box("worth").press("Enter");
  await expect(box("worth")).toHaveCount(0);
  expect(await worth()).toMatch(/^300$/);
});

for (const [sent, next] of [
  ["First note", "Second note"],
  ["Order 1", "Order 12 is late"],
  ["Order 1", "Order 1 and more"],
] as const) {
  test("what stands in the box when a note is sent is the next note, whole: " + next, async ({ page }) => {
    const token = await signIn(page);
    const text = await labels(page);
    const name = "Partner " + unique();
    await caller(page, token)("partners.create", { name });
    await openEntry(page, text("partners.nav.partners"));
    await page.getByRole("main").getByText(name, { exact: true }).click();
    const note = page.getByRole("textbox", { name: text("talk.write_here"), exact: true });
    const send = page.getByRole("button", { name: text("talk.send"), exact: true });
    const said = (words: string) => page.getByRole("main").locator("li").getByText(words, { exact: true });
    await note.fill(sent);
    const sending = await hold(page, "talk.write");
    await send.click();
    await sending.reached;
    await note.selectText();
    await page.keyboard.type(next);
    sending.release();
    await expect(said(sent)).toBeVisible();
    await page.waitForTimeout(500);
    await expect(note).toHaveValue(next);
    await send.click();
    await expect(said(next)).toBeVisible();
    await expect(note).toHaveValue("");
  });
}

test("identical note belongs to the next partner", async ({ page }) => {
  const call = caller(page, await signIn(page));
  const text = await labels(page);
  const open = async () => {
    const name = "Partner " + unique();
    await call("partners.create", { name });
    await openEntry(page, text("partners.nav.partners"));
    await page.getByRole("main").getByText(name, { exact: true }).click();
  };
  const note = page.getByRole("textbox", {
    name: text("talk.write_here"), exact: true,
  });
  await open();
  await note.fill("Call tomorrow");
  const sending = await hold(page, "talk.write");
  await page.getByRole("button", {
    name: text("talk.send"), exact: true,
  }).click();
  await sending.reached;
  await open();
  await expect(note).toHaveValue("");
  await note.fill("Call tomorrow");
  const done = page.waitForResponse(
    r => r.request().postData()?.includes("talk.write") === true,
  );
  sending.release();
  expect((await done).ok()).toBe(true);
  // Let the writer apply the answer before looking at the second draft.
  await page.evaluate(() => new Promise<void>(done => requestAnimationFrame(() => requestAnimationFrame(() => done()))));
  await expect(note).toHaveValue("Call tomorrow");
  await page.getByRole("button", { name: text("talk.send"), exact: true }).click();
  await expect(note).toHaveValue("");
});

test("publishing a file keeps a draft note", async ({ page }) => {
  const call = caller(page, await signIn(page));
  const text = await labels(page);
  const title = "Paper " + unique();
  await call("documents.register", { title });
  await openEntry(page, text("documents.nav.documents"));
  await page.getByRole("main").getByText(title, { exact: true }).first().click();
  const note = page.getByRole("textbox", {
    name: text("talk.write_here"), exact: true,
  });
  await note.fill("Send this to Pat");
  const publish = page.getByRole("button", {
    name: text("documents.action.publish"), exact: true,
  });
  await publish.click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(text("documents.field.file"))
    .setInputFiles("tests/fixtures/procedure.pdf");
  await expect(dialog.getByText("procedure.pdf")).toBeVisible();
  await dialog.locator(publish).click();
  await page.getByRole("alertdialog").getByRole("button", {
    name: text("action.yes_go_ahead"), exact: true,
  }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByText("procedure.pdf").first()).toBeVisible();
  await expect(note).toHaveValue("Send this to Pat");
  await page.getByRole("button", { name: text("talk.send"), exact: true }).click();
  await expect(note).toHaveValue("");
});

/** An order's grid, open on a product of two attributes. */
async function grid(page: Page, language?: "en") {
  const token = await signIn(page);
  const call = caller(page, token);
  let text = await labels(page);
  if (language) {
    await switchLanguage(page, text("shell.settings"), language);
    const words: Record<string, string> = await (await page.request.get("/api/v1/i18n/" + language)).json();
    text = (code) => words[code]!;
  }
  const stamp = unique();
  const name = "Cloth " + stamp;
  const product = await call("products.create", { sku: ("G" + stamp).slice(0, 24), name, unit: "KG" });
  const width = await call("products.add_attribute", { name: ("Wg" + stamp).slice(0, 40), values: ["M", "L"] });
  const colour = await call("products.add_attribute", { name: ("Cg" + stamp).slice(0, 40), values: ["Red", "Blue"] });
  await call("products.set_attributes", { id: product.id, version: product.version, attributes: [width.id, colour.id] });
  await call("sales.set_price", { id: "product:" + product.id, price: "100", vat: "KDV20" });
  const customer = "Customer " + stamp;
  const partner = await call("partners.create", { name: customer });
  await call("sales.create_order", { partner: partner.id });
  await openEntry(page, text("sales.nav.orders"), text);
  await page.getByRole("main").getByText(customer, { exact: true }).first().click();
  await page.getByRole("button", { name: text("sales.action.matrix"), exact: true }).click();
  const box = page.getByRole("dialog");
  const picked = box.getByRole("combobox", { name: text("sales.field.product") });
  const search = box.getByRole("searchbox", { name: text("picker.search") }).first();
  if (await search.isVisible()) await search.fill(name);
  await picked.selectOption({ label: name });
  const cell = (label: string) => box.getByRole("textbox", { name: label, exact: true });
  await expect(cell("M Red")).toBeVisible({ timeout: 15_000 });
  return { text, box, cell, name, save: box.getByRole("button", { name: text("sales.action.matrix"), exact: true }) };
}

test("a grid says its refusal at the cell", async ({ page }) => {
  const { text, box, cell, name, save } = await grid(page, "en");
  await save.click();
  await expect(box.getByRole("alert")).toContainText(text("sales.matrix_empty"));
  // Not a number in this language.
  await cell("M Blue").fill("1.234,5");
  await cell("M Red").fill("2");
  await save.click();
  await expect(box.getByRole("alert")).toContainText("M Blue");
  await expect(cell("M Blue")).toBeFocused();
  await cell("M Blue").fill("");
  await cell("L Blue").fill("-1.2340");
  await save.click();
  const said = box.getByRole("alert");
  await expect(said).toContainText(text("sales.qty_out_of_range"));
  await expect(said).toContainText("L Blue");
  await expect(cell("L Blue")).toHaveAttribute("aria-invalid", "true");
  await expect(cell("L Blue")).toHaveAccessibleDescription(new RegExp(text("sales.qty_out_of_range").slice(0, 20)));
  await expect(cell("L Blue")).toBeFocused();
  await expect(cell("L Blue")).toHaveValue("-1.2340");
  await expect(cell("M Red")).not.toHaveAttribute("aria-invalid", "true");
  await cell("L Blue").fill("1.2340");
  await expect(said).toHaveCount(0);
  await save.click();
  await expect(box).toBeHidden();
  await expect(page.getByRole("cell", { name: new RegExp(name) })).toHaveCount(2);
});

for (const first of ["-0", ".5"]) {
  test("skip valid " + first + " when naming a negative", async ({ page }) => {
    const { cell, box, text, save } = await grid(page);
    await cell("M Red").fill(first);
    await cell("L Blue").fill("-1");
    await save.click();
    await expect(box.getByRole("alert")).toContainText(
      text("sales.qty_out_of_range"),
    );
    await expect(cell("L Blue")).toBeFocused();
    await expect(box.getByRole("alert")).toContainText("L Blue");
    await expect(cell("M Red")).not.toHaveAttribute("aria-invalid", "true");
    await cell("L Blue").fill("1");
    await save.click();
    await expect(box).toBeHidden();
  });
}

test("a grid says a quantity that is too large at its cell", async ({ page }) => {
  const { text, box, cell, save } = await grid(page);
  await cell("M Red").fill("2");
  await cell("L Red").fill("1000000001");
  await save.click();
  const said = box.getByRole("alert");
  await expect(said).toContainText(text("sales.qty_out_of_range"));
  await expect(said).toContainText("L Red");
  await expect(cell("L Red")).toHaveAttribute("aria-invalid", "true");
  await expect(cell("L Red")).toBeFocused();
  await expect(cell("M Red")).not.toHaveAttribute("aria-invalid", "true");
  await cell("L Red").fill("1000000000");
  await expect(said).toHaveCount(0);
});

test("a grid's refusal that names its cell is said there", async ({ page }) => {
  const { box, cell, save } = await grid(page);
  await page.route("**/api/v1/action", (route) => {
    const action = route.request().postDataJSON()?.action;
    return (action?.name ?? action) === "sales.apply_matrix"
      ? route.fulfill({ status: 422, json: { code: "sales.qty_out_of_range", field: "cells.1.qty" } })
      : route.fallback();
  });
  // Each could be a quantity, and the second of the two sent is the last cell.
  await cell("M Red").fill("2");
  await cell("L Blue").fill("3");
  await save.click();
  await expect(box.getByRole("alert")).toContainText("L Blue");
  await expect(cell("L Blue")).toBeFocused();
  await expect(cell("M Red")).not.toHaveAttribute("aria-invalid", "true");
});

test("a grid asks about a number that could be two at its cell", async ({ page }) => {
  const { box, cell, save } = await grid(page);
  await cell("M Blue").fill("1.234");
  await save.click();
  await expect(box.getByRole("alert")).toContainText("1,2340");
  await expect(cell("M Blue")).toHaveAttribute("aria-invalid", "true");
  await expect(cell("M Blue")).toBeFocused();
});

test("a grid's late answer leaves the grid opened since", async ({ page }) => {
  const { text, box, cell, name, save } = await grid(page);
  await cell("M Red").fill("2");
  const sending = await hold(page, "sales.apply_matrix");
  await save.click();
  await sending.reached;
  await page.keyboard.press("Escape");
  await expect(box).toHaveCount(0);
  await page.getByRole("button", { name: text("sales.action.matrix"), exact: true }).click();
  await expect(cell("L Blue")).toBeVisible({ timeout: 15_000 });
  await cell("L Blue").fill("7");
  sending.release();
  // The first grid's line is on the order, under the second grid.
  await expect(page.locator("td", { hasText: name })).toHaveCount(1);
  await page.waitForTimeout(500);
  await expect(cell("L Blue")).toHaveValue("7");
  await expect(cell("M Red")).toHaveValue("");
  await save.click();
  await expect(box).toBeHidden();
  await expect(page.locator("td", { hasText: name })).toHaveCount(2);
});

/** The till with the line down: its boxes, and what the queue holds. */
async function downTill(page: Page) {
  const call = caller(page, await signIn(page));
  const text = await labels(page);
  await openEntry(page, text("pos.nav.sales"));
  await expect(page.getByRole("heading", { level: 1, name: text("pos.title.sales"), exact: true })).toBeVisible();
  await page.context().setOffline(true);
  const till = page.locator(".offline-queue");
  const box = (field: string) => till.getByLabel(text("pos.field." + field), { exact: true });
  const queue = till.getByRole("button", { name: text("pos.action.queue_sale"), exact: true });
  const waiting = till.locator("[data-pos-waiting]");
  await box("till").fill("till-" + unique());
  const add = async (product: string) => {
    await box("product").fill(product);
    await till.getByRole("button", { name: text("pos.action.add_line"), exact: true }).click();
  };
  const kept = () =>
    page.evaluate(
      () =>
        new Promise<{ key: string; cash: string; lines: string }[]>((resolve, reject) => {
          const opening = indexedDB.open("pos-offline-2", 1);
          opening.onerror = () => reject(opening.error);
          opening.onsuccess = () => {
            const all = opening.result.transaction("sales").objectStore("sales").getAll();
            all.onsuccess = () => {
              opening.result.close();
              resolve(all.result.map((row) => ({ key: row.key, cash: row.cash, lines: row.lines.map((line: { product: string }) => line.product).join() })));
            };
          };
        }),
    );
  return { text, call, till, box, add, queue, waiting, kept };
}

/** Another writer at the till's store, which everybody else waits for. */
async function busyStore(page: Page): Promise<() => Promise<void>> {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        const opening = indexedDB.open("pos-offline-2", 1);
        opening.onsuccess = () => {
          const tx = opening.result.transaction(["sales", "state"], "readwrite");
          const held = window as unknown as { letGo?: boolean };
          held.letGo = false;
          const again = () => {
            if (held.letGo) return;
            tx.objectStore("state").get("nothing").onsuccess = again;
          };
          tx.oncomplete = () => opening.result.close();
          again();
          resolve();
        };
      }),
  );
  return () => page.evaluate(() => void ((window as unknown as { letGo?: boolean }).letGo = true));
}

test("a double press, and Enter held down, queue one sale", async ({ page }) => {
  const { box, add, queue, waiting, kept } = await downTill(page);
  await add("PAPER");
  await box("cash").fill("120");
  await queue.dblclick();
  await expect(waiting).toHaveAttribute("data-pos-waiting", "1");
  await add("INK");
  await box("cash").fill("30");
  for (let press = 0; press < 6; press += 1) await page.keyboard.down("Enter");
  await page.keyboard.up("Enter");
  await expect(waiting).toHaveAttribute("data-pos-waiting", "2");
  await page.waitForTimeout(500);
  const sales = await kept();
  expect(sales.map(({ lines, cash }) => lines + " " + cash)).toEqual(["PAPER 120", "INK 30"]);
  expect(new Set(sales.map((sale) => sale.key)).size).toBe(2);
  const flushed = page.waitForRequest((request) => (request.postData() ?? "").includes("pos.flush_offline"));
  await page.context().setOffline(false);
  expect((await flushed).postDataJSON().action.context.sales).toHaveLength(2);
});

test("a sleeping sender cannot delay storing the next sale", async ({ page, context }) => {
  const { box, add, queue, waiting, kept } = await downTill(page);
  await add("INK");
  await box("cash").fill("30");
  await queue.click();
  await expect(waiting).toHaveAttribute("data-pos-waiting", "1");
  const batches: number[] = [];
  await page.route("**/api/v1/action", route => {
    const { action } = route.request().postDataJSON();
    if (action?.name !== "pos.flush_offline") return route.fallback();
    batches.push(action.context.sales.length);
    return route.fulfill({ headers: { "x-xl-outcome": "done" }, json: { sales: [] } });
  });
  // Hold the same origin's replay lock across a brief return of the line.
  await page.evaluate(() => new Promise<void>((ready) => {
    void navigator.locks.request("pos-offline", () => new Promise<void>((release) => {
      window.addEventListener("wake-sender", () => release(), { once: true });
      ready();
    }));
  }));
  await context.setOffline(false);
  await expect(queue).toBeHidden();
  await context.setOffline(true);
  await add("PAPER");
  await box("cash").fill("120");
  await queue.click();
  await expect(waiting).toHaveAttribute("data-pos-waiting", "2");
  expect((await kept()).map(sale => sale.lines)).toEqual(["INK", "PAPER"]);
  expect(batches).toEqual([]);
  await page.evaluate(() => window.dispatchEvent(new Event("wake-sender")));
  await context.setOffline(false);
  await expect(waiting).toHaveCount(0);
  expect(batches).toEqual([2]);
});

test("two tabs keep one sale of one key, and each its own", async ({ page }) => {
  const one = await downTill(page);
  await page.context().setOffline(false);
  const other = await page.context().newPage();
  const second = await downTill(other);
  for (const at of [one, second]) {
    await at.add("PAPER");
    await at.box("cash").fill("120");
  }
  await Promise.all([one.queue.dblclick(), second.queue.dblclick()]);
  await expect.poll(async () => (await one.kept()).length).toBe(2);
  await page.context().setOffline(false);
  // The same sale handed over by both.
  const keep = (at: Page) =>
    at.evaluate(async (from) => {
      const { browserStore, enqueue } = await import(/* @vite-ignore */ from);
      await enqueue(browserStore(), { key: "ab".repeat(16), till: "nobody", lines: [{ product: "PAPER", qty: "1" }], cash: "7" });
    }, "/src/pos-queue.ts");
  await Promise.all([keep(page), keep(other)]);
  expect((await one.kept()).filter((sale) => sale.key === "ab".repeat(16))).toHaveLength(1);
});

test("a sale finished while the one before is being stored is stored next, under its own key", async ({ page }) => {
  const { till, text, box, add, queue, waiting, kept } = await downTill(page);
  const notStored = (n: number) => text("shell.write_till_not_stored").replace("{n}", String(n));
  await add("PAPER");
  await box("cash").fill("120");
  const free = await busyStore(page);
  await queue.click();
  await expect(waiting).toContainText(notStored(1));
  await add("INK");
  await box("cash").fill("200");
  await queue.dblclick();
  await expect(waiting).toContainText(notStored(2));
  // The counter is the next sale's.
  await expect(till.getByRole("listitem")).toHaveCount(0);
  await expect(box("cash")).toHaveValue("");
  await add("GLUE");
  await box("product").fill("PEN");
  await free();
  await expect(waiting).toHaveAttribute("data-pos-waiting", "2");
  await expect(waiting).not.toContainText(notStored(1).slice(0, -2));
  const sales = await kept();
  expect(sales.map(({ lines, cash }) => lines + " " + cash)).toEqual(["PAPER 120", "INK 200"]);
  expect(new Set(sales.map((sale) => sale.key)).size).toBe(2);
  await expect(till.getByRole("listitem")).toHaveText([/GLUE/]);
  await expect(box("product")).toHaveValue("PEN");
});

test("two sales whose storing outlasts the line being down are both booked, once each", async ({ page }) => {
  const { call, box, add, queue, waiting, kept } = await downTill(page);
  const stamp = unique();
  await page.context().setOffline(false);
  const skus = ["PAPER-" + stamp, "INK-" + stamp].map((sku) => sku.slice(0, 24));
  for (const sku of skus) {
    const product = await call("products.create", { sku, name: sku, unit: "PCS" });
    await call("sales.set_price", { id: "product:" + product.id, price: "100", vat: "KDV20" });
    await call("stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "5" });
  }
  const { id } = await call("pos.add_till", { name: "Till " + stamp, shelf: "STOCK" });
  await call("pos.open_session", { till: id, openingCash: "0" });
  await page.context().setOffline(true);
  await box("till").fill(id);
  const free = await busyStore(page);
  for (const sku of skus) {
    await add(sku);
    await box("cash").fill("120");
    await queue.click();
  }
  await page.context().setOffline(false);
  await page.waitForTimeout(300);
  await free();
  const booked = async () => {
    const { rows } = await call("pos.sales", { till: id });
    const sales = await Promise.all((rows as { id: string }[]).map((row) => call("pos.sale", { id: row.id })));
    return sales.flatMap((sale) => sale.lines.map((line: { sku: string }) => line.sku)).sort();
  };
  await expect.poll(booked, { timeout: 15_000 }).toEqual([...skus].sort());
  await expect(waiting).toHaveCount(0);
  expect(await kept()).toEqual([]);
});

/** The device takes no sale, until it is told to again or the page is another. */
async function fullStore(page: Page): Promise<() => Promise<void>> {
  await page.evaluate(() => {
    const at = window as unknown as { add?: typeof IDBObjectStore.prototype.add };
    at.add = IDBObjectStore.prototype.add;
    IDBObjectStore.prototype.add = () => {
      throw new DOMException("full", "QuotaExceededError");
    };
  });
  return () => page.evaluate(() => void (IDBObjectStore.prototype.add = (window as unknown as { add: typeof IDBObjectStore.prototype.add }).add));
}

test("a sale finished behind one the device did not take waits behind it", async ({ page }) => {
  const { text, till, box, add, queue, waiting, kept } = await downTill(page);
  const room = await fullStore(page);
  await add("PAPER");
  await box("cash").fill("120");
  await queue.click();
  const said = text("shell.write_till_not_kept").replace("{sale}", "PAPER × 1");
  await expect(till.getByRole("alert")).toContainText(said);
  await add("INK");
  await box("cash").fill("200");
  await queue.click();
  await expect(waiting).toContainText(text("shell.write_till_not_stored").replace("{n}", "2"));
  await expect(till.getByRole("alert")).toContainText(said);
  await expect(till.getByRole("listitem")).toHaveCount(0);
  await room();
  await queue.click();
  await expect(waiting).toHaveAttribute("data-pos-waiting", "2");
  await expect(till.getByRole("alert")).toHaveCount(0);
  expect((await kept()).map(({ lines, cash }) => lines + " " + cash)).toEqual(["PAPER 120", "INK 200"]);
});

for (const [state, stop] of [["held", fullStore], ["being stored", busyStore]] as const) {
  test("a sale " + state + " is there after a reload, and is stored then", async ({ page }) => {
    const { text, box, add, queue, waiting, kept } = await downTill(page);
    await stop(page);
    for (const [product, cash] of [["PAPER", "120"], ["INK", "200"]] as const) {
      await add(product);
      await box("cash").fill(cash);
      await queue.click();
    }
    await expect(waiting).toContainText(text("shell.write_till_not_stored").replace("{n}", "2"));
    await expect(waiting).not.toContainText(text("shell.write_till_only_here"));
    await page.context().setOffline(false);
    await page.reload();
    await openEntry(page, text("pos.nav.sales"));
    await expect(waiting).toHaveAttribute("data-pos-waiting", "2");
    expect((await kept()).map(({ lines, cash }) => lines + " " + cash)).toEqual(["PAPER 120", "INK 200"]);
    // Nothing is left to store another time.
    expect(await page.evaluate(() => Object.keys(localStorage).filter((key) => key.startsWith("offline-sale:")))).toEqual([]);
  });
}

test("where the browser keeps no second copy the person is told, and asked before leaving", async ({ page }) => {
  const { text, box, add, queue, waiting, kept } = await downTill(page);
  await page.evaluate(() => {
    const set = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key: string, value: string) {
      if (key.startsWith("offline-sale:")) throw new DOMException("full", "QuotaExceededError");
      set.call(this, key, value);
    };
  });
  const free = await busyStore(page);
  await add("PAPER");
  await box("cash").fill("120");
  await queue.click();
  await expect(waiting).toContainText(text("shell.write_till_only_here"));
  const leave = () => page.evaluate(() => void setTimeout(() => location.reload(), 0));
  const asking = page.waitForEvent("dialog", { timeout: 10_000 });
  await leave();
  const asked = await asking;
  expect(asked.type()).toBe("beforeunload");
  await asked.dismiss();
  await free();
  await expect(waiting).toHaveAttribute("data-pos-waiting", "1");
  await expect(waiting).not.toContainText(text("shell.write_till_only_here"));
  expect((await kept()).map(({ lines }) => lines)).toEqual(["PAPER"]);
  // Stored, and the page is left without a question.
  let questions = 0;
  page.on("dialog", (dialog) => {
    questions += 1;
    void dialog.accept();
  });
  await page.context().setOffline(false);
  await page.reload();
  expect(questions).toBe(0);
});

test("a second tab says the true number waiting without BroadcastChannel", async ({ page, context }) => {
  await context.addInitScript(() => Reflect.deleteProperty(window, "BroadcastChannel"));
  const one = await downTill(page);
  await page.context().setOffline(false);
  const other = await page.context().newPage();
  const second = await downTill(other);
  const notStored = one.text("shell.write_till_not_stored").replace("{n}", "1");
  const free = await busyStore(page);
  await one.add("PAPER");
  await one.box("cash").fill("120");
  await one.queue.click();
  await expect(second.waiting).toContainText(notStored);
  await free();
  await expect(second.waiting).toHaveAttribute("data-pos-waiting", "1");
  await expect(second.waiting).not.toContainText(notStored);
  // The first tab sends it, and the second only hears of it.
  await other.evaluate(() => Object.defineProperty(navigator, "onLine", { get: () => false }));
  await page.route("**/api/v1/action", (route) =>
    (route.request().postData() ?? "").includes("pos.flush_offline")
      ? route.fulfill({ status: 200, headers: { "x-xl-outcome": "done" }, json: { sales: [] } })
      : route.fallback(),
  );
  await page.context().setOffline(false);
  await expect(one.waiting).toHaveCount(0);
  await expect(second.waiting).toHaveCount(0);
});

test("a sale the browser could not store is told, and stored by the next press", async ({ page }) => {
  const { text, till, box, add, queue, waiting, kept } = await downTill(page);
  await add("PAPER");
  await box("cash").fill("120");
  await page.evaluate(() => {
    const add = IDBObjectStore.prototype.add;
    IDBObjectStore.prototype.add = function () {
      IDBObjectStore.prototype.add = add;
      throw new DOMException("full", "QuotaExceededError");
    };
  });
  await queue.click();
  await expect(till.getByRole("alert")).toContainText(text("shell.write_till_not_kept").replace("{sale}", "PAPER × 1"));
  await add("INK");
  await queue.click();
  await expect(waiting).toHaveAttribute("data-pos-waiting", "1");
  await expect(till.getByRole("alert")).toHaveCount(0);
  await expect(till.getByRole("listitem")).toHaveText([/INK/]);
  expect((await kept()).map(({ lines, cash }) => lines + " " + cash)).toEqual(["PAPER 120"]);
});

test("a quantity of 1 typed by hand is something typed", async ({ page }) => {
  const { text, till, box, add, queue, waiting } = await downTill(page);
  await add("PAPER");
  await box("cash").fill("120");
  await box("qty").fill("");
  await box("qty").fill("1");
  await queue.click();
  await expect(till.getByRole("alert")).toContainText(text("shell.write_till_not_added"));
  await expect(waiting).toHaveCount(0);
  await box("qty").fill("");
  await queue.click();
  await expect(waiting).toHaveAttribute("data-pos-waiting", "1");
});

async function ringSale(at: Awaited<ReturnType<typeof downTill>>, sku: string) {
  await at.add(sku);
  await at.box("cash").fill("120");
  await at.queue.click();
}

async function openSession(page: Page) {
  const a = await downTill(page);
  const sku = "P" + unique();
  const p = await a.call("products.create", { sku, name: sku, unit: "PCS" });
  await a.call("sales.set_price", { id: "product:" + p.id, price: "100", vat: "KDV20" });
  await a.call("stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "5" });
  const { id } = await a.call("pos.add_till", { name: sku, shelf: "STOCK" });
  await a.call("pos.open_session", { till: id, openingCash: "0" });
  await a.box("till").fill(id);
  // A stored sale is a draft for a moment, and another till that sends it too
  // puts that draft away and writes it anew: only a completed one is booked.
  const booked = async () => {
    const { rows } = await a.call("pos.sales", { till: id });
    return (rows as { state: string }[]).filter((row) => row.state === "completed").length;
  };
  return { ...a, id, sku, booked };
}

test("late append cannot put a booked sale back", async ({ page, context }) => {
  const a = await openSession(page);
  await context.setOffline(false);
  const b = await downTill(await context.newPage());
  const resume = await page.evaluateHandle(() => {
    const pending: IDBOpenDBRequest[] = [];
    indexedDB.open = () => {
      const request = { error: new DOMException("old database unavailable") } as IDBOpenDBRequest;
      pending.push(request);
      return request;
    };
    return () => {
      Reflect.deleteProperty(indexedDB, "open");
      for (const request of pending) request.onerror?.(new Event("error"));
      return pending.length;
    };
  });
  await ringSale(a, a.sku);
  await expect(b.waiting).toContainText(a.text("shell.write_till_not_stored").replace("{n}", "1"));
  await context.setOffline(false);
  await expect.poll(a.booked).toBe(1);
  await expect(b.waiting).toHaveCount(0);
  await context.setOffline(true);
  expect(await resume.evaluate(release => release())).toBeGreaterThan(0);
  // A later append completed, so the first had its turn too.
  await ringSale(a, "INK");
  await expect.poll(async () => (await a.kept()).map(row => row.lines)).toEqual(["INK"]);
  expect(await a.booked()).toBe(1);
});

test("connected till with failed storage", async ({ page, context }) => {
  const a = await downTill(page);
  await fullStore(page);
  await ringSale(a, "PAPER");
  await expect(a.till.getByRole("alert")).toContainText("PAPER");
  await expect(a.till).toContainText(a.text("pos.offline.away"));
  await context.setOffline(false);
  expect(await page.evaluate(async () => navigator.onLine && (await fetch("/api/v1/i18n/tr")).ok)).toBe(true);
  await expect(a.till).not.toContainText(a.text("pos.offline.away"));
  await expect(a.till.getByRole("alert")).toContainText("PAPER");
  await expect(a.queue).toBeEnabled();
});

test("full localStorage leaves the other tab free to book its sale", async ({ page, context }) => {
  const a = await openSession(page);
  await context.setOffline(false);
  const b = await downTill(await context.newPage());
  await b.box("till").fill(a.id);
  await page.evaluate(() => {
    for (let n = 1 << 22; n >= 32; n >>= 1) {
      try { localStorage.setItem("fill" + n, "x".repeat(n)); } catch {}
    }
  });
  const room = await fullStore(page);
  await ringSale(a, a.sku);
  await expect(a.waiting).toContainText(a.text("shell.write_till_only_here"));
  await ringSale(b, a.sku);
  await expect(b.waiting).toHaveAttribute("data-pos-waiting", "1");
  await expect.soft(b.waiting).not.toContainText(a.text("shell.write_till_not_stored").replace("{n}", "1"));
  await context.setOffline(false);
  await expect.poll(a.booked).toBe(1);
  await expect(b.waiting).toHaveCount(0);
  await expect(a.till.getByRole("alert")).toContainText(a.sku);
  await room();
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect.poll(a.booked).toBe(2);
  await expect(a.waiting).toHaveCount(0);
  expect(await a.booked()).toBe(2);
});

test("a reconnect sends the sale when a busy sender lets go without a word", async ({ page, context }) => {
  const a = await openSession(page);
  await page.evaluate(() => {
    Storage.prototype.setItem = () => { throw new DOMException("full", "QuotaExceededError"); };
  });
  await ringSale(a, a.sku);
  await expect(a.waiting).toHaveAttribute("data-pos-waiting", "1");

  // Stand in for a sender that took its snapshot before this sale. Release
  // only after the browser has handled the reconnect's request for the lock.
  await page.evaluate(() => new Promise<void>(ready => {
    const locks = navigator.locks;
    void locks.request("pos-offline", () => new Promise<void>(release => {
      locks.request = new Proxy(locks.request, {
        apply(request, target, args) {
          const asked = Reflect.apply(request, target, args);
          if (args[0] === "pos-offline") {
            Reflect.deleteProperty(locks, "request");
            void locks.query().then(() => release());
          }
          return asked;
        },
      });
      ready();
    }));
  }));
  await context.setOffline(false);
  await expect.poll(a.booked).toBe(1);
  await expect(a.waiting).toHaveCount(0);
  expect(await a.kept()).toEqual([]);
  expect(await a.booked()).toBe(1);
});

test("a tab that finds another one sending keeps no place in line, and sends its own within seconds", async ({ page, context }) => {
  const a = await openSession(page);
  await page.evaluate(() => {
    Storage.prototype.setItem = () => { throw new DOMException("full", "QuotaExceededError"); };
  });
  await ringSale(a, a.sku);
  await expect(a.waiting).toHaveAttribute("data-pos-waiting", "1");
  // Somebody else is sending: the lock is taken, and let go when told.
  const release = await page.evaluateHandle(() => new Promise<{ now: () => void }>((ready) => {
    void navigator.locks.request("pos-offline", () => new Promise<void>((now) => ready({ now })));
  }));
  await context.setOffline(false);
  // A tab in line could be stopped by the browser, be given the lock and keep
  // it from everybody, so nobody is ever in line.
  for (let look = 0; look < 15; look += 1) {
    await page.waitForTimeout(100);
    expect(await page.evaluate(async () => (await navigator.locks.query()).pending?.length)).toBe(0);
  }
  expect(await a.booked()).toBe(0);
  await release.evaluate((held) => held.now());
  await expect.poll(a.booked).toBe(1);
  await expect(a.waiting).toHaveCount(0);
  expect(await a.kept()).toEqual([]);
});

test("an online tab finishes a handover interrupted by close within half a minute", async ({ page, context }) => {
  await page.clock.install();
  const b = await openSession(page);
  await context.setOffline(false);
  const other = await context.newPage();
  await other.goto("/");
  // B sees the backup but cannot open the store until A has gone.
  await page.evaluate(() => { indexedDB.open = () => { throw new Error("unavailable"); }; });
  await other.evaluate(async ({ line, queue, till, product }) => {
    const { joinLine, storeLine } = await import(/* @vite-ignore */ line);
    const { browserStore, newKey } = await import(/* @vite-ignore */ queue);
    Storage.prototype.removeItem = () => { throw new Error("closing"); };
    joinLine({ key: newKey(), till, lines: [{ product, qty: "1" }], cash: "120" });
    await storeLine(browserStore());
  }, { line: "/src/pos-line.ts", queue: "/src/pos-queue.ts", till: b.id, product: b.sku });
  await other.close();
  await expect(b.waiting).toContainText(b.text("shell.write_till_not_stored").replace("{n}", "1"));
  await page.evaluate(() => Reflect.deleteProperty(indexedDB, "open"));
  expect(await b.kept()).toHaveLength(1);
  expect(await b.booked()).toBe(0);
  await page.clock.fastForward(30_000);
  await expect.poll(b.booked).toBe(1);
  await expect(b.waiting).toHaveCount(0);
  expect(await b.kept()).toEqual([]);
  expect(await page.evaluate(() => Object.keys(localStorage).some(key => key.startsWith("offline-sale:")))).toBe(false);
});

test("a sale stored by a till that closed without a word is booked within half a minute", async ({ page, context }) => {
  await page.clock.install();
  const b = await openSession(page);
  await context.setOffline(false);
  const other = await context.newPage();
  await other.goto("/");
  await other.evaluate(async ({ line, queue, till, product }) => {
    const { joinLine, storeLine } = await import(/* @vite-ignore */ line);
    const { browserStore, newKey } = await import(/* @vite-ignore */ queue);
    Storage.prototype.setItem = () => { throw new Error("full"); };
    joinLine({ key: newKey(), till, lines: [{ product, qty: "1" }], cash: "120" });
    await storeLine(browserStore());
  }, { line: "/src/pos-line.ts", queue: "/src/pos-queue.ts", till: b.id, product: b.sku });
  await other.close();
  expect(await b.kept()).toHaveLength(1);
  expect(await b.booked()).toBe(0);
  await expect(b.waiting).toHaveCount(0);
  await page.clock.fastForward(30_000);
  await expect.poll(b.booked).toBe(1);
  expect(await b.kept()).toEqual([]);
});

test("two tills that cannot remove a stored entry do not hand it back and forth", async ({ page, context }) => {
  const a = await openSession(page);
  await context.setOffline(false);
  const other = await context.newPage();
  const b = await downTill(other);
  await b.box("till").fill(a.id);
  for (const at of [page, other]) {
    await at.evaluate(() => {
      const remove = Storage.prototype.removeItem;
      Storage.prototype.removeItem = function (name) {
        if (name.startsWith("offline-sale:")) throw new Error("unavailable");
        remove.call(this, name);
      };
    });
  }
  let sent = 0;
  context.on("request", (request) => {
    if (request.method() === "POST" && request.postData()?.includes("\"sales\":[")) sent += 1;
  });
  await ringSale(a, a.sku);
  await context.setOffline(false);
  await expect.poll(a.booked).toBe(1);
  await page.waitForTimeout(2_000);
  expect(sent).toBeGreaterThan(0);
  // One from each till, and the second is told that it was booked.
  expect(sent).toBeLessThanOrEqual(2);
  expect(await a.booked()).toBe(1);
});

test("a clock set back leaves sales in store order", async ({ page }) => {
  const a = await downTill(page);
  await ringSale(a, "PAPER");
  await expect(a.waiting).toHaveAttribute("data-pos-waiting", "1");
  await page.evaluate(() => { Object.defineProperty(performance, "timeOrigin", { value: performance.timeOrigin - 60_000 }); });
  await ringSale(a, "INK");
  await expect(a.waiting).toHaveAttribute("data-pos-waiting", "2");
  expect((await a.kept()).map(row => row.lines)).toEqual(["PAPER", "INK"]);
});

for (const held of [true, false]) {
  test("open till online after reload, held=" + held, async ({ page, context }) => {
    const a = await openSession(page);
    if (held) await fullStore(page);
    await ringSale(a, a.sku);
    if (held) {
      await expect(a.till.getByRole("alert")).toContainText(a.sku);
    } else {
      await expect(a.waiting).toHaveAttribute("data-pos-waiting", "1");
      await page.route("**/api/v1/action", async r => {
        if (!r.request().postData()?.includes("pos.flush_offline")) return r.fallback();
        await r.fetch();
        await r.abort();
      });
    }
    await context.setOffline(false);
    if (!held) await expect.poll(a.booked).toBe(1);
    await page.unrouteAll({ behavior: "wait" });
    expect(await a.booked()).toBe(held ? 0 : 1);
    expect(await a.kept()).toHaveLength(held ? 0 : 1);
    await page.reload();
    await openEntry(page, a.text("pos.nav.sales"));
    await expect(a.till).toBeAttached();
    await expect.poll(a.booked).toBe(1);
    await expect.poll(a.kept).toEqual([]);
    await expect(a.waiting).toHaveCount(0);
    expect(await a.booked()).toBe(1);
  });
}

test("the line releases completed sale keys", async ({ page }) => {
  await page.goto("/");
  const counts = await page.evaluate(async ([linePath, queuePath]) => {
    const line = await import(/* @vite-ignore */ linePath!);
    const { memoryStore, newKey } = await import(/* @vite-ignore */ queuePath!);
    const store = memoryStore();
    const keys = Array.from({ length: 96 }, () => newKey());
    // Observe the collections without keeping temporary copies alive.
    type Owner = Set<string> | Map<string, unknown>;
    const owners: WeakRef<Owner>[] = [];
    const add = Set.prototype.add;
    const set = Map.prototype.set;
    Set.prototype.add = function (key) {
      if (keys.includes(key)) owners.push(new WeakRef(this));
      return add.call(this, key);
    };
    Map.prototype.set = function (key, value) {
      if (keys.includes(key)) owners.push(new WeakRef(this));
      return set.call(this, key, value);
    };
    const retained = () => {
      const live = [...new Set(owners.map(owner => owner.deref()))];
      return keys.filter(key => live.some(collection => collection?.has(key))).length;
    };
    try {
      for (const key of keys) line.joinLine({ key, till: "one", lines: [{ product: "PAPER", qty: "1" }] });
      const held = retained();
      await line.storeLine(store);
      const rows = await store.list();
      await store.remove(rows);
      Object.assign(window, { retained });
      return { held, stored: rows.length, waiting: line.notStored().length };
    } finally {
      Set.prototype.add = add;
      Map.prototype.set = set;
    }
  }, ["/src/pos-line.ts", "/src/pos-queue.ts"]);
  expect(counts).toEqual({ held: 96, stored: 96, waiting: 0 });
  await page.requestGC();
  expect(await page.evaluate(() => (window as unknown as { retained(): number }).retained())).toBe(0);
});

// A three-place currency lets the payment prove both suggestions work.
// Read the document afresh after every attempt, including refusals.
for (const language of ["tr", "de", "en"]) {
  const point = language === "en" ? "." : ",";
  for (const field of ["amount", "unitPrice", "qty", "correction"] as const) {
    const payment = field === "amount";
    const dot = !payment && language === "en";
    const comma = !payment && language !== "en";
    const examples: [string, string | [string, string] | null][] = [
      ["2.750", dot ? "2.750" : ["2" + point + "75", "2750"]],
      ["2,750", comma ? "2.750" : ["2" + point + "75", "2750"]],
      ["1.500", dot ? "1.500" : ["1" + point + "50", "1500"]],
      ["1,500", comma ? "1.500" : ["1" + point + "50", "1500"]],
      ["1.234", dot ? "1.234" : ["1" + point + "2340", "1234"]],
      ["1,234", comma ? "1.234" : ["1" + point + "2340", "1234"]],
      ["1.234,5", language === "en" ? null : "1234.5"],
      ["12.500,00", language === "en" ? null : "12500.00"],
      ["0,125", "0.125"],
      ["1500", "1500"],
      ["1" + point + "50", "1.50"],
      ["12.345", dot ? "12.345" : ["12" + point + "3450", "12345"]],
      ["12345", "12345"],
      ["12" + point + "3450", "12.345"],
    ];
    test(`typed amounts in ${language} on ${field}`, async ({ page }) => {
      const call = caller(page, await signIn(page));
      const words = await (await page.request.get("/api/v1/i18n/" + language)).json();
      const text = (key: string): string => words[key];
      if (language !== "tr") await pickLanguage(page, language, (await labels(page))("shell.settings"));
      const [kwd] = (await call("currency.list", { show: "all", query: "KWD" })).rows;
      if (!kwd.inUse) await call("currency.switch_on", { id: kwd.id, version: kwd.version });
      const name = "Partner " + unique();
      const partner = await call("partners.create", { name, kind: payment ? "supplier" : "customer" });
      const correcting = field === "correction";
      const key = correcting ? "qty" : field;
      const action = payment ? "purchase.record_payment" : correcting ? "sales.update_line" : "sales.add_line";
      const label = text(payment ? "purchase.field.amount" : field === "unitPrice" ? "sales.field.unit_price" : "sales.field.qty");
      const title = text(payment ? "purchase.action.record_payment" : "sales.action.add_text");
      const dialog = page.getByRole("dialog");
      const edit = page.getByTitle(text("detail.correct").replace("{field}", label), { exact: true });
      const box = (correcting ? page : dialog).getByLabel(label, { exact: true });
      const about = { partner: partner.id, currency: "KWD" };
      const today = new Date().toISOString().slice(0, 10);
      const order = await call(payment ? "purchase.create_order" : "sales.create_quote", about);
      let id = order.id;
      const stored = async (): Promise<string[]> => {
        const doc = await call(payment ? "purchase.supplier_invoice" : "sales.quote", { id });
        return (payment ? doc.payments : doc.lines).map((row: Record<string, string>) => row[key]);
      };
      if (payment) {
        const sku = "P" + unique();
        const number = "B" + unique();
        // The same one-person workspace as the supplier payment walk.
        const { rows } = await call("approvals.policies", {});
        for (const tier of rows) {
          if (tier.subject === "purchase.order" && Number(tier.fromAmount) < 1_000_000) {
            await call("approvals.update_policy", { id: tier.id, version: tier.version, fromAmount: "1000000" });
          }
        }
        await call("currency.set_rate", { currency: "KWD", day: today, rate: "10" });
        await call("products.create", { sku, name: sku, unit: "KG" });
        await call("purchase.add_line", { id, product: sku, qty: "1", unitPrice: "30000", vatCode: "KDV20A" });
        const { version, lines } = await call("purchase.order", { id });
        await call("purchase.submit", { id, version });
        await call("purchase.receive", { id: lines[0].id, qty: "1", place: "STOCK" });
        id = (await call("purchase.enter_invoice", { id, number, day: today })).id;
        await openEntry(page, text("purchase.nav.orders"), text);
        await page.getByRole("cell", { name, exact: true }).click();
        await page.getByRole("cell", { name: number, exact: true }).click();
        await expect(page.getByRole("heading", { name: number, exact: true })).toBeVisible();
      } else {
        const description = "Visit " + unique();
        if (correcting) await call("sales.add_line", { id, description, qty: "1.500", unitPrice: "10", vatCode: "KDV20" });
        await openEntry(page, text("sales.nav.quotes"), text);
        await page.getByRole("cell", { name: order.code, exact: true }).click();
        if (correcting) await page.getByRole("cell", { name: description, exact: true }).click();
      }
      const sent = sentAs(page, action, key);
      if (correcting) {
        await edit.click();
        await expect(box).toHaveValue("1.500");
        await box.press("Enter");
        await expect(edit).toBeVisible();
        expect(await stored()).toEqual(["1.500"]);
        expect(sent).toEqual([]);
      }
      for (const [typed, expected] of examples) {
        const before = await stored();
        const count = sent.length;
        if (correcting) {
          await edit.click();
        } else {
          await page.getByRole("button", { name: title, exact: true }).click();
          if (payment) {
            await dialog.getByLabel(text("purchase.field.paid_on"), { exact: true }).fill(today);
            await dialog.getByLabel(text("purchase.field.reference"), { exact: true }).fill(unique());
          } else {
            await dialog.getByLabel(text("sales.field.description"), { exact: true }).fill("Visit " + unique());
            await dialog.getByLabel(text("sales.field.unit_price"), { exact: true }).fill("1");
            await dialog.getByRole("combobox", { name: text("sales.field.vat"), exact: true }).selectOption({ label: "KDV20" });
          }
        }
        await box.fill("");
        await box.pressSequentially(typed);
        if (correcting) await box.press("Enter");
        else await dialog.getByRole("button", { name: title, exact: true }).click();
        if (typeof expected !== "string") {
          const message = expected
            ? text("field.ambiguous_number").replace("{decimal}", expected[0]).replace("{grouped}", expected[1])
            : text("field.invalid_number");
          await expect(box).toHaveAccessibleDescription(message);
          expect(await stored(), typed).toEqual(before);
          expect(sent, typed).toHaveLength(count);
          await box.press("Escape");
        } else {
          await expect(box).toBeHidden();
          expect(sent.slice(count), typed).toEqual([expected]);
          const after = await stored();
          // Payments omit trailing decimal zeros and can arrive in any order.
          const digits = (value: string) => value.replace(/(\.\d*?)0+$/, "$1").replace(/\.$/, "");
          const wanted = correcting ? [expected] : [...before, expected];
          expect(after.map(digits).sort(), typed).toEqual(wanted.map(digits).sort());
        }
      }
    });
  }
}
