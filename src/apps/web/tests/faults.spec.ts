import { expect, test, type Page } from "@playwright/test";
import { labels, openEntry, press, showFullMenu, signIn, unfold, unique } from "./session";

// Faults (spec 034). A member of staff reports one from a phone, saying it
// stops the instrument; a manager is told in the bell, sees it, opens the work
// that fixes it, finishes the work saying what it cost, and resolves the
// fault; the member of staff is told. Walked at a phone's width and a
// laptop's, and photographed.

const PASSWORD = "a long enough password for anyone";

async function menu(page: Page, label: string): Promise<void> {
  await openEntry(page, label);
}

/** Signs in at the door as somebody other than the developer. */
async function door(page: Page, email: string): Promise<void> {
  const text = await labels(page);
  await page.evaluate(() => window.sessionStorage.removeItem("xlarge.session"));
  await page.goto("/");
  await page.getByLabel(text("auth.field.email")).fill(email);
  await page.getByLabel(text("auth.field.password")).fill(PASSWORD);
  await page.getByRole("button", { name: text("auth.action.sign_in"), exact: true }).click();
  await expect(page.getByRole("button", { name: text("shell.account"), exact: true })).toBeVisible({
    timeout: 15_000,
  });
  await expect(page.getByLabel(text("auth.field.email"))).toHaveCount(0);
  await showFullMenu(page, text);
}

/** Opens the bell, waits for these words in it, and closes it again. */
async function told(page: Page, words: string): Promise<void> {
  const text = await labels(page);
  const bell = page.getByRole("button", { name: text("shell.notifications"), exact: true });
  await bell.click();
  await expect(page.getByText(words).first()).toBeVisible();
  await bell.click();
}

/** Moves a piece of work on through the move form, saying what it cost. */
async function move(page: Page, title: string, state: string, cost?: string): Promise<void> {
  const text = await labels(page);
  await menu(page, text("equipment.nav.requests"));
  await press(page.getByRole("button", { name: text("equipment.action.move_request"), exact: true }));
  await expect(page.getByRole("heading", { name: text("equipment.title.move_request") }).first()).toBeVisible();
  await page.getByRole("combobox", { name: text("equipment.field.request") }).selectOption({ label: title });
  await page.getByLabel(text("equipment.field.to")).selectOption({ label: text(`equipment.state.${state}`) });
  if (cost) await page.getByLabel(text("equipment.field.cost")).fill(cost);
  await page.getByRole("button", { name: text("action.save"), exact: true }).click();
  await expect(await unfold(page.getByRole("button", { name: text("equipment.action.move_request"), exact: true }))).toBeVisible();
}

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`staff report a fault and it is seen, worked on and resolved (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    const owner = await signIn(page);
    const text = await labels(page);
    const act = async (token: string, action: string, context: Record<string, unknown>) => {
      const answer = await page.request.post("/api/v1/action", {
        headers: { authorization: `Bearer ${token}` },
        data: { surfaceId: "", action, context },
      });
      expect(answer.ok(), `${action}: ${await answer.text()}`).toBeTruthy();
      return answer.json();
    };
    const stamp = unique();
    const code = `PUMP-${stamp}`;
    await act(owner, "equipment.create", { code, name: `Pump ${stamp}` });
    const staff = `staff-${stamp}@example.com`;
    const manager = `manager-${stamp}@example.com`;
    for (const [email, role] of [
      [staff, "staff"],
      [manager, "manager"],
    ]) {
      await act(owner, "identity.invite", { email, name: role, role });
      await act(owner, "identity.set_password", { email, password: PASSWORD });
    }

    // The member of staff, from the door.
    await door(page, staff);
    await menu(page, text("equipment.nav.faults"));
    await page.getByRole("button", { name: text("equipment.action.report_fault"), exact: true }).click();
    const title = `The pump stops ${stamp}`;
    await page.getByLabel(text("equipment.field.title"), { exact: true }).fill(title);
    await page.getByRole("combobox", { name: text("equipment.field.equipment") }).selectOption({ label: code });
    await page.getByLabel(text("equipment.field.severity")).selectOption({ label: text("equipment.severity.critical") });
    await page.getByLabel(text("equipment.field.stops_use")).check();
    await page.screenshot({ path: test.info().outputPath(`fault-report-${name}.png`) });
    await page.getByRole("button", { name: text("equipment.action.report_fault"), exact: true }).click();
    await expect(page.getByRole("cell", { name: title })).toBeVisible();

    // The rules are run the way the job runs them, and the manager is told.
    await act(owner, "alerts.evaluate", {});
    await door(page, manager);
    await told(
      page,
      text("equipment.alert.fault_stops_use").replace("{title}", title).replace("{equipment}", code),
    );

    // Seen, its work opened: neither is offered again.
    await menu(page, text("equipment.nav.faults"));
    await page.getByPlaceholder(text("list.search")).fill(stamp);
    await page.getByRole("cell", { name: title }).click();
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
    const seeing = page.getByRole("button", { name: text("equipment.action.acknowledge_fault"), exact: true });
    await seeing.click();
    await expect(seeing).toHaveCount(0);
    const opening = page.getByRole("button", { name: text("equipment.action.fault_request"), exact: true });
    await press(opening);
    await expect(opening).toHaveCount(0);
    await expect(page.getByText(text("equipment.state.new"), { exact: true })).toBeVisible();
    await page.screenshot({ path: test.info().outputPath(`fault-${name}.png`) });

    // The work: started, then done, with what it cost.
    await move(page, title, "in_progress");
    await move(page, title, "done", "250");
    // Done work leaves the open list; the fault's own screen says it is done.
    await page.getByPlaceholder(text("list.search")).fill(stamp);
    await expect(page.getByRole("cell", { name: title })).toHaveCount(0);

    // Resolved and closed: nothing is offered on it any more.
    await menu(page, text("equipment.nav.faults"));
    await page.getByPlaceholder(text("list.search")).fill(stamp);
    await page.getByRole("cell", { name: title }).click();
    await expect(page.getByText(text("equipment.state.done"), { exact: true })).toBeVisible();
    await press(page.getByRole("button", { name: text("equipment.action.resolve_fault"), exact: true }));
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel(text("equipment.field.resolution")).fill("A new seal");
    await dialog.getByRole("button", { name: text("equipment.action.resolve_fault"), exact: true }).click();
    await expect(
      page.getByRole("button", { name: text("equipment.action.resolve_fault"), exact: true }),
    ).toHaveCount(0);
    await expect(page.getByText("A new seal")).toBeVisible();

    // What it cost is on the instrument's own line.
    const lines = (await act(owner, "equipment.reliability", {})) as { rows: { code: string; cost: string }[] };
    expect(lines.rows.find((row) => row.code === code)?.cost).toMatch(/^250(\.0+)?$/);

    // And the member of staff is told.
    await door(page, staff);
    await told(page, text("equipment.notice.fault_resolved").replace("{title}", title));
  });
}
