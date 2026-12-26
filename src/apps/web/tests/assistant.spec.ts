import { expect, test, type Page } from "@playwright/test";
import { labels, revealEntry, signIn, unique } from "./session";

// The assistant (spec 033). The owner points the workspace at a model in the
// building — the walks' stand-in, which the server reaches through rig as it
// would reach Ollama — lends it the drafting of quotes, and asks for a quote
// in words. What the assistant did is shown step by step, and the draft it
// made opens on its own screen. At the default level the model is told that a
// step was done and how many records, never a value: that is the platform's
// tests; here the person's side of it is walked, at a phone's width and a
// laptop's, and photographed.

async function act(page: Page, token: string, action: string, context: Record<string, unknown>) {
  const response = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
  return response.json();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`a request in words becomes a draft quote (${name})`, { tag: "@path" }, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const stamp = unique();
    // Names nobody else has. The stored name is two words and the request
    // names only the first: a one-word display name is a reference before
    // the model sees it (spec 148), and the stand-in searches for the word
    // it was given.
    const customer = `Walkfield${stamp}`;
    const caustic = `Walkcaustic${stamp}`;
    const acetone = `Walkacetone${stamp}`;
    await act(page, token, "partners.create", { name: `${customer} Kimya`, kind: "customer" });
    // The SKU must not sit inside the word the request names. `C` plus the
    // stamp is the end of `Walkcaustic`, and after the list answers that SKU
    // the next call is held back as a leak.
    for (const [sku, product] of [[`ZC${stamp}`, caustic], [`ZA${stamp}`, acetone]]) {
      const made = await act(page, token, "products.create", { sku, name: `${product} soda`, unit: "KG" });
      await act(page, token, "sales.set_price", { id: `product:${made.id}`, price: "42.50", vat: "KDV20" });
    }

    const menu = async (code: string) => {
      const entry = page.getByRole("button", { name: text(code), exact: true });
      if (!(await entry.isVisible())) await revealEntry(page, entry, text(code));
      await entry.click();
    };

    // The owner's model: one in the building, named by the operator.
    await menu("agents.nav.model");
    const local = page.locator("form").filter({
      has: page.getByRole("button", { name: text("agents.action.use_local"), exact: true }),
    });
    await local
      .getByRole("combobox", { name: text("agents.field.local_model"), exact: true })
      .selectOption({ label: "walk-model" });
    await local.getByLabel(text("agents.field.model"), { exact: true }).fill("walk-model");
    await local.getByRole("button", { name: text("agents.action.use_local"), exact: true }).click();
    await expect(page.getByText(text("agents.place.local"), { exact: true }).first()).toBeVisible();

    // What the owner lends it: drafting quotes, asked to be confirmed.
    await menu("agents.nav.lendings");
    const lending = page.locator("form").filter({
      has: page.getByRole("button", { name: text("agents.action.lend"), exact: true }),
    });
    await lending
      .getByRole("combobox", { name: text("agents.field.rights"), exact: true })
      .selectOption({ label: text("agents.rights.sales.drafting_quotes") });
    await lending.getByRole("button", { name: text("agents.action.lend"), exact: true }).click();
    const confirming = page.getByRole("alertdialog");
    if (await confirming.isVisible()) {
      await confirming.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    }
    await expect(
      page.getByRole("row").filter({ hasText: text("agents.rights.sales.drafting_quotes") }).first(),
    ).toBeVisible();

    // The request, in words.
    await menu("agents.nav.assistant");
    const asking = page.locator("form").filter({
      has: page.getByRole("button", { name: text("agents.action.ask"), exact: true }),
    });
    await asking
      .getByRole("combobox", { name: text("agents.field.rights"), exact: true })
      .selectOption({ label: text("agents.rights.sales.drafting_quotes") });
    await asking
      .getByLabel(text("agents.field.words"), { exact: true })
      .fill(`a quote for ${customer}: 10 kg ${caustic}, 5 kg ${acetone}`);
    await asking.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();

    // Each step, done; the model's last words; and the draft, to open.
    const steps = page.getByRole("list", { name: text("agents.steps") }).getByRole("listitem");
    for (const count of [4, 5, 6]) {
      await expect(steps).toHaveCount(count, { timeout: 30_000 });
      await expect(steps.last()).toContainText(text("agents.outcome.waiting"));
      await steps.last().getByRole("button", { name: text("agents.action.take") }).click();
      await steps.last().getByRole("button", { name: text("action.yes_go_ahead") }).click();
    }
    await expect(steps).toHaveCount(6, { timeout: 30_000 });
    await expect(steps.getByText(text("agents.outcome.done"), { exact: true })).toHaveCount(6);
    // Where the run stands (spec 213, 2C): one stage is the current one, said
    // to a screen reader, and with every step done it is the last. A line of
    // stages on a laptop, one under another on a phone.
    await expect(page.locator('[aria-current="step"]')).toHaveCount(1);
    await expect(steps.nth(5)).toHaveAttribute("aria-current", "step");
    const first = await steps.nth(0).boundingBox();
    const second = await steps.nth(1).boundingBox();
    if (width < 640) expect(second!.y).toBeGreaterThanOrEqual(first!.y + first!.height - 1);
    else expect(Math.abs(second!.y - first!.y)).toBeLessThan(2);
    await expect(page.getByText("The draft quote is ready for you to check.")).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`assistant-${name}.png`), fullPage: true });

    // Nothing on the page runs sideways off a phone.
    const wide = await page.evaluate(() => document.documentElement.scrollWidth);
    expect(wide).toBeLessThanOrEqual(width);

    await steps.nth(3).getByRole("button", { name: text("agents.action.open"), exact: true }).click();
    await expect(page.getByText(caustic).first()).toBeVisible();
    await expect(page.getByText(acetone).first()).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`draft-${name}.png`), fullPage: true });
    // A customer's long name breaks inside its card rather than widening a
    // phone's page (Yerly, 2026-10-06).
    const draftWide = await page.evaluate(() => document.documentElement.scrollWidth);
    expect(draftWide).toBeLessThanOrEqual(width);
  });
}

test("review and take a waiting step on the assistant screen", { tag: "@path" }, async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const token = await signIn(page);
  const text = await labels(page);
  if (!(await act(page, token, "agents.model", {})).model) {
    await act(page, token, "agents.set_model", {
      place: "local", endpoint: "walk-model", model: "walk-model",
    });
  }
  await act(page, token, "agents.lend", { rights: "sales.drafting_quotes" });
  const entry = page.getByRole("button", { name: text("agents.nav.assistant"), exact: true });
  if (!(await entry.isVisible())) await revealEntry(page, entry, text("agents.nav.assistant"));
  await entry.click();

  const input = { partner: "partner:7", other: "unlabelled" };
  const writes: unknown[] = [];
  const keys: Record<string, (string | null)[]> = { "sales.create_quote": [], "agents.ask": [] };
  await page.route("**/api/v1/action", async (route) => {
    const call = route.request().postDataJSON().action;
    const asked = keys[call?.name];
    if (!asked) return route.continue();
    asked.push(await route.request().headerValue("idempotency-key"));
    // The first answer to each does not say what became of it. It is asked
    // about again under the same key, and that answer does.
    const said = asked.length % 2 === 1 ? {} : { headers: { "x-xl-outcome": "done; repeat" } };
    if (call.name === "sales.create_quote") {
      writes.push(call.context);
      return route.fulfill({ ...said, json: {} });
    }
    const step = {
      outcome: "waiting", action: "sales.create_quote", input,
      preview: { partner: { label: "sales.field.partner", value: "Acme" } },
    };
    return route.fulfill({ ...said, json: { steps: [step] } });
  });
  const asking = page.locator("form").filter({
    has: page.getByRole("button", { name: text("agents.action.ask"), exact: true }),
  });
  await asking.getByRole("combobox", { name: text("agents.field.rights"), exact: true })
    .selectOption({ label: text("agents.rights.sales.drafting_quotes") });
  await asking.getByLabel(text("agents.field.words"), { exact: true }).fill("prepare a quote");
  await asking.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
  const steps = page.getByRole("list", { name: text("agents.steps") });
  const take = steps.getByRole("button", { name: text("agents.action.take"), exact: true });
  await take.press("Enter");
  const review = steps.getByRole("alertdialog");
  await expect(review).toContainText(text("sales.field.partner"));
  await expect(review).toContainText("Acme");
  await expect(review).toContainText("unlabelled");
  await review.getByRole("button", { name: text("action.cancel") }).press("Enter");
  await expect(review).toHaveCount(0);
  expect(writes).toEqual([]);
  await take.press("Enter");
  await review.getByRole("button", { name: text("action.yes_go_ahead") }).press("Enter");
  await expect(steps).toContainText(text("agents.outcome.taken"));
  expect(writes).toEqual([input, input]);
  for (const asked of Object.values(keys)) {
    expect(asked).toEqual([asked[0], asked[0]]);
    expect(asked[0]).toBeTruthy();
  }
});
