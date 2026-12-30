import { expect, test, type Page } from "@playwright/test";
import { labels, press, revealEntry, signIn, unique } from "./session";

// Manufacturing (spec 092), walked at a phone's width and a laptop's and
// photographed: an order made from a bill's screen, confirmed with its copy,
// its operation started and done with the minutes it took, and completed
// with its scrap. Batches, the books, a component
// short and eight completions at once are `manufacturing/tests/rules.rs`
// and `just rehearse manufacturing`.

test.describe.configure({ mode: "serial" });

async function caller(page: Page, token: string) {
  return async (action: string, context: Record<string, unknown>) => {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: `Bearer ${token}` },
      data: { surfaceId: "", action, context },
    });
    expect(response.ok(), `${action}: ${await response.text()}`).toBeTruthy();
    return response.json();
  };
}

async function menu(page: Page, label: string): Promise<void> {
  const text = await labels(page);
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  const entry = page.getByRole("button", { name: label, exact: true });
  // A phone's drawer, or at a desk its group's panel (spec 213).
  if (!(await entry.isVisible())) await revealEntry(page, entry, label);
  await entry.click();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`an order is made from its bill, confirmed, started and completed (${name})`, async ({ page }) => {
    test.setTimeout(90_000);
    await page.setViewportSize({ width, height });
    const token = await signIn(page);
    const text = await labels(page);
    const call = await caller(page, token);
    const made = `MK-${unique()}`.slice(0, 20);
    const part = `PT-${unique()}`.slice(0, 20);
    const centre = `C${unique()}`.slice(0, 20);
    await call("products.create", { sku: made, name: `Kit ${made}`, unit: "PCS" });
    await call("products.create", { sku: part, name: `Part ${part}`, unit: "PCS" });
    await call("manufacturing.add_centre", { code: centre, name: "Filling", rate: "120" });
    const bill = await call("manufacturing.add_bill", { product: made, name: `Kit bill ${made}`, yields: "1" });
    const withPart = await call("manufacturing.add_part", { id: bill.id, version: bill.version, product: part, qty: "2" });
    await call("manufacturing.add_step", {
      id: bill.id,
      version: withPart.version,
      name: "Fill",
      centre,
      minutes: "30",
    });

    await menu(page, text("manufacturing.nav.bills"));
    await page.getByRole("row").filter({ hasText: `Kit bill ${made}` }).click();
    await expect(page.getByRole("heading", { level: 1, name: new RegExp(`Kit bill ${made}`) })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`mfg-bill-${name}.png`), fullPage: true });
    await press(page.getByRole("button", { name: text("manufacturing.action.make"), exact: true }));
    const making = page.getByRole("dialog");
    await making.getByLabel(text("manufacturing.field.qty"), { exact: true }).fill("3");
    const makingIt = page.waitForResponse(
      (response) => response.ok() && (response.request().postData()?.includes("manufacturing.make") ?? false),
    );
    await making.getByRole("button", { name: text("manufacturing.action.make"), exact: true }).click();
    // An unnamed shelf is the first internal place by code. Another walk may
    // have added one that sorts before STOCK, so the parts go on the place
    // this order uses.
    const order = (await (await makingIt).json()) as { shelf: string };
    await call("stock.receive", { sku: part, from: "SUPPLIER", to: order.shelf, qty: "10", value: "50" });

    // The order's own screen: confirmed, started, completed.
    await expect(page.getByRole("heading", { level: 1, name: /URT-\d{4}-\d{4}/ })).toBeVisible();
    await press(page.getByRole("button", { name: text("manufacturing.action.confirm"), exact: true }));
    // A draft already offers "start the operation". Confirm reads the screen
    // again, and a dialog opened on the screen it replaces is torn down with
    // it, so the submit button never sits still. The order is confirmed first.
    await expect(page.getByRole("heading").getByText(text("manufacturing.state.confirmed"))).toBeVisible();
    // Its operation recorded where it is done (spec 093): started, which
    // starts the order, then done with the minutes it took.
    await press(page.getByRole("button", { name: text("manufacturing.action.start_step"), exact: true }));
    const starting = page.getByRole("dialog");
    await starting.getByLabel(text("manufacturing.field.position"), { exact: true }).selectOption("1");
    await starting.getByRole("button", { name: text("manufacturing.action.start_step"), exact: true }).click();
    await expect(page.getByRole("heading").getByText(text("manufacturing.state.in_progress"))).toBeVisible();
    await press(page.getByRole("button", { name: text("manufacturing.action.done_step"), exact: true }));
    const finishing = page.getByRole("dialog");
    await finishing.getByLabel(text("manufacturing.field.position"), { exact: true }).selectOption("1");
    await finishing.getByLabel(text("manufacturing.field.minutes_taken"), { exact: true }).fill("100");
    await finishing.getByRole("button", { name: text("manufacturing.action.done_step"), exact: true }).click();
    await expect(page.getByRole("row").filter({ hasText: text("manufacturing.step_state.done") })).toBeVisible();
    await press(page.getByRole("button", { name: text("manufacturing.action.complete"), exact: true }));
    const completing = page.getByRole("dialog");
    await completing.getByLabel(text("manufacturing.field.scrap"), { exact: true }).fill("1");
    await completing.getByRole("button", { name: text("manufacturing.action.complete"), exact: true }).click();
    await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    await expect(page.getByRole("heading").getByText(text("manufacturing.state.done"))).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`mfg-order-${name}.png`), fullPage: true });
  });
}
