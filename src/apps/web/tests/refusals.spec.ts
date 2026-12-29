import { expect, test } from "@playwright/test";
import { labels, openEntry, signIn } from "./session";

for (const offline of [false, true]) {
  test(`a foreign refusal speaks the reader's language (offline: ${offline})`, async ({ page }) => {
    await signIn(page);
    const text = await labels(page);
    await openEntry(page, text("partners.nav.partners"));
    await page.getByRole("button", { name: text("partners.action.create") }).click();
    const name = page.getByLabel(text("partners.field.name"));
    await page.setViewportSize({ width: 375, height: 600 });
    await name.fill("Example");
    const code = offline ? "absent.unknown" : "calibration.retired";
    if (offline) await page.route("**/api/v1/i18n/**", route => route.abort());
    await page.route("**/api/v1/action", route => {
      if (route.request().postDataJSON().action.name !== "partners.create") return route.continue();
      return route.fulfill({ status: 400, json: { code } });
    });
    await page.getByRole("button", { name: text("action.save") }).click();
    const alert = page.getByRole("alert").filter({ hasText: text(offline ? "shell.failed" : code) });
    await expect(alert).toBeInViewport();
  });
}
