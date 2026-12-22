import { expect, test, type Page } from "@playwright/test";
import { labels, signIn } from "./session";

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

test("review a waiting step by keyboard, cancel, retry a refusal and send once", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const token = await signIn(page);
  const text = await labels(page);
  if (!(await act(page, token, "agents.model", {})).model) {
    await act(page, token, "agents.set_model", {
      place: "local", endpoint: "walk-model", model: "walk-model",
    });
  }
  const input = { paidOn: "2026-12-22", amount: "1234.50", partner: "partner:7", phone: "private", extra: "x".repeat(80) };
  const step = {
    action: "invoice.record_payment", outcome: "waiting", input,
    preview: {
      paidOn: { label: "invoice.field.paid_on", value: input.paidOn, format: "date" },
      amount: { label: "invoice.field.amount", value: input.amount, format: "money" },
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
  await expect(card).toContainText("1.234,50");
  await expect(card).toContainText("extra");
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
