import { expect, test } from "@playwright/test";
import { labels, revealEntry, signIn } from "./session";

// A server whose company door is not set up (spec 036). The bubble is there
// and Help works; Write to the team is not offered. Walked at a phone's width
// and a laptop's, and photographed. `just e2e` starts a server that sets the
// company door, so this walk starts one that does not.

for (const [width, height, name] of [
  [390, 844, "phone"],
  [1280, 800, "desktop"],
] as const) {
  test(`without the company door, the bubble offers no writing to the team (${name})`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await signIn(page);
    const text = await labels(page);

    const entry = page.getByRole("button", { name: text("identity.nav.people"), exact: true });
    if (!(await entry.isVisible())) await revealEntry(page, entry, text("identity.nav.people"));
    await entry.click();
    await expect(page.getByRole("heading", { name: text("identity.title.people") }).first()).toBeVisible();

    const home = page.waitForResponse((response) =>
      response.url().endsWith("/api/v1/action") && response.request().postDataJSON()?.action === "help.home",
    );
    await page.getByRole("button", { name: text("helper.open"), exact: true }).click();
    const bubble = page.getByRole("dialog", { name: text("helper.title") });
    await expect(bubble).toBeVisible();
    expect((await home).ok()).toBeTruthy();
    await expect(bubble.getByText(text("helper.for_this_screen"))).toBeVisible();
    await expect(bubble.getByRole("button", { name: text("helper.write_to_team") })).toHaveCount(0);
    await expect(bubble.getByText(text("helper.write_to_team"))).toHaveCount(0);
    // Home, where Write to the team would sit, under the articles for this screen.
    await page.screenshot({ path: test.info().outputPath(`helper-no-team-${name}.png`) });

    await bubble.getByRole("button", { name: text("helper.tab.messages"), exact: true }).click();
    await expect(bubble.getByRole("button", { name: text("helper.new_message") })).toHaveCount(0);
    await expect(bubble.getByText(text("helper.write_to_team"))).toHaveCount(0);

    await bubble.getByRole("button", { name: text("helper.tab.help"), exact: true }).click();
    await expect(bubble.getByRole("heading", { name: text("shell.group.system") })).toBeVisible();
  });
}
