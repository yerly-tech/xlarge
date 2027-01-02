import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, showFullMenu, signIn, unique } from "./session";

// Asking, and somebody else deciding.
//
// A stocktake difference is the first thing in this product that one person
// asks for and another posts. What has to hold on screen is what holds in the
// database (`src/platform/tests/approvals.rs`): the asker is told before they
// send it that it will wait, the one who asked is never offered it to decide,
// somebody senior enough is, and until they say yes the shelf holds what it
// held.
//
// Every test asks as a person made for it, so the name on the request is this
// test's and nobody else's: the decide form offers a request by who asked.

/** Run one action the way a screen does, with a session's token. */
async function act(page: Page, token: string, action: string, context: unknown) {
  const answer = await page.request.post("/api/v1/action", {
    headers: { authorization: `Bearer ${token}` },
    data: { surfaceId: "", action, context },
  });
  return { status: answer.status(), body: await answer.json() };
}

type Person = { email: string; password: string };

/** A manager, invited through the product's own action. The default policy
 *  for a stocktake difference asks a manager, so they may ask and may not
 *  decide what they asked. */
async function aManager(page: Page, token: string, name: string): Promise<Person> {
  const email = `${name}-${unique()}@example.com`;
  const password = "a long enough password for anyone";
  for (const call of [
    { action: "identity.invite", context: { email, name, role: "manager" } },
    { action: "identity.set_password", context: { email, password } },
  ]) {
    const done = await act(page, token, call.action, call.context);
    expect(done.status, `${call.action}: ${JSON.stringify(done.body)}`).toBe(200);
  }
  return { email, password };
}

/** Sign in as somebody other than the developer, through the screen. */
async function signInAs(page: Page, who: Person): Promise<string> {
  const text = await labels(page);
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(who.email);
  await page.getByLabel(text("auth.field.password")).fill(who.password);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  // The workspace, and the door gone: which screen is behind it is the
  // server's answer, not this test's (`session.ts`).
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible();
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
  const token = await page.evaluate(() => window.sessionStorage.getItem("xlarge.session"));
  if (!token) throw new Error("signed in, but the client kept no session");
  await showFullMenu(page, text);
  return token;
}

/** A product with ten on the shelf, and the places a count moves between. */
async function aShelfOfTen(page: Page, token: string) {
  const sku = `DRUM-${unique()}`;
  expect((await act(page, token, "products.create", { sku, name: "A drum", unit: "KG" })).status).toBe(200);
  for (const [code, kind] of [["STOCK", "internal"], ["SUPPLIER", "supplier"], ["COUNT", "inventory"]]) {
    // Already there from another test, or from the seed: the places are the
    // workspace's, not this test's.
    await act(page, token, "stock.add_location", { code, name: code, kind });
  }
  const received = await act(page, token, "stock.receive", { sku, from: "SUPPLIER", to: "STOCK", qty: "10" });
  expect(received.status, JSON.stringify(received.body)).toBe(200);
  return sku;
}

/** What the shelf holds of one product, as the ledger counts it. */
async function onTheShelf(page: Page, token: string, sku: string) {
  const onHand = await act(page, token, "stock.on_hand", { sku });
  const here = (onHand.body as { rows: { sku: string; location: string; qty: string }[] }).rows
    .filter((row) => row.sku === sku && row.location === "STOCK");
  expect(here, JSON.stringify(onHand.body)).toHaveLength(1);
  return String(here[0]?.qty);
}

/** The requests waiting for the person this token belongs to, asked by `asker`. */
async function waitingFrom(page: Page, token: string, asker: string) {
  const inbox = await act(page, token, "approvals.inbox", {});
  expect(inbox.status, JSON.stringify(inbox.body)).toBe(200);
  const rows = (inbox.body as { rows: { requestedBy: string }[] }).rows;
  return rows.filter((row) => row.requestedBy === asker);
}

/** The two lists of the approvals screen: what waits for this person, and what
 *  they asked for themselves. Only the second says when a request was resolved. */
function approvalLists(page: Page, text: (code: string) => string) {
  const resolved = page.getByRole("columnheader", { name: text("approvals.field.resolved"), exact: true });
  const lists = page.getByRole("table");
  return { waiting: lists.filter({ hasNot: resolved }), mine: lists.filter({ has: resolved }) };
}

/** Fill the first step of the stocktake form: two found on the shelf. */
async function countTwoMore(page: Page, sku: string) {
  const text = await labels(page);
  await openEntry(page, text("stock.nav.adjust"));
  const product = page.getByLabel(text("stock.field.product"));
  await expect(product).toBeVisible();
  await product.selectOption({ label: sku });
  await page.getByLabel(text("stock.field.from")).selectOption({ value: "COUNT" });
  await page.getByLabel(text("stock.field.to")).selectOption({ value: "STOCK" });
  await page.getByLabel(text("stock.field.qty")).fill("2");
}

test("a single stocktake difference asks for a batch only for a tracked product", async ({ page }) => {
  const owner = await signIn(page);
  const text = await labels(page);
  const plain = await aShelfOfTen(page, owner);
  const sku = `BATCH-${unique()}`;
  for (const call of [
    { action: "products.create", context: { sku, name: "A batch", unit: "KG" } },
    { action: "stock.keep_in_batches", context: { sku, batches: true } },
    { action: "stock.find_or_create_lot", context: { sku, code: "LOT-A" } },
  ]) {
    const done = await act(page, owner, call.action, call.context);
    expect(done.status, JSON.stringify(done.body)).toBe(200);
  }
  const asker = await aManager(page, owner, "batch");
  await signInAs(page, asker);
  await countTwoMore(page, plain);
  const lot = page.getByLabel(text("stock.field.lot"), { exact: true });
  await expect(lot).toHaveCount(0);
  await page.getByLabel(text("stock.field.product")).selectOption({ label: sku });
  await expect(lot).toBeVisible();
  await page.getByRole("button", { name: text("action.next") }).click();
  await expect(page.getByRole("alert")).toContainText(text("field.required"));
  await lot.fill("LOT-A");
  await page.getByRole("button", { name: text("action.next") }).click();
  await page.getByRole("button", { name: text("stock.action.ask_to_adjust") }).click();
  await expect.poll(async () => (await waitingFrom(page, owner, asker.email)).length).toBe(1);
});

test("a stocktake difference says it will be asked for, before it is sent", async ({ page }) => {
  const owner = await signIn(page);
  const text = await labels(page);
  const sku = await aShelfOfTen(page, owner);
  const asker = await aManager(page, owner, "asker");
  await signInAs(page, asker);

  await countTwoMore(page, sku);
  await page.getByRole("button", { name: text("action.next") }).click();

  // Before anything is sent: who decides, and that nothing moves meanwhile.
  await expect(page.getByText(text("stock.adjust.asked_for"))).toBeVisible();
  expect(await waitingFrom(page, owner, asker.email), "nothing is asked until it is sent").toHaveLength(0);

  await page.getByRole("button", { name: text("stock.action.ask_to_adjust") }).click();
  await expect(page.getByRole("heading", { name: text("stock.title.list") })).toBeVisible();
  await expect.poll(async () => (await waitingFrom(page, owner, asker.email)).length).toBe(1);
});

test("the person who asked is not offered it to decide, and somebody who can is", async ({ page }) => {
  const owner = await signIn(page);
  const text = await labels(page);
  const sku = await aShelfOfTen(page, owner);
  const asker = await aManager(page, owner, "asker");
  const askerToken = await signInAs(page, asker);

  const asked = await act(page, askerToken, "stock.ask_to_adjust", { sku, from: "COUNT", to: "STOCK", qty: "2" });
  expect(asked.status, JSON.stringify(asked.body)).toBe(200);

  // The asker's own first screen counts it as theirs, waiting on somebody else.
  const mine = (await act(page, askerToken, "shell.metrics", {})).body as { waitingForMe: number; myPending: number };
  expect(mine.myPending).toBeGreaterThanOrEqual(1);
  await openEntry(page, text("shell.nav.dashboard"));
  const theirs = page.getByText(text("shell.metric.my_pending"), { exact: true });
  await expect(page.locator("[data-xl-tile]").filter({ has: theirs }).locator(".xl-tile-figure")).toHaveText(
    String(mine.myPending),
  );

  // Their own requests hold it, and what waits for them does not.
  await openEntry(page, text("approvals.nav.waiting"));
  await expect(page.getByRole("heading", { name: text("approvals.title.waiting") })).toBeVisible();
  const { waiting: forThem, mine: theirOwn } = approvalLists(page, text);
  await expect(theirOwn.getByRole("cell", { name: asker.email })).toBeVisible();
  await expect(forThem.getByRole("cell", { name: asker.email })).toHaveCount(0);

  // The owner's does, saying which role it needs, in words.
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await signIn(page);
  await openEntry(page, text("approvals.nav.waiting"));
  const row = approvalLists(page, text).waiting.getByRole("row", { name: new RegExp(asker.email.replace(/[.+]/g, "\\$&")) });
  await expect(row).toBeVisible();
  await expect(row.getByRole("cell", { name: text("identity.role.manager") })).toBeVisible();
  await expect(row.getByRole("cell", { name: text("approvals.subject.stock.adjustment") })).toBeVisible();

  // And the owner's first screen counts it.
  const waiting = (await act(page, owner, "shell.metrics", {})).body as { waitingForMe: number };
  expect(waiting.waitingForMe).toBeGreaterThanOrEqual(1);
  await openEntry(page, text("shell.nav.dashboard"));
  const forMe = page.getByText(text("shell.metric.waiting_for_me"), { exact: true });
  await expect(page.locator("[data-xl-tile]").filter({ has: forMe }).locator(".xl-tile-figure")).toHaveText(
    String(waiting.waitingForMe),
  );

  // Asked anyway, through the door, the asker is told who can.
  const step = (await waitingFrom(page, owner, asker.email))[0] as unknown as { id: string };
  const refused = await act(page, askerToken, "approvals.decide", { step: step.id, decision: "approved" });
  expect(refused.status, JSON.stringify(refused.body)).toBe(400);
  expect(refused.body).toMatchObject({
    code: "approvals.asker_cannot_decide",
    params: { role: "identity.role.manager" },
  });
});

test("nothing moves while it waits, and a yes posts it", async ({ page }) => {
  const owner = await signIn(page);
  const text = await labels(page);
  const sku = await aShelfOfTen(page, owner);
  const asker = await aManager(page, owner, "counter");
  const askerToken = await signInAs(page, asker);

  const asked = await act(page, askerToken, "stock.ask_to_adjust", { sku, from: "COUNT", to: "STOCK", qty: "2" });
  expect(asked.status, JSON.stringify(asked.body)).toBe(200);
  expect(await onTheShelf(page, owner, sku), "a request is not a move").toBe("10");

  // The owner decides, on the decide form, choosing the request by who asked.
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await signIn(page);
  await openEntry(page, text("approvals.nav.waiting"));
  await page.getByRole("button", { name: text("approvals.action.decide") }).click();
  const picker = page.getByLabel(text("approvals.field.step"));
  const option = picker.locator("option").filter({ hasText: sku });
  await expect(option).toContainText(asker.email);
  await picker.selectOption(await option.getAttribute("value") ?? "");
  await page.getByLabel(text("approvals.field.decision")).selectOption({ label: text("approvals.decision.approved") });
  await page.getByRole("button", { name: text("approvals.action.decide") }).click();
  // A decision is asked about before it is sent, and nothing is sent until
  // the person says yes (the phase-3 audit).
  await expect(page.getByRole("alertdialog")).toBeVisible();
  expect(await onTheShelf(page, owner, sku), "sent before the yes").toBe("10");
  await page.getByRole("button", { name: text("action.yes_go_ahead") }).click();
  await expect(page.getByRole("heading", { name: text("approvals.title.waiting") })).toBeVisible();

  await expect.poll(() => onTheShelf(page, owner, sku)).toBe("12");
  expect(await waitingFrom(page, owner, asker.email), "decided, so no longer waiting").toHaveLength(0);
});

test("a refusal naming a field this screen has no box for is still shown", async ({ page }) => {
  // The decide form has two boxes, `step` and `decision`. The door behind it
  // answers with fields that are on neither — `unit` here, `qty` when an
  // approved difference would take a shelf below zero — and a mark for a box
  // that is not there is read by nobody: no mark, no sentence, no notice, and
  // a button that looks dead however often it is pressed.
  const owner = await signIn(page);
  const text = await labels(page);

  // A product counted in kilograms and a difference asked for in them. Nothing
  // of it has ever moved, so its unit can still be changed — and once it is,
  // the quantity waiting for a decision was counted in a unit the product no
  // longer has (`stock.unit_changed`, on `unit`).
  const sku = `DRUM-${unique()}`;
  const made = await act(page, owner, "products.create", { sku, name: "A drum", unit: "KG" });
  expect(made.status, JSON.stringify(made.body)).toBe(200);
  for (const [code, kind] of [["STOCK", "internal"], ["COUNT", "inventory"]]) {
    await act(page, owner, "stock.add_location", { code, name: code, kind });
  }
  const asker = await aManager(page, owner, "unit");
  const askerToken = await signInAs(page, asker);
  const asked = await act(page, askerToken, "stock.ask_to_adjust", {
    sku,
    from: "COUNT",
    to: "STOCK",
    qty: "2",
  });
  expect(asked.status, JSON.stringify(asked.body)).toBe(200);

  const product = made.body as { id: string; version: number };
  const changed = await act(page, owner, "products.update", {
    id: product.id,
    version: product.version,
    unit: "G",
  });
  expect(changed.status, JSON.stringify(changed.body)).toBe(200);

  // The owner decides, on the form the product gives them for it.
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await signIn(page);
  await openEntry(page, text("approvals.nav.waiting"));
  await page.getByRole("button", { name: text("approvals.action.decide") }).click();
  const picker = page.getByLabel(text("approvals.field.step"));
  const option = picker.locator("option").filter({ hasText: sku });
  await expect(option).toContainText(asker.email);
  await picker.selectOption(await option.getAttribute("value") ?? "");
  await page.getByLabel(text("approvals.field.decision")).selectOption({ label: text("approvals.decision.approved") });
  await page.getByRole("button", { name: text("approvals.action.decide") }).click();
  // A decision is asked about before it is sent (the phase-3 audit).
  await page.getByRole("button", { name: text("action.yes_go_ahead") }).click();

  // The server's sentence, on the screen, in the reader's own language.
  await expect(page.getByRole("alert")).toHaveText(text("stock.unit_changed"));
});

test("a refusal on a step that is not showing walks the wizard back to it", async ({ page }) => {
  // turkish-on-purpose: the button a person presses twice is named here in
  // the words they read on it.
  // The wizard draws one step at a time. It already walks back to the step
  // that refuses when it is the one refusing; the server's refusals arrive
  // after the last step, and used to be marked on a box that was not in the
  // tree — nothing drawn, nothing moved, and "Onaya gönder" doing nothing
  // twice.
  const owner = await signIn(page);
  const text = await labels(page);
  const sku = await aShelfOfTen(page, owner);
  const asker = await aManager(page, owner, "somewhere");
  await signInAs(page, asker);

  await openEntry(page, text("stock.nav.adjust"));
  const product = page.getByLabel(text("stock.field.product"));
  await expect(product).toBeVisible();
  await product.selectOption({ label: sku });
  // The same place twice. No box can say this on its own — it is true of the
  // pair — so the server is the first to know, and by then the person is on
  // the step that holds neither box.
  await page.getByLabel(text("stock.field.from")).selectOption({ value: "STOCK" });
  await page.getByLabel(text("stock.field.to")).selectOption({ value: "STOCK" });
  await page.getByLabel(text("stock.field.qty")).fill("2");
  await page.getByRole("button", { name: text("action.next") }).click();
  await expect(page.getByText(text("stock.adjust.asked_for"))).toBeVisible();
  await page.getByRole("button", { name: text("stock.action.ask_to_adjust") }).click();

  // Back on the step that holds `to`, with the mark on the box and the
  // sentence under it.
  const to = page.getByLabel(text("stock.field.to"));
  await expect(to).toBeVisible();
  await expect(to).toHaveAttribute("aria-invalid", "true");
  await expect(page.getByText(text("stock.same_place"))).toBeVisible();

  // And nothing was asked for: a refused request is not a request.
  expect(await waitingFrom(page, owner, asker.email), "refused, so nothing waits").toHaveLength(0);
});

test("a workspace whose timezone this browser cannot read still draws its dates", async ({ page }) => {
  // The timezone belongs to the workspace, and `Intl` throws on a name it does
  // not recognise. Nothing in this client catches that: one workspace saved
  // with a misspelt zone drew every screen with a date as a blank page,
  // including the one somebody would use to correct it.
  const owner = await signIn(page);
  const text = await labels(page);
  const sku = await aShelfOfTen(page, owner);
  const asker = await aManager(page, owner, "far-away");
  const askerToken = await signInAs(page, asker);
  const asked = await act(page, askerToken, "stock.ask_to_adjust", { sku, from: "COUNT", to: "STOCK", qty: "2" });
  expect(asked.status, JSON.stringify(asked.body)).toBe(200);

  // The same workspace, described with a timezone nobody has heard of.
  await page.route("**/api/v1/action", async (route) => {
    const sent = route.request().postDataJSON() as { action?: string } | null;
    if (sent?.action !== "shell.describe") return route.continue();
    const answer = await route.fetch();
    // Nobody is signed in yet on the first of these, and a refusal describes
    // no workspace.
    if (!answer.ok()) return route.fulfill({ response: answer });
    const described = (await answer.json()) as { workspace?: { timezone: string } };
    if (described.workspace) described.workspace.timezone = "Mars/Olympus_Mons";
    await route.fulfill({ response: answer, json: described });
  });

  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await signIn(page);
  // A screen whose table has a column of moments in it, which is where the
  // formatter is asked for the workspace's zone.
  await openEntry(page, text("approvals.nav.waiting"));
  await expect(page.getByRole("heading", { name: text("approvals.title.waiting") })).toBeVisible();
  const { waiting } = approvalLists(page, text);
  await expect(waiting.getByRole("cell", { name: asker.email })).toBeVisible();
  await expect(waiting.getByRole("columnheader", { name: text("approvals.field.requested_at") })).toBeVisible();
});

for (const width of [1280, 390]) {
  test(`the order and the approval identify each other (${width})`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    const owner = await signIn(page);
    const text = await labels(page);
    const tag = unique();
    const supplier = `Mill ${tag}`;
    const sku = `BAR-${tag}`;
    const call = async (action: string, context: unknown) => {
      const result = await act(page, owner, action, context);
      expect(result.status, JSON.stringify(result.body)).toBe(200);
      return result.body;
    };
    const party = await call("partners.create", { name: supplier, kind: "supplier" });
    await call("products.create", { sku, name: "Bar", unit: "KG" });
    const buyer = await signInAs(page, await aManager(page, owner, "buyer"));
    const made = await call("purchase.create_order", { partner: party.id });
    // Above the tier used by the walks that receive goods immediately.
    await call("purchase.add_line", { id: made.id, product: sku, qty: "2", unitPrice: "600000", vatCode: "KDV20A" });
    const order = await call("purchase.order", { id: made.id });
    const sent = await act(page, buyer, "purchase.submit", { id: made.id, version: order.version });
    expect(sent.status, JSON.stringify(sent.body)).toBe(200);
    await openEntry(page, text("purchase.nav.orders"));
    await page.getByRole("row").filter({ hasText: supplier }).click();
    await expect(page.getByRole("definition").filter({ hasText: text("identity.role.manager") })).toBeVisible();
    await page.getByRole("button", { name: text("approvals.field.step"), exact: true }).click();
    const card = page.getByRole("heading").filter({ hasText: order.code });
    await expect(card).toContainText(supplier);
    await expect(card).toContainText("1200000.00 TRY");
    await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
    await signIn(page);
    await openEntry(page, text("approvals.nav.waiting"));
    const row = page.getByRole("row").filter({ hasText: order.code });
    await expect(row).toContainText(supplier);
    await expect(row).toContainText("1200000.00 TRY");
    await row.click();
    await expect(card).toContainText(supplier);
    await openEntry(page, text("approvals.nav.waiting"));
    await page.getByRole("button", { name: text("approvals.action.decide") }).click();
    const option = page.getByLabel(text("approvals.field.step")).locator("option").filter({ hasText: order.code });
    await expect(option).toContainText(supplier);
    await expect(option).toContainText("1200000.00 TRY");
  });
}
