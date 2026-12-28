import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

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
    await expect(page.getByRole("alert")).toContainText("1,234");
    await expect(page.getByRole("alert")).toContainText("1234");
    expect(Number(await worth())).toBe(7);
  });
}

/** Settings, chosen by keyboard or from behind a dialog: the words of the
 *  page change, and the next reading of the screen does not come. */
async function switchWithoutReading(page: Page, settings: string, to: string): Promise<void> {
  await page.route("**/api/v1/action", async (route) => {
    const name = String(route.request().postDataJSON()?.action?.name ?? "");
    if (name.startsWith("screen:")) return route.abort();
    return route.fallback();
  });
  await page.evaluate(() => (document.querySelector("#xl-account") as HTMLElement).click());
  await page.getByRole("menuitem", { name: settings, exact: true }).dispatchEvent("click");
  await page.locator('[data-language="' + to + '"]').dispatchEvent("click");
  await expect(page.locator("html")).toHaveAttribute("lang", to);
  await page.waitForTimeout(1000);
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
  await worth.press("End");
  await page.keyboard.type("4");
  await save.click();
  await expect(page.locator("form").getByRole("alert")).toContainText("1.234");
  await expect(page.locator("form").getByRole("alert")).toContainText("1234");
  expect(await rows()).toHaveLength(0);
  // Emptied and typed again, it is the language of now.
  await worth.fill("");
  await worth.fill("1.234");
  await save.click();
  await expect.poll(async () => (await rows()).map((row) => Number(row.worth))).toEqual([1.234]);
});

test("a German number typed before the language changed keeps its value", async ({ page }) => {
  const { german, english, call } = await inGerman(page);
  await openEntry(page, german["crm.nav.leads"]!, (code) => german[code]!);
  await page.getByRole("button", { name: german["crm.action.create"]!, exact: true }).first().click();
  const title = "Sprache " + unique();
  await page.getByLabel(german["crm.field.title"]!, { exact: true }).fill(title);
  await page.getByLabel(german["crm.field.worth"]!, { exact: true }).fill("1,234");
  await switchWithoutReading(page, german["shell.settings"]!, "en");
  await page.locator("form").getByRole("button", { name: english["crm.action.create"]!, exact: true }).click();
  await expect
    .poll(async () => ((await call("crm.leads", { query: title })).rows as { worth: string }[]).map((row) => Number(row.worth)))
    .toEqual([1.234]);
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
  await box.getByRole("textbox", { name: "M Red" }).fill("1,234");
  await switchWithoutReading(page, german["shell.settings"]!, "en");
  const sent = page.waitForRequest((request) => {
    const action = request.method() === "POST" && request.url().endsWith("/api/v1/action") ? request.postDataJSON()?.action : undefined;
    return (action?.name ?? action) === "sales.apply_matrix";
  });
  await box.getByRole("button", { name: english["sales.action.matrix"]!, exact: true }).click();
  const body = JSON.stringify((await sent).postDataJSON());
  expect(body).toContain('"1.234"');
  await expect(box).toBeHidden();
});
