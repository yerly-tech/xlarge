import { expect, test, type Page } from "@playwright/test";
import { DEVELOPER_PASSWORD, labels, revealEntry, signIn } from "./session";

// The owner takes the whole workspace away (spec 082): asked for on its
// screen, made by the server in the background, and downloaded as the file a
// restore takes. Walked at a phone's width, which asks, and a laptop's, which
// finds the day's one already asked and downloads it; one a day is the
// workspace's, and these walks share one. Photographed.

test.describe.configure({ mode: "serial" });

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
  test(`the owner asks for the whole workspace and downloads it (${name})`, async ({ page }) => {
    test.setTimeout(120_000);
    await page.setViewportSize({ width, height });
    // What the server drew the takeout's screen with, said if its button never
    // shows: under a full run's load it once opened with every field empty.
    const drawn: string[] = [];
    page.on("response", async (response) => {
      if (!response.url().includes("/api/v1/action")) return;
      if (!(response.request().postData() ?? "").includes('"screen:workspace.takeout"')) return;
      // The data the screen was drawn with, which is what was missing; the
      // components before it are the same every time.
      const body = await response.text().catch(() => "");
      const data = body.indexOf("updateDataModel");
      drawn.push(`${response.status()} ${data < 0 ? body.slice(0, 1500) : body.slice(data, data + 1500)}`);
    });
    const token = await signIn(page);
    const text = await labels(page);
    const title = page.getByRole("heading", { level: 1, name: text("workspace.title.takeouts"), exact: true });
    await menu(page, text("workspace.nav.takeouts"));
    await expect(title).toBeVisible();
    const ask = page.getByRole("button", { name: text("workspace.action.takeout_ask") });
    if (name === "phone") {
      await ask.click();
      await page.getByRole("button", { name: text("action.yes_go_ahead"), exact: true }).click();
    }
    // Made by the server's loop, which looks every fifteen seconds.
    // Exact: the ready state's name is the start of the name of one still being made.
    const ready = page.getByRole("cell", { name: text("workspace.takeout_state.ready"), exact: true }).first();
    await expect(async () => {
      await menu(page, text("workspace.nav.takeouts"));
      await expect(title).toBeVisible();
      await expect(ready).toBeVisible({ timeout: 1_000 });
    }).toPass({ timeout: 75_000 });
    // One a day: asked, so not offered again.
    await expect(ask).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.screenshot({ path: test.info().outputPath(`takeouts-${name}.png`), fullPage: true });

    await ready.click();
    await expect(
      page.getByRole("heading", { level: 1, name: text("workspace.title.takeout"), exact: true }),
    ).toBeVisible();
    await page.route("**/api/v1/export/workspace.takeout_file**", route =>
      route.fulfill({ status: 403, json: { code: "identity.step_up_needed" } }), { times: 1 });
    const answered = page.waitForResponse((response) =>
      response.ok() && response.url().includes("/api/v1/export/workspace.takeout_file"),
    );
    const saving = page.waitForEvent("download");
    const download = page.getByRole("button", { name: text("workspace.action.takeout_download") });
    try {
      await expect(download).toBeVisible({ timeout: 15_000 });
    } catch (error) {
      throw new Error(`${error}\nthe takeout's screen as the server drew it:\n${drawn.join("\n")}`);
    }
    await download.click();
    const proof = page.getByRole("dialog");
    await proof.getByLabel(text("auth.field.password")).fill(DEVELOPER_PASSWORD);
    await proof.getByRole("button", { name: text("action.yes_go_ahead") }).click();
    const file = await answered;
    expect(file.status()).toBe(200);
    expect(file.headers()["content-disposition"]).toMatch(/^attachment;.*\.xlarge/);
    expect(file.headers()["cache-control"]).toBe("no-store");
    const saved = await saving;
    expect(saved.suggestedFilename()).toMatch(/\.xlarge$/);
    // What arrived is a takeout: its first line says so. Read from the export
    // with the person's session: this machine's browser refuses to write the
    // download it began.
    const fetched = await page.request.get(file.url(), {
      headers: { authorization: `Bearer ${token}` },
    });
    expect(fetched.ok()).toBeTruthy();
    expect((await fetched.text()).slice(0, 400)).toContain("xlarge-takeout/");
    await page.screenshot({ path: test.info().outputPath(`takeout-${name}.png`), fullPage: true });
  });
}
