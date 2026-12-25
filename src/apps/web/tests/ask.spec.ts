import { expect, test } from "@playwright/test";
import { labels, signIn, unique } from "./session";

test("Turkish keyboard alone chooses the second customer", { tag: "@path" }, async ({ page }) => {
  const token = await signIn(page);
  const name = "Ada" + unique();
  for (let i = 0; i < 2; i++) {
    const response = await page.request.post("/api/v1/action", {
      headers: { authorization: "Bearer " + token },
      data: { surfaceId: "", action: "partners.create", context: { name } },
    });
    expect(response.ok()).toBeTruthy();
  }
  await page.keyboard.press("Control+k");
  await expect(page.getByRole("dialog").getByRole("combobox")).toBeFocused();
  // turkish-on-purpose: enter the exact Turkish declaration.
  await page.keyboard.insertText(name + " müşterisini aç");
  const options = page.getByRole("dialog").getByRole("option");
  await expect(options.nth(1)).toContainText(name);
  const code = await options.nth(1).locator("span").last().innerText();
  await page.keyboard.press("ArrowDown");
  await expect(options.nth(1)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText(code, { exact: true }).first()).toBeVisible();
});

test("a phone offers a blank form and drops a late answer", { tag: "@path" }, async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await signIn(page);
  const text = await labels(page);
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  await page.route("**/api/v1/action", async (route) => {
    const body = route.request().postDataJSON();
    if (body.action === "shell.ask" && body.context.text === "old request") {
      await held;
      await route.fulfill({ json: { kind: "open", title: "Late", screen: "screen:crm.leads" } });
    } else await route.continue();
  });
  await page.keyboard.press("Control+k");
  const box = page.getByRole("dialog").getByRole("combobox");
  const first = page.getByRole("dialog").getByRole("option").first();
  const sent = page.waitForRequest((r) => r.postData()?.includes("shell.ask") ?? false);
  await box.fill("old request");
  await sent;
  // turkish-on-purpose: the registered write phrase.
  await box.fill("Unsubmitted adında müşteri ekle");
  await expect(first).toContainText(text("shell.ask_write"));
  const late = page.waitForResponse((response) => {
    const data = response.request().postData() ?? "";
    return data.includes("shell.ask") && data.includes("old request");
  });
  release();
  await (await late).finished();
  await expect(first).toContainText(text("shell.ask_write"));
  await first.click();
  await expect(page.getByLabel(text("partners.field.name")).first()).toHaveValue("");
});
