import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// YerlyBot answering in words (spec 036), where the workspace has a model:
// the owner points it at the walks' model in the building, and a question is
// answered from the help articles, naming the one it used, which opens. The
// model is sent the question and the articles alone; that it is never sent a
// row is the platform's test. Walked at a phone's width and a laptop's.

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
  test(`YerlyBot answers from the articles (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    // The walks share one workspace: the model is registered by whichever
    // walk comes first, and the others find it there.
    const shown = await act(page, token, "agents.model", {});
    if (!shown.model) {
      await act(page, token, "agents.set_model", {
        place: "local",
        endpoint: "walk-model",
        model: "walk-model",
      });
    }

    await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
    const bubble = page.getByRole("dialog", { name: text("helper.title") });
    // turkish-on-purpose: a Turkish question, answered from the Turkish article
    await bubble.getByRole("textbox", { name: text("helper.ask") }).fill("faturayı nasıl keserim");
    await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
    const said = bubble.getByRole("status");
    await expect(said).toContainText("Fatura kesmek");
    await expect(said).not.toContainText("[invoice.issue]");
    await expect(said.getByText(text("helper.used"))).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`helper-ask-${name}.png`) });
    await said.getByRole("button", { name: "Fatura kesmek" }).click();
    await expect(bubble.getByRole("heading", { name: "Fatura kesmek" })).toBeVisible();
  });
}

async function enableAsking(page: Page, token: string) {
  if (!(await act(page, token, "agents.model", {})).model) {
    await act(page, token, "agents.set_model", {
      place: "local", endpoint: "walk-model", model: "walk-model",
    });
  }
}

test("review a waiting step by keyboard, cancel, retry a refusal and send once", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const token = await signIn(page);
  const text = await labels(page);
  await enableAsking(page, token);
  const input = { paidOn: "2026-12-22", amount: "1234.50", partner: "partner:7", phone: "private", extra: "x".repeat(80) };
  const step = {
    action: "invoice.record_payment", outcome: "waiting", input,
    preview: {
      paidOn: { label: "invoice.field.paid_on", value: input.paidOn, format: "date" },
      amount: { label: "invoice.field.amount", value: input.amount, format: "decimal" },
      partner: { label: "sales.field.partner", value: "Acme" },
      phone: { value: "[masked]" },
    },
  };
  const writes: unknown[] = [];
  await page.route("**/api/v1/action", async (route) => {
    const body = route.request().postDataJSON();
    const call = typeof body.action === "string" ? body : body.action;
    if (["agents.ask", "help.ask"].includes(call.name ?? call.action)) {
      return route.fulfill({ json: { covered: true, used: [], steps: [step] } });
    }
    if ((call.name ?? call.action) !== step.action) return route.continue();
    writes.push(call.context);
    if (writes.length === 1) return route.fulfill({ status: 422, json: { code: "action.bad_input" } });
    return route.fulfill({ json: null });
  });
  await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
  const bubble = page.getByRole("dialog", { name: text("helper.title") });
  const ask = async () => {
    await bubble.getByRole("textbox", { name: text("helper.ask") }).fill("record payment");
    await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
  };
  await ask();
  const card = bubble.getByRole("alertdialog", { name: text("action.confirm") });
  await expect(card).toContainText(text("invoice.field.paid_on"));
  await expect(card).toContainText("22.12.2026");
  await expect(card).toContainText("Acme");
  await expect(card.getByText("1.234,50", { exact: true })).toBeVisible();
  await expect(card).toContainText("Extra");
  await expect(card).toContainText(input.extra);
  await expect(card).not.toContainText("private");
  expect(await card.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await card.getByRole("button", { name: text("action.cancel") }).press("Enter");
  await expect(card).toHaveCount(0);
  expect(writes).toEqual([]);
  await ask();
  const yes = card.getByRole("button", { name: text("action.yes_go_ahead") });
  await yes.press("Enter");
  await expect(card.getByRole("alert")).toContainText(text("action.bad_input"));
  expect(writes).toEqual([input]);
  await yes.evaluate((el) => {
    (el as HTMLButtonElement).click();
    (el as HTMLButtonElement).click();
  });
  await expect(bubble).toContainText(text("agents.outcome.taken"));
  await expect(card).toHaveCount(0);
  expect(writes).toEqual([input, input]);
});

for (const source of ["bubble", "form"] as const) {
  test(`a lost answer and an in-flight retry create one partner from the ${source}`, async ({ page }) => {
    const token = await signIn(page);
    const text = await labels(page);
    const name = `Retry ${unique()}`;
    const keys: (string | null)[] = [];
    const step = { action: "partners.create", outcome: "waiting", input: { name, kind: "customer" } };
    await page.route("**/api/v1/action", async (route) => {
      const request = route.request();
      const { action } = request.postDataJSON();
      const called = typeof action === "string" ? action : action.name;
      if (called === "agents.ask" || called === "help.ask") {
        return route.fulfill({ json: { covered: true, used: [], steps: [step] } });
      }
      if (called !== step.action) return route.continue();
      keys.push(await request.headerValue("idempotency-key"));
      // Drop only the answer. The first and third writes reach the real
      // server. Supply the middle response to reproduce the race reliably.
      if (keys.length === 1) {
        const first = await route.fetch();
        expect(first.ok()).toBeTruthy();
        return route.abort();
      }
      if (keys.length === 2) {
        return route.fulfill({ status: 409, json: { code: "once.in_flight" } });
      }
      return route.continue();
    });

    if (source === "bubble") {
      await enableAsking(page, token);
      await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
      const bubble = page.getByRole("dialog", { name: text("helper.title") });
      await bubble.getByRole("textbox", { name: text("helper.ask") }).fill(name);
      await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
    } else {
      await openEntry(page, text("partners.nav.partners"));
      await page.getByRole("button", { name: text("partners.action.create") }).click();
      await page.getByLabel(text("partners.field.name")).fill(name);
    }
    const submit = page.getByRole("button", {
      name: text(source === "bubble" ? "action.yes_go_ahead" : "action.save"), exact: true,
    });
    await submit.click();
    await expect(page.getByText(text("shell.failed"), { exact: true })).toBeVisible();
    await submit.click();
    await expect(page.getByText(text("once.in_flight"), { exact: true })).toBeVisible();
    await submit.click();
    if (source === "bubble") {
      await expect(page.getByText(text("agents.outcome.taken"), { exact: true })).toBeVisible();
    } else {
      await expect(page.getByRole("cell", { name, exact: true }).first()).toBeVisible();
    }
    const { rows } = await act(page, token, "partners.list", { query: name });
    expect(keys[0]).toBeTruthy();
    expect.soft(keys).toEqual([keys[0], keys[0], keys[0]]);
    expect(rows.filter((row: { name: string }) => row.name === name)).toHaveLength(1);
  });
}

test("the first waiting card keeps focus and shows each journal line", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const token = await signIn(page);
  const text = await labels(page);
  await enableAsking(page, token);
  const stamp = unique().slice(-6);
  const account = async (prefix: string, kind: string) => {
    const code = prefix + "." + stamp;
    const name = `Journal ${kind} ${stamp}`;
    await act(page, token, "accounting.add_account", { code, name, kind });
    return { code, name };
  };
  const debit = await account("120", "asset");
  const credit = await account("600", "income");
  const lines = [
    { account: debit.code, debit: "1234.50", credit: null, note: "private" },
    { account: credit.code, credit: "1234.50" },
  ];
  const step = {
    action: "accounting.add_entry", outcome: "waiting",
    input: { lines, description: "Journal review", day: null, postedOn: "2026-12-22", sendCopy: true, is_final: false },
    preview: {
      lines: {
        value: [{ ...lines[0], note: "[personal]" }, lines[1]],
        columns: {
          account: { label: "accounting.field.account", lookup: "accounting.account" },
          debit: { label: "accounting.field.debit", format: "money" },
          credit: { label: "accounting.field.credit", format: "money" },
        },
      },
    },
  };
  await page.route("**/api/v1/action", (route) => {
    const { action } = route.request().postDataJSON();
    if (action !== "agents.ask" && action !== "help.ask") return route.continue();
    return route.fulfill({ json: { covered: true, used: [], steps: [step, step] } });
  });
  await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
  const bubble = page.getByRole("dialog", { name: text("helper.title") });
  await bubble.getByRole("textbox", { name: text("helper.ask") }).fill("record entries");
  await bubble.getByRole("button", { name: text("agents.action.ask"), exact: true }).click();
  const cards = bubble.getByRole("alertdialog");
  await expect(cards).toHaveCount(2);
  const first = cards.first();
  await expect(first).toBeFocused();
  const yes = first.getByRole("button", { name: text("action.yes_go_ahead") });
  await expect(first).toContainText(text("accounting.field.lines"));
  const rows = first.getByRole("listitem");
  await expect(rows).toHaveCount(2);
  await expect(rows.first()).toContainText(text("accounting.field.account"));
  await expect(rows.first()).toContainText(debit.name);
  await expect(rows.first()).toContainText(text("accounting.field.debit"));
  await expect(rows.first()).toContainText(text("accounting.field.note"));
  await expect(rows.first()).toContainText(text("agents.step.hidden"));
  await expect(rows.last()).toContainText(text("accounting.field.credit"));
  await expect(rows.last()).toContainText(credit.name);
  await expect(first.getByText("₺1.234,50", { exact: true })).toHaveCount(2);
  await expect(first).not.toContainText("private");
  await expect(first).not.toContainText("null");
  await expect(first).not.toContainText(text("accounting.field.day"));
  await expect(rows.first()).not.toContainText(text("accounting.field.credit"));
  await expect(first).toContainText("22.12.2026");
  await expect(first).toContainText("Send copy");
  await expect(first).toContainText("Is final");
  await expect(first).toContainText(text("agents.step.yes"));
  await expect(first).toContainText(text("agents.step.no"));
  expect(await first.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  await yes.press("Enter");
  await expect(cards).toHaveCount(1);
  await expect(first).toBeFocused();
  await yes.press("Enter");
  await expect(cards).toHaveCount(0);
  await expect(bubble.getByText(text("agents.outcome.taken"), { exact: true }).last()).toBeFocused();
});
