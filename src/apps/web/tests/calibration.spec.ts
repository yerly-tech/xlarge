import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, signIn, unique } from "./session";

// Past its day: a batch of reagent and a balance's calibration.
//
// A notification is the announcement of a rule, never its enforcement. So the
// bell and the refusal are asserted in the same test, for the same batch, and
// cannot drift into a product that announces a rule and then lets the work
// through. The month-ahead half of this — a server started thirty-one days
// later judging a batch that was in date when it arrived — is
// `scripts/rehearse/thirty-first-day.sh`; here the days are simply behind us,
// which is the same question asked on today.
//
// An overdue calibration does not stop maintenance (decided 2026-09-19). What
// it stops is a measurement, and the measurement is phase 3's result entry,
// which asks the calibration lock inside its own write. So the second test
// asks the lock, and watches the list say the same thing in words.

/** Run one action the way a screen does, with the session the browser holds. */
async function act(page: Page, token: string, action: string, context: unknown) {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  return { status: answer.status(), body: await answer.json() };
}

/** A day in the workspace's timezone, `days` from today. The workspace this
 *  server makes for itself is in Istanbul, and a day is always a workspace's
 *  day, never the machine's. */
function day(days: number): string {
  const at = new Date(Date.now() + days * 86_400_000);
  return new Intl.DateTimeFormat("en-CA", { timeZone: "Europe/Istanbul" }).format(at);
}

async function mustWork(page: Page, token: string, action: string, context: unknown) {
  const done = await act(page, token, action, context);
  expect(done.status, `${action}: ${JSON.stringify(done.body)}`).toBe(200);
  return done.body;
}

test("an expired batch cannot be given to a customer, and the bell said so first", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const sku = `REAGENT-${unique()}`;
  const lot = `L-${unique()}`;
  const lastDay = day(-1);

  await mustWork(page, token, "products.create", { sku, name: "A reagent", unit: "KG" });
  await mustWork(page, token, "stock.keep_in_batches", { sku, batches: true });
  await mustWork(page, token, "stock.find_or_create_lot", { sku, code: lot, expiresOn: lastDay });
  await mustWork(page, token, "stock.receive", { sku, lot, from: "SUPPLIER", to: "STOCK", qty: "3" });

  // The bell, first: the rules are run the way the hourly job runs them.
  await mustWork(page, token, "alerts.evaluate", {});
  const told = text("stock.alert.lot_expired").replace("{code}", lot).replace("{expiredOn}", lastDay);
  expect(told, "the alert's words carry the batch and its day").not.toBe(text("stock.alert.lot_expired"));
  await page.getByRole("button", { name: text("shell.notifications"), exact: true }).click();
  await expect(page.getByText(told)).toBeVisible();
  await page.getByRole("button", { name: text("shell.notifications"), exact: true }).click();

  // Then the work, through the screen a person would use.
  await openEntry(page, text("stock.nav.issue"));
  const product = page.getByLabel(text("stock.field.product"));
  await expect(product).toBeVisible();
  await product.selectOption({ label: sku });
  const batch = page.getByLabel(text("stock.field.lot"));
  await batch.fill(lot);
  await page.getByLabel(text("stock.field.from")).selectOption({ value: "STOCK" });
  await page.getByLabel(text("stock.field.to")).selectOption({ value: "CUSTOMER" });
  await page.getByLabel(text("stock.field.qty")).fill("1");
  await page.getByRole("button", { name: text("stock.action.issue") }).click();

  // Refused, naming the batch and its last day, on the box that named it.
  const refused = text("stock.lot_expired").replace("{lot}", lot).replace("{expiredOn}", lastDay);
  expect(refused, "the refusal's words carry the batch and its day").not.toBe(text("stock.lot_expired"));
  await expect(page.getByText(refused)).toBeVisible();
  await expect(batch).toHaveAttribute("aria-invalid", "true");

  // And nothing left the shelf.
  const onHand = (await mustWork(page, token, "stock.on_hand", { sku })) as {
    rows: { sku: string; location: string; qty: string }[];
  };
  const here = onHand.rows.filter((row) => row.sku === sku && row.location === "STOCK");
  expect(here.map((row) => String(row.qty))).toEqual(["3"]);
  expect(onHand.rows.filter((row) => row.sku === sku && row.location === "CUSTOMER")).toHaveLength(0);
});

test("an overdue instrument is listed as overdue, and the lock says no and when it was due", async ({ page }) => {
  const token = await signIn(page);
  const text = await labels(page);
  const code = `BAL-${unique()}`;
  const due = day(-1);

  await mustWork(page, token, "equipment.create", { code, name: "Analytical balance" });
  await mustWork(page, token, "calibration.enrol", { equipment: code, intervalDays: 365 });
  await mustWork(page, token, "calibration.record", {
    equipment: code,
    calibratedOn: day(-366),
    dueOn: due,
    outcome: "pass",
  });

  // The question a measurement will ask, and its answer.
  const lock = await mustWork(page, token, "calibration.lock_status", { equipment: code });
  expect(lock).toMatchObject({ answer: "denied", code: "calibration.overdue", dueOn: due });

  // The list says it in words, not as `overdue`.
  await openEntry(page, text("calibration.nav.calibrations"));
  await expect(page.getByRole("heading", { name: text("calibration.title.list") })).toBeVisible();
  const row = page.getByRole("row", { name: new RegExp(code) });
  await expect(row.getByRole("cell", { name: text("calibration.status.overdue"), exact: true })).toBeVisible();
  await expect(row.getByRole("cell", { name: "overdue", exact: true })).toHaveCount(0);
});
